//! M3 团队协作客户端：Team Server REST 调用、端到端加密（AES-256-GCM）、
//! 会话白名单打包（tar.gz）、独占锁获取/心跳/释放与启动/关闭自动联动。
//!
//! 设计约束：
//! - 单机模式（`team.enabled == false`）不发起任何外部请求；
//! - Vault Key 仅保存在本机 DPAPI 加密的 state.json 中，永远不上传；
//! - 快照、元数据均以密文信封传输，服务端零明文。

use std::collections::HashSet;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::{Arc, Mutex};

#[cfg(test)]
use base64::Engine as _;
#[cfg(test)]
use flate2::write::GzEncoder;
#[cfg(test)]
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::json;

#[cfg(test)]
use crate::models::Profile;
use crate::AppContext;

#[path = "../team_resources.rs"]
pub(crate) mod resources;
#[path = "../team_devices.rs"]
pub(crate) mod devices;

mod session_pack;
#[cfg(target_os = "linux")]
pub(crate) fn ensure_secure_store_available() -> Result<(), String> {
    session_pack::ensure_secure_store_available()
}
#[cfg(target_os = "linux")]
pub(crate) fn migrate_legacy_linux_cookie_store(
    user_data_dir: &std::path::Path,
) -> Result<(), String> {
    session_pack::migrate_legacy_linux_cookie_store(user_data_dir)
}
#[cfg(test)]
pub(crate) use session_pack::{allowed_session_path, pack_session, unpack_session};

mod crypto;
mod http;
mod lease;
mod metadata;
mod share;
mod conflict;
pub(crate) mod commands;
mod runtime;
pub(crate) use runtime::TeamRuntime;
mod permissions;
pub(crate) use permissions::{
    ensure_cookie_export_allowed, ensure_cookie_export_allowed_async,
    ensure_proxy_manage_allowed_async,
};
pub(crate) use permissions::{
    can_register_profile, ensure_admin_role_async,
    ensure_can_register_profile_async,
};
pub(crate) use permissions::{
    can_upload_own, ensure_can_upload_own_async, group_allowed, has_allowed_group,
    is_team_admin, team_action_error, vault_key_missing_error,
};
#[cfg(test)]
pub(crate) use permissions::{cookie_export_denied, proxy_manage_denied};
mod invites;
pub(crate) use invites::{encode_invite_code, parse_invite_code, InvitePayload};

mod snapshot;

pub(crate) use crypto::{
    decode_key, decrypt_payload, encrypt_payload, generate_vault_key,
};
#[cfg(test)]
pub(crate) use crypto::snapshot_aad;
#[cfg(test)]
use crypto::metadata_aad;
pub(crate) use http::{
    auth_header, base_url, decode, ensure_ok, extract_error, http_for_cfg, refresh_self_from_server,
};
#[cfg(test)]
pub(crate) use http::TeamRequestError;
use http::{
    fetch_locks, fetch_profiles,
    normalize_server_url,
    DEFAULT_TIMEOUT_SECS,
};
#[cfg(test)]
use http::{bypasses_proxy_with, percent_encode_header, should_bypass_proxy};
pub(crate) use lease::{
    abort_launch, spawn_heartbeat_for,
};
#[cfg(test)]
pub(crate) use lease::{classify_heartbeat_http, HeartbeatFailure};
use metadata::{merge_profile_into, merge_remote_metadata};
#[cfg(test)]
use metadata::profile_metadata_envelope;
pub(crate) use snapshot::{
    finalize_close_with_report, has_pending_snapshot, mark_snapshot_cleared, prepare_launch,
};
#[cfg(test)]
pub(crate) use snapshot::record_applied_snapshot;
#[cfg(test)]
use snapshot::push_profile_snapshot_with_lease_retry;
#[cfg(test)]
pub(crate) use share::team_share_profiles_in;

#[cfg(test)]
use share::{collect_applicable_extension_ids};


// ---------------------------------------------------------------------------
// 配置与持久化结构
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TeamConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    #[serde(default)]
    pub session_token: String,
    #[serde(default)]
    pub vault_key_base64: String,
    #[serde(default)]
    pub vault_key_server_url: String,
    #[serde(default)]
    pub device_name: String,
    /// Local profile ids whose metadata changed and has not been shared yet.
    /// Stored in state.json so a restart still skips remote overwrite.
    #[serde(default)]
    pub dirty_profile_ids: Vec<String>,
    /// Remote metadata already merged locally, so the 30s sync can skip it.
    #[serde(default)]
    pub applied_profile_metadata: Vec<AppliedProfileMetadata>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppliedProfileMetadata {
    pub profile_id: String,
    pub revision: u64,
    pub content_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub version: String,
    pub bootstrapped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamUser {
    pub id: String,
    pub username: String,
    pub role: String,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    pub lease_id: String,
    pub profile_id: String,
    pub holder_user_id: String,
    pub holder_username: String,
    pub device_name: String,
    pub acquired_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMeta {
    pub profile_id: String,
    pub group: String,
    pub revision: u64,
    #[serde(default)]
    pub encrypted_metadata: String,
    pub snapshot_revision: u64,
    pub snapshot_size: u64,
    pub updated_at: String,
    pub updated_by: String,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub active_lock: Option<Lease>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLog {
    pub id: i64,
    pub action: String,
    pub actor_id: String,
    pub actor_username: String,
    pub target_id: String,
    pub detail: String,
    #[serde(default)]
    pub actor_ip: String,
    #[serde(default)]
    pub device_name: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamStatus {
    pub enabled: bool,
    pub logged_in: bool,
    pub server_url: String,
    pub username: String,
    pub user_id: String,
    pub role: String,
    pub allowed_groups: Vec<String>,
    pub device_name: String,
    pub vault_key_set: bool,
    pub health: Option<Health>,
    pub locks: Vec<Lease>,
    pub profiles: Vec<ProfileMeta>,
    pub events: Vec<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AuthResponse {
    token: String,
    user: TeamUser,
}

#[derive(Debug, Deserialize)]
struct ProfilesResponse {
    profiles: Vec<ProfileMeta>,
}

#[derive(Debug, Deserialize)]
struct LocksResponse {
    locks: Vec<Lease>,
}

#[derive(Debug, Deserialize)]
struct MembersResponse {
    members: Vec<TeamUser>,
}

#[derive(Debug, Deserialize)]
struct AuditLogsResponse {
    logs: Vec<AuditLogWire>,
}

/// 服务端审计记录里的 actor / target / detail / ip / device 可为 `null`，这里做一次归一化，
/// 保证前端拿到的一直是字符串。
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct AuditLogWire {
    id: i64,
    action: String,
    #[serde(default)]
    actor_id: Option<String>,
    #[serde(default)]
    actor_username: Option<String>,
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    actor_ip: Option<String>,
    #[serde(default)]
    device_name: Option<String>,
    created_at: String,
}

impl From<AuditLogWire> for AuditLog {
    fn from(wire: AuditLogWire) -> Self {
        AuditLog {
            id: wire.id,
            action: wire.action,
            actor_id: wire.actor_id.unwrap_or_default(),
            actor_username: wire.actor_username.unwrap_or_default(),
            target_id: wire.target_id.unwrap_or_default(),
            detail: wire.detail.unwrap_or_default(),
            actor_ip: wire.actor_ip.unwrap_or_default(),
            device_name: wire.device_name.unwrap_or_default(),
            created_at: wire.created_at,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    pub nonce: String,
    pub ciphertext: String,
    pub aad: String,
    pub sha256: String,
}



#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMemberInput {
    pub username: String,
    pub password: String,
    pub role: String,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
}

#[derive(Debug, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMemberInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_groups: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}












pub(crate) fn config(ctx: &AppContext) -> Result<TeamConfig, String> {
    ctx.read(|state| Ok(state.team.clone()))
}

fn save_config(ctx: &AppContext, cfg: TeamConfig) -> Result<(), String> {
    ctx.change(|state| {
        state.team = cfg;
        Ok(())
    })
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "xiya-device".to_string())
}

pub(crate) fn require_login(cfg: &TeamConfig) -> Result<(), String> {
    if !cfg.enabled {
        return Err("当前为单机模式，请先在「团队管理 → 连接与同步」登录 Team Server".to_string());
    }
    if cfg.session_token.trim().is_empty() || cfg.server_url.trim().is_empty() {
        return Err("尚未登录 Team Server".to_string());
    }
    Ok(())
}

fn same_team_session(current: &TeamConfig, expected: &TeamConfig) -> bool {
    current.enabled
        && expected.enabled
        && !current.session_token.trim().is_empty()
        && current.session_token == expected.session_token
        && current.server_url == expected.server_url
}

fn with_current_team_session<T>(ctx: &AppContext, expected: &TeamConfig, update: impl FnOnce() -> T) -> Result<T, String> {
    ctx.read(|state| {
        if !same_team_session(&state.team, expected) {
            return Err("团队登录状态已变化，请重试".to_string());
        }
        Ok(update())
    })
}
































fn build_status(ctx: &AppContext, cfg: &TeamConfig) -> TeamStatus {
    let snapshot = ctx.team.snapshot();
    TeamStatus {
        enabled: cfg.enabled,
        logged_in: cfg.enabled && !cfg.session_token.trim().is_empty(),
        server_url: cfg.server_url.clone(),
        username: cfg.username.clone(),
        user_id: cfg.user_id.clone(),
        role: cfg.role.clone(),
        allowed_groups: cfg.allowed_groups.clone(),
        device_name: cfg.device_name.clone(),
        vault_key_set: !cfg.vault_key_base64.trim().is_empty(),
        health: snapshot.health,
        locks: snapshot.locks,
        profiles: snapshot.profiles,
        events: snapshot.events,
        last_error: snapshot.last_error,
    }
}

pub(crate) fn persist_metadata_dirty(ctx: &AppContext, profile_id: &str) {
    ctx.team.mark_metadata_dirty(profile_id);
    let id = profile_id.to_string();
    let _ = ctx.change(|state| {
        if !state.team.dirty_profile_ids.iter().any(|item| item == &id) {
            state.team.dirty_profile_ids.push(id.clone());
        }
        Ok(())
    });
}

pub(crate) fn persist_metadata_clean(ctx: &AppContext, profile_id: &str) {
    ctx.team.clear_metadata_dirty(profile_id);
    let id = profile_id.to_string();
    let _ = ctx.change(|state| {
        state.team.dirty_profile_ids.retain(|item| item != &id);
        Ok(())
    });
}

fn apply_auth(ctx: &AppContext, server_url: String, username: String, auth: AuthResponse) -> Result<(), String> {
    ctx.change(|state| {
        let cfg = &mut state.team;
        if cfg.vault_key_server_url.is_empty() && !cfg.vault_key_base64.trim().is_empty() {
            cfg.vault_key_server_url = cfg.server_url.clone();
        }
        cfg.enabled = true;
        cfg.server_url = server_url;
        cfg.username = username;
        cfg.user_id = auth.user.id;
        cfg.role = auth.user.role;
        cfg.allowed_groups = auth.user.allowed_groups;
        cfg.session_token = auth.token;
        if cfg.device_name.trim().is_empty() {
            cfg.device_name = default_device_name();
        }
        Ok(())
    })?;
    ctx.team.reset();
    Ok(())
}
















pub(crate) fn report_audit_event(
    ctx: &AppContext,
    action: &str,
    target_id: Option<&str>,
    detail: serde_json::Value,
) {
    let Ok(cfg) = config(ctx) else {
        return;
    };
    if !cfg.enabled || cfg.session_token.trim().is_empty() || cfg.server_url.trim().is_empty() {
        return;
    }
    let action = action.to_string();
    let target_id = target_id.map(str::to_string);
    let fut = async move {
        let Ok(client) = http_for_cfg(&cfg, 5) else {
            return;
        };
        let _ = client
            .post(format!("{}/api/v1/audit-logs/events", base_url(&cfg.server_url)))
            .header("authorization", auth_header(&cfg))
            .json(&json!({
                "action": action,
                "targetId": target_id,
                "detail": detail,
            }))
            .send()
            .await;
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(fut);
    } else {
        tauri::async_runtime::spawn(fut);
    }
}
























/// 是否允许登记/更新团队环境元数据：仅 owner / admin。


// ---------------------------------------------------------------------------
// 一键接入码、跨分组全量共享、取消共享与统一同步
// ---------------------------------------------------------------------------


#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamInviteBundle {
    pub invite_code: String,
    pub server_url: String,
    pub username: String,
    pub has_password: bool,
    pub message_text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamShareResult {
    pub profiles_shared: usize,
    pub proxies_shared: usize,
    pub extensions_shared: usize,
    pub skipped: Vec<String>,
    pub errors: Vec<String>,
    pub status: TeamStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSyncAllResult {
    pub status: TeamStatus,
    pub resources: Vec<resources::ResourceMeta>,
    pub profiles_synced: usize,
    pub resources_imported: usize,
    pub resources_skipped: usize,
    pub errors: Vec<String>,
}

fn is_localhost_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn ensure_vault_key_for_admin(ctx: &AppContext, cfg: &mut TeamConfig) -> Result<(), String> {
    if cfg.vault_key_base64.trim().is_empty() {
        let key = generate_vault_key();
        cfg.vault_key_base64 = key;
        cfg.vault_key_server_url = cfg.server_url.clone();
        save_config(ctx, cfg.clone())?;
        ctx.team
            .push_event("已自动生成 Team Vault Key（仅保存在本机并用于团队端到端加密）");
    } else {
        decode_key(&cfg.vault_key_base64)?;
    }
    Ok(())
}

pub(crate) fn profile_owned_by(cfg: &TeamConfig, meta: Option<&ProfileMeta>) -> bool {
    if is_team_admin(&cfg.role) {
        return true;
    }
    if cfg.role != "operator" {
        return false;
    }
    match meta {
        None => true,
        Some(meta) => !meta.created_by.is_empty() && meta.created_by == cfg.user_id,
    }
}

pub(crate) fn can_upsert_profile_metadata(
    cfg: &TeamConfig,
    meta: Option<&ProfileMeta>,
) -> bool {
    is_team_admin(&cfg.role) || (cfg.role == "operator" && profile_owned_by(cfg, meta))
}

/// Owner/admin keep the legacy auto-generation behavior; operators must never
/// bootstrap a new team Vault Key implicitly while publishing.
pub(crate) fn ensure_vault_key_for_publisher(
    ctx: &AppContext,
    cfg: &mut TeamConfig,
) -> Result<(), String> {
    if is_team_admin(&cfg.role) {
        return ensure_vault_key_for_admin(ctx, cfg);
    }
    if cfg.vault_key_base64.trim().is_empty() {
        return Err(vault_key_missing_error(&cfg.role));
    }
    decode_key(&cfg.vault_key_base64)
        .map(|_| ())
        .map_err(|error| team_action_error("vault_key_invalid", &format!("团队加密密钥无效：{error}")))
}







trait JoinResultsExt<A, B, E> {
    fn pipe_or_split(self) -> Result<(A, B), E>;
}

impl<A, B, E> JoinResultsExt<A, B, E> for (Result<A, E>, Result<B, E>) {
    fn pipe_or_split(self) -> Result<(A, B), E> {
        match self {
            (Ok(a), Ok(b)) => Ok((a, b)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }
}


pub(crate) async fn team_sync_all_in(ctx: &AppContext) -> Result<TeamSyncAllResult, String> {
    let _ = refresh_self_from_server(ctx).await;
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    // sync_resources_in applies the device key. Calling it here as well repeated that request.

    let mut synced_resources = Vec::new();
    let mut resources_imported = 0usize;
    let mut resources_skipped = 0usize;
    let mut errors = Vec::new();

    match resources::sync_resources_in(ctx).await {
        Ok(res) => {
            synced_resources = res.resources;
            resources_imported = res.imported;
            resources_skipped = res.skipped;
            errors.extend(res.errors);
        }
        Err(err) => {
            errors.push(err);
        }
    }

    let cfg = config(ctx)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let (profiles, locks) = tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg));
    let profiles = profiles?;
    let locks = locks?;
    with_current_team_session(ctx, &cfg, || ctx.team.set_sync(profiles.clone(), locks.clone()))?;
    let running_ids: HashSet<String> = crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .map(|s| s.profile_id)
        .collect();
    let (profiles_synced, merge_errors) =
        merge_remote_metadata(ctx, &cfg, &profiles, &running_ids);
    errors.extend(merge_errors);

    // Auto-enable synced extensions bound to any synced team profile.
    let synced_profile_ids: HashSet<String> = profiles.iter().map(|m| m.profile_id.clone()).collect();
    let _ = ctx.change(|state| {
        let mut bound_ext_ids: HashSet<String> = HashSet::new();
        for p in &state.profiles {
            if synced_profile_ids.contains(&p.id) || resources::is_shared_configuration(state, &p.id)
            {
                for ext_id in &p.extension_ids {
                    bound_ext_ids.insert(ext_id.clone());
                }
            }
        }
        for ext in &mut state.extensions {
            let is_synced_ext = state.team_resource_revisions.iter().any(|r| {
                r.server_url == cfg.server_url
                    && r.kind == resources::ResourceKind::Extension
                    && resources::canonical_local_id(&r.resource_id) == ext.id
            });
            if is_synced_ext && bound_ext_ids.contains(&ext.id) && !ext.enabled {
                ext.enabled = true;
            }
        }
        Ok(())
    });

    if let Some(first) = errors.first() {
        ctx.team.note_error(first.clone());
    } else {
        ctx.team.clear_note();
    }
    ctx.team.push_event(format!(
        "全量同步完成：环境配置 {profiles_synced} 个，依赖资源导入 {resources_imported} / 跳过 {resources_skipped}，活跃锁 {} 个",
        locks.len()
    ));
    let latest_cfg = config(ctx)?;
    Ok(TeamSyncAllResult {
        status: build_status(ctx, &latest_cfg),
        resources: synced_resources,
        profiles_synced,
        resources_imported,
        resources_skipped,
        errors,
    })
}


/// 把团队事件副本写回各环境的 recent_events，方便在环境详情「活动」页看到团队操作。
fn spill_team_events(ctx: &AppContext, profile_id: &str) {
    let events = ctx.team.snapshot().events;
    if events.is_empty() {
        return;
    }
    let preview: Vec<String> = events.into_iter().take(3).collect();
    let _ = ctx.change(|state| {
        if let Some(profile) = state.profiles.iter_mut().find(|profile| profile.id == profile_id) {
            for message in preview.iter().rev() {
                profile.recent_events.insert(0, message.clone());
            }
            profile.recent_events.truncate(20);
        }
        Ok(())
    });
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
