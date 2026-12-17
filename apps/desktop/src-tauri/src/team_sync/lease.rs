//! Exclusive profile leases: acquire, heartbeat, and release.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::http::{
    auth_header, base_url, decode, ensure_ok, http_for_cfg, TeamRequestError, DEFAULT_TIMEOUT_SECS,
};
use super::{config, Lease, TeamConfig, TeamRuntime};
use crate::models::Profile;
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
) -> Result<(), TeamRequestError> {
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
        .map_err(|error| TeamRequestError::plain(format!("释放团队独占锁失败：{error}")))?;
    ensure_ok(resp).await
}

/// 启动失败时释放本次新申请的锁。模式切换失败不得调用本函数，否则会丢掉仍应保留的旧租约。
pub(crate) async fn abort_launch(ctx: &AppContext, profile_id: &str) {
    let Some(lease_id) = ctx.team.lease_for(profile_id) else {
        return;
    };
    ctx.team.end_heartbeat(&lease_id);
    let cfg = match config(ctx) {
        Ok(cfg) => cfg,
        Err(error) => {
            ctx.team.push_event(format!(
                "启动失败后无法读取团队配置，未释放独占锁，本地租约记录已保留：{error}"
            ));
            return;
        }
    };
    if !cfg.enabled {
        ctx.team.forget_lease_if(profile_id, &lease_id);
        return;
    }
    let client = match http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(error) => {
            ctx.team.push_event(format!(
                "启动失败后无法连接 Team Server，未释放独占锁，本地租约记录已保留：{error}"
            ));
            return;
        }
    };
    match release_lease_id(ctx, &client, &cfg, profile_id, &lease_id).await {
        LeaseReleaseOutcome::Released | LeaseReleaseOutcome::NotHeld => {}
        LeaseReleaseOutcome::AlreadyLost => {
            ctx.team.push_event(format!("环境 {profile_id} 的独占锁已失效，本地记录已清除"));
        }
        LeaseReleaseOutcome::Failed(error) => ctx.team.push_event(format!(
            "启动失败后释放独占锁失败，本地租约记录已保留：{error}"
        )),
    }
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
            if !runtime.is_heartbeat_active(&lease_id)
                || runtime.lease_for(&profile_id).as_deref() != Some(lease_id.as_str())
            {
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
            if !runtime.is_heartbeat_active(&lease_id) {
                runtime.end_heartbeat(&lease_id);
                break;
            }
            match result {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let text = if resp.status().is_success() {
                        String::new()
                    } else {
                        resp.text().await.unwrap_or_default()
                    };
                    if !runtime.is_heartbeat_active(&lease_id) {
                        runtime.end_heartbeat(&lease_id);
                        break;
                    }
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
                                    if !runtime.rotate_heartbeat_lease(
                                        &profile_id,
                                        &lease_id,
                                        &lease.lease_id,
                                    ) {
                                        release_abandoned_heartbeat_lease(
                                            runtime.as_ref(),
                                            &client,
                                            &cfg,
                                            &profile_id,
                                            &lease_id,
                                            &lease.lease_id,
                                        )
                                        .await;
                                        runtime.end_heartbeat(&lease_id);
                                        break;
                                    }
                                    lease_id = lease.lease_id;
                                    transient_errors = 0;
                                    runtime.push_event(format!(
                                        "环境 {profile_id} 的独占锁已重新获取。锁失效期间其他设备可能使用过该环境，关闭时若出现版本冲突，请到「团队管理 → 环境独占锁」处理"
                                    ));
                                }
                                Err(error) => {
                                    if !runtime.is_heartbeat_active(&lease_id) {
                                        runtime.end_heartbeat(&lease_id);
                                        break;
                                    }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LeaseReleaseOutcome {
    Released,
    AlreadyLost,
    NotHeld,
    Failed(String),
}

impl LeaseReleaseOutcome {
    pub(super) fn lock_cleared(&self) -> bool {
        matches!(self, Self::Released | Self::AlreadyLost)
    }

    pub(super) fn failure(&self) -> Option<&str> {
        match self {
            Self::Failed(error) => Some(error),
            _ => None,
        }
    }
}

async fn release_lease_in_runtime(
    runtime: &TeamRuntime,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    lease_id: &str,
) -> LeaseReleaseOutcome {
    runtime.end_heartbeat(lease_id);
    match release_lock(client, cfg, profile_id, lease_id, false).await {
        Ok(()) => {
            runtime.forget_lease_if(profile_id, lease_id);
            LeaseReleaseOutcome::Released
        }
        Err(error) if error.is_lease_lost() => {
            runtime.forget_lease_if(profile_id, lease_id);
            LeaseReleaseOutcome::AlreadyLost
        }
        Err(error) => LeaseReleaseOutcome::Failed(error.to_string()),
    }
}

async fn release_abandoned_heartbeat_lease(
    runtime: &TeamRuntime,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    old_lease_id: &str,
    lease_id: &str,
) {
    match release_lease_in_runtime(runtime, client, cfg, profile_id, lease_id).await {
        LeaseReleaseOutcome::Released
        | LeaseReleaseOutcome::AlreadyLost
        | LeaseReleaseOutcome::NotHeld => {}
        LeaseReleaseOutcome::Failed(error) => {
            let retained =
                runtime.retain_lease_if_matches_or_empty(profile_id, old_lease_id, lease_id);
            let detail = if retained {
                "，本地租约记录已保留"
            } else {
                "，本地已有其他租约记录，未覆盖"
            };
            let message = format!(
                "环境 {profile_id} 释放重新获取的独占锁失败{detail}：{error}"
            );
            runtime.note_error(message.clone());
            runtime.push_event(message);
        }
    }
}

pub(super) async fn release_lease_id(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    lease_id: &str,
) -> LeaseReleaseOutcome {
    release_lease_in_runtime(ctx.team.as_ref(), client, cfg, profile_id, lease_id).await
}

pub(super) async fn release_launch_lease(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile_id: &str,
    profile_name: &str,
    lease_id: &str,
) {
    match release_lease_id(ctx, client, cfg, profile_id, lease_id).await {
        LeaseReleaseOutcome::Released | LeaseReleaseOutcome::NotHeld => {}
        LeaseReleaseOutcome::AlreadyLost => ctx.team.push_event(format!(
            "环境「{profile_name}」的独占锁已失效，本地记录已清除"
        )),
        LeaseReleaseOutcome::Failed(error) => ctx.team.push_event(format!(
            "环境「{profile_name}」释放独占锁失败，本地租约记录已保留：{error}"
        )),
    }
}

pub(super) async fn release_held_lease(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile: &Profile,
) -> LeaseReleaseOutcome {
    let Some(lease_id) = ctx.team.lease_for(&profile.id) else {
        return LeaseReleaseOutcome::NotHeld;
    };
    ctx.team.end_heartbeat(&lease_id);
    let client = match http_for_cfg(cfg, DEFAULT_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(error) => {
            ctx.team.push_event(format!(
                "环境「{}」释放独占锁失败，本地租约记录已保留：{error}",
                profile.name
            ));
            return LeaseReleaseOutcome::Failed(error);
        }
    };
    let outcome = release_lease_id(ctx, &client, cfg, &profile.id, &lease_id).await;
    match &outcome {
        LeaseReleaseOutcome::Released => {
            ctx.team.push_event(format!("已释放「{}」独占锁", profile.name));
        }
        LeaseReleaseOutcome::AlreadyLost => {
            ctx.team.push_event(format!(
                "「{}」的独占锁已失效，本地记录已清除",
                profile.name
            ));
        }
        LeaseReleaseOutcome::Failed(error) => {
            ctx.team.push_event(format!(
                "环境「{}」释放独占锁失败，本地租约记录已保留：{error}",
                profile.name
            ));
        }
        LeaseReleaseOutcome::NotHeld => {}
    }
    outcome
}
