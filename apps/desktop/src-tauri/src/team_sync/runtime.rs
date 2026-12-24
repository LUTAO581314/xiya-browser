//! In-memory team cache. Not written to disk.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use super::{Health, Lease, ProfileMeta};

// ---------------------------------------------------------------------------
// 运行时缓存（不落盘）
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub(crate) struct RuntimeSnapshot {
    pub health: Option<Health>,
    pub locks: Vec<Lease>,
    pub profiles: Vec<ProfileMeta>,
    pub events: Vec<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct RuntimeInner {
    pub(super) health: Option<Health>,
    pub(super) locks: Vec<Lease>,
    pub(super) profiles: Vec<ProfileMeta>,
    pub(super) events: Vec<String>,
    pub(super) last_error: Option<String>,
    /// profileId -> 本机持有的 leaseId（用于心跳与关闭后释放）。
    pub(super) leases: HashMap<String, String>,
    /// 本机改过、尚未成功共享的环境。30 秒元数据同步不得覆盖这些修改。
    pub(super) dirty_metadata: HashSet<String>,
    /// 正在心跳的 leaseId。同一租约只保留一个心跳任务。
    pub(super) heartbeats: HashSet<String>,
    /// 正在上传快照的 profileId，防止同一环境并发重复打包上传。
    pub(super) uploading_snapshots: HashSet<String>,
    /// profileId -> (revision, sha256 of encrypted metadata) already merged.
    applied_metadata: HashMap<String, (u64, String)>,
}

#[derive(Debug, Default)]
pub(crate) struct TeamRuntime {
    pub(super) inner: Mutex<RuntimeInner>,
}

impl TeamRuntime {
    pub(crate) fn push_event(&self, message: impl Into<String>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.events.insert(
                0,
                format!("{} {}", chrono::Local::now().format("%m-%d %H:%M"), message.into()),
            );
            inner.events.truncate(40);
        }
    }

    pub(super) fn set_health(&self, health: Option<Health>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.health = health;
            inner.last_error = None;
        }
    }

    pub(super) fn set_error(&self, message: impl Into<String>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.health = None;
            inner.last_error = Some(message.into());
        }
    }

    /// 记录同步或关闭上传失败，保留已有健康状态，供团队页「最近错误」展示。
    pub(crate) fn note_error(&self, message: impl Into<String>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.last_error = Some(message.into());
        }
    }

    pub(crate) fn clear_note(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.last_error = None;
        }
    }

    pub(super) fn set_sync(&self, profiles: Vec<ProfileMeta>, locks: Vec<Lease>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.profiles = profiles;
            inner.locks = locks;
        }
    }

    pub(crate) fn upsert_profile(&self, meta: ProfileMeta) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(existing) = inner.profiles.iter_mut().find(|m| m.profile_id == meta.profile_id) {
                *existing = meta;
            } else {
                inner.profiles.push(meta);
            }
        }
    }

    pub(super) fn set_locks(&self, locks: Vec<Lease>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.locks = locks;
        }
    }

    pub(crate) fn remember_lease(&self, profile_id: &str, lease_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.leases.insert(profile_id.to_string(), lease_id.to_string());
        }
    }

    pub(crate) fn hydrate_dirty_profiles(&self, ids: &[String]) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.dirty_metadata = ids.iter().cloned().collect();
        }
    }

    pub(crate) fn note_applied_metadata(&self, profile_id: &str, revision: u64, content_sha256: String) {
        if let Ok(mut inner) = self.inner.lock() {
            inner
                .applied_metadata
                .insert(profile_id.to_string(), (revision, content_sha256));
        }
    }

    pub(crate) fn applied_metadata_matches(&self, profile_id: &str, revision: u64, content_sha256: &str) -> bool {
        self.inner.lock().ok().is_some_and(|inner| {
            inner
                .applied_metadata
                .get(profile_id)
                .is_some_and(|(applied_revision, sha)| {
                    *applied_revision == revision && sha == content_sha256
                })
        })
    }

    pub(crate) fn hydrate_applied_metadata(&self, rows: &[super::AppliedProfileMetadata]) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.applied_metadata = rows
                .iter()
                .map(|row| {
                    (
                        row.profile_id.clone(),
                        (row.revision, row.content_sha256.clone()),
                    )
                })
                .collect();
        }
    }

    pub(crate) fn mark_metadata_dirty(&self, profile_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.dirty_metadata.insert(profile_id.to_string());
        }
    }

    pub(crate) fn clear_metadata_dirty(&self, profile_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.dirty_metadata.remove(profile_id);
        }
    }

    pub(crate) fn is_metadata_dirty(&self, profile_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|inner| inner.dirty_metadata.contains(profile_id))
    }

    pub(super) fn try_begin_heartbeat(&self, lease_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|mut inner| inner.heartbeats.insert(lease_id.to_string()))
    }

    pub(super) fn end_heartbeat(&self, lease_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.heartbeats.remove(lease_id);
        }
    }

    pub(crate) fn is_heartbeat_active(&self, lease_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|inner| inner.heartbeats.contains(lease_id))
    }

    pub(super) fn try_begin_snapshot_upload(&self, profile_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|mut inner| inner.uploading_snapshots.insert(profile_id.to_string()))
    }

    pub(super) fn end_snapshot_upload(&self, profile_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.uploading_snapshots.remove(profile_id);
        }
    }

    pub(crate) fn rotate_heartbeat_lease(
        &self,
        profile_id: &str,
        old_lease_id: &str,
        new_lease_id: &str,
    ) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        if inner.leases.get(profile_id).map(String::as_str) != Some(old_lease_id)
            || !inner.heartbeats.contains(old_lease_id)
            || inner.heartbeats.contains(new_lease_id)
        {
            return false;
        }
        inner.leases.insert(profile_id.to_string(), new_lease_id.to_string());
        inner.heartbeats.remove(old_lease_id);
        inner.heartbeats.insert(new_lease_id.to_string());
        true
    }

    pub(crate) fn retain_lease_if_matches_or_empty(
        &self,
        profile_id: &str,
        expected_lease_id: &str,
        lease_id: &str,
    ) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let replace = match inner.leases.get(profile_id).map(String::as_str) {
            None => true,
            Some(current) => current == expected_lease_id,
        };
        if replace {
            inner.leases.insert(profile_id.to_string(), lease_id.to_string());
        }
        replace
    }

    pub(crate) fn forget_lease(&self, profile_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(lease_id) = inner.leases.remove(profile_id) {
                inner.locks.retain(|lease| lease.lease_id != lease_id);
                inner.heartbeats.remove(&lease_id);
            }
        }
    }

    pub(crate) fn forget_lease_if(&self, profile_id: &str, lease_id: &str) -> bool {
        let Ok(mut inner) = self.inner.lock() else {
            return false;
        };
        let matched = inner.leases.get(profile_id).map(String::as_str) == Some(lease_id);
        if matched {
            inner.leases.remove(profile_id);
        }
        inner.locks.retain(|lease| lease.lease_id != lease_id);
        inner.heartbeats.remove(lease_id);
        matched
    }

    pub(crate) fn lease_for(&self, profile_id: &str) -> Option<String> {
        self.inner.lock().ok().and_then(|inner| inner.leases.get(profile_id).cloned())
    }

    pub(crate) fn snapshot(&self) -> RuntimeSnapshot {
        match self.inner.lock() {
            Ok(inner) => RuntimeSnapshot {
                health: inner.health.clone(),
                locks: inner.locks.clone(),
                profiles: inner.profiles.clone(),
                events: inner.events.clone(),
                last_error: inner.last_error.clone(),
            },
            Err(_) => RuntimeSnapshot::default(),
        }
    }

    /// 退出登录时清空运行时缓存，避免切换服务器后残留旧健康状态 / 锁 / 目录。
    pub(crate) fn reset(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.health = None;
            inner.locks.clear();
            inner.profiles.clear();
            inner.last_error = None;
            inner.leases.clear();
            inner.heartbeats.clear();
            inner.uploading_snapshots.clear();
        }
    }
}
