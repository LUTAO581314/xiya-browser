//! Pending snapshot conflicts and explicit resolution.

use super::http::{fetch_profiles, http_for_cfg, DEFAULT_TIMEOUT_SECS};
use super::lease::{release_held_lease, LeaseReleaseOutcome};
use super::snapshot::{
    applied_snapshot_revision, clear_applied_snapshot, has_pending_snapshot,
    is_snapshot_conflict_marked, mark_snapshot_conflict, push_profile_snapshot_outcome,
    record_applied_snapshot, PushSnapshotOutcome,
};
use super::{config, require_login};
use crate::AppContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SnapshotConflictKind {
    Conflict,
    Pending,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotConflictItem {
    pub(crate) profile_id: String,
    pub(crate) profile_name: String,
    pub(crate) kind: SnapshotConflictKind,
    pub(crate) local_revision: u64,
    pub(crate) remote_revision: u64,
    pub(crate) remote_updated_by: String,
    pub(crate) remote_updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SnapshotResolutionStrategy {
    UseTeam,
    KeepLocal,
}

impl SnapshotResolutionStrategy {
    pub(super) fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "use_team" => Ok(Self::UseTeam),
            "keep_local" => Ok(Self::KeepLocal),
            _ => Err("未知的处理方式".into()),
        }
    }
}

pub(super) fn classify_snapshot_conflict(
    marked_conflict: bool,
    local_revision: u64,
    remote_revision: u64,
) -> SnapshotConflictKind {
    if marked_conflict || local_revision != remote_revision {
        SnapshotConflictKind::Conflict
    } else {
        SnapshotConflictKind::Pending
    }
}

fn pending_dirs(ctx: &AppContext) -> Result<Vec<(String, String)>, String> {
    ctx.read(|state| {
        Ok(state
            .profiles
            .iter()
            .filter(|profile| {
                has_pending_snapshot(&ctx.data_dir.join("profiles").join(&profile.id))
            })
            .map(|profile| (profile.id.clone(), profile.name.clone()))
            .collect())
    })
}

pub(super) async fn list_snapshot_conflicts(
    ctx: &AppContext,
) -> Result<Vec<SnapshotConflictItem>, String> {
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    let items = pending_dirs(ctx)?;
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let remote = fetch_profiles(&client, &cfg).await?;
    Ok(items
        .into_iter()
        .map(|(profile_id, profile_name)| {
            let dir = ctx.data_dir.join("profiles").join(&profile_id);
            let local_revision = applied_snapshot_revision(&dir).unwrap_or(0);
            let remote_meta = remote.iter().find(|meta| meta.profile_id == profile_id);
            let remote_revision = remote_meta.map(|meta| meta.snapshot_revision).unwrap_or(0);
            let (remote_updated_by, remote_updated_at) = remote_meta
                .map(|meta| (meta.updated_by.clone(), meta.updated_at.clone()))
                .unwrap_or_default();
            SnapshotConflictItem {
                profile_id,
                profile_name,
                kind: classify_snapshot_conflict(
                    is_snapshot_conflict_marked(&dir),
                    local_revision,
                    remote_revision,
                ),
                local_revision,
                remote_revision,
                remote_updated_by,
                remote_updated_at,
            }
        })
        .collect())
}

fn restore_snapshot_state(dir: &std::path::Path, previous: Option<u64>, conflict: bool) {
    match previous {
        Some(revision) => record_applied_snapshot(dir, revision),
        None => clear_applied_snapshot(dir),
    }
    if conflict {
        mark_snapshot_conflict(dir);
    }
}

pub(super) async fn resolve_snapshot_conflict(
    ctx: &AppContext,
    profile_id: &str,
    strategy: &str,
) -> Result<String, String> {
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    if crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .iter()
        .any(|session| session.profile_id == profile_id)
    {
        return Err("环境正在运行，请先关闭浏览器再处理会话冲突".into());
    }
    let dir = ctx.data_dir.join("profiles").join(profile_id);
    if !has_pending_snapshot(&dir) {
        return Err("该环境没有待处理的会话冲突".into());
    }
    match SnapshotResolutionStrategy::parse(strategy)? {
        SnapshotResolutionStrategy::UseTeam => {
            let profile = ctx.read(|state| {
                state
                    .profiles
                    .iter()
                    .find(|profile| profile.id == profile_id)
                    .cloned()
                    .ok_or_else(|| format!("找不到环境: {profile_id}"))
            })?;
            if let LeaseReleaseOutcome::Failed(error) =
                release_held_lease(ctx, &cfg, &profile).await
            {
                return Err(format!(
                    "改用云端会话前释放独占锁失败，本地会话与租约记录已保留：{error}"
                ));
            }
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let backup_root = ctx.data_dir.join("conflict-backups");
            std::fs::create_dir_all(&backup_root)
                .map_err(|e| format!("创建备份目录失败：{e}"))?;
            let backup = backup_root.join(format!("{profile_id}-{stamp}"));
            std::fs::rename(&dir, &backup).map_err(|e| format!("备份本地会话失败：{e}"))?;
            ctx.team.push_event(format!(
                "环境 {profile_id} 已改用云端会话，本地版本备份在 {}",
                backup.display()
            ));
            Ok(format!(
                "已改用云端版本。本地会话已备份到 {}，下次启动该环境会自动下载云端会话",
                backup.display()
            ))
        }
        SnapshotResolutionStrategy::KeepLocal => {
            let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
            let remote = fetch_profiles(&client, &cfg)
                .await?
                .into_iter()
                .find(|meta| meta.profile_id == profile_id)
                .ok_or_else(|| "团队目录中找不到该环境".to_string())?;
            let previous = applied_snapshot_revision(&dir);
            let was_conflict = is_snapshot_conflict_marked(&dir);
            if remote.snapshot_revision == 0 {
                clear_applied_snapshot(&dir);
            } else {
                record_applied_snapshot(&dir, remote.snapshot_revision);
            }
            match push_profile_snapshot_outcome(ctx, &cfg, profile_id).await {
                Ok(PushSnapshotOutcome::Full { message, .. }) => {
                    Ok(format!("已用本地会话覆盖云端：{message}"))
                }
                Ok(PushSnapshotOutcome::UploadedWithWarning { warning }) => {
                    Ok(format!("已用本地会话覆盖云端：{warning}"))
                }
                Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning }) => {
                    restore_snapshot_state(&dir, previous, was_conflict);
                    Err(warning)
                }
                Err(error) => {
                    restore_snapshot_state(&dir, previous, was_conflict);
                    Err(error)
                }
            }
        }
    }
}
