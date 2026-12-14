//! M3 团队协作客户端：Team Server REST 调用、端到端加密（AES-256-GCM）、
//! 会话白名单打包（tar.gz）、独占锁获取/心跳/释放与启动/关闭自动联动。
//!
//! 设计约束：
//! - 单机模式（`team.enabled == false`）不发起任何外部请求；
//! - Vault Key 仅保存在本机 DPAPI 加密的 state.json 中，永远不上传；
//! - 快照、元数据均以密文信封传输，服务端零明文。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::models::Profile;
use crate::AppContext;

#[path = "../team_resources.rs"]
pub(crate) mod resources;
#[path = "../team_devices.rs"]
pub(crate) mod devices;

mod session_pack;
pub(crate) use session_pack::{allowed_session_path, pack_session, unpack_session};

mod crypto;
mod http;
mod lease;
mod metadata;
mod share;
pub(crate) mod commands;
pub(crate) use commands::{
    get_team_status, team_accept_invite_code, team_bootstrap, team_create_invite_code,
    team_create_member, team_force_unlock, team_generate_vault_key, team_list_audit_logs,
    team_list_locks, team_list_members, team_login, team_logout, team_probe_server,
    team_push_profile, team_set_vault_key, team_share_profiles, team_sync_all, team_sync_pull,
    team_unshare_resource, team_update_member,
};
mod snapshot;

pub(crate) use crypto::{
    decode_key, decrypt_payload, encrypt_payload, generate_vault_key, snapshot_aad,
};
use crypto::metadata_aad;
pub(crate) use http::{
    auth_header, base_url, decode, ensure_ok, extract_error, http_for_cfg, refresh_self_from_server,
    TeamRequestError,
};
use http::{
    bypasses_proxy_with, fetch_locks, fetch_members, fetch_profiles, http_with_device,
    normalize_server_url, percent_encode_header, probe_health, should_bypass_proxy,
    DEFAULT_TIMEOUT_SECS,
};
pub(crate) use lease::{
    abort_launch, classify_heartbeat_http, spawn_heartbeat_for, HeartbeatFailure,
};
use lease::release_lock;
use metadata::{merge_profile_into, merge_remote_metadata, profile_metadata_envelope};
pub(crate) use snapshot::{finalize_close_with_report, has_pending_snapshot, prepare_launch};
use snapshot::{push_profile_snapshot, push_profile_snapshot_with_lease_retry};
pub(crate) use share::team_share_profiles_in;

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
struct RuntimeInner {
    health: Option<Health>,
    locks: Vec<Lease>,
    profiles: Vec<ProfileMeta>,
    events: Vec<String>,
    last_error: Option<String>,
    /// profileId -> 本机持有的 leaseId（用于心跳与关闭后释放）。
    leases: HashMap<String, String>,
    /// 本机改过、尚未成功共享的环境。30 秒元数据同步不得覆盖这些修改。
    dirty_metadata: HashSet<String>,
    /// 正在心跳的 leaseId。同一租约只保留一个心跳任务。
    heartbeats: HashSet<String>,
}

#[derive(Debug, Default)]
pub(crate) struct TeamRuntime {
    inner: Mutex<RuntimeInner>,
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

    fn set_health(&self, health: Option<Health>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.health = health;
            inner.last_error = None;
        }
    }

    fn set_error(&self, message: impl Into<String>) {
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

    fn set_sync(&self, profiles: Vec<ProfileMeta>, locks: Vec<Lease>) {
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

    fn set_locks(&self, locks: Vec<Lease>) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.locks = locks;
        }
    }

    pub(crate) fn remember_lease(&self, profile_id: &str, lease_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.leases.insert(profile_id.to_string(), lease_id.to_string());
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

    fn try_begin_heartbeat(&self, lease_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .is_some_and(|mut inner| inner.heartbeats.insert(lease_id.to_string()))
    }

    fn end_heartbeat(&self, lease_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.heartbeats.remove(lease_id);
        }
    }

    pub(crate) fn forget_lease(&self, profile_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.leases.remove(profile_id);
        }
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
            inner.dirty_metadata.clear();
            inner.heartbeats.clear();
        }
    }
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
fn can_register_profile(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

/// 是否禁止导出 Cookie：operator 与 viewer 同样受限。
fn cookie_export_denied(role: &str) -> bool {
    matches!(role, "operator" | "viewer")
}

/// 是否禁止管理/修改代理配置：operator 与 viewer 同样受限。
fn proxy_manage_denied(role: &str) -> bool {
    matches!(role, "operator" | "viewer")
}

/// 团队模式下限制 operator 与 viewer 导出 Cookie（代理管理同样受限）。
pub(crate) fn ensure_cookie_export_allowed(ctx: &AppContext) -> Result<(), String> {
    let cfg = config(ctx)?;
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止导出 Cookie", cfg.role));
    }
    Ok(())
}


pub(crate) async fn ensure_cookie_export_allowed_async(ctx: &AppContext) -> Result<(), String> {
    let mut cfg = config(ctx)?;
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
    }
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止导出 Cookie", cfg.role));
    }
    Ok(())
}

pub(crate) async fn ensure_proxy_manage_allowed_async(ctx: &AppContext) -> Result<(), String> {
    let mut cfg = config(ctx)?;
    if cfg.enabled && proxy_manage_denied(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
    }
    if cfg.enabled && proxy_manage_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止管理或修改代理配置", cfg.role));
    }
    Ok(())
}

pub(super) async fn ensure_admin_role_async(
    ctx: &AppContext,
    err_msg: &str,
) -> Result<TeamConfig, String> {
    let mut cfg = config(ctx)?;
    require_login(&cfg)?;
    if !can_register_profile(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
        require_login(&cfg)?;
    }
    if !can_register_profile(&cfg.role) {
        return Err(err_msg.to_string());
    }
    Ok(cfg)
}

async fn ensure_can_register_profile_async(
    ctx: &AppContext,
    err_msg: &str,
) -> Result<TeamConfig, String> {
    ensure_admin_role_async(ctx, err_msg).await
}


// ---------------------------------------------------------------------------
// 一键接入码、跨分组全量共享、取消共享与统一同步
// ---------------------------------------------------------------------------

const INVITE_PREFIX: &str = "xiya-team://v1/";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvitePayload {
    pub(crate) server_url: String,
    #[serde(default)]
    pub(crate) username: String,
    #[serde(default)]
    pub(crate) password: String,
    pub(crate) vault_key: String,
}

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

pub(crate) fn encode_invite_code(payload: &InvitePayload) -> Result<String, String> {
    let bytes =
        serde_json::to_vec(payload).map_err(|e| format!("序列化团队接入码失败：{e}"))?;
    Ok(format!("{INVITE_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

pub(crate) fn parse_invite_code(raw: &str) -> Result<InvitePayload, String> {
    let Some(start) = raw.find(INVITE_PREFIX) else {
        return Err("未在粘贴内容中找到有效的团队接入码（xiya-team://v1/...）".to_string());
    };
    let rest = &raw[start + INVITE_PREFIX.len()..];
    let token: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    if token.is_empty() {
        return Err("团队接入码内容为空".to_string());
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(token.as_bytes())
        .map_err(|_| "团队接入码格式无效（Base64 解码失败）".to_string())?;
    let mut payload: InvitePayload = serde_json::from_slice(&decoded)
        .map_err(|_| "团队接入码格式无效（JSON 解析失败）".to_string())?;
    payload.server_url = normalize_server_url(&payload.server_url)?;
    decode_key(&payload.vault_key)?;
    Ok(payload)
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
    let _cfg = devices::sync_device_key(ctx, &cfg).await?;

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
