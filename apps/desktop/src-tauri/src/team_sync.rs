//! M3 团队协作客户端：Team Server REST 调用、端到端加密（AES-256-GCM）、
//! 会话白名单打包（tar.gz）、独占锁获取/心跳/释放与启动/关闭自动联动。
//!
//! 设计约束：
//! - 单机模式（`team.enabled == false`）不发起任何外部请求；
//! - Vault Key 仅保存在本机 DPAPI 加密的 state.json 中，永远不上传；
//! - 快照、元数据均以密文信封传输，服务端零明文。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use flate2::write::GzEncoder;
use flate2::Compression;
use rand_core::{OsRng, RngCore};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::models::Profile;
use crate::AppContext;

#[path = "team_resources.rs"]
pub(crate) mod resources;
#[path = "team_devices.rs"]
pub(crate) mod devices;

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

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    code: String,
    message: String,
}

#[derive(Debug, Deserialize)]
struct ApiError {
    error: ApiErrorBody,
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

// ---------------------------------------------------------------------------
// 基础工具：HTTP / 配置 / 响应解析
// ---------------------------------------------------------------------------

const DEFAULT_TIMEOUT_SECS: u64 = 20;
const SNAPSHOT_TIMEOUT_SECS: u64 = 120;
const HEARTBEAT_INTERVAL_SECS: u64 = 30;

fn percent_encode_header(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.trim().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

/// 按目标地址决定是否走系统代理：本机 / 内网 / Tailscale（100.64/10）直连，
/// 公网域名默认允许系统代理；`XIYA_TEAM_PROXY=1/0` 可强制覆盖。
fn http_with_device(
    server_url: &str,
    timeout: u64,
    device_name: &str,
) -> Result<reqwest::Client, String> {
    let override_value = std::env::var("XIYA_TEAM_PROXY").ok();
    let direct = bypasses_proxy_with(server_url, override_value.as_deref());
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 10 {
                attempt.error("Team Server 重定向次数过多")
            } else if bypasses_proxy_with(attempt.url().as_str(), override_value.as_deref()) != direct {
                attempt.error("Team Server 重定向变更了代理路由，请填写最终服务地址")
            } else {
                attempt.follow()
            }
        }));
    let device = device_name.trim();
    if !device.is_empty() {
        let encoded = percent_encode_header(device);
        if let Ok(value) = reqwest::header::HeaderValue::from_str(&encoded) {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::HeaderName::from_static("x-xiya-device"), value);
            builder = builder.default_headers(headers);
        }
    }
    if direct {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|error| format!("创建 Team Server HTTP 客户端失败：{error}"))
}

fn http(server_url: &str, timeout: u64) -> Result<reqwest::Client, String> {
    http_with_device(server_url, timeout, "")
}

pub(super) fn http_for_cfg(cfg: &TeamConfig, timeout: u64) -> Result<reqwest::Client, String> {
    let device = if cfg.device_name.trim().is_empty() {
        default_device_name()
    } else {
        cfg.device_name.clone()
    };
    http_with_device(&cfg.server_url, timeout, &device)
}

fn bypasses_proxy_with(url: &str, override_value: Option<&str>) -> bool {
    match override_value.map(|value| value.trim().to_ascii_lowercase()).as_deref() {
        Some("1") | Some("true") | Some("yes") | Some("on") => false,
        Some("0") | Some("false") | Some("no") | Some("off") => true,
        _ => should_bypass_proxy(url),
    }
}

/// 判定某个 URL 是否属于应绕开系统代理的地址（localhost / 回环 / RFC1918 /
/// Tailscale CGNAT / 链路本地 IPv6）。
fn should_bypass_proxy(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let domain = host.trim_end_matches('.');
    if domain == "localhost" || domain.ends_with(".localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => is_local_ipv4(ip),
        Ok(std::net::IpAddr::V6(ip)) => {
            let segments = ip.segments();
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(is_local_ipv4)
                // fc00::/7 唯一本地地址
                || (segments[0] & 0xFE00) == 0xFC00
                // fe80::/10 链路本地地址
                || (segments[0] & 0xFFC0) == 0xFE80
        }
        Err(_) => false,
    }
}

fn is_local_ipv4(ip: std::net::Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        // Tailscale / CGNAT：100.64.0.0/10
        || matches!(ip.octets(), [100, 64..=127, _, _])
}

pub(crate) fn base_url(server_url: &str) -> String {
    server_url.trim().trim_end_matches('/').to_string()
}

fn normalize_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("请填写 Team Server 地址".to_string());
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let url = reqwest::Url::parse(&with_scheme).map_err(|_| "Team Server 地址格式无效".to_string())?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
        return Err("Team Server 地址须使用 HTTP 或 HTTPS，并包含主机名或 IP".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("Team Server 地址不能包含账号、密码、查询参数或片段".to_string());
    }
    Ok(base_url(url.as_str()))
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

pub(crate) fn extract_error(text: &str) -> Option<String> {
    serde_json::from_str::<ApiError>(text)
        .ok()
        .map(|error| {
            let code = error.error.code.trim();
            if code.is_empty() {
                error.error.message
            } else {
                format!("{}（{}）", error.error.message, code)
            }
        })
        .filter(|message| !message.trim().is_empty())
}

/// Team Server HTTP 失败。关闭上传与快照重试按状态码和错误码分支，不再匹配错误文案。
#[derive(Debug, Clone)]
pub(crate) struct TeamRequestError {
    pub status: Option<u16>,
    pub code: String,
    pub message: String,
}

impl TeamRequestError {
    pub(crate) fn plain(message: impl Into<String>) -> Self {
        Self {
            status: None,
            code: String::new(),
            message: message.into(),
        }
    }

    pub(crate) fn from_http(status: u16, text: &str) -> Self {
        let parsed = serde_json::from_str::<ApiError>(text).ok();
        let code = parsed
            .as_ref()
            .map(|error| error.error.code.trim().to_string())
            .unwrap_or_default();
        let message = if let Some(error) = parsed.as_ref() {
            let body = error.error.message.trim();
            if code.is_empty() {
                if body.is_empty() {
                    format!("Team Server 返回 HTTP {status}")
                } else {
                    body.to_string()
                }
            } else if body.is_empty() {
                format!("Team Server 返回 HTTP {status}（{code}）")
            } else {
                format!("{body}（{code}）")
            }
        } else {
            let snippet: String = text.chars().take(300).collect();
            if snippet.trim().is_empty() {
                format!("Team Server 返回 HTTP {status}")
            } else {
                format!("Team Server 返回 HTTP {status}：{snippet}")
            }
        };
        Self {
            status: Some(status),
            code,
            message,
        }
    }

    pub(crate) fn is_lease_lost(&self) -> bool {
        matches!(self.code.as_str(), "lease_lost" | "lock_lost")
            || self.message.contains("lease_lost")
            || self.message.contains("lock_lost")
            || self.message.contains("独占锁已失效")
    }

    pub(crate) fn is_revision_conflict(&self) -> bool {
        if self.is_lease_lost() {
            return false;
        }
        self.code == "revision_conflict"
            || self.message.contains("revision_conflict")
            || self.status == Some(409)
    }

    pub(crate) fn is_payload_too_large(&self) -> bool {
        self.status == Some(413)
            || self.code == "snapshot_too_large"
            || self.message.contains("413")
    }

    pub(crate) fn text_is_payload_too_large(message: &str) -> bool {
        message.contains("413")
            || message.contains("snapshot_too_large")
            || message.contains("payload_too_large")
    }
}

impl std::fmt::Display for TeamRequestError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<TeamRequestError> for String {
    fn from(error: TeamRequestError) -> Self {
        error.message
    }
}

impl From<String> for TeamRequestError {
    fn from(message: String) -> Self {
        Self::plain(message)
    }
}

pub(crate) async fn ensure_ok(resp: reqwest::Response) -> Result<(), TeamRequestError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let text = resp.text().await.unwrap_or_default();
    Err(TeamRequestError::from_http(status.as_u16(), &text))
}

pub(crate) async fn decode<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T, String> {
    let status = resp.status();
    let text = resp
        .text()
        .await
        .map_err(|error| format!("读取 Team Server 响应失败：{error}"))?;
    if !status.is_success() {
        if let Some(message) = extract_error(&text) {
            return Err(message);
        }
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("Team Server 返回 HTTP {}：{snippet}", status.as_u16()));
    }
    serde_json::from_str(&text).map_err(|error| format!("解析 Team Server 响应失败：{error}"))
}

pub(crate) fn auth_header(cfg: &TeamConfig) -> String {
    format!("Bearer {}", cfg.session_token.trim())
}

async fn probe_health(server_url: &str) -> Result<Health, String> {
    let resp = http(server_url, 3)?
        .get(format!("{}/health", base_url(server_url)))
        .send()
        .await
        .map_err(|error| format!("{error}"))?;
    decode(resp).await
}

async fn fetch_profiles(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<ProfileMeta>, String> {
    let resp = client
        .get(format!("{}/api/v1/sync/profiles", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: ProfilesResponse = decode(resp).await?;
    Ok(response.profiles)
}

async fn fetch_locks(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<Lease>, String> {
    let resp = client
        .get(format!("{}/api/v1/locks", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: LocksResponse = decode(resp).await?;
    Ok(response.locks)
}

async fn fetch_members(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<TeamUser>, String> {
    let resp = client
        .get(format!("{}/api/v1/members", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: MembersResponse = decode(resp).await?;
    Ok(response.members)
}

pub(crate) async fn refresh_self_from_server(ctx: &AppContext) -> Result<TeamConfig, String> {
    let cfg = config(ctx)?;
    if !cfg.enabled || cfg.session_token.trim().is_empty() || cfg.server_url.trim().is_empty() {
        return Ok(cfg);
    }
    let client = http_for_cfg(&cfg, 6)?;
    let resp = match client
        .get(format!("{}/api/v1/auth/me", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(_) => return Ok(cfg),
    };
    let status = resp.status();
    if status.is_success() {
        let Ok(user) = resp.json::<TeamUser>().await else {
            return Ok(cfg);
        };
        if user.disabled {
            let (updated, cleared) = ctx.change(|state| {
                if !same_team_session(&state.team, &cfg) {
                    return Ok((state.team.clone(), false));
                }
                state.team.enabled = false;
                state.team.session_token.clear();
                state.team.role.clear();
                state.team.allowed_groups.clear();
                Ok((state.team.clone(), true))
            })?;
            if cleared {
                ctx.team.reset();
                ctx.team.push_event("当前成员账号已被停用，已退回单机模式");
            }
            return Ok(updated);
        }
        let (updated, changed_role) = ctx.change(|state| {
            if !same_team_session(&state.team, &cfg) {
                return Ok((state.team.clone(), None));
            }
            let s = &mut state.team;
            if user.role != s.role
                || user.allowed_groups != s.allowed_groups
                || user.username != s.username
            {
                s.role = user.role.clone();
                s.allowed_groups = user.allowed_groups.clone();
                s.username = user.username.clone();
                if !user.id.trim().is_empty() {
                    s.user_id = user.id.clone();
                }
                Ok((s.clone(), Some(s.role.clone())))
            } else {
                Ok((s.clone(), None))
            }
        })?;
        if let Some(role) = changed_role {
            ctx.team.push_event(format!("团队权限已同步更新：{role}"));
        }
        return Ok(updated);
    }
    if matches!(
        status,
        reqwest::StatusCode::UNAUTHORIZED | reqwest::StatusCode::FORBIDDEN
    ) {
        let text = resp.text().await.unwrap_or_default();
        let (updated, cleared) = ctx.change(|state| {
            if !same_team_session(&state.team, &cfg) {
                return Ok((state.team.clone(), false));
            }
            state.team.enabled = false;
            state.team.session_token.clear();
            state.team.role.clear();
            state.team.allowed_groups.clear();
            Ok((state.team.clone(), true))
        })?;
        if cleared {
            ctx.team.reset();
            let msg = if text.contains("account_disabled") || text.contains("disabled") {
                "当前成员账号已被停用，已退回单机模式"
            } else {
                "团队登录状态已失效，已退回单机模式"
            };
            ctx.team.push_event(msg);
        }
        return Ok(updated);
    }
    Ok(cfg)
}

async fn acquire_lock(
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

async fn release_lock(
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

async fn download_snapshot(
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
        let text = resp.text().await.unwrap_or_default();
        return Err(extract_error(&text).unwrap_or_else(|| format!("下载团队快照失败：HTTP {}", status.as_u16())));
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
        .map_err(|error| format!("读取团队快照失败：{error}"))?;
    Ok((header_revision, header_sha, body.to_vec()))
}

// ---------------------------------------------------------------------------
// 端到端加密（AES-256-GCM）
// ---------------------------------------------------------------------------

pub(crate) fn generate_vault_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn decode_key(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("尚未配置 Team Vault Key，请先生成或导入密钥".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| "Team Vault Key 不是合法的 Base64 字符串".to_string())?;
    if bytes.len() != 32 {
        return Err(format!("Team Vault Key 必须是 32 字节，当前为 {} 字节", bytes.len()));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}

pub(crate) fn snapshot_aad(profile_id: &str, revision: u64) -> String {
    format!("xiya-team:snapshot:{profile_id}:{revision}")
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

fn metadata_aad(profile_id: &str, revision: u64) -> String {
    format!("xiya-team:meta:{profile_id}:{revision}")
}

pub(crate) fn encrypt_payload(key: &[u8; 32], aad: &str, plaintext: &[u8]) -> Result<Envelope, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "初始化 AES-256-GCM 失败".to_string())?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            aes_gcm::aead::Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "加密载荷失败".to_string())?;
    Ok(Envelope {
        nonce: base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
        ciphertext: base64::engine::general_purpose::STANDARD.encode(&ciphertext),
        aad: aad.to_string(),
        sha256: hex::encode(Sha256::digest(&ciphertext)),
    })
}

pub(crate) fn decrypt_payload(key: &[u8; 32], expected_aad: &str, envelope: &Envelope) -> Result<Vec<u8>, String> {
    if envelope.aad != expected_aad {
        return Err("快照 AAD 与预期不一致，已拒绝解密（可能是旧版本或密文被替换）".to_string());
    }
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(&envelope.ciphertext)
        .map_err(|_| "密文不是合法的 Base64".to_string())?;
    let digest = hex::encode(Sha256::digest(&ciphertext));
    if !envelope.sha256.trim().is_empty() && !digest.eq_ignore_ascii_case(envelope.sha256.trim()) {
        return Err("密文完整性校验失败（SHA-256 不一致）".to_string());
    }
    let nonce_bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.nonce)
        .map_err(|_| "Nonce 不是合法的 Base64".to_string())?;
    if nonce_bytes.len() != 12 {
        return Err("Nonce 长度必须为 12 字节".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "初始化 AES-256-GCM 失败".to_string())?;
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            aes_gcm::aead::Payload {
                msg: &ciphertext,
                aad: expected_aad.as_bytes(),
            },
        )
        .map_err(|_| "解密失败：密钥不匹配或密文被篡改".to_string())
}

#[path = "team_session_pack.rs"]
pub(crate) mod session_pack;
pub(crate) use session_pack::{allowed_session_path, pack_session, unpack_session};

// ---------------------------------------------------------------------------
// 命令：状态 / 认证 / 密钥 / 同步目录
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn get_team_status(ctx: tauri::State<'_, AppContext>) -> Result<TeamStatus, String> {
    let _ = refresh_self_from_server(&ctx).await;
    let mut cfg = config(&ctx)?;
    if cfg.device_name.trim().is_empty() {
        cfg.device_name = default_device_name();
        let _ = ctx.change(|state| {
            if state.team.device_name.trim().is_empty() {
                state.team.device_name = cfg.device_name.clone();
            }
            Ok(())
        });
    }
    if require_login(&cfg).is_ok() {
        let result = probe_health(cfg.server_url.trim()).await;
        let _ = with_current_team_session(&ctx, &cfg, || match result {
            Ok(health) => ctx.team.set_health(Some(health)),
            Err(error) => ctx.team.set_error(format!("Team Server 不可达：{error}")),
        });
    }
    ctx.read(|state| Ok(build_status(&ctx, &state.team)))
}

/// 探测用户输入框中的 Team Server 地址，仅返回健康信息，不强制写入持久化配置。
#[tauri::command]
pub(crate) async fn team_probe_server(
    _ctx: tauri::State<'_, AppContext>,
    server_url: String,
) -> Result<Health, String> {
    let url = normalize_server_url(&server_url)?;
    probe_health(&url).await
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

#[tauri::command]
pub(crate) async fn team_bootstrap(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    server_url: String,
    username: String,
    password: String,
) -> Result<TeamStatus, String> {
    let server_url = normalize_server_url(&server_url)?;
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return Err("用户名与密码不能为空".to_string());
    }
    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{server_url}/api/v1/auth/bootstrap"))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, server_url, username, auth)?;
    ctx.team.push_event("已完成 Team Server 首次初始化，当前为 owner");
    // 登录态变化后立刻同步反向中继：登录成功即开始外连。
    crate::relay::restart(&app);
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_login(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    server_url: String,
    username: String,
    password: String,
) -> Result<TeamStatus, String> {
    let server_url = normalize_server_url(&server_url)?;
    let username = username.trim().to_string();
    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{server_url}/api/v1/auth/login"))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, server_url, username, auth)?;
    ctx.team.push_event("已登录 Team Server");
    // 登录态变化后立刻同步反向中继：登录成功即开始外连。
    crate::relay::restart(&app);
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_logout(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
) -> Result<TeamStatus, String> {
    let previous = ctx.change(|state| {
        let cfg = &mut state.team;
        let previous = cfg.clone();
        cfg.enabled = false;
        cfg.session_token.clear();
        cfg.username.clear();
        cfg.user_id.clear();
        cfg.role.clear();
        cfg.allowed_groups.clear();
        Ok(previous)
    })?;
    ctx.team.reset();
    ctx.team.push_event("已退出团队模式，回到单机模式");
    // 登出后立即断开反向中继，避免使用失效 Token 继续重连。
    crate::relay::restart(&app);
    if require_login(&previous).is_ok() {
        if let Ok(client) = http_for_cfg(&previous, 3) {
            let _ = client
                .post(format!("{}/api/v1/auth/logout", base_url(&previous.server_url)))
                .header("authorization", auth_header(&previous))
                .send()
                .await;
        }
    }
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_generate_vault_key(ctx: tauri::State<'_, AppContext>) -> Result<String, String> {
    let mut cfg = config(&ctx)?;
    if cfg.enabled {
        cfg = ensure_can_register_profile_async(&ctx, "仅 Owner 或 Admin 可以生成新的团队密钥").await?;
    }
    let key = generate_vault_key();
    cfg.vault_key_base64 = key.clone();
    cfg.vault_key_server_url = cfg.server_url.clone();
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已生成新的 Team Vault Key（仅保存在本机）");
    Ok(key)
}

#[tauri::command]
pub(crate) async fn team_set_vault_key(
    ctx: tauri::State<'_, AppContext>,
    vault_key: String,
) -> Result<TeamStatus, String> {
    let trimmed = vault_key.trim().to_string();
    decode_key(&trimmed)?;
    let mut cfg = config(&ctx)?;
    cfg.vault_key_base64 = trimmed;
    cfg.vault_key_server_url = cfg.server_url.clone();
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已导入 Team Vault Key");
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_sync_pull(ctx: tauri::State<'_, AppContext>) -> Result<TeamStatus, String> {
    let _ = refresh_self_from_server(&ctx).await;
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let (profiles, locks) = tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg));
    let profiles = profiles?;
    let locks = locks?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_sync(profiles.clone(), locks.clone()))?;
    let running_ids: HashSet<String> = crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .map(|s| s.profile_id)
        .collect();
    let (merged, _diags) = merge_remote_metadata(&ctx, &cfg, &profiles, &running_ids);
    ctx.team.push_event(format!(
        "同步完成：{} 个团队环境（其中 {merged} 个配置已解密合并到本机），{} 个活跃独占锁",
        profiles.len(),
        locks.len()
    ));
    Ok(build_status(&ctx, &config(&ctx)?))
}

/// 云端元数据是整份 Profile。合并时保留本机运行时字段，避免 30 秒同步把
/// 启动次数、运行时长、活动记录和本机操作台账盖掉。
fn preserve_device_local_fields(remote: &mut Profile, existing: &Profile) {
    remote.last_launch = existing.last_launch.clone();
    remote.sessions = existing.sessions;
    remote.runtime_min = existing.runtime_min;
    remote.recent_events = existing.recent_events.clone();
    remote.action_ledger = existing.action_ledger.clone();
    remote.disk_encrypted = existing.disk_encrypted;
}

/// 合并单条远端环境配置：同 id 覆盖，否则新增；非空分组写入本机分组列表。
fn merge_profile_into(profiles: &mut Vec<Profile>, groups: &mut Vec<String>, profile: Profile) {
    let group = profile.group.trim().to_string();
    if let Some(existing) = profiles.iter_mut().find(|item| item.id == profile.id) {
        let mut profile = profile;
        preserve_device_local_fields(&mut profile, existing);
        *existing = profile;
    } else {
        profiles.push(profile);
    }
    if !group.is_empty() && !groups.iter().any(|item| item == &group) {
        groups.push(group);
        groups.sort();
    }
}

/// 用 Vault Key 解密团队目录中的环境配置并合并到本机状态。
/// 返回成功合并的条数及诊断提示列表；无密钥或单条解密失败不中断列表刷新。
fn merge_remote_metadata(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profiles: &[ProfileMeta],
    running_ids: &HashSet<String>,
) -> (usize, Vec<String>) {
    if profiles.iter().all(|meta| meta.encrypted_metadata.trim().is_empty()) {
        return (0, Vec::new());
    }
    let key = match decode_key(&cfg.vault_key_base64) {
        Ok(key) => key,
        Err(_) => {
            let msg = format!(
                "已拉取 {} 个团队环境，但本机尚未导入 Team Vault Key，导入后即可解密并合并环境配置",
                profiles.len()
            );
            ctx.team.push_event(&msg);
            return (0, vec![msg]);
        }
    };
    let mut merged = 0usize;
    let mut failed = 0usize;
    let mut diags = Vec::new();
    for meta in profiles {
        if meta.encrypted_metadata.trim().is_empty() || running_ids.contains(&meta.profile_id) {
            continue;
        }
        let envelope: Envelope = match serde_json::from_str(&meta.encrypted_metadata) {
            Ok(envelope) => envelope,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的加密元数据无法解析：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        let plain = match decrypt_payload(
            &key,
            &metadata_aad(&meta.profile_id, meta.revision),
            &envelope,
        ) {
            Ok(plain) => plain,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的配置解密失败（可能 Vault Key 不一致）：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        let mut profile: Profile = match serde_json::from_slice(&plain) {
            Ok(profile) => profile,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的配置不是合法 Profile：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        profile.id = meta.profile_id.clone();
        if profile.group.trim().is_empty() {
            profile.group = meta.group.clone();
        }
        let name = profile.name.clone();
        if ctx.team.is_metadata_dirty(&profile.id) {
            let msg = format!("环境「{name}」有尚未共享的本地修改，已跳过云端覆盖");
            ctx.team.push_event(&msg);
            diags.push(msg);
            continue;
        }
        let merged_id = profile.id.clone();
        match ctx.change(move |state| {
            if !same_team_session(&state.team, cfg) {
                return Err("团队登录状态已变化，请重试".to_string());
            }
            if resources::is_shared_configuration(state, &profile.id) {
                return Ok(false);
            }
            merge_profile_into(&mut state.profiles, &mut state.groups, profile);
            Ok(true)
        }) {
            Ok(true) => {
                merged += 1;
                ctx.team.clear_metadata_dirty(&merged_id);
                ctx.team.push_event(format!("已从云端解密并合并环境「{name}」"));
            }
            Ok(false) => {}
            Err(error) => {
                failed += 1;
                let msg = format!("合并环境 {} 失败：{error}", meta.profile_id);
                ctx.team.push_event(&msg);
                diags.push(msg);
            }
        }
    }
    if failed > 0 {
        ctx.team.push_event(format!("{failed} 个团队环境配置同步失败，详见上方日志"));
    }
    (merged, diags)
}

// ---------------------------------------------------------------------------
// 命令：成员 / 独占锁 / 审计日志
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn team_list_members(ctx: tauri::State<'_, AppContext>) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    fetch_members(&http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_create_member(
    ctx: tauri::State<'_, AppContext>,
    input: CreateMemberInput,
) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let resp = client
        .post(format!("{}/api/v1/members", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg))
        .json(&json!({
            "username": input.username,
            "password": input.password,
            "role": input.role,
            "allowedGroups": input.allowed_groups,
        }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    ensure_ok(resp).await?;
    ctx.team.push_event(format!("已创建成员「{}」", input.username));
    fetch_members(&client, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_update_member(
    ctx: tauri::State<'_, AppContext>,
    member_id: String,
    input: UpdateMemberInput,
) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let resp = client
        .patch(format!("{}/api/v1/members/{member_id}", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg))
        .json(&input)
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    ensure_ok(resp).await?;
    ctx.team.push_event("已更新成员权限");
    fetch_members(&client, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_list_locks(ctx: tauri::State<'_, AppContext>) -> Result<Vec<Lease>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let locks = fetch_locks(&http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?, &cfg).await?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_locks(locks.clone()))?;
    Ok(locks)
}

#[tauri::command]
pub(crate) async fn team_force_unlock(
    ctx: tauri::State<'_, AppContext>,
    profile_id: String,
) -> Result<Vec<Lease>, String> {
    let cfg = ensure_admin_role_async(&ctx, "只有 owner / admin 可以强制解锁").await?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    release_lock(&client, &cfg, &profile_id, "", true).await?;
    ctx.team.push_event(format!("已强制解锁环境 {profile_id}"));
    let locks = fetch_locks(&client, &cfg).await?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_locks(locks.clone()))?;
    Ok(locks)
}

#[tauri::command]
pub(crate) async fn team_list_audit_logs(
    ctx: tauri::State<'_, AppContext>,
    action: Option<String>,
    target_id: Option<String>,
    actor: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<AuditLog>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let mut request = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?
        .get(format!("{}/api/v1/audit-logs", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg));
    if let Some(action) = action.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("action", action.trim().to_string())]);
    }
    if let Some(target_id) = target_id.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("targetId", target_id.trim().to_string())]);
    }
    if let Some(actor) = actor.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("actor", actor.trim().to_string())]);
    }
    request = request.query(&[("limit", limit.unwrap_or(100).clamp(1, 500).to_string())]);
    let resp = request
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: AuditLogsResponse = decode(resp).await?;
    Ok(response.logs.into_iter().map(AuditLog::from).collect())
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

// ---------------------------------------------------------------------------
// 命令：快照推送
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn team_push_profile(
    ctx: tauri::State<'_, AppContext>,
    profile_id: String,
) -> Result<String, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    push_profile_snapshot(&ctx, &cfg, &profile_id).await
}

/// 把完整 `Profile` 配置（指纹、语言/时区、启动参数、标签、备注等）序列化后加密，
/// 作为团队环境元数据上传；服务端只看到密文。
fn profile_metadata_envelope(
    key: &[u8; 32],
    profile: &Profile,
    revision: u64,
) -> Result<String, String> {
    let plaintext =
        serde_json::to_vec(profile).map_err(|error| format!("序列化环境配置失败：{error}"))?;
    let envelope = encrypt_payload(key, &metadata_aad(&profile.id, revision), &plaintext)?;
    serde_json::to_string(&envelope).map_err(|error| format!("序列化加密元数据失败：{error}"))
}

/// owner/admin 登记或更新团队环境元数据，并刷新本地团队目录缓存。
async fn register_profile_metadata(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    key: &[u8; 32],
    profile: &Profile,
    known: Option<&ProfileMeta>,
) -> Result<ProfileMeta, String> {
    let revision = known.map(|meta| meta.revision).unwrap_or(0) + 1;
    let mut group = if !profile.group.trim().is_empty() {
        profile.group.trim().to_string()
    } else {
        known
            .map(|meta| meta.group.trim().to_string())
            .unwrap_or_default()
    };
    if group.is_empty() || group == "*" {
        group = "default".to_string();
    }
    let meta_body = profile_metadata_envelope(key, profile, revision)?;
    let resp = client
        .put(format!(
            "{}/api/v1/sync/profiles/{}",
            base_url(&cfg.server_url),
            profile.id
        ))
        .header("authorization", auth_header(cfg))
        .json(&json!({
            "expectedRevision": revision.saturating_sub(1),
            "group": group,
            "encryptedMetadata": meta_body,
        }))
        .send()
        .await
        .map_err(|error| format!("登记环境元数据失败：{error}"))?;
    ensure_ok(resp).await?;
    let meta = ProfileMeta {
        profile_id: profile.id.clone(),
        group,
        revision,
        encrypted_metadata: String::new(),
        snapshot_revision: known.map(|meta| meta.snapshot_revision).unwrap_or(0),
        snapshot_size: known.map(|meta| meta.snapshot_size).unwrap_or(0),
        updated_at: chrono::Local::now().to_rfc3339(),
        updated_by: cfg.username.clone(),
        active_lock: None,
    };
    with_current_team_session(ctx, cfg, || ctx.team.upsert_profile(meta.clone()))?;
    ctx.team.clear_metadata_dirty(&profile.id);
    ctx.team.push_event(format!(
        "已加密登记环境「{}」完整配置（revision {}）",
        profile.name, revision
    ));
    Ok(meta)
}

enum PushSnapshotOutcome {
    Full(String),
    MetadataOnlyWithWarning { warning: String },
}

async fn push_profile_snapshot_outcome(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile_id: &str,
) -> Result<PushSnapshotOutcome, String> {
    if cfg.role == "viewer" {
        return Err("当前团队角色为 viewer，禁止上传会话快照".to_string());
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
    let can_register = can_register_profile(&cfg.role);
    if !can_register && known.is_none() {
        return Err("仅 owner/admin 可首次登记团队环境".to_string());
    }
    // owner/admin 上传完整环境配置；operator 跳过元数据 upsert，只对云端已登记环境持锁上传快照。
    let mut meta = if can_register {
        register_profile_metadata(ctx, &client, cfg, &key, &profile, known.as_ref()).await?
    } else {
        known
            .clone()
            .ok_or_else(|| "仅 owner/admin 可首次登记团队环境".to_string())?
    };
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if !session_dir.is_dir() {
        if can_register {
            return Ok(PushSnapshotOutcome::Full(format!(
                "已将环境「{}」的完整配置加密登记到团队目录（本地尚未启动，启动一次后再次推送即可上传登录态快照）",
                profile.name
            )));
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
    let upload_phase: Result<(Vec<u8>, Vec<String>, u64), TeamRequestError> = async {
        let (lease, acquired_here) = match ctx.team.lease_for(profile_id) {
            Some(lease_id) => (lease_id, false),
            None => {
                let lease = acquire_lock(&client, cfg, profile_id, &cfg.device_name).await?;
                ctx.team.remember_lease(profile_id, &lease.lease_id);
                (lease.lease_id, true)
            }
        };
        let inner_res: Result<(Vec<u8>, Vec<String>, u64), TeamRequestError> = async {
            let next_revision = meta.snapshot_revision + 1;
            let (payload, files) = pack_session(&session_dir)?;
            let envelope =
                encrypt_payload(&key, &snapshot_aad(profile_id, next_revision), &payload)?;
            let envelope_bytes = serde_json::to_vec(&envelope)
                .map_err(|error| format!("序列化加密快照失败：{error}"))?;
            let resp = client
                .put(format!(
                    "{}/api/v1/sync/profiles/{profile_id}/snapshot",
                    base_url(&cfg.server_url)
                ))
                .header("authorization", auth_header(cfg))
                .query(&[
                    ("expectedRevision", next_revision.saturating_sub(1).to_string()),
                    ("leaseId", lease.clone()),
                ])
                .header("content-type", "application/octet-stream")
                .body(envelope_bytes)
                .send()
                .await
                .map_err(|error| format!("上传团队快照失败：{error}"))?;
            ensure_ok(resp).await?;
            Ok((payload, files, next_revision))
        }
        .await;
        if acquired_here {
            let _ = release_lock(&client, cfg, profile_id, &lease, false).await;
            ctx.team.forget_lease(profile_id);
        }
        inner_res
    }
    .await;

    match upload_phase {
        Ok((payload, files, next_revision)) => {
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
            Ok(PushSnapshotOutcome::Full(format!(
                "已推送环境「{}」会话快照：{} 个文件，{} KiB，revision {}",
                profile.name,
                files.len(),
                payload.len() / 1024,
                next_revision
            )))
        }
        Err(err) if can_register => {
            let mut warning = format!(
                "环境「{}」配置已共享，但会话快照上传失败：{err}",
                profile.name
            );
            if err.is_payload_too_large() {
                warning.push_str("（检测到服务端 Nginx/反代限制上传大小 HTTP 413，请在 Nginx 配置中添加 client_max_body_size 128m;）");
            }
            ctx.team.push_event(&warning);
            Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning })
        }
        Err(err) => Err(err.into()),
    }
}

async fn push_profile_snapshot(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile_id: &str,
) -> Result<String, String> {
    match push_profile_snapshot_outcome(ctx, cfg, profile_id).await? {
        PushSnapshotOutcome::Full(msg) => Ok(msg),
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
    if ctx.read(|state| Ok(resources::is_shared_configuration(state, &profile.id)))? {
        // Team resource configurations keep an independent browser session on each device.
        return Ok(None);
    }
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let profiles = match fetch_profiles(&client, &cfg).await {
        Ok(profiles) => {
            with_current_team_session(ctx, &cfg, || {
                ctx.team.set_sync(profiles.clone(), ctx.team.snapshot().locks);
            })?;
            profiles
        }
        Err(error) => {
            ctx.team.push_event(format!("拉取团队环境目录失败：{error}"));
            Vec::new()
        }
    };
    let Some(meta) = profiles.into_iter().find(|meta| meta.profile_id == profile.id) else {
        // 未登记到团队目录的环境按本机环境处理，不申请锁、不同步快照。
        return Ok(None);
    };
    let lease = acquire_lock(&client, &cfg, &profile.id, &cfg.device_name).await?;
    ctx.team.remember_lease(&profile.id, &lease.lease_id);
    ctx.team.push_event(format!(
        "已获取「{}」独占锁（设备 {}，到期 {}）",
        profile.name, lease.device_name, lease.expires_at
    ));

    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if has_pending_snapshot(&session_dir) {
        ctx.team.push_event(format!(
            "环境「{}」本地有尚未上传成功的会话，已跳过云端快照覆盖",
            profile.name
        ));
    } else if meta.snapshot_revision > 0 && !cfg.vault_key_base64.trim().is_empty() {
        match download_and_apply_snapshot(ctx, &client, &cfg, &meta).await {
            Ok(files) => ctx
                .team
                .push_event(format!("已下载并应用团队快照：{} 个会话文件", files)),
            Err(error) => {
                ctx.team.forget_lease(&profile.id);
                let _ = release_lock(&client, &cfg, &profile.id, &lease.lease_id, false).await;
                let msg = format!("下载团队快照失败，为避免本地过期数据污染已中止启动：{error}");
                ctx.team.push_event(msg.clone());
                spill_team_events(ctx, &profile.id);
                return Err(msg);
            }
        }
    }
    spill_team_events(ctx, &profile.id);
    Ok(Some(lease))
}

async fn download_and_apply_snapshot(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    meta: &ProfileMeta,
) -> Result<usize, String> {
    let key = decode_key(&cfg.vault_key_base64)?;
    let (revision, expected_sha, body) =
        download_snapshot(client, cfg, &meta.profile_id, meta.snapshot_revision).await?;
    if let Some(expected) = expected_sha {
        let actual = hex::encode(Sha256::digest(&body));
        if actual != expected {
            return Err("快照 SHA-256 校验失败，已拒绝写入本地".to_string());
        }
    }
    let envelope: Envelope =
        serde_json::from_slice(&body).map_err(|error| format!("快照信封格式错误：{error}"))?;
    let aad = snapshot_aad(&meta.profile_id, revision);
    let plaintext = decrypt_payload(&key, &aad, &envelope)?;
    let session_dir = ctx.data_dir.join("profiles").join(&meta.profile_id);
    fs::create_dir_all(&session_dir).map_err(|error| format!("创建会话目录失败：{error}"))?;
    let files = unpack_session(&session_dir, &plaintext)?;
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

/// 关闭后：有团队会话时先打包上传，成功后再释放独占锁，并上报关闭审计事件。
#[allow(dead_code)]
pub(crate) async fn finalize_close(ctx: &AppContext, profile: &Profile) {
    let _ = finalize_close_with_report(ctx, profile, &profile.default_mode, 0).await;
}

pub(crate) async fn finalize_close_with_report(
    ctx: &AppContext,
    profile: &Profile,
    mode: &str,
    duration_secs: u64,
) -> SnapshotCloseReport {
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
    if !cfg.enabled || cfg.session_token.trim().is_empty() {
        ctx.team.forget_lease(&profile.id);
        return SnapshotCloseReport::local_only();
    }
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    let shared = ctx
        .read(|state| Ok(resources::is_shared_configuration(state, &profile.id)))
        .unwrap_or(false);
    let has_lease = ctx.team.lease_for(&profile.id).is_some();
    let registered = ctx
        .team
        .snapshot()
        .profiles
        .iter()
        .any(|meta| meta.profile_id == profile.id);
    let team_session =
        !shared && (has_lease || registered || has_pending_snapshot(&session_dir));
    if !team_session {
        ctx.team.forget_lease(&profile.id);
        report_session_closed(ctx, profile, mode, duration_secs, false);
        return SnapshotCloseReport::local_only();
    }
    if cfg.role == "viewer" {
        let released = release_held_lease(ctx, &cfg, profile).await;
        ctx.team.push_event(format!(
            "当前角色无法上传「{}」的会话快照，已按关闭处理独占锁",
            profile.name
        ));
        report_session_closed(ctx, profile, mode, duration_secs, false);
        return SnapshotCloseReport {
            team_session: true,
            uploaded: false,
            lock_released: released,
            error: None,
        };
    }
    if !session_dir.is_dir() {
        let released = release_held_lease(ctx, &cfg, profile).await;
        ctx.team.push_event(format!(
            "环境「{}」本地会话目录不存在，已释放独占锁",
            profile.name
        ));
        report_session_closed(ctx, profile, mode, duration_secs, false);
        spill_team_events(ctx, &profile.id);
        return SnapshotCloseReport {
            team_session: true,
            uploaded: false,
            lock_released: released,
            error: None,
        };
    }

    match upload_close_snapshot(ctx, &cfg, profile).await {
        Ok(uploaded) => {
            clear_snapshot_pending(&session_dir);
            let released = release_held_lease(ctx, &cfg, profile).await;
            spill_team_events(ctx, &profile.id);
            report_session_closed(ctx, profile, mode, duration_secs, uploaded);
            SnapshotCloseReport {
                team_session: true,
                uploaded,
                lock_released: released,
                error: None,
            }
        }
        Err(error) => {
            mark_snapshot_pending(&session_dir);
            let message = error.to_string();
            ctx.team.push_event(format!(
                "关闭后上传团队快照失败，已保留独占锁与本地会话：{message}"
            ));
            ctx.team.note_error(message.clone());
            if let Some(lease_id) = ctx.team.lease_for(&profile.id) {
                spawn_heartbeat_for(ctx, &profile.id, &lease_id);
            }
            spill_team_events(ctx, &profile.id);
            report_session_closed(ctx, profile, mode, duration_secs, false);
            SnapshotCloseReport {
                team_session: true,
                uploaded: false,
                lock_released: false,
                error: Some(message),
            }
        }
    }
}

fn report_session_closed(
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

async fn release_held_lease(ctx: &AppContext, cfg: &TeamConfig, profile: &Profile) -> bool {
    let Some(lease_id) = ctx.team.lease_for(&profile.id) else {
        return false;
    };
    let client = match http_for_cfg(cfg, DEFAULT_TIMEOUT_SECS) {
        Ok(client) => client,
        Err(error) => {
            ctx.team.push_event(format!("释放独占锁失败：{error}"));
            return false;
        }
    };
    match release_lock(&client, cfg, &profile.id, &lease_id, false).await {
        Ok(()) => {
            ctx.team.forget_lease(&profile.id);
            ctx.team.push_event(format!("已释放「{}」独占锁", profile.name));
            true
        }
        Err(error) => {
            if TeamRequestError::plain(error.clone()).is_lease_lost()
                || error.contains("lease_lost")
                || error.contains("lock_lost")
                || error.contains("独占锁已失效")
            {
                ctx.team.forget_lease(&profile.id);
                ctx.team
                    .push_event(format!("「{}」的独占锁已失效，本地记录已清除", profile.name));
                true
            } else {
                ctx.team.push_event(format!("释放独占锁失败：{error}"));
                false
            }
        }
    }
}

async fn upload_close_snapshot(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profile: &Profile,
) -> Result<bool, TeamRequestError> {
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

async fn push_profile_snapshot_with_lease_retry(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile: &Profile,
    lease_id: &str,
) -> Result<(bool, String), TeamRequestError> {
    match push_profile_snapshot_with_lease(ctx, client, cfg, profile, lease_id).await {
        Ok(result) => Ok(result),
        Err(error) if error.is_revision_conflict() => {
            if let Ok(profiles) = fetch_profiles(client, cfg).await {
                let _ = with_current_team_session(ctx, cfg, || {
                    ctx.team.set_sync(profiles, ctx.team.snapshot().locks);
                });
            }
            push_profile_snapshot_with_lease(ctx, client, cfg, profile, lease_id).await
        }
        Err(error) => Err(error),
    }
}

async fn push_profile_snapshot_with_lease(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    profile: &Profile,
    lease_id: &str,
) -> Result<(bool, String), TeamRequestError> {
    let key = decode_key(&cfg.vault_key_base64)?;
    let session_dir = ctx.data_dir.join("profiles").join(&profile.id);
    if !session_dir.is_dir() {
        return Err(TeamRequestError::plain("本地会话目录不存在"));
    }
    let known = ctx
        .team
        .snapshot()
        .profiles
        .into_iter()
        .find(|meta| meta.profile_id == profile.id);
    let next_revision = known
        .as_ref()
        .map(|meta| meta.snapshot_revision)
        .unwrap_or(0)
        + 1;
    let (payload, files) = pack_session(&session_dir)?;
    if files.is_empty() {
        return Ok((
            false,
            "本机没有可同步的会话文件，跳过团队快照上传".to_string(),
        ));
    }
    let envelope = encrypt_payload(&key, &snapshot_aad(&profile.id, next_revision), &payload)?;
    let envelope_bytes = serde_json::to_vec(&envelope)
        .map_err(|error| TeamRequestError::plain(format!("序列化加密快照失败：{error}")))?;
    let resp = client
        .put(format!(
            "{}/api/v1/sync/profiles/{}/snapshot",
            base_url(&cfg.server_url),
            profile.id
        ))
        .header("authorization", auth_header(cfg))
        .query(&[
            ("expectedRevision", next_revision.saturating_sub(1).to_string()),
            ("leaseId", lease_id.to_string()),
        ])
        .header("content-type", "application/octet-stream")
        .body(envelope_bytes)
        .send()
        .await
        .map_err(|error| TeamRequestError::plain(format!("上传团队快照失败：{error}")))?;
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
        active_lock: None,
    };
    let _ = with_current_team_session(ctx, cfg, || ctx.team.upsert_profile(meta));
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
            tokio::time::sleep(Duration::from_secs(HEARTBEAT_INTERVAL_SECS)).await;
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
                                        "环境 {profile_id} 的独占锁已重新获取"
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

/// 团队模式下限制 operator 与 viewer 修改代理配置。
#[allow(dead_code)]
pub(crate) fn ensure_proxy_manage_allowed(ctx: &AppContext) -> Result<(), String> {
    let cfg = config(ctx)?;
    if cfg.enabled && proxy_manage_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止管理或修改代理配置", cfg.role));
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

/// operator / viewer 是否应隐藏代理密码明文（前端统一按此口径脱敏）。
#[allow(dead_code)]
pub(crate) fn proxy_password_hidden(ctx: &AppContext) -> bool {
    matches!(config(ctx), Ok(cfg) if cfg.enabled && proxy_manage_denied(&cfg.role))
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

#[tauri::command]
pub(crate) async fn team_create_invite_code(
    ctx: tauri::State<'_, AppContext>,
    username: Option<String>,
    password: Option<String>,
    server_url_override: Option<String>,
) -> Result<TeamInviteBundle, String> {
    let mut cfg = ensure_can_register_profile_async(&ctx, "仅 Owner 或 Admin 可以生成团队接入码").await?;
    ensure_vault_key_for_admin(&ctx, &mut cfg)?;

    let resolved_server_url = if let Some(override_url) = server_url_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        normalize_server_url(&override_url)?
    } else if is_localhost_url(&cfg.server_url) {
        let local_cfg = ctx.read(|state| Ok(state.local_team_server.clone()))?;
        let local_status = ctx.local_team_server.status(&ctx.data_dir, &local_cfg);
        local_status
            .lan_urls
            .into_iter()
            .next()
            .unwrap_or_else(|| cfg.server_url.clone())
    } else {
        cfg.server_url.clone()
    };

    let target_username = username
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| cfg.username.clone());
    let target_password = password.unwrap_or_default();
    let has_password = !target_password.is_empty();

    let payload = InvitePayload {
        server_url: resolved_server_url.clone(),
        username: target_username.clone(),
        password: target_password.clone(),
        vault_key: cfg.vault_key_base64.trim().to_string(),
    };
    let invite_code = encode_invite_code(&payload)?;
    let mut lines = vec![
        "【Xiya Browser 团队接入邀请】".to_string(),
        format!("服务器：{resolved_server_url}"),
        format!("账号：{target_username}"),
    ];
    if has_password {
        lines.push(format!("密码：{target_password}"));
    } else {
        lines.push("密码：请联系管理员单独获取".to_string());
    }
    lines.push(format!("接入码：{invite_code}"));
    lines.push("复制整段消息 → 打开 Xiya Browser「团队管理」→ 一键粘贴即可加入并同步全部环境".to_string());

    Ok(TeamInviteBundle {
        invite_code,
        server_url: resolved_server_url,
        username: target_username,
        has_password,
        message_text: lines.join("\n"),
    })
}

#[tauri::command]
pub(crate) async fn team_accept_invite_code(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    invite_code: String,
    username_override: Option<String>,
    password_override: Option<String>,
) -> Result<TeamSyncAllResult, String> {
    let payload = parse_invite_code(&invite_code)?;
    let username = username_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| payload.username.trim().to_string());
    let password = password_override
        .filter(|s| !s.is_empty())
        .unwrap_or(payload.password);
    if username.is_empty() {
        return Err("接入码未包含账号，请填写成员账号".to_string());
    }
    if password.is_empty() {
        return Err("接入码未包含密码，请填写成员密码".to_string());
    }

    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&payload.server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{}/api/v1/auth/login", payload.server_url))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, payload.server_url.clone(), username, auth)?;
    let mut cfg = config(&ctx)?;
    cfg.vault_key_base64 = payload.vault_key.trim().to_string();
    cfg.vault_key_server_url = payload.server_url;
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已通过团队接入码登录并配置密钥");
    crate::relay::restart(&app);
    team_sync_all_in(&ctx).await
}

fn collect_applicable_extension_ids(
    profile: &Profile,
    target_group: &str,
    all_extensions: &[crate::models::ExtensionItem],
) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut warnings = Vec::new();
    let mut warned_ids = HashSet::new();
    let mut check_ext = |ext: &crate::models::ExtensionItem| {
        if ids.contains(&ext.id) {
            return;
        }
        if Path::new(&ext.path).join("manifest.json").is_file() {
            ids.push(ext.id.clone());
        } else if warned_ids.insert(ext.id.clone()) {
            warnings.push(format!(
                "已跳过扩展「{}」：本地目录或 manifest.json 不存在（{}）",
                ext.name, ext.path
            ));
        }
    };
    for id in &profile.extension_ids {
        if let Some(ext) = all_extensions.iter().find(|ext| &ext.id == id) {
            check_ext(ext);
        }
    }
    for ext in all_extensions {
        if !ext.enabled {
            continue;
        }
        let matches_scope = ext.scope.eq_ignore_ascii_case("ALL")
            || ext
                .scope
                .strip_prefix("GROUP:")
                .is_some_and(|g| !target_group.is_empty() && g == target_group)
            || (!profile.platform.is_empty()
                && !ext.scope.eq_ignore_ascii_case("MANUAL")
                && ext.scope.eq_ignore_ascii_case(&profile.platform));
        if matches_scope {
            check_ext(ext);
        }
    }
    (ids, warnings)
}

#[tauri::command]
pub(crate) async fn team_share_profiles(
    ctx: tauri::State<'_, AppContext>,
    profile_ids: Vec<String>,
    group: Option<String>,
) -> Result<TeamShareResult, String> {
    team_share_profiles_in(&ctx, profile_ids, group).await
}

pub(crate) async fn team_share_profiles_in(
    ctx: &AppContext,
    profile_ids: Vec<String>,
    group: Option<String>,
) -> Result<TeamShareResult, String> {
    let mut cfg = ensure_can_register_profile_async(ctx, "仅 Owner 或 Admin 可以共享环境到团队").await?;
    if profile_ids.is_empty() {
        return Err("请至少选择一个要共享的环境".into());
    }
    let group_override = group
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty());
    if let Some(ref g) = group_override {
        if g == "*" || g.len() > 128 || g.chars().any(char::is_control) {
            return Err("目标分组名称无效（不能为 * 或包含控制字符）".into());
        }
    }

    ensure_vault_key_for_admin(ctx, &mut cfg)?;
    crate::reap_and_finalize_sessions(ctx).await;
    let running = crate::launcher::list_running_sessions(&ctx.sessions).await;

    let client = http_for_cfg(&cfg, 120)?;
    let mut catalog = resources::list_resources(&client, &cfg).await?;
    let mut published_deps: HashSet<(resources::ResourceKind, String)> = HashSet::new();
    let mut profiles_shared = 0usize;
    let mut proxies_shared = 0usize;
    let mut extensions_shared = 0usize;
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for profile_id in profile_ids {
        let prepared = ctx.change(|state| {
            let Some(pos) = state.profiles.iter().position(|p| p.id == profile_id) else {
                return Err(format!("找不到环境: {profile_id}"));
            };
            let existing = state.profiles[pos].clone();
            let profile_name = existing.name.clone();
            let target_group = group_override
                .clone()
                .or_else(|| {
                    let g = existing.group.trim();
                    if g.is_empty() || g == "*" {
                        None
                    } else {
                        Some(g.to_string())
                    }
                })
                .unwrap_or_else(|| "default".to_string());
            let (ext_ids_out, ext_warnings) =
                collect_applicable_extension_ids(&existing, &target_group, &state.extensions);
            let proxy_id_out = existing.proxy_id.clone();

            let profile = &mut state.profiles[pos];
            profile.group = target_group.clone();
            profile.extension_ids = ext_ids_out.clone();
            if !state.groups.iter().any(|g| g == &target_group) {
                state.groups.push(target_group.clone());
                state.groups.sort();
            }
            resources::clear_profile_template_revision(state, &cfg.server_url, &profile_id);
            Ok((profile_name, target_group, proxy_id_out, ext_ids_out, ext_warnings))
        });

        let (profile_name, target_group, proxy_id_opt, ext_ids, ext_warnings) = match prepared {
            Ok(v) => v,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        skipped.extend(ext_warnings);

        let mut dep_failed = false;
        if let Some(ref proxy_id) = proxy_id_opt {
            let scoped_id = resources::scoped_resource_id(
                proxy_id,
                &target_group,
                &catalog,
                resources::ResourceKind::Proxy,
            );
            if !published_deps.contains(&(resources::ResourceKind::Proxy, scoped_id.clone())) {
                match resources::publish_scoped_resource(
                    ctx,
                    &cfg,
                    &client,
                    resources::ResourceKind::Proxy,
                    &scoped_id,
                    &target_group,
                )
                .await
                {
                    Ok(meta) => {
                        proxies_shared += 1;
                        published_deps
                            .insert((resources::ResourceKind::Proxy, scoped_id.clone()));
                        if let Some(slot) = catalog.iter_mut().find(|m| {
                            m.kind == meta.kind && m.resource_id == meta.resource_id
                        }) {
                            *slot = meta;
                        } else {
                            catalog.push(meta);
                        }
                    }
                    Err(err) => {
                        errors.push(format!("环境「{profile_name}」依赖代理发布失败：{err}"));
                        dep_failed = true;
                    }
                }
            }
        }

        if dep_failed {
            continue;
        }

        for ext_id in &ext_ids {
            let scoped_id = resources::scoped_resource_id(
                ext_id,
                &target_group,
                &catalog,
                resources::ResourceKind::Extension,
            );
            if !published_deps.contains(&(resources::ResourceKind::Extension, scoped_id.clone())) {
                match resources::publish_scoped_resource(
                    ctx,
                    &cfg,
                    &client,
                    resources::ResourceKind::Extension,
                    &scoped_id,
                    &target_group,
                )
                .await
                {
                    Ok(meta) => {
                        extensions_shared += 1;
                        published_deps
                            .insert((resources::ResourceKind::Extension, scoped_id.clone()));
                        if let Some(slot) = catalog.iter_mut().find(|m| {
                            m.kind == meta.kind && m.resource_id == meta.resource_id
                        }) {
                            *slot = meta;
                        } else {
                            catalog.push(meta);
                        }
                    }
                    Err(err) => {
                        let mut msg = format!("环境「{profile_name}」依赖扩展发布失败：{err}");
                        if TeamRequestError::text_is_payload_too_large(&err) {
                            msg.push_str("（检测到服务端 Nginx/反代限制上传大小 HTTP 413，请在 Nginx 配置中添加 client_max_body_size 128m;，已继续共享环境与代理）");
                        }
                        errors.push(msg);
                    }
                }
            }
        }

        if let Some(running_sess) = running.iter().find(|s| s.profile_id == profile_id) {
            let key = match decode_key(&cfg.vault_key_base64) {
                Ok(key) => key,
                Err(err) => {
                    errors.push(format!("环境「{profile_name}」共享失败：{err}"));
                    continue;
                }
            };
            let mut live_profile = match ctx.read(|state| {
                state
                    .profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .cloned()
                    .ok_or_else(|| format!("找不到环境: {profile_id}"))
            }) {
                Ok(p) => p,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            if running_sess.mode.eq_ignore_ascii_case("agent") {
                if let Some(port) = running_sess.cdp_port {
                    if let Ok(cookies_json) = crate::cdp::export_cookies(port).await {
                        if !cookies_json.trim().is_empty()
                            && crate::cdp::count_exported_cookies(&cookies_json) > 0
                        {
                            live_profile.cookies = cookies_json;
                        }
                    }
                }
            }
            if let Ok(server_profiles) = fetch_profiles(&client, &cfg).await {
                let _ = with_current_team_session(ctx, &cfg, || {
                    ctx.team.set_sync(server_profiles, ctx.team.snapshot().locks)
                });
            }
            let known = ctx
                .team
                .snapshot()
                .profiles
                .into_iter()
                .find(|meta| meta.profile_id == profile_id);
            match register_profile_metadata(
                ctx,
                &client,
                &cfg,
                &key,
                &live_profile,
                known.as_ref(),
            )
            .await
            {
                Ok(_) => {
                    profiles_shared += 1;
                    skipped.push(format!(
                        "环境「{profile_name}」正在运行，已即时共享环境配置与 Cookie；完整磁盘历史快照将在关闭浏览器后自动上传"
                    ));
                }
                Err(err) => errors.push(format!("环境「{profile_name}」共享失败：{err}")),
            }
        } else {
            match push_profile_snapshot_outcome(ctx, &cfg, &profile_id).await {
                Ok(PushSnapshotOutcome::Full(msg)) => {
                    profiles_shared += 1;
                    if msg.contains("尚未启动") {
                        skipped.push(format!(
                            "环境「{profile_name}」已共享完整配置（尚无本地会话目录，启动并关闭一次后自动上传 Cookie/历史快照）"
                        ));
                    }
                }
                Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning }) => {
                    profiles_shared += 1;
                    errors.push(warning);
                }
                Err(err) => errors.push(format!("环境「{profile_name}」共享失败：{err}")),
            }
        }
    }

    if let Ok((profiles, locks)) =
        tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg))
            .pipe_or_split()
    {
        let _ = with_current_team_session(ctx, &cfg, || ctx.team.set_sync(profiles, locks));
    }
    let latest_cfg = config(ctx)?;
    Ok(TeamShareResult {
        profiles_shared,
        proxies_shared,
        extensions_shared,
        skipped,
        errors,
        status: build_status(ctx, &latest_cfg),
    })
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

#[tauri::command]
pub(crate) async fn team_unshare_resource(
    ctx: tauri::State<'_, AppContext>,
    kind: String,
    resource_id: String,
) -> Result<(), String> {
    let cfg = ensure_admin_role_async(&ctx, "仅 Owner 或 Admin 可以取消团队共享").await?;
    let kind_trimmed = kind.trim();
    let id_trimmed = resource_id.trim();
    if id_trimmed.is_empty() {
        return Err("资源 ID 不能为空".into());
    }
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    if kind_trimmed == "stateful_profile" {
        let resp = client
            .delete(format!(
                "{}/api/v1/sync/profiles/{id_trimmed}",
                base_url(&cfg.server_url)
            ))
            .header("authorization", auth_header(&cfg))
            .send()
            .await
            .map_err(|error| format!("取消共享环境失败：{error}"))?;
        ensure_ok(resp).await?;
        ctx.team.forget_lease(id_trimmed);
        if let Ok((profiles, locks)) =
            tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg)).pipe_or_split()
        {
            let _ = with_current_team_session(&ctx, &cfg, || ctx.team.set_sync(profiles, locks));
        }
        ctx.team.push_event(format!("已取消共享团队环境 {id_trimmed}"));
        Ok(())
    } else if matches!(kind_trimmed, "profile" | "proxy" | "extension") {
        let resp = client
            .delete(format!(
                "{}/api/v1/sync/resources/{kind_trimmed}/{id_trimmed}",
                base_url(&cfg.server_url)
            ))
            .header("authorization", auth_header(&cfg))
            .send()
            .await
            .map_err(|error| format!("取消共享团队资源失败：{error}"))?;
        ensure_ok(resp).await?;
        let _ = ctx.change(|state| {
            resources::remove_resource_revision(state, &cfg.server_url, kind_trimmed, id_trimmed);
            Ok(())
        });
        ctx.team
            .push_event(format!("已从团队目录取消共享 {kind_trimmed} {id_trimmed}"));
        Ok(())
    } else {
        Err(format!("不支持的团队资源类型：{kind_trimmed}"))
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

#[tauri::command]
pub(crate) async fn team_sync_all(
    ctx: tauri::State<'_, AppContext>,
) -> Result<TeamSyncAllResult, String> {
    team_sync_all_in(&ctx).await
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
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "xiya-team-sync-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn test_key() -> [u8; 32] {
        let mut key = [0u8; 32];
        for (index, byte) in key.iter_mut().enumerate() {
            *byte = index as u8;
        }
        key
    }

    fn raw_tar_gz(name: &[u8], data: &[u8]) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        {
            let old = header.as_old_mut();
            let len = name.len().min(old.name.len());
            old.name[..len].copy_from_slice(&name[..len]);
        }
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_cksum();
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        builder.append(&header, data).expect("append raw entry");
        builder.into_inner().expect("builder inner").finish().expect("finish gzip")
    }

    #[test]
    fn vault_key_is_32_bytes_base64() {
        let key = generate_vault_key();
        let decoded = base64::engine::general_purpose::STANDARD.decode(key).expect("base64");
        assert_eq!(decoded.len(), 32);
        assert!(decode_key(&generate_vault_key()).is_ok());
        assert!(decode_key("not-base64!!").is_err());
        assert!(decode_key("AAAA").is_err());
    }

    #[test]
    fn crypto_roundtrip_and_envelope_serialization() {
        let key = test_key();
        let aad = snapshot_aad("profile-1", 1);
        let envelope = encrypt_payload(&key, &aad, "会话快照".as_bytes()).expect("encrypt");
        let json = serde_json::to_string(&envelope).expect("serialize envelope");
        let parsed: Envelope = serde_json::from_str(&json).expect("parse envelope");
        let plain = decrypt_payload(&key, &aad, &parsed).expect("decrypt");
        assert_eq!(String::from_utf8(plain).unwrap(), "会话快照");
        assert_eq!(parsed.aad, aad);
    }

    #[test]
    fn crypto_rejects_tampered_ciphertext() {
        let key = test_key();
        let aad = snapshot_aad("profile-1", 1);
        let mut envelope = encrypt_payload(&key, &aad, b"payload").expect("encrypt");
        let mut bytes = base64::engine::general_purpose::STANDARD
            .decode(&envelope.ciphertext)
            .expect("decode");
        bytes[0] ^= 0xFF;
        envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(bytes);
        assert!(decrypt_payload(&key, &aad, &envelope).is_err());
    }

    #[test]
    fn crypto_rejects_wrong_aad_and_wrong_key() {
        let key = test_key();
        let envelope = encrypt_payload(&key, &snapshot_aad("profile-1", 1), b"payload").expect("encrypt");
        assert!(decrypt_payload(&key, &snapshot_aad("profile-1", 2), &envelope).is_err());
        assert!(decrypt_payload(&key, &snapshot_aad("profile-2", 1), &envelope).is_err());
        let mut other = test_key();
        other[0] ^= 0xFF;
        assert!(decrypt_payload(&other, &snapshot_aad("profile-1", 1), &envelope).is_err());
    }

    #[test]
    fn whitelist_accepts_only_session_paths() {
        assert!(allowed_session_path("Default/Cookies"));
        assert!(allowed_session_path("Default/Network/Cookies"));
        assert!(allowed_session_path("Default/Local Storage/leveldb/000001.ldb"));
        assert!(!allowed_session_path("Default/Cache/data_0"));
        assert!(!allowed_session_path("Default/Code Cache/js/abc"));
        assert!(!allowed_session_path("Default/Network/Cookies/../../evil"));
    }

    #[test]
    fn pack_session_excludes_cache_and_lock_files() {
        let source = temp_dir("pack-src");
        fs::create_dir_all(source.join("Default/Local Storage/leveldb")).unwrap();
        fs::create_dir_all(source.join("Default/Cache")).unwrap();
        fs::create_dir_all(source.join("Default/Code Cache")).unwrap();
        fs::create_dir_all(source.join("Default/Network")).unwrap();
        fs::write(source.join("Default/Cookies"), b"cookie-db").unwrap();
        fs::write(source.join("Default/Network/Cookies"), b"network-cookie-db").unwrap();
        fs::write(source.join("Default/Local Storage/leveldb/000001.ldb"), b"ldb").unwrap();
        fs::write(source.join("Default/Local Storage/leveldb/LOCK"), b"lock").unwrap();
        fs::write(source.join("Default/Cache/data_0"), b"cache").unwrap();
        fs::write(source.join("Default/Code Cache/js.bin"), b"code-cache").unwrap();

        let (bytes, files) = pack_session(&source).expect("pack");
        assert!(files.iter().any(|file| file == "Default/Cookies"));
        assert!(files.iter().any(|file| file == "Default/Local Storage/leveldb/000001.ldb"));
        assert!(!files.iter().any(|file| file.contains("Cache")));
        assert!(!files.iter().any(|file| file.contains("LOCK")));

        let target = temp_dir("pack-dst");
        let written = unpack_session(&target, &bytes).expect("unpack");
        assert!(target.join("Default/Cookies").is_file());
        assert!(target.join("Default/Local Storage/leveldb/000001.ldb").is_file());
        assert!(!target.join("Default/Cache/data_0").exists());
        assert_eq!(written.len(), files.len());
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn unpack_rejects_parent_traversal() {
        let target = temp_dir("traversal");
        let archive = raw_tar_gz(b"../evil.txt", b"evil");
        let error = unpack_session(&target, &archive).expect_err("must reject traversal");
        assert!(error.contains("非法路径") || error.contains("白名单"), "unexpected error: {error}");
        assert!(!target.parent().unwrap().join("evil.txt").exists());
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn unpack_rejects_absolute_path() {
        let target = temp_dir("absolute");
        for name in [b"/etc/evil.txt".as_slice(), b"C:/evil.txt".as_slice()] {
            let archive = raw_tar_gz(name, b"evil");
            assert!(unpack_session(&target, &archive).is_err(), "must reject {name:?}");
        }
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn unpack_rejects_entries_outside_whitelist() {
        let target = temp_dir("outside");
        let archive = raw_tar_gz(b"Default/Cache/data_0", b"cache");
        let error = unpack_session(&target, &archive).expect_err("must reject cache path");
        assert!(error.contains("白名单"), "unexpected error: {error}");
        assert!(!target.join("Default/Cache/data_0").exists());
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn server_url_normalization() {
        assert_eq!(normalize_server_url("127.0.0.1:18900").unwrap(), "http://127.0.0.1:18900");
        assert_eq!(normalize_server_url("http://team.local:18900/").unwrap(), "http://team.local:18900");
        assert_eq!(normalize_server_url(" HTTPS://Team.Example.com/team/ ").unwrap(), "https://team.example.com/team");
        assert_eq!(normalize_server_url("[::1]:18900").unwrap(), "http://[::1]:18900");
        for invalid in ["  ", "https://", "ftp://team.example.com", "http://team server:18900", "http://user:pass@team.example.com", "https://team.example.com/team?q=1", "https://team.example.com/#fragment"] {
            assert!(normalize_server_url(invalid).is_err(), "accepted {invalid}");
        }
    }

    #[test]
    fn server_list_wrappers_deserialize() {
        let profiles: ProfilesResponse = serde_json::from_str(
            r#"{"profiles":[{"profileId":"p1","group":"g","revision":1,"snapshotRevision":0,"snapshotSize":0,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"u1"}]}"#,
        )
        .unwrap();
        assert_eq!(profiles.profiles.len(), 1);
        assert_eq!(profiles.profiles[0].profile_id, "p1");

        let locks: LocksResponse = serde_json::from_str(r#"{"locks":[]}"#).unwrap();
        assert!(locks.locks.is_empty());

        let members: MembersResponse = serde_json::from_str(
            r#"{"members":[{"id":"u1","username":"alice","role":"owner","allowedGroups":["*"],"disabled":false,"createdAt":"2026-01-01T00:00:00Z"}]}"#,
        )
        .unwrap();
        assert_eq!(members.members[0].username, "alice");
        assert_eq!(members.members[0].allowed_groups, vec!["*".to_string()]);

        let logs: AuditLogsResponse = serde_json::from_str(
            r#"{"logs":[{"id":1,"action":"login","actorId":"u1","actorUsername":"alice","targetId":null,"detail":"","createdAt":"2026-01-01T00:00:00Z"},{"id":2,"action":"lock_force_released","actorId":null,"actorUsername":null,"targetId":null,"detail":null,"createdAt":"2026-01-01T00:00:01Z"}]}"#,
        )
        .unwrap();
        assert_eq!(logs.logs.len(), 2);
        let first = AuditLog::from(logs.logs[0].clone());
        assert_eq!(first.action, "login");
        assert_eq!(first.actor_username, "alice");
        assert_eq!(first.target_id, "");
        let second = AuditLog::from(logs.logs[1].clone());
        assert_eq!(second.actor_id, "");
        assert_eq!(second.detail, "");
    }

    fn test_profile(id: &str) -> Profile {
        Profile {
            id: id.to_string(),
            uuid: format!("uuid-{id}"),
            name: format!("环境 {id}"),
            group: "team-a".to_string(),
            platform: "Windows".to_string(),
            window_color: "#6366f1".to_string(),
            tags: vec!["tk".to_string(), "us".to_string()],
            note: "海外账号备注".to_string(),
            account_username: "user@example.com".to_string(),
            account_password: "secret".to_string(),
            cookies: "c1=v1".to_string(),
            seed: 123456,
            os: "windows".to_string(),
            os_version: "11".to_string(),
            brand: "Chrome".to_string(),
            brand_version: "148.0.7778.215".to_string(),
            user_agent: "Mozilla/5.0".to_string(),
            cpu_cores: 8,
            device_memory: 16,
            lang: "en-US".to_string(),
            accept_lang: "en-US,en".to_string(),
            timezone: "America/New_York".to_string(),
            auto_timezone_by_ip: false,
            auto_lang_by_ip: false,
            geolocation_mode: "prompt".to_string(),
            screen_width: 1920,
            screen_height: 1080,
            hardware_acceleration: true,
            proxy_id: Some("proxy-1".to_string()),
            extension_ids: vec![],
            start_url: "https://www.wikipedia.org".to_string(),
            default_mode: "agent".to_string(),
            clear_on_close: false,
            disable_canvas_spoof: false,
            disable_webgl_spoof: false,
            disable_audio_spoof: false,
            disable_client_rects_spoof: false,
            disable_font_spoof: false,
            webgpu_policy: "disabled".to_string(),
            device_scale_factor: 1.0,
            webrtc_policy: "public".to_string(),
            do_not_track: "1".to_string(),
            port_scan_protection: true,
            disk_encrypted: false,
            totp_secret: Some("JBSWY3DPEHPK3PXP".to_string()),
            custom_args: "--lang=en-US".to_string(),
            spoof_focus_visibility: true,
            guardrails: crate::models::ProfileGuardrails::default(),
            action_ledger: crate::models::ProfileActionLedger::default(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![],
        }
    }

    #[test]
    fn full_profile_metadata_roundtrip() {
        let key = test_key();
        let profile = test_profile("p-full");
        let body = profile_metadata_envelope(&key, &profile, 3).expect("encrypt metadata");
        let envelope: Envelope = serde_json::from_str(&body).expect("parse envelope");
        let plain = decrypt_payload(&key, &metadata_aad("p-full", 3), &envelope).expect("decrypt");
        let decoded: Profile = serde_json::from_slice(&plain).expect("parse profile");
        assert_eq!(decoded.id, "p-full");
        assert_eq!(decoded.start_url, "https://www.wikipedia.org");
        assert_eq!(decoded.timezone, "America/New_York");
        assert_eq!(decoded.default_mode, "agent");
        assert_eq!(decoded.seed, 123456);
        assert_eq!(decoded.tags, vec!["tk".to_string(), "us".to_string()]);
        assert_eq!(decoded.cookies, "c1=v1");
        assert_eq!(decoded.totp_secret.as_deref(), Some("JBSWY3DPEHPK3PXP"));
        assert!(
            decrypt_payload(&key, &metadata_aad("p-full", 4), &envelope).is_err(),
            "revision 不一致时必须解密失败"
        );
    }

    #[test]
    fn merge_remote_profile_updates_local_state_and_groups() {
        let mut profiles: Vec<Profile> = Vec::new();
        let mut groups: Vec<String> = vec!["default".to_string()];
        merge_profile_into(&mut profiles, &mut groups, test_profile("p1"));
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].id, "p1");
        assert!(groups.iter().any(|group| group == "team-a"));
        assert!(groups.iter().any(|group| group == "default"));

        let mut updated = test_profile("p1");
        updated.name = "改名后的环境".to_string();
        merge_profile_into(&mut profiles, &mut groups, updated);
        assert_eq!(profiles.len(), 1, "同 id 应覆盖而不是重复新增");
        assert_eq!(profiles[0].name, "改名后的环境");

        let mut second = test_profile("p2");
        second.group = "team-b".to_string();
        merge_profile_into(&mut profiles, &mut groups, second);
        assert_eq!(profiles.len(), 2);
        assert_eq!(groups.iter().filter(|group| *group == "team-a").count(), 1);
        assert!(groups.iter().any(|group| group == "team-b"));
    }

    #[test]
    fn pull_payload_meets_local_merge_path() {
        // 模拟 `GET /api/v1/sync/profiles` 的真实响应：元数据字段是桌面端上传的密文信封。
        let key = test_key();
        let mut remote = test_profile("remote-1");
        remote.name = "云端环境".to_string();
        remote.group = "team-cloud".to_string();
        let body = profile_metadata_envelope(&key, &remote, 5).expect("encrypt metadata");
        let payload = format!(
            r#"{{"profiles":[{{"profileId":"remote-1","group":"team-cloud","revision":5,"encryptedMetadata":{},"snapshotRevision":2,"snapshotSize":1024,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"owner1"}}]}}"#,
            serde_json::to_string(&body).unwrap()
        );
        let response: ProfilesResponse = serde_json::from_str(&payload).expect("parse pull payload");
        assert_eq!(response.profiles.len(), 1);
        let meta = &response.profiles[0];
        let envelope: Envelope =
            serde_json::from_str(&meta.encrypted_metadata).expect("parse envelope");
        let plain = decrypt_payload(&key, &metadata_aad(&meta.profile_id, meta.revision), &envelope)
            .expect("decrypt");
        let mut profile: Profile = serde_json::from_slice(&plain).expect("parse profile");
        profile.id = meta.profile_id.clone();

        let mut state = crate::models::PersistedState {
            groups: vec!["default".to_string()],
            profiles: Vec::new(),
            proxies: Vec::new(),
            extensions: Vec::new(),
            settings: crate::models::AppSettings::default(),
            local_api: Default::default(),
            team: TeamConfig::default(),
            team_resource_revisions: vec![],
            team_devices: vec![],
            remote_console: Default::default(),
            webhook: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
        };
        merge_profile_into(&mut state.profiles, &mut state.groups, profile);
        assert_eq!(state.profiles.len(), 1);
        assert_eq!(state.profiles[0].id, "remote-1");
        assert_eq!(state.profiles[0].name, "云端环境");
        assert!(state.groups.iter().any(|group| group == "team-cloud"));
    }

    #[test]
    fn role_permissions_match_team_rules() {
        assert!(can_register_profile("owner"));
        assert!(can_register_profile("admin"));
        assert!(!can_register_profile("operator"));
        assert!(!can_register_profile("viewer"));

        assert!(cookie_export_denied("operator"));
        assert!(cookie_export_denied("viewer"));
        assert!(!cookie_export_denied("admin"));
        assert!(!cookie_export_denied("owner"));

        assert!(proxy_manage_denied("operator"));
        assert!(proxy_manage_denied("viewer"));
        assert!(!proxy_manage_denied("admin"));
        assert!(!proxy_manage_denied("owner"));
    }

    #[test]
    fn local_and_tailscale_targets_bypass_system_proxy() {
        for url in [
            "http://localhost:18900",
            "http://LOCALHOST.:18900",
            "http://127.0.0.1:18900/health",
            "http://192.168.1.104:18900",
            "http://10.0.0.5:18900",
            "http://172.16.3.4:18900",
            "http://169.254.10.20:18900",
            "http://100.64.0.7:18900",
            "http://100.127.255.254:18900",
            "http://[::1]:18900",
            "http://[::ffff:192.168.1.10]:18900",
            "http://[fd7a:115c:a1e0::1]:18900",
            "http://[fe80::1]:18900",
        ] {
            assert!(should_bypass_proxy(url), "expected direct connection for {url}");
        }
    }

    #[test]
    fn public_domains_keep_system_proxy_and_env_can_override() {
        for url in [
            "https://team.example.com",
            "http://203.0.113.9:18900",
            "http://100.63.255.255:18900",
            "http://100.128.0.1:18900",
            "http://172.32.0.1:18900",
            "http://localhost.example.com:18900",
            "http://127.0.0.1:not-a-port",
        ] {
            assert!(!should_bypass_proxy(url), "expected proxied connection for {url}");
        }

        assert!(!bypasses_proxy_with("http://127.0.0.1:18900", Some("1")));
        assert!(!bypasses_proxy_with("http://127.0.0.1:18900", Some(" TRUE ")));
        assert!(bypasses_proxy_with("https://team.example.com", Some("0")));
        assert!(bypasses_proxy_with("https://team.example.com", Some("no")));
        // 无法识别的取值不强行覆盖，回退到按目标地址自动判断（公网域名走系统代理）。
        assert!(!bypasses_proxy_with("https://team.example.com", Some("unknown")));
        assert!(bypasses_proxy_with("http://192.168.1.10:18900", Some("unknown")));
        assert!(!bypasses_proxy_with("https://team.example.com", None));
    }

    #[test]
    fn logout_reset_clears_runtime_caches() {
        let runtime = TeamRuntime::default();
        {
            let mut inner = runtime.inner.lock().unwrap();
            inner.health = Some(Health { version: "0.1.0".to_string(), bootstrapped: true });
            inner.locks.push(Lease::default());
            inner.profiles.push(ProfileMeta::default());
            inner.last_error = Some("旧错误".to_string());
            inner.leases.insert("p1".to_string(), "old-lease".to_string());
        }
        runtime.reset();
        let snapshot = runtime.snapshot();
        assert!(snapshot.health.is_none());
        assert!(snapshot.locks.is_empty());
        assert!(snapshot.profiles.is_empty());
        assert!(snapshot.last_error.is_none());
        assert!(runtime.lease_for("p1").is_none());
    }

    #[test]
    fn whitelist_includes_history_bookmarks_and_extension_settings() {
        for allowed in [
            "Default/History",
            "Default/History-journal",
            "Default/History-wal",
            "Default/Bookmarks",
            "Default/Bookmarks.bak",
            "Default/Visited Links",
            "Default/Web Data",
            "Default/Web Data-journal",
            "Default/Network/Cookies",
            "Default/Network/Cookies-wal",
            "Default/Extension State/000003.log",
            "Default/Local Extension Settings/ext1/000001.ldb",
            "Default/Sync Extension Settings/ext1/000001.ldb",
        ] {
            assert!(allowed_session_path(allowed), "expected allowed: {allowed}");
        }
        assert!(!allowed_session_path("Default/Cache/data_0"));
        assert!(!allowed_session_path("Default/Code Cache/js/1"));
    }

    #[test]
    fn invite_code_parses_from_wechat_message_text() {
        let key = generate_vault_key();
        let code = encode_invite_code(&InvitePayload {
            server_url: "http://100.64.0.12:18900".to_string(),
            username: "op1".to_string(),
            password: "pw-secret-123".to_string(),
            vault_key: key.clone(),
        })
        .expect("encode invite");

        let wechat_msg = format!(
            "【Xiya Browser 团队接入邀请】\n服务器：http://100.64.0.12:18900\n账号：op1\n接入码：{code}  \n请粘贴到客户端！"
        );
        let parsed = parse_invite_code(&wechat_msg).expect("parse invite from wechat text");
        assert_eq!(parsed.server_url, "http://100.64.0.12:18900");
        assert_eq!(parsed.username, "op1");
        assert_eq!(parsed.password, "pw-secret-123");
        assert_eq!(parsed.vault_key, key);

        assert!(parse_invite_code("没有接入码的普通消息").is_err());
        assert!(parse_invite_code("xiya-team://v1/!!!").is_err());
    }

    #[test]
    fn header_percent_encoding_preserves_utf8_device_names() {
        assert_eq!(
            percent_encode_header("张三的电脑"),
            "%E5%BC%A0%E4%B8%89%E7%9A%84%E7%94%B5%E8%84%91"
        );
        assert_eq!(percent_encode_header("Office-PC_01"), "Office-PC_01");
    }

    fn make_test_ctx(tag: &str, mut state: crate::models::PersistedState) -> (PathBuf, AppContext) {
        let dir = temp_dir(tag);
        if state.groups.is_empty() {
            state.groups = vec!["default".to_string()];
        }
        let ctx = AppContext {
            data_dir: dir.clone(),
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: Default::default(),
            profile_lifecycle: Default::default(),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        };
        (dir, ctx)
    }

    async fn spawn_mock_http(
        handler: impl Fn(String, String) -> (u16, String) + Send + Sync + 'static,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("mock addr");
        let handler = Arc::new(handler);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    while let Ok(n) = stream.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            break;
                        }
                    }
                    let Some(hend) = header_end else {
                        return;
                    };
                    let head = String::from_utf8_lossy(&buf[..hend]);
                    let mut lines = head.lines();
                    let first = lines.next().unwrap_or("");
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let content_length: usize = lines
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                v.trim().parse::<usize>().ok()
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
                    let (status, body) = handler(method, path);
                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        413 => "Payload Too Large",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn refresh_self_updates_promoted_role_and_clears_disabled_or_401() {
        let mode = Arc::new(Mutex::new("promote"));
        let mode_srv = mode.clone();
        let (origin, srv) = spawn_mock_http(move |_method, path| {
            if path.starts_with("/api/v1/auth/me") {
                let current = *mode_srv.lock().unwrap();
                match current {
                    "promote" => (
                        200,
                        r#"{"id":"u1","username":"op1","role":"admin","allowedGroups":["*"],"disabled":false,"createdAt":"2026-01-01T00:00:00Z"}"#.to_string(),
                    ),
                    "disabled" => (
                        200,
                        r#"{"id":"u1","username":"op1","role":"admin","allowedGroups":["*"],"disabled":true,"createdAt":"2026-01-01T00:00:00Z"}"#.to_string(),
                    ),
                    _ => (
                        401,
                        r#"{"error":{"code":"unauthorized","message":"token expired"}}"#.to_string(),
                    ),
                }
            } else {
                (404, "{}".to_string())
            }
        })
        .await;

        let state = crate::models::PersistedState {
            team: TeamConfig {
                enabled: true,
                server_url: origin.clone(),
                username: "op1".to_string(),
                user_id: "u1".to_string(),
                role: "operator".to_string(),
                allowed_groups: vec!["g1".to_string()],
                session_token: "tok-1".to_string(),
                vault_key_base64: generate_vault_key(),
                vault_key_server_url: origin.clone(),
                device_name: "pc-1".to_string(),
            },
            ..Default::default()
        };
        let (dir, ctx) = make_test_ctx("refresh-role", state);

        // Operator was promoted to admin on server: async guards revalidate immediately.
        ensure_proxy_manage_allowed_async(&ctx)
            .await
            .expect("promoted operator should manage proxy immediately");
        ensure_cookie_export_allowed_async(&ctx)
            .await
            .expect("promoted operator should export cookies immediately");
        let cfg = config(&ctx).unwrap();
        assert_eq!(cfg.role, "admin");
        assert_eq!(cfg.allowed_groups, vec!["*".to_string()]);
        assert!(ctx
            .team
            .snapshot()
            .events
            .iter()
            .any(|e| e.contains("团队权限已同步更新：admin")));

        // Disabled user clears session cleanly.
        *mode.lock().unwrap() = "disabled";
        let cfg = refresh_self_from_server(&ctx).await.unwrap();
        assert!(!cfg.enabled);
        assert!(cfg.session_token.is_empty());
        assert!(ctx
            .team
            .snapshot()
            .events
            .iter()
            .any(|e| e.contains("当前成员账号已被停用")));

        // Re-enable locally and simulate 401 unauthorized.
        ctx.change(|s| {
            s.team.enabled = true;
            s.team.session_token = "tok-2".to_string();
            s.team.role = "admin".to_string();
            Ok(())
        })
        .unwrap();
        *mode.lock().unwrap() = "401";
        let cfg = refresh_self_from_server(&ctx).await.unwrap();
        assert!(!cfg.enabled);
        assert!(cfg.session_token.is_empty());

        srv.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn collect_applicable_extension_ids_skips_missing_manifest() {
        let dir = temp_dir("ext-manifest");
        let valid_dir = dir.join("valid-ext");
        fs::create_dir_all(&valid_dir).unwrap();
        fs::write(valid_dir.join("manifest.json"), b"{}").unwrap();
        let missing_dir = dir.join("missing-ext");

        let profile = test_profile("p-ext");
        let extensions = vec![
            crate::models::ExtensionItem {
                id: "ext-ok".to_string(),
                name: "ValidExt".to_string(),
                version: "1.0".to_string(),
                description: String::new(),
                path: valid_dir.to_string_lossy().into_owned(),
                scope: "ALL".to_string(),
                enabled: true,
            },
            crate::models::ExtensionItem {
                id: "ext-missing".to_string(),
                name: "MissingExt".to_string(),
                version: "1.0".to_string(),
                description: String::new(),
                path: missing_dir.to_string_lossy().into_owned(),
                scope: "ALL".to_string(),
                enabled: true,
            },
        ];

        let (ids, warnings) = collect_applicable_extension_ids(&profile, "default", &extensions);
        assert_eq!(ids, vec!["ext-ok".to_string()]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("MissingExt"));
        let _ = fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn team_share_profiles_continues_on_extension_and_snapshot_413_and_releases_lock() {
        let lock_released = Arc::new(Mutex::new(false));
        let lock_released_srv = lock_released.clone();
        let (origin, srv) = spawn_mock_http(move |method, path| {
            if method == "GET" && path == "/api/v1/sync/resources" {
                (200, r#"{"resources":[]}"#.to_string())
            } else if method == "PUT" && path.starts_with("/api/v1/sync/resources/extension/") {
                (413, "413 Request Entity Too Large".to_string())
            } else if method == "GET" && path == "/api/v1/sync/profiles" {
                (200, r#"{"profiles":[]}"#.to_string())
            } else if method == "PUT" && path == "/api/v1/sync/profiles/p-413" {
                (200, r#"{"ok":true}"#.to_string())
            } else if method == "POST" && path == "/api/v1/profiles/p-413/lock" {
                (
                    200,
                    r#"{"leaseId":"lease-413","profileId":"p-413","holderUserId":"u1","holderUsername":"owner","deviceName":"pc-1","acquiredAt":"2026-01-01T00:00:00Z","expiresAt":"2026-01-01T00:05:00Z"}"#.to_string(),
                )
            } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-413/snapshot") {
                (413, "413 Request Entity Too Large".to_string())
            } else if method == "DELETE" && path == "/api/v1/profiles/p-413/lock" {
                *lock_released_srv.lock().unwrap() = true;
                (200, r#"{"ok":true}"#.to_string())
            } else if method == "GET" && path == "/api/v1/locks" {
                (200, r#"{"locks":[]}"#.to_string())
            } else {
                (200, "{}".to_string())
            }
        })
        .await;

        let mut profile = test_profile("p-413");
        profile.proxy_id = None;
        profile.group = String::new();
        let state = crate::models::PersistedState {
            profiles: vec![profile],
            team: TeamConfig {
                enabled: true,
                server_url: origin.clone(),
                username: "owner".to_string(),
                user_id: "u1".to_string(),
                role: "owner".to_string(),
                allowed_groups: vec!["*".to_string()],
                session_token: "tok-owner".to_string(),
                vault_key_base64: generate_vault_key(),
                vault_key_server_url: origin.clone(),
                device_name: "pc-1".to_string(),
            },
            ..Default::default()
        };
        let (dir, ctx) = make_test_ctx("share-413", state);
        let ext_dir = dir.join("ext-big");
        fs::create_dir_all(&ext_dir).unwrap();
        fs::write(
            ext_dir.join("manifest.json"),
            br#"{"manifest_version":3,"name":"BigExt","version":"1.0"}"#,
        )
        .unwrap();
        let session_default = dir.join("profiles/p-413/Default");
        fs::create_dir_all(&session_default).unwrap();
        fs::write(session_default.join("Cookies"), b"cookie-bytes").unwrap();

        ctx.change(|s| {
            s.extensions.push(crate::models::ExtensionItem {
                id: "ext-big".to_string(),
                name: "BigExt".to_string(),
                version: "1.0".to_string(),
                description: String::new(),
                path: ext_dir.to_string_lossy().into_owned(),
                scope: "ALL".to_string(),
                enabled: true,
            });
            Ok(())
        })
        .unwrap();

        let res = team_share_profiles_in(&ctx, vec!["p-413".to_string()], None)
            .await
            .expect("share should still complete with warnings");
        assert_eq!(res.profiles_shared, 1);
        assert!(res
            .errors
            .iter()
            .any(|e| e.contains("依赖扩展发布失败") && e.contains("client_max_body_size 128m;")));
        assert!(res
            .errors
            .iter()
            .any(|e| e.contains("会话快照上传失败") && e.contains("client_max_body_size 128m;")));
        assert!(*lock_released.lock().unwrap(), "lease must be released on snapshot failure");
        assert!(ctx.team.lease_for("p-413").is_none());

        srv.abort();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn merge_remote_metadata_reports_vault_key_diagnostics() {
        let key = test_key();
        let remote = test_profile("remote-diag");
        let meta = ProfileMeta {
            profile_id: "remote-diag".to_string(),
            group: "default".to_string(),
            revision: 1,
            encrypted_metadata: profile_metadata_envelope(&key, &remote, 1).unwrap(),
            snapshot_revision: 0,
            snapshot_size: 0,
            updated_at: String::new(),
            updated_by: "owner".to_string(),
            active_lock: None,
        };
        let (dir, ctx) = make_test_ctx("merge-diag", Default::default());
        let running = HashSet::new();

        let missing_key_cfg = TeamConfig {
            enabled: true,
            server_url: "http://127.0.0.1:18900".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: String::new(),
            ..Default::default()
        };
        let (count, diags) =
            merge_remote_metadata(&ctx, &missing_key_cfg, std::slice::from_ref(&meta), &running);
        assert_eq!(count, 0);
        assert_eq!(diags.len(), 1);
        assert!(diags[0].contains("Team Vault Key"));

        let wrong_key_cfg = TeamConfig {
            vault_key_base64: generate_vault_key(),
            ..missing_key_cfg
        };
        let (count, diags) = merge_remote_metadata(&ctx, &wrong_key_cfg, &[meta], &running);
        assert_eq!(count, 0);
        assert_eq!(diags.len(), 1);
        assert!(diags[0].contains("Vault Key 不一致"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unpack_restores_backup_when_the_archive_is_invalid() {
        let target = temp_dir("unpack-crash");
        let cookies = target.join("Default/Cookies");
        fs::create_dir_all(cookies.parent().unwrap()).unwrap();
        fs::write(&cookies, b"original-cookies").unwrap();
        let backup = target.join(format!(
            "{}/Default/Cookies",
            session_pack::UNPACK_BACKUP_DIR
        ));
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::rename(&cookies, &backup).unwrap();
        assert!(!cookies.exists());
        let error = unpack_session(&target, b"not-a-gzip").expect_err("invalid archive");
        assert!(
            cookies.is_file(),
            "interrupted unpack should restore cookies, err={error}"
        );
        assert_eq!(fs::read(&cookies).unwrap(), b"original-cookies");
        assert!(!target.join(session_pack::UNPACK_BACKUP_DIR).exists());
        assert!(!target.join(session_pack::UNPACK_STAGE_DIR).exists());
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn unpack_commit_leaves_no_stage_or_backup() {
        let source = temp_dir("unpack-clean-src");
        fs::create_dir_all(source.join("Default")).unwrap();
        fs::write(source.join("Default/Cookies"), b"fresh-cookies").unwrap();
        let (bytes, _) = pack_session(&source).unwrap();
        let target = temp_dir("unpack-clean-dst");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"stale-cookies").unwrap();
        unpack_session(&target, &bytes).unwrap();
        assert_eq!(fs::read(target.join("Default/Cookies")).unwrap(), b"fresh-cookies");
        assert!(!target.join(session_pack::UNPACK_BACKUP_DIR).exists());
        assert!(!target.join(session_pack::UNPACK_STAGE_DIR).exists());
        assert!(!target.join(session_pack::UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(source);
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn merge_preserves_runtime_fields_and_skips_dirty_local_edits() {
        let key = test_key();
        let mut remote = test_profile("prof-merge");
        remote.name = "云端名称".to_string();
        remote.runtime_min = 1;
        remote.sessions = 1;
        remote.recent_events = vec!["cloud".to_string()];
        let meta = ProfileMeta {
            profile_id: "prof-merge".to_string(),
            group: "team-a".to_string(),
            revision: 2,
            encrypted_metadata: profile_metadata_envelope(&key, &remote, 2).unwrap(),
            snapshot_revision: 3,
            snapshot_size: 0,
            updated_at: String::new(),
            updated_by: "owner".to_string(),
            active_lock: None,
        };
        let mut local = test_profile("prof-merge");
        local.name = "本地未共享".to_string();
        local.runtime_min = 40;
        local.sessions = 9;
        local.recent_events = vec!["local-event".to_string()];
        let (dir, ctx) = make_test_ctx(
            "merge-dirty",
            crate::models::PersistedState {
                profiles: vec![local],
                team: TeamConfig {
                    enabled: true,
                    server_url: "http://127.0.0.1:18900".to_string(),
                    session_token: "tok".to_string(),
                    vault_key_base64: base64::engine::general_purpose::STANDARD.encode(key),
                    ..TeamConfig::default()
                },
                ..Default::default()
            },
        );
        ctx.team.mark_metadata_dirty("prof-merge");
        let running = HashSet::new();
        let cfg = config(&ctx).unwrap();
        let (count, diags) = merge_remote_metadata(&ctx, &cfg, &[meta.clone()], &running);
        assert_eq!(count, 0);
        assert!(diags.iter().any(|item| item.contains("尚未共享")));
        let kept = ctx
            .read(|state| {
                Ok(state
                    .profiles
                    .iter()
                    .find(|profile| profile.id == "prof-merge")
                    .cloned()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(kept.name, "本地未共享");
        assert_eq!(kept.runtime_min, 40);

        ctx.team.clear_metadata_dirty("prof-merge");
        let (count, _) = merge_remote_metadata(&ctx, &cfg, &[meta], &running);
        assert_eq!(count, 1);
        let merged = ctx
            .read(|state| {
                Ok(state
                    .profiles
                    .iter()
                    .find(|profile| profile.id == "prof-merge")
                    .cloned()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(merged.name, "云端名称");
        assert_eq!(merged.runtime_min, 40);
        assert_eq!(merged.sessions, 9);
        assert_eq!(merged.recent_events, vec!["local-event".to_string()]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn heartbeat_failure_keeps_the_lease_classification() {
        assert_eq!(
            classify_heartbeat_http(204, ""),
            Ok(())
        );
        assert_eq!(
            classify_heartbeat_http(503, "unavailable"),
            Err(HeartbeatFailure::Transient)
        );
        assert_eq!(
            classify_heartbeat_http(
                409,
                r#"{"error":{"code":"lock_lost","message":"独占锁已失效，请重新获取"}}"#
            ),
            Err(HeartbeatFailure::LeaseLost)
        );
        assert_eq!(
            classify_heartbeat_http(
                409,
                r#"{"error":{"code":"revision_conflict","message":"版本冲突"}}"#
            ),
            Err(HeartbeatFailure::LeaseLost)
        );
        let conflict = TeamRequestError::from_http(
            409,
            r#"{"error":{"code":"revision_conflict","message":"版本冲突"}}"#,
        );
        assert!(conflict.is_revision_conflict());
        assert!(!conflict.is_lease_lost());
        let lost = TeamRequestError::from_http(
            409,
            r#"{"error":{"code":"lock_lost","message":"独占锁已失效"}}"#,
        );
        assert!(lost.is_lease_lost());
        assert!(!lost.is_revision_conflict());
    }

    #[tokio::test]
    async fn revision_conflict_retry_uses_typed_status_not_message_contains() {
        let calls = Arc::new(Mutex::new(0u32));
        let calls_srv = calls.clone();
        let (origin, server) = spawn_mock_http(move |method, path| {
            if method == "PUT" && path.contains("/snapshot") {
                let mut count = calls_srv.lock().unwrap();
                *count += 1;
                if *count == 1 {
                    (
                        409,
                        r#"{"error":{"code":"revision_conflict","message":"版本冲突"}}"#.to_string(),
                    )
                } else {
                    (200, r#"{"ok":true}"#.to_string())
                }
            } else if method == "GET" && path.starts_with("/api/v1/sync/profiles") {
                (
                    200,
                    r#"{"profiles":[{"profileId":"prof-retry","group":"default","revision":1,"snapshotRevision":4,"snapshotSize":1,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"owner"}]}"#.to_string(),
                )
            } else {
                (200, "{}".to_string())
            }
        })
        .await;
        let key = generate_vault_key();
        let mut profile = test_profile("prof-retry");
        profile.id = "prof-retry".to_string();
        let (dir, ctx) = make_test_ctx(
            "retry-409",
            crate::models::PersistedState {
                profiles: vec![profile.clone()],
                team: TeamConfig {
                    enabled: true,
                    server_url: origin.clone(),
                    username: "owner".to_string(),
                    user_id: "u1".to_string(),
                    role: "owner".to_string(),
                    session_token: "tok".to_string(),
                    vault_key_base64: key,
                    device_name: "pc-1".to_string(),
                    ..TeamConfig::default()
                },
                ..Default::default()
            },
        );
        let session = dir.join("profiles/prof-retry/Default");
        fs::create_dir_all(&session).unwrap();
        fs::write(session.join("Cookies"), b"retry-cookie").unwrap();
        ctx.team.upsert_profile(ProfileMeta {
            profile_id: "prof-retry".to_string(),
            group: "default".to_string(),
            revision: 1,
            encrypted_metadata: String::new(),
            snapshot_revision: 1,
            snapshot_size: 1,
            updated_at: String::new(),
            updated_by: "owner".to_string(),
            active_lock: None,
        });
        let cfg = config(&ctx).unwrap();
        let client = http_for_cfg(&cfg, 5).unwrap();
        let (uploaded, _) = push_profile_snapshot_with_lease_retry(
            &ctx,
            &client,
            &cfg,
            &profile,
            "lease-retry",
        )
        .await
        .expect("retry after typed revision conflict");
        assert!(uploaded);
        assert_eq!(*calls.lock().unwrap(), 2);
        server.abort();
        let _ = fs::remove_dir_all(dir);
    }
}
