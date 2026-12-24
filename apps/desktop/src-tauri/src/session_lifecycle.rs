//! 环境会话的结束入口。
//!
//! 关闭、窗口消失、退出应用和删除环境都先打包并上传团队快照，再做破坏性的本地清理。
//! 模式切换不走这里的上传：进程关掉后保留独占锁，等最终关闭再回传。

use crate::launcher::{self, ReapedSession};
use crate::models::Profile;
use crate::team_sync;
use crate::AppContext;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionEndReason {
    /// 用户关闭、窗口消失或应用退出。
    Close,
    /// 删除环境档案。上传失败时调用方必须留下本地目录。
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionEndReport {
    pub closed: bool,
    pub team_session: bool,
    pub uploaded: bool,
    pub lock_released: bool,
    pub local_cleared: bool,
    pub error: Option<String>,
}

impl SessionEndReport {
    fn idle() -> Self {
        Self {
            closed: false,
            team_session: false,
            uploaded: false,
            lock_released: false,
            local_cleared: false,
            error: None,
        }
    }
}

/// 调用方必须已经持有 `profile_lifecycle` 锁。
pub(crate) async fn end_profile_session_locked(
    ctx: &AppContext,
    profile_id: &str,
    pid: Option<u32>,
    reason: SessionEndReason,
    event_label: &str,
) -> Result<SessionEndReport, String> {
    if let Some(pid) = pid {
        let still_current = launcher::list_running_sessions(&ctx.sessions)
            .await
            .into_iter()
            .any(|view| view.profile_id == profile_id && view.pid == pid);
        if !still_current {
            return Ok(SessionEndReport::idle());
        }
    }
    if let Some(reaped) =
        launcher::close_profile_session_with_info(&ctx.sessions, profile_id).await?
    {
        return finalize_reaped_session(ctx, &reaped, reason, event_label, true)
            .await
            .map_err(|error| format!("环境已关闭，保存关闭记录失败：{error}"));
    }
    if matches!(reason, SessionEndReason::Delete) {
        return finalize_idle_team_session(ctx, profile_id).await;
    }
    Ok(SessionEndReport::idle())
}

pub(crate) async fn finalize_reaped_session(
    ctx: &AppContext,
    reaped: &ReapedSession,
    reason: SessionEndReason,
    event_label: &str,
    record_stats: bool,
) -> Result<SessionEndReport, String> {
    let profile = if record_stats {
        record_close_stats(ctx, reaped, event_label)?
    } else {
        ctx.read(|state| {
            Ok(state
                .profiles
                .iter()
                .find(|profile| profile.id == reaped.profile_id)
                .cloned())
        })?
    };
    let profile = profile.unwrap_or_else(|| stub_profile(&reaped.profile_id));
    let mut snapshot =
        team_sync::finalize_close_with_report(ctx, &profile, &reaped.mode, reaped.duration_secs)
            .await;
    if snapshot.error.is_none() && team_sync::has_pending_snapshot(&reaped.user_data_dir) {
        snapshot.error = Some("会话快照尚未上传，本地数据已保留".to_string());
    }
    let mut local_cleared = false;
    if matches!(reason, SessionEndReason::Close) && reaped.clear_on_close {
        if snapshot.error.is_none() {
            match launcher::cleanup_profile_on_close(&reaped.user_data_dir) {
                Ok(()) => local_cleared = true,
                Err(error) => snapshot.error = Some(error),
            }
        } else {
            ctx.team
                .push_event("关闭清除已延后：团队快照尚未上传成功，本地 Cookie 已保留");
        }
    }
    Ok(SessionEndReport {
        closed: true,
        team_session: snapshot.team_session,
        uploaded: snapshot.uploaded,
        lock_released: snapshot.lock_released,
        local_cleared,
        error: snapshot.error,
    })
}

async fn finalize_idle_team_session(
    ctx: &AppContext,
    profile_id: &str,
) -> Result<SessionEndReport, String> {
    let profile = ctx.read(|state| {
        Ok(state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned())
    })?;
    let Some(profile) = profile else {
        if ctx.team.lease_for(profile_id).is_some()
            || team_sync::has_pending_snapshot(&ctx.data_dir.join("profiles").join(profile_id))
        {
            let reaped = ReapedSession {
                profile_id: profile_id.to_string(),
                mode: "manual".to_string(),
                duration_secs: 0,
                user_data_dir: ctx.data_dir.join("profiles").join(profile_id),
                clear_on_close: false,
            };
            let mut report =
                finalize_reaped_session(ctx, &reaped, SessionEndReason::Delete, "", false).await?;
            report.closed = false;
            return Ok(report);
        }
        return Ok(SessionEndReport::idle());
    };
    let dir = ctx.data_dir.join("profiles").join(profile_id);
    let should_upload =
        ctx.team.lease_for(profile_id).is_some() || team_sync::has_pending_snapshot(&dir);
    if !should_upload {
        return Ok(SessionEndReport::idle());
    }
    let reaped = ReapedSession {
        profile_id: profile.id.clone(),
        mode: profile.default_mode.clone(),
        duration_secs: 0,
        user_data_dir: dir,
        clear_on_close: false,
    };
    let mut report = finalize_reaped_session(
        ctx,
        &reaped,
        SessionEndReason::Delete,
        "删除环境前补传未上传的会话",
        false,
    )
    .await?;
    report.closed = false;
    Ok(report)
}

fn record_close_stats(
    ctx: &AppContext,
    reaped: &ReapedSession,
    event_label: &str,
) -> Result<Option<Profile>, String> {
    let duration_secs = reaped.duration_secs;
    let added_min = ((duration_secs + 30) / 60).max(if duration_secs > 0 { 1 } else { 0 });
    ctx.change(|state| {
        if let Some(profile) = state
            .profiles
            .iter_mut()
            .find(|profile| profile.id == reaped.profile_id)
        {
            let now = super::local_timestamp();
            profile.runtime_min = profile.runtime_min.saturating_add(added_min);
            if !event_label.is_empty() {
                profile
                    .recent_events
                    .insert(0, format!("{now} {event_label}"));
                profile.recent_events.truncate(20);
            }
            Ok(Some(profile.clone()))
        } else {
            Ok(None)
        }
    })
}

fn stub_profile(id: &str) -> Profile {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "uuid": id,
        "name": id,
        "windowColor": "#000000",
        "seed": 1,
        "os": "windows",
        "brand": "Chrome",
        "cpuCores": 4,
        "deviceMemory": 8,
        "lang": "en-US",
        "acceptLang": "en-US",
        "timezone": "UTC",
        "proxyId": null,
        "defaultMode": "manual",
        "createdAt": "1970-01-01T00:00:00Z",
        "lastLaunch": null,
        "sessions": 0,
        "runtimeMin": 0
    }))
    .expect("stub profile")
}

/// 本次启动新申请到的租约才在失败时释放。模式切换沿用旧租约，失败不能释放。
pub(crate) async fn rollback_failed_launch(
    ctx: &AppContext,
    profile_id: &str,
    acquired_new_lease: bool,
) {
    if acquired_new_lease {
        team_sync::abort_launch(ctx, profile_id).await;
    }
}

/// 退出应用前关闭仍在运行的浏览器，并在清除本地会话之前上传快照。
pub(crate) async fn upload_and_close_all_sessions(ctx: &AppContext) {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    let reaped = launcher::close_all_sessions_with_info(&ctx.sessions).await;
    for reaped in reaped {
        let _ = finalize_reaped_session(
            ctx,
            &reaped,
            SessionEndReason::Close,
            "应用退出，已关闭浏览器并回传会话",
            true,
        )
        .await;
    }
    if !launcher::list_running_sessions(&ctx.sessions)
        .await
        .is_empty()
    {
        launcher::shutdown_all_sessions_blocking(&ctx.sessions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{RunningSession, SessionManager};
    use crate::models::PersistedState;
    use crate::team_sync::{
        decode_key, decrypt_payload, snapshot_aad, unpack_session, Envelope, ProfileMeta,
        TeamConfig, TeamRuntime,
    };
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xiya-life-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().expect("canonical temp dir")
    }

    fn sample_profile(id: &str, clear_on_close: bool) -> Profile {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "uuid": format!("uuid-{id}"),
            "name": format!("环境 {id}"),
            "group": "default",
            "windowColor": "#3366ff",
            "seed": 100001,
            "os": "windows",
            "brand": "Chrome",
            "cpuCores": 8,
            "deviceMemory": 8,
            "lang": "zh-CN",
            "acceptLang": "zh-CN,zh",
            "timezone": "Asia/Shanghai",
            "proxyId": null,
            "defaultMode": "manual",
            "clearOnClose": clear_on_close,
            "createdAt": "2026-01-01T00:00:00Z",
            "lastLaunch": null,
            "sessions": 3,
            "runtimeMin": 12
        }))
        .expect("profile json")
    }

    fn team_config(origin: &str, key: &str) -> TeamConfig {
        TeamConfig {
            enabled: true,
            server_url: origin.to_string(),
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            allowed_groups: vec!["*".to_string()],
            session_token: "tok".to_string(),
            vault_key_base64: key.to_string(),
            vault_key_server_url: origin.to_string(),
            device_name: "pc-1".to_string(),
            dirty_profile_ids: Vec::new(),
            applied_profile_metadata: Vec::new(),
        }
    }

    fn test_ctx(dir: &Path, state: PersistedState) -> AppContext {
        AppContext {
            data_dir: dir.to_path_buf(),
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: SessionManager::default(),
            profile_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Arc::new(TeamRuntime::default()),
        }
    }

    fn spawn_sleeper() -> Child {
        #[cfg(unix)]
        {
            Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("spawn sleep")
        }
        #[cfg(windows)]
        {
            Command::new("powershell")
                .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"])
                .spawn()
                .expect("spawn sleep")
        }
    }

    /// Already-exited process. Mode switch will not kill a window that ignores WM_CLOSE.
    fn spawn_finished_child() -> Child {
        let mut child = {
            #[cfg(unix)]
            {
                Command::new("true").spawn().expect("spawn true")
            }
            #[cfg(windows)]
            {
                Command::new("cmd")
                    .args(["/c", "exit"])
                    .spawn()
                    .expect("spawn cmd")
            }
        };
        let _ = child.wait();
        child
    }

    async fn insert_session(
        ctx: &AppContext,
        profile_id: &str,
        clear_on_close: bool,
        child: Child,
    ) {
        let pid = child.id();
        let session = RunningSession {
            profile_id: profile_id.to_string(),
            mode: "manual".to_string(),
            pid,
            cdp_port: None,
            ws_endpoint: None,
            bridge_port: None,
            started_at: "2026-01-01T00:00:00Z".to_string(),
            started_instant: Instant::now(),
            needs_human: false,
            clear_on_close,
            user_data_dir: ctx.data_dir.join("profiles").join(profile_id),
            child,
            bridge: None,
            emulation_guard: None,
            resolved_geo: None,
            cursor_pos: (0.0, 0.0),
            spoof_focus: false,
        };
        ctx.sessions
            .sessions
            .lock()
            .await
            .insert(profile_id.to_string(), session);
    }

    fn write_cookie(dir: &Path, profile_id: &str, bytes: &[u8]) -> PathBuf {
        let cookie = dir
            .join("profiles")
            .join(profile_id)
            .join("Default")
            .join("Cookies");
        fs::create_dir_all(cookie.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(&cookie).unwrap();
        conn.execute_batch(
            "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cookies (host_key, value, encrypted_value) VALUES ('example.test', ?1, X'')",
            [String::from_utf8_lossy(bytes).as_ref()],
        )
        .unwrap();
        cookie
    }

    fn read_cookie(path: &Path) -> Option<Vec<u8>> {
        let conn = rusqlite::Connection::open(path).ok()?;
        conn.query_row("SELECT value FROM cookies", [], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .map(String::into_bytes)
    }

    struct MockHit {
        method: String,
        path: String,
        body: Vec<u8>,
    }

    async fn spawn_mock(
        hits: Arc<Mutex<Vec<MockHit>>>,
        handler: impl Fn(&str, &str, &[u8]) -> (u16, String) + Send + Sync + 'static,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                let hits = hits.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    while let Ok(n) = stream.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            break;
                        }
                    }
                    let Some(hend) = header_end else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..hend]).to_string();
                    let mut lines = head.lines();
                    let request = lines.next().unwrap_or("");
                    let mut parts = request.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let content_length = lines
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            if key.trim().eq_ignore_ascii_case("content-length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while buf.len() < hend + content_length {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body = buf.get(hend..hend + content_length).unwrap_or(&[]).to_vec();
                    let (status, response_body) = handler(&method, &path, &body);
                    hits.lock().unwrap().push(MockHit {
                        method: method.clone(),
                        path: path.clone(),
                        body,
                    });
                    let reason = match status {
                        200 => "OK",
                        409 => "Conflict",
                        _ => "Error",
                    };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        response_body.len(),
                        response_body
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), task)
    }

    fn lease_json(id: &str) -> String {
        format!(
            r#"{{"leaseId":"{id}","profileId":"prof-x","holderUserId":"u1","holderUsername":"owner","deviceName":"pc-1","acquiredAt":"2026-01-01T00:00:00Z","expiresAt":"2026-01-01T00:05:00Z"}}"#
        )
    }

    fn snapshot_contains_cookie(
        key: &str,
        body: &[u8],
        profile_id: &str,
        revision: u64,
        cookie: &[u8],
    ) -> bool {
        let Ok(key) = decode_key(key) else {
            return false;
        };
        let Ok(envelope) = serde_json::from_slice::<Envelope>(body) else {
            return false;
        };
        let Ok(plain) = decrypt_payload(&key, &snapshot_aad(profile_id, revision), &envelope)
        else {
            return false;
        };
        let dir = std::env::temp_dir().join(format!("xiya-unpack-{}", uuid::Uuid::new_v4()));
        let _ = fs::create_dir_all(&dir);
        let ok = unpack_session(&dir, &plain)
            .ok()
            .map(|_| read_cookie(&dir.join("Default/Cookies")))
            .flatten()
            .is_some_and(|bytes| bytes == cookie);
        let _ = fs::remove_dir_all(dir);
        ok
    }

    #[tokio::test]
    async fn logged_out_pending_session_is_not_deleted_or_cleared() {
        let dir = temp_root("pending-logged-out");
        let id = "prof-pending1";
        let cookie = write_cookie(&dir, id, b"unsynced cookie");
        let session_dir = dir.join("profiles").join(id);
        fs::write(session_dir.join(".xiya-snapshot-pending"), b"pending").unwrap();
        let mut state = PersistedState::default();
        state.profiles.push(sample_profile(id, true));
        let ctx = test_ctx(&dir, state);
        let reaped = ReapedSession {
            profile_id: id.to_string(), mode: "manual".to_string(), duration_secs: 0,
            user_data_dir: session_dir.clone(), clear_on_close: true,
        };
        let report = finalize_reaped_session(&ctx, &reaped, SessionEndReason::Close, "", false)
            .await.unwrap();
        assert!(report.error.is_some());
        assert!(!report.local_cleared);
        assert_eq!(read_cookie(&cookie).unwrap(), b"unsynced cookie");
        assert!(super::super::delete_profiles_in(&ctx, vec![id.to_string()])
            .await
            .is_err());
        assert_eq!(read_cookie(&cookie).unwrap(), b"unsynced cookie");
        assert!(ctx
            .read(|state| Ok(state.profiles.iter().any(|p| p.id == id)))
            .unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn logout_blocks_active_team_sessions_and_preserves_idle_leases() {
        let dir = temp_root("logout-guard");
        let id = "prof-team";
        let cookie = write_cookie(&dir, id, b"unsynced");
        let ctx = test_ctx(&dir, PersistedState::default());
        ctx.team.remember_lease(id, "lease-1");
        insert_session(&ctx, id, false, spawn_finished_child()).await;
        assert!(team_sync::commands::prepare_logout(&ctx).await.is_err());
        assert!(ctx.team.lease_for(id).is_some());
        ctx.sessions.sessions.lock().await.remove(id);
        insert_session(&ctx, "local-only", false, spawn_finished_child()).await;
        team_sync::commands::prepare_logout(&ctx).await.unwrap();
        assert!(team_sync::has_pending_snapshot(
            &dir.join("profiles").join(id)
        ));
        assert_eq!(read_cookie(&cookie).unwrap(), b"unsynced");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_refuses_pending_snapshot() {
        let dir = temp_root("cleanup-pending");
        let cookie = write_cookie(&dir, "prof-pending2", b"unsynced");
        let session_dir = dir.join("profiles").join("prof-pending2");
        fs::write(session_dir.join(".xiya-snapshot-pending"), b"pending").unwrap();
        assert!(launcher::cleanup_profile_on_close(&session_dir).is_err());
        assert_eq!(read_cookie(&cookie).unwrap(), b"unsynced");
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn clear_on_close_uploads_cookies_before_local_cleanup() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |_method, path, _body| {
            if path.contains("/snapshot") || path.contains("/lock") || path.contains("/audit") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = team_sync::generate_vault_key();
        let dir = temp_root("clear");
        let profile_id = "prof-clear1";
        let cookie = write_cookie(&dir, profile_id, b"cookie-before-close");
        let mut state = PersistedState::default();
        state.profiles = vec![sample_profile(profile_id, true)];
        state.team = team_config(&origin, &key);
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-clear");
        let child = spawn_sleeper();
        insert_session(&ctx, profile_id, true, child).await;

        let closed = super::super::close_profile_if_current(&ctx, profile_id.to_string(), None)
            .await
            .expect("close");
        assert!(closed);
        assert!(
            !cookie.exists(),
            "clearOnClose should remove cookies after a successful upload"
        );
        let session_dir = dir.join("profiles").join(profile_id);
        assert_eq!(
            fs::read_to_string(session_dir.join(".xiya-snapshot-applied"))
                .unwrap()
                .trim(),
            "1",
            "clearOnClose must keep the successfully uploaded revision as the next base"
        );
        assert!(
            session_dir.join(".xiya-snapshot-cleared").is_file(),
            "cleared local data must force the next launch to pull the same cloud revision"
        );
        let hits = hits.lock().unwrap();
        let snapshot = hits
            .iter()
            .find(|hit| hit.method == "PUT" && hit.path.contains("/snapshot"))
            .expect("snapshot upload");
        assert!(
            snapshot_contains_cookie(&key, &snapshot.body, profile_id, 1, b"cookie-before-close"),
            "uploaded snapshot must contain the cookies that clearOnClose later removes"
        );
        assert!(hits
            .iter()
            .any(|hit| hit.method == "DELETE" && hit.path.contains("/lock")));
        assert!(ctx.team.lease_for(profile_id).is_none());
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn close_without_local_lease_still_uploads_snapshot() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |method, path, _body| {
            if method == "POST" && path.contains("/lock") && !path.contains("heartbeat") {
                (200, lease_json("lease-reacquired"))
            } else if path.contains("/snapshot") || path.contains("/audit") {
                (200, r#"{"ok":true}"#.to_string())
            } else if method == "DELETE" && path.contains("/lock") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = team_sync::generate_vault_key();
        let dir = temp_root("nolease");
        let profile_id = "prof-nolease";
        let _cookie = write_cookie(&dir, profile_id, b"cookie-after-heartbeat");
        team_sync::record_applied_snapshot(&dir.join("profiles").join(profile_id), 4);
        let mut state = PersistedState::default();
        state.profiles = vec![sample_profile(profile_id, false)];
        state.team = team_config(&origin, &key);
        let ctx = test_ctx(&dir, state);
        ctx.team.upsert_profile(ProfileMeta {
            profile_id: profile_id.to_string(),
            group: "default".to_string(),
            revision: 1,
            encrypted_metadata: String::new(),
            snapshot_revision: 4,
            snapshot_size: 1,
            updated_at: String::new(),
            updated_by: "owner".to_string(),
            created_by: "owner".to_string(),
            active_lock: None,
        });
        let child = spawn_sleeper();
        insert_session(&ctx, profile_id, false, child).await;

        super::super::close_profile_if_current(&ctx, profile_id.to_string(), None)
            .await
            .expect("close");
        let hits = hits.lock().unwrap();
        let snapshot = hits
            .iter()
            .find(|hit| hit.method == "PUT" && hit.path.contains("/snapshot"))
            .expect("best-effort snapshot upload without a stored lease");
        assert!(snapshot_contains_cookie(
            &key,
            &snapshot.body,
            profile_id,
            5,
            b"cookie-after-heartbeat"
        ));
        assert!(ctx.team.lease_for(profile_id).is_none());
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn delete_running_profile_uploads_before_removing_files() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |_method, path, _body| {
            if path.contains("/snapshot") || path.contains("/lock") || path.contains("/audit") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = team_sync::generate_vault_key();
        let dir = temp_root("delete");
        let profile_id = "prof-delete1";
        let _cookie = write_cookie(&dir, profile_id, b"cookie-before-delete");
        let mut state = PersistedState::default();
        state.profiles = vec![sample_profile(profile_id, true)];
        state.team = team_config(&origin, &key);
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-delete");
        insert_session(&ctx, profile_id, true, spawn_sleeper()).await;

        super::super::delete_profiles_in(&ctx, vec![profile_id.to_string()])
            .await
            .expect("delete");
        let hits = hits.lock().unwrap();
        let snapshot = hits
            .iter()
            .find(|hit| hit.method == "PUT" && hit.path.contains("/snapshot"))
            .expect("delete must upload");
        assert!(snapshot_contains_cookie(
            &key,
            &snapshot.body,
            profile_id,
            1,
            b"cookie-before-delete"
        ));
        assert!(!dir.join("profiles").join(profile_id).exists());
        assert!(ctx
            .read(|state| Ok(state
                .profiles
                .iter()
                .all(|profile| profile.id != profile_id)))
            .unwrap());
        assert!(ctx.team.lease_for(profile_id).is_none());
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn failed_mode_switch_keeps_existing_lease() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |method, path, _body| {
            if method == "DELETE" && path.contains("/lock") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let dir = temp_root("switch");
        let profile_id = "prof-switch1";
        let mut state = PersistedState::default();
        state.team = team_config(&origin, &team_sync::generate_vault_key());
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-switch");
        rollback_failed_launch(&ctx, profile_id, false).await;
        assert_eq!(
            ctx.team.lease_for(profile_id).as_deref(),
            Some("lease-switch")
        );
        assert!(hits.lock().unwrap().is_empty());
        rollback_failed_launch(&ctx, profile_id, true).await;
        assert!(ctx.team.lease_for(profile_id).is_none());
        assert!(hits
            .lock()
            .unwrap()
            .iter()
            .any(|hit| hit.method == "DELETE" && hit.path.contains("/lock")));
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn mode_switch_close_keeps_cookies_and_lease() {
        let dir = temp_root("switch-close");
        let profile_id = "prof-switch2";
        let cookie = write_cookie(&dir, profile_id, b"cookie-during-switch");
        let state = PersistedState {
            profiles: vec![sample_profile(profile_id, true)],
            ..PersistedState::default()
        };
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-keep");
        insert_session(&ctx, profile_id, true, spawn_finished_child()).await;
        let reaped = launcher::close_profile_for_switch_with_info(&ctx.sessions, profile_id)
            .await
            .expect("switch close")
            .expect("session");
        assert!(!reaped.clear_on_close);
        assert!(cookie.is_file());
        assert_eq!(read_cookie(&cookie).unwrap(), b"cookie-during-switch");
        assert_eq!(
            ctx.team.lease_for(profile_id).as_deref(),
            Some("lease-keep")
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn team_sync_all_does_not_change_snapshot_revision() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |_method, path, _body| {
            let path = path.split('?').next().unwrap_or(path);
            if path == "/api/v1/auth/me" {
                (
                    200,
                    r#"{"id":"u1","username":"owner","role":"owner","allowedGroups":["*"],"disabled":false,"createdAt":"2026-01-01T00:00:00Z"}"#.to_string(),
                )
            } else if path == "/api/v1/sync/resources" {
                (200, r#"{"resources":[]}"#.to_string())
            } else if path == "/api/v1/sync/profiles" {
                (
                    200,
                    r#"{"profiles":[{"profileId":"prof-sync","group":"default","revision":2,"encryptedMetadata":"","snapshotRevision":7,"snapshotSize":10,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"owner"}]}"#.to_string(),
                )
            } else if path == "/api/v1/locks" {
                (200, r#"{"locks":[]}"#.to_string())
            } else {
                (404, r#"{"error":{"code":"not_found","message":"no"}}"#.to_string())
            }
        })
        .await;
        let dir = temp_root("sync30");
        let mut state = PersistedState::default();
        state.team = team_config(&origin, &team_sync::generate_vault_key());
        let ctx = test_ctx(&dir, state);
        let result = team_sync::team_sync_all_in(&ctx).await.expect("sync all");
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let revision = ctx
            .team
            .snapshot()
            .profiles
            .into_iter()
            .find(|meta| meta.profile_id == "prof-sync")
            .map(|meta| meta.snapshot_revision);
        assert_eq!(revision, Some(7));
        let hits = hits.lock().unwrap();
        assert!(
            hits.iter().all(|hit| !hit.path.contains("/snapshot")),
            "30s sync must not upload or download a session snapshot: {:?}",
            hits.iter()
                .map(|hit| format!("{} {}", hit.method, hit.path))
                .collect::<Vec<_>>()
        );
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn app_exit_uploads_cookies_before_clear_on_close() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |_method, path, _body| {
            if path.contains("/snapshot") || path.contains("/lock") || path.contains("/audit") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = team_sync::generate_vault_key();
        let dir = temp_root("exit");
        let profile_id = "prof-exit1";
        let cookie = write_cookie(&dir, profile_id, b"cookie-on-exit");
        let mut state = PersistedState::default();
        state.profiles = vec![sample_profile(profile_id, true)];
        state.team = team_config(&origin, &key);
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-exit");
        insert_session(&ctx, profile_id, true, spawn_sleeper()).await;

        upload_and_close_all_sessions(&ctx).await;
        assert!(!cookie.exists());
        let hits = hits.lock().unwrap();
        let snapshot = hits
            .iter()
            .find(|hit| hit.method == "PUT" && hit.path.contains("/snapshot"))
            .expect("app exit uploads");
        assert!(snapshot_contains_cookie(
            &key,
            &snapshot.body,
            profile_id,
            1,
            b"cookie-on-exit"
        ));
        assert!(ctx.team.lease_for(profile_id).is_none());
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn reap_without_profile_still_releases_lease() {
        let hits = Arc::new(Mutex::new(Vec::new()));
        let (origin, server) = spawn_mock(hits.clone(), |_method, path, _body| {
            if path.contains("/snapshot") || path.contains("/lock") || path.contains("/audit") {
                (200, r#"{"ok":true}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = team_sync::generate_vault_key();
        let dir = temp_root("reap");
        let profile_id = "prof-reap1";
        let _cookie = write_cookie(&dir, profile_id, b"cookie-reap");
        let mut state = PersistedState::default();
        state.team = team_config(&origin, &key);
        let ctx = test_ctx(&dir, state);
        ctx.team.remember_lease(profile_id, "lease-reap");
        let child = spawn_sleeper();
        let pid = child.id();
        insert_session(&ctx, profile_id, false, child).await;
        kill_pid(pid);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let mut sessions = ctx.sessions.sessions.lock().await;
            if let Some(session) = sessions.get_mut(profile_id) {
                if session.child.try_wait().ok().flatten().is_some() {
                    break;
                }
            }
            drop(sessions);
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        super::super::reap_and_finalize_sessions(&ctx).await;
        let hits = hits.lock().unwrap();
        assert!(
            hits.iter()
                .any(|hit| hit.method == "PUT" && hit.path.contains("/snapshot")),
            "reap should still upload when the profile record is already gone"
        );
        assert!(hits
            .iter()
            .any(|hit| hit.method == "DELETE" && hit.path.contains("/lock")));
        assert!(ctx.team.lease_for(profile_id).is_none());
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }

    fn kill_pid(pid: u32) {
        #[cfg(unix)]
        {
            let _ = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        #[cfg(windows)]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .status();
        }
    }
}
