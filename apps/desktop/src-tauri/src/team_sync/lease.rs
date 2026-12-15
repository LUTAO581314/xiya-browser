//! Exclusive profile leases: acquire, heartbeat, and release.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::http::{
    auth_header, base_url, decode, ensure_ok, http_for_cfg, TeamRequestError, DEFAULT_TIMEOUT_SECS,
};
use super::{config, Lease, TeamConfig, TeamRuntime};
use crate::sync_contract::LEASE_HEARTBEAT_INTERVAL_SECS;
use crate::AppContext;

pub(super) async fn acquire_lock(
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    device_name: &str,
) -> Result<Lease, String> {
    let resp = client
        .post(format!("{}/api/v1/profiles/{profile_id}/lock", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .json(&json!({ "deviceName": device_name }))
        .send()
        .await
        .map_err(|error| format!("申请团队独占锁失败：{error}"))?;
    decode(resp).await
}

pub(super) async fn release_lock(
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    lease_id: &str,
    force: bool,
) -> Result<(), String> {
    let mut request = client
        .delete(format!("{}/api/v1/profiles/{profile_id}/lock", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg));
    if !lease_id.is_empty() {
        request = request.json(&json!({ "leaseId": lease_id }));
    }
    if force {
        request = request.query(&[("force", "true")]);
    }
    let resp = request
        .send()
        .await
        .map_err(|error| format!("释放团队独占锁失败：{error}"))?;
    ensure_ok(resp).await.map_err(String::from)
}

/// 启动失败时释放本次新申请的锁。模式切换失败不得调用本函数，否则会丢掉仍应保留的旧租约。
pub(crate) async fn abort_launch(ctx: &AppContext, profile_id: &str) {
    let Some(lease_id) = ctx.team.lease_for(profile_id) else {
        return;
    };
    if let Ok(cfg) = config(ctx) {
        if cfg.enabled {
            if let Ok(client) = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS) {
                let _ = release_lock(&client, &cfg, profile_id, &lease_id, false).await;
            }
        }
    }
    ctx.team.forget_lease(profile_id);
}

/// 心跳失败分类：瞬态失败和租约丢失都保留本地 leaseId，关闭时仍尝试上传。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeartbeatFailure {
    Transient,
    LeaseLost,
}

pub(crate) fn classify_heartbeat_http(status: u16, body: &str) -> Result<(), HeartbeatFailure> {
    if (200..300).contains(&status) {
        return Ok(());
    }
    let error = TeamRequestError::from_http(status, body);
    if error.is_lease_lost() || matches!(status, 403 | 404 | 409) {
        Err(HeartbeatFailure::LeaseLost)
    } else {
        Err(HeartbeatFailure::Transient)
    }
}

/// 心跳续租：每 30 秒一次。网络失败不清除本地租约；租约失效时尝试重新获取。
pub(crate) fn spawn_heartbeat(
    runtime: Arc<TeamRuntime>,
    cfg: TeamConfig,
    profile_id: String,
    lease_id: String,
) {
    if !runtime.try_begin_heartbeat(&lease_id) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let client = match http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS) {
            Ok(client) => client,
            Err(error) => {
                runtime.push_event(error);
                runtime.end_heartbeat(&lease_id);
                return;
            }
        };
        let mut lease_id = lease_id;
        let mut transient_errors: u32 = 0;
        loop {
            tokio::time::sleep(Duration::from_secs(LEASE_HEARTBEAT_INTERVAL_SECS)).await;
            if runtime.lease_for(&profile_id).as_deref() != Some(lease_id.as_str()) {
                runtime.end_heartbeat(&lease_id);
                break;
            }
            let result = client
                .post(format!(
                    "{}/api/v1/profiles/{profile_id}/lock/heartbeat",
                    base_url(&cfg.server_url)
                ))
                .header("authorization", format!("Bearer {}", cfg.session_token.trim()))
                .json(&json!({ "leaseId": lease_id }))
                .send()
                .await;
            match result {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let text = if resp.status().is_success() {
                        String::new()
                    } else {
                        resp.text().await.unwrap_or_default()
                    };
                    match classify_heartbeat_http(status, &text) {
                        Ok(()) => transient_errors = 0,
                        Err(HeartbeatFailure::Transient) => {
                            transient_errors = transient_errors.saturating_add(1);
                            let message = TeamRequestError::from_http(status, &text).to_string();
                            runtime.push_event(format!(
                                "环境 {profile_id} 的独占锁心跳暂时受阻（{message}，第 {transient_errors} 次）。本地租约保留，关闭时仍会上传会话"
                            ));
                        }
                        Err(HeartbeatFailure::LeaseLost) => {
                            let message = TeamRequestError::from_http(status, &text).to_string();
                            runtime.push_event(format!(
                                "环境 {profile_id} 的独占锁心跳失败：{message}。正在尝试重新获取"
                            ));
                            match acquire_lock(&client, &cfg, &profile_id, &cfg.device_name).await {
                                Ok(lease) => {
                                    if runtime.lease_for(&profile_id).as_deref() != Some(lease_id.as_str())
                                    {
                                        let _ = release_lock(
                                            &client,
                                            &cfg,
                                            &profile_id,
                                            &lease.lease_id,
                                            false,
                                        )
                                        .await;
                                        runtime.end_heartbeat(&lease_id);
                                        break;
                                    }
                                    runtime.end_heartbeat(&lease_id);
                                    runtime.remember_lease(&profile_id, &lease.lease_id);
                                    if !runtime.try_begin_heartbeat(&lease.lease_id) {
                                        let _ = release_lock(
                                            &client,
                                            &cfg,
                                            &profile_id,
                                            &lease.lease_id,
                                            false,
                                        )
                                        .await;
                                        runtime.forget_lease(&profile_id);
                                        break;
                                    }
                                    lease_id = lease.lease_id;
                                    transient_errors = 0;
                                    runtime.push_event(format!(
                                        "环境 {profile_id} 的独占锁已重新获取。锁失效期间其他设备可能使用过该环境，关闭时若出现版本冲突，请到「团队管理 → 环境独占锁」处理"
                                    ));
                                }
                                Err(error) => {
                                    runtime.push_event(format!(
                                        "环境 {profile_id} 的独占锁暂时无法续租：{error}。关闭浏览器时仍会尝试上传会话"
                                    ));
                                }
                            }
                        }
                    }
                }
                Err(error) => {
                    transient_errors = transient_errors.saturating_add(1);
                    runtime.push_event(format!(
                        "环境 {profile_id} 的独占锁心跳网络异常（{error}，第 {transient_errors} 次）。本地租约保留，关闭时仍会上传会话"
                    ));
                }
            }
        }
    });
}

/// 为该环境已持有的锁启动心跳续租协程。
pub(crate) fn spawn_heartbeat_for(ctx: &AppContext, profile_id: &str, lease_id: &str) {
    let Ok(cfg) = config(ctx) else {
        return;
    };
    if !cfg.enabled {
        return;
    }
    spawn_heartbeat(
        ctx.team.clone(),
        cfg,
        profile_id.to_string(),
        lease_id.to_string(),
    );
}
