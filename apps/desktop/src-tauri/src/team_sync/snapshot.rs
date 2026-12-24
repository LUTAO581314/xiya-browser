//! Session snapshots: pull before launch, push on close.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use sha2::{Digest, Sha256};

use super::crypto::{decode_key, decrypt_payload, encrypt_payload, snapshot_aad};
use super::http::{
    auth_header, base_url, ensure_ok, extract_error, fetch_profiles, http_for_cfg,
    put_octets_with_retry, TeamRequestError,
    DEFAULT_TIMEOUT_SECS, SNAPSHOT_TIMEOUT_SECS,
};
use super::lease::{
    acquire_lock, release_held_lease, release_launch_lease, release_lease_id, spawn_heartbeat_for,
    LeaseReleaseOutcome,
};
use super::metadata::register_profile_metadata;
use super::resources;
use super::session_pack::{pack_session, unpack_session, SESSION_WHITELIST};
use super::{
    can_upload_own, can_upsert_profile_metadata, config, report_audit_event, spill_team_events,
    team_action_error, vault_key_missing_error, with_current_team_session, Envelope, Lease,
    ProfileMeta, TeamConfig,
};
use crate::models::Profile;
use crate::AppContext;

pub(super) async fn download_snapshot(
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    revision: u64,
) -> Result<(u64, Option<String>, Vec<u8>), String> {
    let resp = client
        .get(format!(
            "{}/api/v1/sync/profiles/{profile_id}/snapshot",
            base_url(&cfg.server_url)
        ))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("下载团队快照失败：{error}"))?;
    let status = resp.status();
    if !status.is_success() {
        let status_code = status.as_u16();
        let text = resp
            .text()
            .await
            .map_err(|error| format!("读取团队快照 HTTP {status_code} 错误响应失败：{error}"))?;
        let detail = extract_error(&text).unwrap_or_else(|| {
            let snippet: String = text.chars().take(300).collect();
            if snippet.trim().is_empty() {
                format!("HTTP {status_code}")
            } else {
                format!("HTTP {status_code}：{snippet}")
            }
        });
        return Err(format!("下载团队快照失败：{detail}"));
    }
    let header_revision = resp
        .headers()
        .get("x-snapshot-revision")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(revision);
    let header_sha = resp
        .headers()
        .get("x-snapshot-sha256")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.to_ascii_lowercase());
    let body = resp
        .bytes()
        .await
        .map_err(|error| format!("读取团队快照响应体失败：{error}"))?;
    Ok((header_revision, header_sha, body.to_vec()))
}

pub(crate) const SNAPSHOT_PENDING_FILE: &str = ".xiya-snapshot-pending";

pub(crate) fn snapshot_pending_path(session_dir: &Path) -> PathBuf {
    session_dir.join(SNAPSHOT_PENDING_FILE)
}

pub(crate) fn has_pending_snapshot(session_dir: &Path) -> bool {
    snapshot_pending_path(session_dir).is_file()
}

pub(crate) fn mark_snapshot_pending(session_dir: &Path) {
    let _ = fs::write(snapshot_pending_path(session_dir), b"pending");
}

pub(crate) fn clear_snapshot_pending(session_dir: &Path) {
    let _ = fs::remove_file(snapshot_pending_path(session_dir));
}

pub(crate) const SNAPSHOT_CLEARED_FILE: &str = ".xiya-snapshot-cleared";

pub(crate) fn snapshot_cleared_path(session_dir: &Path) -> PathBuf {
    session_dir.join(SNAPSHOT_CLEARED_FILE)
}

pub(crate) fn mark_snapshot_cleared(session_dir: &Path) -> Result<(), String> {
    let path = snapshot_cleared_path(session_dir);
    fs::write(&path, b"cleared")
        .map_err(|error| format!("写入会话清除标记失败（{}）：{error}", path.display()))
}

pub(crate) fn clear_snapshot_cleared(session_dir: &Path) {
    let _ = fs::remove_file(snapshot_cleared_path(session_dir));
}

pub(crate) fn is_snapshot_cleared(session_dir: &Path) -> bool {
    snapshot_cleared_path(session_dir).is_file()
}

/// 本地会话已被 clearOnClose 清除时的启动判定。清除后本地是空会话，
/// 云端有快照时必须先拉取成功才能启动，绝不能删标记放行空会话，
/// 否则关闭时可能把空会话当新版本上传覆盖云端。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClearedLaunchDecision {
    /// 本地未清除，走既有 pending/下载判定。
    NotCleared,
    /// 云端有快照且 Vault Key 已配置：强制拉取，成功后标记由
    /// `record_applied_snapshot` 清除。
    PullCloud,
    /// 云端尚无快照：合法的新会话，启动后可清除标记。
    FreshSession,
    /// 云端有快照但未配置 Vault Key：fail-closed，保留标记并中止启动。
    RefuseMissingVault,
}

pub(super) fn cleared_launch_decision(
    cleared: bool,
    remote_revision: u64,
    vault_configured: bool,
) -> ClearedLaunchDecision {
    if !cleared {
        ClearedLaunchDecision::NotCleared
    } else if remote_revision == 0 {
        ClearedLaunchDecision::FreshSession
    } else if vault_configured {
        ClearedLaunchDecision::PullCloud
    } else {
        ClearedLaunchDecision::RefuseMissingVault
    }
}

/// Marks the pending upload as a revision conflict that needs an explicit decision.
pub(crate) fn mark_snapshot_conflict(session_dir: &Path) {
    let _ = fs::write(snapshot_pending_path(session_dir), b"conflict");
}

pub(crate) fn is_snapshot_conflict_marked(session_dir: &Path) -> bool {
    fs::read_to_string(snapshot_pending_path(session_dir))
        .map(|text| text.trim() == "conflict")
        .unwrap_or(false)
}

pub(crate) const SNAPSHOT_APPLIED_FILE: &str = ".xiya-snapshot-applied";

pub(crate) fn snapshot_applied_path(session_dir: &Path) -> PathBuf {
    session_dir.join(SNAPSHOT_APPLIED_FILE)
}

/// Revision of the last cloud snapshot applied to, or uploaded from, this profile directory.
/// A successful clear-on-close keeps this baseline revision and marks the local session cleared
/// separately, so the next upload does not incorrectly fall back to revision 0.
pub(crate) fn applied_snapshot_revision(session_dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(snapshot_applied_path(session_dir)).ok()?;
    let revision = text.trim().parse::<u64>().ok()?;
    if revision == 0 || !session_dir.is_dir() {
        None
    } else {
        Some(revision)
    }
}

pub(crate) fn record_applied_snapshot(session_dir: &Path, revision: u64) {
    if revision == 0 {
        return;
    }
    let _ = fs::create_dir_all(session_dir);
    let _ = fs::write(snapshot_applied_path(session_dir), revision.to_string());
    clear_snapshot_cleared(session_dir);
}

pub(crate) fn clear_applied_snapshot(session_dir: &Path) {
    let _ = fs::remove_file(snapshot_applied_path(session_dir));
    clear_snapshot_cleared(session_dir);
}

pub(crate) fn local_snapshot_matches(session_dir: &Path, remote_revision: u64) -> bool {
    remote_revision > 0
        && !is_snapshot_cleared(session_dir)
        && applied_snapshot_revision(session_dir) == Some(remote_revision)
}

fn snapshot_conflict_message() -> &'static str {
    "团队快照版本冲突：云端会话已更新。本地会话已保留，请在「团队管理 → 环境独占锁」的待处理会话冲突中选择使用云端版本或保留本地版本。"
}

#[derive(Debug, Clone)]
pub(super) enum SnapshotUploadError {
    RevisionConflict,
    Request(TeamRequestError),
}

impl SnapshotUploadError {
    pub(super) fn from_request(error: TeamRequestError) -> Self {
        if error.is_revision_conflict() {
            Self::RevisionConflict
        } else {
            Self::Request(error)
        }
    }

    pub(super) fn is_revision_conflict(&self) -> bool {
        matches!(self, Self::RevisionConflict)
    }

    pub(super) fn is_lease_lost(&self) -> bool {
        matches!(self, Self::Request(error) if error.is_lease_lost())
    }

    fn is_payload_too_large(&self) -> bool {
        matches!(self, Self::Request(error) if error.is_payload_too_large())
    }
}

impl From<TeamRequestError> for SnapshotUploadError {
    fn from(error: TeamRequestError) -> Self {
        Self::from_request(error)
    }
}

impl From<String> for SnapshotUploadError {
    fn from(message: String) -> Self {
        Self::Request(TeamRequestError::plain(message))
    }
}

impl std::fmt::Display for SnapshotUploadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RevisionConflict => formatter.write_str(snapshot_conflict_message()),
            Self::Request(error) => error.fmt(formatter),
        }
    }
}

pub(super) enum PushSnapshotOutcome {
    Full {
        message: String,
        metadata_only: bool,
    },
    UploadedWithWarning { warning: String },
    MetadataOnlyWithWarning { warning: String },
}

pub(super) async fn push_profile_snapshot_outcome(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile_id: &str,
) -> Result<PushSnapshotOutcome, String> {
    if !can_upload_own(&cfg.role) {
        return Err(team_action_error(
            "forbidden",
            &format!("当前团队角色为 {}，禁止上传会话快照", cfg.role),
        ));
    }
    if cfg.vault_key_base64.trim().is_empty() {
        return Err(vault_key_missing_error(&cfg.role));
    }
    let key = decode_key(&cfg.vault_key_base64)?;
    let profile = ctx.read(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })?;
    let client = http_for_cfg(cfg, SNAPSHOT_TIMEOUT_SECS)?;
    if let Ok(server_profiles) = fetch_profiles(&client, cfg).await {
        let _ = with_current_team_session(ctx, cfg, || {
            ctx.team.set_sync(server_profiles, ctx.team.snapshot().locks)
        });
    }
    let known = ctx
        .team
        .snapshot()
        .profiles
        .into_iter()
        .find(|meta| meta.profile_id == profile_id);
    let can_register = can_upsert_profile_metadata(cfg, known.as_ref());
    if !can_register && known.is_none() {
        return Err(team_action_error(
            "profile_not_owned",
            "无权首次登记他人创建的团队环境，仅可对已登记环境回传快照",
        ));
    }
    // owner/admin 与自己的环境由 operator 登记元数据；他人环境仅持锁回传快照。
    let mut meta = if can_register {
        register_profile_metadata(ctx, &client, cfg, &key, &profile, known.as_ref()).await?
    } else {
        known
            .clone()
            .ok_or_else(|| {
                team_action_error("profile_not_owned", "无权首次登记他人创建的团队环境")
            })?
    };
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if !session_dir.is_dir() {
        if can_register {
            return Ok(PushSnapshotOutcome::Full {
                message: format!(
                    "已将环境「{}」的完整配置加密登记到团队目录（本地尚未启动，启动一次后再次推送即可上传登录态快照）",
                    profile.name
                ),
                metadata_only: true,
            });
        }
        return Err("本地会话目录不存在，请先启动一次该环境".to_string());
    }
    if session_dir.is_dir()
        && crate::launcher::list_running_sessions(&ctx.sessions)
            .await
            .iter()
            .any(|s| s.profile_id == profile_id)
    {
        return Err("环境正在运行中，请先关闭浏览器后再上传完整会话快照".to_string());
    }
    if is_snapshot_cleared(&session_dir) {
        return Ok(PushSnapshotOutcome::Full {
            message: format!(
                "环境「{}」的本地会话已按关闭清理策略清除，尚未启动；启动一次拉取云端快照后再上传",
                profile.name
            ),
            metadata_only: false,
        });
    }
    let upload_phase: Result<
        (Vec<u8>, Vec<String>, u64, Option<String>),
        (SnapshotUploadError, Option<String>),
    > = async {
        let (lease, acquired_here) = match ctx.team.lease_for(profile_id) {
            Some(lease_id) => (lease_id, false),
            None => {
                let lease = acquire_lock(&client, cfg, profile_id, &cfg.device_name)
                    .await
                    .map_err(|error| (SnapshotUploadError::from(error), None))?;
                ctx.team.remember_lease(profile_id, &lease.lease_id);
                (lease.lease_id, true)
            }
        };
        let inner_res: Result<(Vec<u8>, Vec<String>, u64), TeamRequestError> = async {
            let next_revision = applied_snapshot_revision(&session_dir).unwrap_or(0) + 1;
            let packed_dir = session_dir.clone();
            let key_for_pack = key;
            let profile_for_aad = profile_id.to_string();
            let (payload, files, envelope) = tokio::task::spawn_blocking(move || {
                let (payload, files) = pack_session(&packed_dir)?;
                let envelope = encrypt_payload(
                    &key_for_pack,
                    &snapshot_aad(&profile_for_aad, next_revision),
                    &payload,
                )?;
                Ok::<_, String>((payload, files, envelope))
            })
            .await
            .map_err(|error| TeamRequestError::plain(format!("打包团队快照任务失败：{error}")))??;
            let envelope_bytes = serde_json::to_vec(&envelope)
                .map_err(|error| format!("序列化加密快照失败：{error}"))?;
            let resp = put_octets_with_retry(
                &client,
                &format!(
                    "{}/api/v1/sync/profiles/{profile_id}/snapshot",
                    base_url(&cfg.server_url)
                ),
                &auth_header(cfg),
                &[
                    ("expectedRevision", next_revision.saturating_sub(1).to_string()),
                    ("leaseId", lease.clone()),
                ],
                envelope_bytes,
            )
            .await?;
            ensure_ok(resp).await?;
            Ok((payload, files, next_revision))
        }
        .await;
        let mut release_error = None;
        if acquired_here {
            match release_lease_id(ctx, &client, cfg, profile_id, &lease).await {
                LeaseReleaseOutcome::Released | LeaseReleaseOutcome::AlreadyLost => {}
                LeaseReleaseOutcome::NotHeld => {}
                LeaseReleaseOutcome::Failed(error) => {
                    release_error = Some(error.clone());
                    ctx.team.push_event(format!(
                        "环境「{}」释放独占锁失败，本地租约记录已保留：{error}",
                        profile.name
                    ));
                }
            }
        }
        match inner_res {
            Ok((payload, files, next_revision)) => {
                Ok((payload, files, next_revision, release_error))
            }
            Err(error) => Err((SnapshotUploadError::from_request(error), release_error)),
        }
    }
    .await;

    match upload_phase {
        Ok((payload, files, next_revision, release_error)) => {
            record_applied_snapshot(&session_dir, next_revision);
            clear_snapshot_pending(&session_dir);
            meta.snapshot_revision = next_revision;
            meta.snapshot_size = payload.len() as u64;
            let _ = with_current_team_session(ctx, cfg, || ctx.team.upsert_profile(meta));
            ctx.team.push_event(format!(
                "已加密上传环境「{}」快照（{} 个文件，{} KiB，revision {}）",
                profile.name,
                files.len(),
                payload.len() / 1024,
                next_revision
            ));
            if let Some(release_error) = release_error {
                let warning = format!(
                    "环境「{}」快照已上传，但释放独占锁失败，本地租约记录已保留：{release_error}",
                    profile.name
                );
                return Ok(PushSnapshotOutcome::UploadedWithWarning { warning });
            }
            Ok(PushSnapshotOutcome::Full {
                message: format!(
                    "已推送环境「{}」会话快照：{} 个文件，{} KiB，revision {}",
                    profile.name,
                    files.len(),
                    payload.len() / 1024,
                    next_revision
                ),
                metadata_only: false,
            })
        }
        Err((err, release_error)) => {
            if err.is_revision_conflict() {
                mark_snapshot_conflict(&session_dir);
            } else {
                mark_snapshot_pending(&session_dir);
            }
            let mut failure = err.to_string();
            if let Some(release_error) = release_error {
                failure.push_str(&format!(
                    "；同时释放独占锁失败，本地租约记录已保留：{release_error}"
                ));
            }
            if can_register {
                let mut warning = format!(
                    "环境「{}」配置已共享，但会话快照上传失败：{failure}",
                    profile.name
                );
                if err.is_payload_too_large() {
                    warning.push_str("（检测到服务端 Nginx/反代限制上传大小 HTTP 413，请在 Nginx 配置中添加 client_max_body_size 128m;）");
                }
                ctx.team.push_event(&warning);
                Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning })
            } else {
                Err(failure)
            }
        }
    }
}

fn copy_backup_path(source: &Path, dest: &Path) -> Result<(), String> {
    let metadata = match fs::symlink_metadata(source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("读取旧版会话文件失败：{error}")),
    };
    if metadata.is_file() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("创建旧版会话备份目录失败：{error}"))?;
        }
        fs::copy(source, dest).map_err(|error| format!("备份旧版会话文件失败：{error}"))?;
        return Ok(());
    }
    if !metadata.is_dir() {
        // 符号链接等非常规条目不跟随复制，避免备份逃逸出会话目录。
        return Ok(());
    }
    fs::create_dir_all(dest).map_err(|error| format!("创建旧版会话备份目录失败：{error}"))?;
    let mut entries: Vec<_> = fs::read_dir(source)
        .map_err(|error| format!("读取旧版会话目录失败：{error}"))?
        .collect::<Result<_, _>>()
        .map_err(|error| format!("读取旧版会话目录失败：{error}"))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        copy_backup_path(&entry.path(), &dest.join(entry.file_name()))?;
    }
    Ok(())
}

/// 备份缺少版本标记的待上传会话：只复制白名单文件（及 pending 标记与
/// `Local State`，供人工恢复时解密），原目录不移动。后续下载/解密/解包
/// 失败时原目录完整保留；成功时解包只替换白名单文件，扩展本体等
/// 非白名单文件原地保留。
fn backup_legacy_pending_session(
    ctx: &AppContext,
    profile_id: &str,
    session_dir: &Path,
) -> Result<PathBuf, String> {
    let backup_root = ctx.data_dir.join("conflict-backups");
    fs::create_dir_all(&backup_root)
        .map_err(|error| format!("创建旧版会话备份目录失败：{error}"))?;
    let backup = backup_root.join(format!(
        "{profile_id}-legacy-{}",
        uuid::Uuid::new_v4()
    ));
    let copied = (|| {
        fs::create_dir_all(&backup)
            .map_err(|error| format!("创建旧版会话备份目录失败：{error}"))?;
        for prefix in SESSION_WHITELIST {
            copy_backup_path(&session_dir.join(prefix), &backup.join(prefix))?;
        }
        copy_backup_path(
            &snapshot_pending_path(session_dir),
            &snapshot_pending_path(&backup),
        )?;
        copy_backup_path(
            &session_dir.join("Local State"),
            &backup.join("Local State"),
        )
    })();
    if let Err(error) = copied {
        // 备份不完整时删掉半成品，避免误以为已有可恢复副本；原目录未动。
        let _ = fs::remove_dir_all(&backup);
        return Err(error);
    }
    Ok(backup)
}

pub(super) async fn push_profile_snapshot(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile_id: &str,
) -> Result<String, String> {
    match push_profile_snapshot_outcome(ctx, cfg, profile_id).await? {
        PushSnapshotOutcome::Full { message, .. }
        | PushSnapshotOutcome::UploadedWithWarning { warning: message } => Ok(message),
        PushSnapshotOutcome::MetadataOnlyWithWarning { warning } => Err(warning),
    }
}

// ---------------------------------------------------------------------------
// 启动前 / 关闭后的自动联动
// ---------------------------------------------------------------------------

/// 启动前：申请独占锁、必要时下载并解密团队快照覆盖本地会话目录。
/// 返回 `Some(lease)` 表示需要心跳与关闭后上传；`None` 表示本机环境或单机模式。
pub(crate) async fn prepare_launch(
    ctx: &AppContext,
    profile: &Profile,
) -> Result<Option<Lease>, String> {
    let cfg = config(ctx)?;
    if !cfg.enabled || cfg.session_token.trim().is_empty() {
        return Ok(None);
    }
    if cfg.role == "viewer" {
        return Err("当前团队角色为 viewer，仅可查看，禁止启动环境".to_string());
    }
    let shared_configuration =
        ctx.read(|state| Ok(resources::is_shared_configuration(state, &profile.id)))?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let profiles = match fetch_profiles(&client, &cfg).await {
        Ok(profiles) => {
            with_current_team_session(ctx, &cfg, || {
                ctx.team.set_sync(profiles.clone(), ctx.team.snapshot().locks);
            })?;
            profiles
        }
        Err(error) => {
            ctx.team
                .push_event(format!("拉取团队环境目录失败：{error}"));
            let cached_snapshot = ctx
                .team
                .snapshot()
                .profiles
                .iter()
                .any(|meta| meta.profile_id == profile.id && meta.snapshot_revision > 0);
            if shared_configuration && cached_snapshot {
                return Err(format!(
                    "环境「{}」同时存在配置模板与状态快照，但无法确认云端快照版本；已中止启动：{error}",
                    profile.name
                ));
            }
            if has_pending_snapshot(&ctx.data_dir.join("profiles").join(&profile.id)) {
                return Err(format!("本地有尚未上传的团队会话，无法确认云端版本，已中止启动并保留本地会话：{error}"));
            }
            Vec::new()
        }
    };
    let Some(meta) = profiles.into_iter().find(|meta| meta.profile_id == profile.id) else {
        if has_pending_snapshot(&ctx.data_dir.join("profiles").join(&profile.id)) {
            return Err("本地有尚未上传的团队会话，但团队目录中找不到该环境；已中止启动并保留本地会话".to_string());
        }
        // 未登记到团队目录的环境按本机环境处理，不申请锁、不同步快照。
        return Ok(None);
    };
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if !stateful_team_session_required(
        shared_configuration,
        true,
        meta.snapshot_revision,
        has_pending_snapshot(&session_dir),
        false,
    ) {
        return Ok(None);
    }
    let lease = acquire_lock(&client, &cfg, &profile.id, &cfg.device_name).await?;
    ctx.team.remember_lease(&profile.id, &lease.lease_id);
    ctx.team.push_event(format!(
        "已获取「{}」独占锁（设备 {}，到期 {}）",
        profile.name, lease.device_name, lease.expires_at
    ));

    let cleared_decision = cleared_launch_decision(
        is_snapshot_cleared(&session_dir),
        meta.snapshot_revision,
        !cfg.vault_key_base64.trim().is_empty(),
    );
    if cleared_decision == ClearedLaunchDecision::RefuseMissingVault {
        release_launch_lease(ctx, &client, &cfg, &profile.id, &profile.name, &lease.lease_id).await;
        let message = format!(
            "环境「{}」本地会话已按关闭清理策略清除，云端有快照 revision {}，但未配置 Vault Key，无法拉取；已中止启动以免空会话覆盖云端，请先配置 Vault Key 后重试",
            profile.name, meta.snapshot_revision
        );
        ctx.team.push_event(message.clone());
        spill_team_events(ctx, &profile.id);
        return Err(message);
    }
    // 本地已清除时 pending 标记对应的是空会话，不能挡住拉取云端快照。
    let force_pull = cleared_decision == ClearedLaunchDecision::PullCloud;
    let mut skip_download = has_pending_snapshot(&session_dir) && !force_pull;
    // 旧版 pending 会话已备份、改为拉云端时，成功应用后要清掉本地 pending
    // 标记，否则下次启动还会误判本地有未上传会话。
    let mut legacy_pending_backed_up = force_pull && has_pending_snapshot(&session_dir);
    if skip_download {
        match applied_snapshot_revision(&session_dir) {
            Some(base) if base != meta.snapshot_revision => {
                release_launch_lease(ctx, &client, &cfg, &profile.id, &profile.name, &lease.lease_id).await;
                mark_snapshot_conflict(&session_dir);
                let message = snapshot_conflict_message().to_string();
                ctx.team.push_event(message.clone());
                spill_team_events(ctx, &profile.id);
                return Err(message);
            }
            Some(_) => {
                ctx.team.push_event(format!(
                    "环境「{}」本地有尚未上传成功的会话，已跳过云端快照覆盖",
                    profile.name
                ));
            }
            None if meta.snapshot_revision == 0 => {
                ctx.team.push_event(format!(
                    "环境「{}」本地有尚未上传成功的会话，云端尚无快照，继续使用本地会话",
                    profile.name
                ));
            }
            None => {
                if cfg.vault_key_base64.trim().is_empty() {
                    release_launch_lease(ctx, &client, &cfg, &profile.id, &profile.name, &lease.lease_id).await;
                    let message = format!(
                        "环境「{}」缺少本地快照版本标记且未配置 Vault Key，无法拉取云端快照，已保留本地会话",
                        profile.name
                    );
                    ctx.team.push_event(message.clone());
                    spill_team_events(ctx, &profile.id);
                    return Err(message);
                }
                match backup_legacy_pending_session(ctx, &profile.id, &session_dir) {
                    Ok(backup) => {
                        skip_download = false;
                        legacy_pending_backed_up = true;
                        ctx.team.push_event(format!(
                            "环境「{}」缺少旧版快照版本标记，已将待上传会话文件备份到 {}（原目录保留），继续拉取云端快照",
                            profile.name,
                            backup.display()
                        ));
                    }
                    Err(error) => {
                        release_launch_lease(ctx, &client, &cfg, &profile.id, &profile.name, &lease.lease_id).await;
                        let message = format!(
                            "环境「{}」缺少旧版快照版本标记，备份本地待上传会话失败，已保留原目录并中止启动：{error}",
                            profile.name
                        );
                        ctx.team.push_event(message.clone());
                        spill_team_events(ctx, &profile.id);
                        return Err(message);
                    }
                }
            }
        }
    }
    if !skip_download && meta.snapshot_revision > 0 && !cfg.vault_key_base64.trim().is_empty() {
        if local_snapshot_matches(&session_dir, meta.snapshot_revision) {
            ctx.team.push_event(format!(
                "环境「{}」本地会话已是团队快照 revision {}，已跳过下载",
                profile.name, meta.snapshot_revision
            ));
        } else {
            match download_and_apply_snapshot(ctx, &client, &cfg, &meta).await {
                Ok(files) => {
                    if legacy_pending_backed_up {
                        clear_snapshot_pending(&session_dir);
                    }
                    ctx.team
                        .push_event(format!("已下载并应用团队快照：{} 个会话文件", files))
                }
                Err(error) => {
                    release_launch_lease(ctx, &client, &cfg, &profile.id, &profile.name, &lease.lease_id).await;
                    let msg = format!("团队快照同步失败，为避免本地过期数据污染已中止启动：{error}");
                    ctx.team.push_event(msg.clone());
                    spill_team_events(ctx, &profile.id);
                    return Err(msg);
                }
            }
        }
    }
    // 只在合法新会话（云端无快照）或本地未清除时清标记；PullCloud 成功时
    // 标记已由 record_applied_snapshot 清除，失败路径在此之前已中止启动。
    if matches!(
        cleared_decision,
        ClearedLaunchDecision::NotCleared | ClearedLaunchDecision::FreshSession
    ) {
        clear_snapshot_cleared(&session_dir);
    }
    spill_team_events(ctx, &profile.id);
    Ok(Some(lease))
}

pub(super) fn stateful_team_session_required(
    shared_configuration: bool,
    registered: bool,
    snapshot_revision: u64,
    pending_snapshot: bool,
    has_lease: bool,
) -> bool {
    pending_snapshot
        || has_lease
        || (registered && (!shared_configuration || snapshot_revision > 0))
}

pub(super) async fn download_and_apply_snapshot(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    meta: &ProfileMeta,
) -> Result<usize, String> {
    let key = decode_key(&cfg.vault_key_base64)
        .map_err(|error| format!("解析团队快照密钥失败：{error}"))?;
    let (revision, expected_sha, body) =
        download_snapshot(client, cfg, &meta.profile_id, meta.snapshot_revision).await?;
    if let Some(expected) = expected_sha {
        let actual = hex::encode(Sha256::digest(&body));
        if actual != expected {
            return Err("团队快照 SHA-256 校验失败，已拒绝写入本地".to_string());
        }
    }
    let envelope: Envelope = serde_json::from_slice(&body)
        .map_err(|error| format!("解析团队快照信封失败：{error}"))?;
    let aad = snapshot_aad(&meta.profile_id, revision);
    let plaintext = tokio::task::spawn_blocking(move || decrypt_payload(&key, &aad, &envelope))
        .await
        .map_err(|error| format!("执行团队快照解密任务失败：{error}"))?
        .map_err(|error| format!("解密团队快照失败：{error}"))?;
    let session_dir = ctx.data_dir.join("profiles").join(&meta.profile_id);
    fs::create_dir_all(&session_dir)
        .map_err(|error| format!("准备团队快照会话目录失败：{error}"))?;
    let session_for_unpack = session_dir.clone();
    let files = tokio::task::spawn_blocking(move || unpack_session(&session_for_unpack, &plaintext))
        .await
        .map_err(|error| format!("执行团队快照解包任务失败：{error}"))?
        .map_err(|error| format!("解包团队快照失败：{error}"))?;
    record_applied_snapshot(&session_dir, revision);
    Ok(files.len())
}

/// 关闭后上传会话快照的结果。上传失败时保留独占锁，避免其他设备用旧快照覆盖本机 Cookie。
pub(crate) struct SnapshotCloseReport {
    pub team_session: bool,
    pub uploaded: bool,
    pub lock_released: bool,
    pub error: Option<String>,
}

impl SnapshotCloseReport {
    fn local_only() -> Self {
        Self {
            team_session: false,
            uploaded: false,
            lock_released: false,
            error: None,
        }
    }
}

pub(crate) async fn finalize_close_with_report(
    ctx: &AppContext,
    profile: &Profile,
    mode: &str,
    duration_secs: u64,
) -> SnapshotCloseReport {
    if let Some(lease_id) = ctx.team.lease_for(&profile.id) {
        ctx.team.end_heartbeat(&lease_id);
    }
    let cfg = match config(ctx) {
        Ok(cfg) => cfg,
        Err(error) => {
            ctx.team.push_event(format!("读取团队配置失败：{error}"));
            ctx.team.note_error(error.clone());
            return SnapshotCloseReport {
                team_session: true,
                uploaded: false,
                lock_released: false,
                error: Some(error),
            };
        }
    };
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if has_pending_snapshot(&session_dir)
        && (!cfg.enabled || cfg.session_token.trim().is_empty() || cfg.role == "viewer")
    {
        let message = "本地有尚未上传的团队会话，请使用有上传权限的团队账号登录后处理；本地会话已保留".to_string();
        ctx.team.note_error(message.clone());
        return SnapshotCloseReport {
            team_session: true,
            uploaded: false,
            lock_released: false,
            error: Some(message),
        };
    }
    if !cfg.enabled || cfg.session_token.trim().is_empty() {
        ctx.team.forget_lease(&profile.id);
        return SnapshotCloseReport::local_only();
    }
    let shared = match ctx.read(|state| Ok(resources::is_shared_configuration(state, &profile.id)))
    {
        Ok(shared) => shared,
        Err(error) => {
            let message = format!(
                "无法确认环境「{}」是否仅为配置模板；为避免错误上传，本机会话已保留：{error}",
                profile.name
            );
            ctx.team.note_error(message.clone());
            report_session_closed(ctx, profile, mode, duration_secs, false);
            return SnapshotCloseReport {
                team_session: true,
                uploaded: false,
                lock_released: false,
                error: Some(message),
            };
        }
    };
    let has_lease = ctx.team.lease_for(&profile.id).is_some();
    let profile_meta = ctx
        .team
        .snapshot()
        .profiles
        .into_iter()
        .find(|meta| meta.profile_id == profile.id);
    let team_session = stateful_team_session_required(
        shared,
        profile_meta.is_some(),
        profile_meta
            .as_ref()
            .map(|meta| meta.snapshot_revision)
            .unwrap_or(0),
        has_pending_snapshot(&session_dir),
        has_lease,
    );
    if !team_session {
        ctx.team.forget_lease(&profile.id);
        report_session_closed(ctx, profile, mode, duration_secs, false);
        return SnapshotCloseReport::local_only();
    }
    if cfg.role == "viewer" {
        let release = release_held_lease(ctx, &cfg, profile).await;
        let lock_released = release.lock_cleared();
        let message = match &release {
            LeaseReleaseOutcome::Released => format!(
                "当前角色无法上传「{}」的会话快照，已释放独占锁",
                profile.name
            ),
            LeaseReleaseOutcome::AlreadyLost => format!(
                "当前角色无法上传「{}」的会话快照，独占锁已失效并已清除本地记录",
                profile.name
            ),
            LeaseReleaseOutcome::NotHeld => format!(
                "当前角色无法上传「{}」的会话快照，本机未持有独占锁",
                profile.name
            ),
            LeaseReleaseOutcome::Failed(error) => format!(
                "当前角色无法上传「{}」的会话快照，释放独占锁失败，本地租约记录已保留：{error}",
                profile.name
            ),
        };
        ctx.team.push_event(message);
        let error = release.failure().map(|error| {
            format!("当前角色无法上传团队会话，释放独占锁失败，本地租约记录已保留：{error}")
        });
        if let Some(error) = &error {
            ctx.team.note_error(error.clone());
        }
        report_session_closed(ctx, profile, mode, duration_secs, false);
        return SnapshotCloseReport {
            team_session: true,
            uploaded: false,
            lock_released,
            error,
        };
    }
    if !session_dir.is_dir() {
        let release = release_held_lease(ctx, &cfg, profile).await;
        let lock_released = release.lock_cleared();
        let message = match &release {
            LeaseReleaseOutcome::Released => format!(
                "环境「{}」本地会话目录不存在，已释放独占锁",
                profile.name
            ),
            LeaseReleaseOutcome::AlreadyLost => format!(
                "环境「{}」本地会话目录不存在，独占锁已失效并已清除本地记录",
                profile.name
            ),
            LeaseReleaseOutcome::NotHeld => format!(
                "环境「{}」本地会话目录不存在，本机未持有独占锁",
                profile.name
            ),
            LeaseReleaseOutcome::Failed(error) => format!(
                "环境「{}」本地会话目录不存在，释放独占锁失败，本地租约记录已保留：{error}",
                profile.name
            ),
        };
        ctx.team.push_event(message);
        let error = release.failure().map(|error| {
            format!("本地会话目录不存在，释放独占锁失败，本地租约记录已保留：{error}")
        });
        if let Some(error) = &error {
            ctx.team.note_error(error.clone());
        }
        report_session_closed(ctx, profile, mode, duration_secs, false);
        spill_team_events(ctx, &profile.id);
        return SnapshotCloseReport {
            team_session: true,
            uploaded: false,
            lock_released,
            error,
        };
    }

    match upload_close_snapshot(ctx, &cfg, profile).await {
        Ok(uploaded) => {
            clear_snapshot_pending(&session_dir);
            let release = release_held_lease(ctx, &cfg, profile).await;
            let lock_released = release.lock_cleared();
            let error = release.failure().map(|error| {
                format!("团队快照已上传，但释放独占锁失败，本地租约记录已保留：{error}")
            });
            if let Some(error) = &error {
                ctx.team.note_error(error.clone());
            }
            spill_team_events(ctx, &profile.id);
            report_session_closed(ctx, profile, mode, duration_secs, uploaded);
            SnapshotCloseReport {
                team_session: true,
                uploaded,
                lock_released,
                error,
            }
        }
        Err(error) => {
            if error.is_revision_conflict() {
                mark_snapshot_conflict(&session_dir);
            } else {
                mark_snapshot_pending(&session_dir);
            }
            let upload_error = error.to_string();
            // 浏览器已经关闭：仍尝试释放独占锁；若释放失败，保留本地租约记录并如实报告。
            let release = release_held_lease(ctx, &cfg, profile).await;
            let lock_released = release.lock_cleared();
            let message = match &release {
                LeaseReleaseOutcome::Released => format!(
                    "关闭后上传团队快照失败，已释放独占锁并保留本地会话：{upload_error}"
                ),
                LeaseReleaseOutcome::AlreadyLost => format!(
                    "关闭后上传团队快照失败，独占锁已失效并已清除本地记录，本地会话已保留：{upload_error}"
                ),
                LeaseReleaseOutcome::NotHeld => format!(
                    "关闭后上传团队快照失败，本机未持有独占锁，本地会话已保留：{upload_error}"
                ),
                LeaseReleaseOutcome::Failed(lock_error) => format!(
                    "关闭后上传团队快照失败，且释放独占锁失败，本地会话和本地租约记录已保留：{upload_error}；锁错误：{lock_error}"
                ),
            };
            ctx.team.push_event(message.clone());
            ctx.team.note_error(message.clone());
            spill_team_events(ctx, &profile.id);
            report_session_closed(ctx, profile, mode, duration_secs, false);
            SnapshotCloseReport {
                team_session: true,
                uploaded: false,
                lock_released,
                error: Some(message),
            }
        }
    }
}

pub(super) fn report_session_closed(
    ctx: &AppContext,
    profile: &Profile,
    mode: &str,
    duration_secs: u64,
    snapshot_uploaded: bool,
) {
    report_audit_event(
        ctx,
        "session_closed",
        Some(&profile.id),
        json!({
            "profileName": profile.name,
            "mode": mode,
            "durationSecs": duration_secs,
            "snapshotUploaded": snapshot_uploaded,
        }),
    );
}

pub(super) async fn upload_close_snapshot(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile: &Profile,
) -> Result<bool, SnapshotUploadError> {
    let client = http_for_cfg(cfg, SNAPSHOT_TIMEOUT_SECS)?;
    let lease_id = if let Some(lease_id) = ctx.team.lease_for(&profile.id) {
        lease_id
    } else {
        let lease = acquire_lock(&client, cfg, &profile.id, &cfg.device_name).await?;
        ctx.team.remember_lease(&profile.id, &lease.lease_id);
        spawn_heartbeat_for(ctx, &profile.id, &lease.lease_id);
        lease.lease_id
    };
    match push_profile_snapshot_with_lease_retry(ctx, &client, cfg, profile, &lease_id).await {
        Ok((uploaded, message)) => {
            ctx.team.push_event(message);
            Ok(uploaded)
        }
        Err(error) if error.is_lease_lost() => {
            let lease = acquire_lock(&client, cfg, &profile.id, &cfg.device_name).await?;
            ctx.team.remember_lease(&profile.id, &lease.lease_id);
            spawn_heartbeat_for(ctx, &profile.id, &lease.lease_id);
            let (uploaded, message) =
                push_profile_snapshot_with_lease_retry(ctx, &client, cfg, profile, &lease.lease_id)
                    .await?;
            ctx.team.push_event(message);
            Ok(uploaded)
        }
        Err(error) => Err(error),
    }
}

pub(super) async fn push_profile_snapshot_with_lease_retry(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile: &Profile,
    lease_id: &str,
) -> Result<(bool, String), SnapshotUploadError> {
    push_profile_snapshot_with_lease(ctx, client, cfg, profile, lease_id)
        .await
        .map_err(SnapshotUploadError::from_request)
}

struct SnapshotUploadGuard<'a> {
    ctx: &'a AppContext,
    profile_id: String,
}

impl<'a> SnapshotUploadGuard<'a> {
    fn try_acquire(ctx: &'a AppContext, profile_id: &str) -> Option<Self> {
        if ctx.team.try_begin_snapshot_upload(profile_id) {
            Some(Self {
                ctx,
                profile_id: profile_id.to_string(),
            })
        } else {
            None
        }
    }
}

impl Drop for SnapshotUploadGuard<'_> {
    fn drop(&mut self) {
        self.ctx.team.end_snapshot_upload(&self.profile_id);
    }
}

pub(super) async fn push_profile_snapshot_with_lease(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile: &Profile,
    lease_id: &str,
) -> Result<(bool, String), TeamRequestError> {
    let Some(_upload_guard) = SnapshotUploadGuard::try_acquire(ctx, &profile.id) else {
        return Ok((
            false,
            format!("环境「{}」快照正在上传中，已合并本次请求", profile.name),
        ));
    };
    let key = decode_key(&cfg.vault_key_base64)?;
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if !session_dir.is_dir() {
        return Err(TeamRequestError::plain("本地会话目录不存在"));
    }
    if is_snapshot_cleared(&session_dir) {
        return Ok((
            false,
            format!("环境「{}」的本地会话已清除，跳过空会话快照上传", profile.name),
        ));
    }
    let known = ctx
        .team
        .snapshot()
        .profiles
        .into_iter()
        .find(|meta| meta.profile_id == profile.id);
    // The local files are based on the last snapshot actually applied, not the
    // latest server metadata (which may have advanced while this device was offline).
    let next_revision = applied_snapshot_revision(&session_dir).unwrap_or(0) + 1;
    let packed_dir = session_dir.clone();
    let profile_for_aad = profile.id.clone();
    let (payload, files, envelope) = tokio::task::spawn_blocking(move || {
        let (payload, files) = pack_session(&packed_dir)?;
        if files.is_empty() {
            return Ok::<_, String>((payload, files, None));
        }
        let envelope = encrypt_payload(&key, &snapshot_aad(&profile_for_aad, next_revision), &payload)?;
        Ok((payload, files, Some(envelope)))
    })
    .await
    .map_err(|error| TeamRequestError::plain(format!("打包团队快照任务失败：{error}")))??;
    if files.is_empty() {
        return Ok((
            false,
            "本机没有可同步的会话文件，跳过团队快照上传".to_string(),
        ));
    }
    let envelope = envelope.ok_or_else(|| TeamRequestError::plain("打包团队快照失败"))?;
    let envelope_bytes = serde_json::to_vec(&envelope)
        .map_err(|error| TeamRequestError::plain(format!("序列化加密快照失败：{error}")))?;
    let resp = put_octets_with_retry(
        client,
        &format!(
            "{}/api/v1/sync/profiles/{}/snapshot",
            base_url(&cfg.server_url),
            profile.id
        ),
        &auth_header(cfg),
        &[
            ("expectedRevision", next_revision.saturating_sub(1).to_string()),
            ("leaseId", lease_id.to_string()),
        ],
        envelope_bytes,
    )
    .await
    .map_err(TeamRequestError::plain)?;
    ensure_ok(resp).await?;
    let meta = ProfileMeta {
        profile_id: profile.id.clone(),
        group: known
            .as_ref()
            .map(|meta| meta.group.clone())
            .unwrap_or_else(|| profile.group.clone()),
        revision: known.as_ref().map(|meta| meta.revision).unwrap_or(0),
        encrypted_metadata: String::new(),
        snapshot_revision: next_revision,
        snapshot_size: payload.len() as u64,
        updated_at: chrono::Local::now().to_rfc3339(),
        updated_by: cfg.username.clone(),
        created_by: known
            .as_ref()
            .map(|meta| meta.created_by.clone())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| cfg.user_id.clone()),
        active_lock: None,
    };
    let _ = with_current_team_session(ctx, cfg, || ctx.team.upsert_profile(meta));
    record_applied_snapshot(&session_dir, next_revision);
    Ok((
        true,
        format!(
            "已加密上传环境「{}」快照（{} 个文件，{} KiB，revision {}）",
            profile.name,
            files.len(),
            payload.len() / 1024,
            next_revision
        ),
    ))
}
