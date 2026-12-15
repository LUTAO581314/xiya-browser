//! HTTP client, URL checks, and Team Server error decoding.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::{
    config, default_device_name, same_team_session,
    Health, Lease, LocksResponse, MembersResponse, ProfileMeta, ProfilesResponse, TeamConfig,
    TeamUser,
};
use crate::AppContext;

#[derive(Debug, Deserialize)]
pub(super) struct ApiErrorBody {
    code: String,
    message: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ApiError {
    error: ApiErrorBody,
}

// ---------------------------------------------------------------------------
// 基础工具：HTTP / 配置 / 响应解析
// ---------------------------------------------------------------------------

pub(super) const DEFAULT_TIMEOUT_SECS: u64 = 20;

pub(super) const SNAPSHOT_TIMEOUT_SECS: u64 = 120;

pub(super) fn percent_encode_header(raw: &str) -> String {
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
#[derive(Clone, PartialEq, Eq, Hash)]
struct ClientCacheKey {
    server_url: String,
    timeout: u64,
    device: String,
    direct: bool,
}

fn client_cache() -> &'static Mutex<HashMap<ClientCacheKey, reqwest::Client>> {
    static CLIENTS: OnceLock<Mutex<HashMap<ClientCacheKey, reqwest::Client>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) fn http_with_device(
    server_url: &str,
    timeout: u64,
    device_name: &str,
) -> Result<reqwest::Client, String> {
    let override_value = std::env::var("XIYA_TEAM_PROXY").ok();
    let direct = bypasses_proxy_with(server_url, override_value.as_deref());
    let device = device_name.trim().to_string();
    let key = ClientCacheKey {
        server_url: server_url.to_string(),
        timeout,
        device: device.clone(),
        direct,
    };
    if let Ok(guard) = client_cache().lock() {
        if let Some(client) = guard.get(&key) {
            return Ok(client.clone());
        }
    }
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
    if !device.is_empty() {
        let encoded = percent_encode_header(&device);
        if let Ok(value) = reqwest::header::HeaderValue::from_str(&encoded) {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::HeaderName::from_static("x-xiya-device"), value);
            builder = builder.default_headers(headers);
        }
    }
    if direct {
        builder = builder.no_proxy();
    }
    let client = builder
        .build()
        .map_err(|error| format!("创建 Team Server HTTP 客户端失败：{error}"))?;
    if let Ok(mut guard) = client_cache().lock() {
        guard.insert(key, client.clone());
    }
    Ok(client)
}

pub(super) fn http(server_url: &str, timeout: u64) -> Result<reqwest::Client, String> {
    http_with_device(server_url, timeout, "")
}

pub(crate) fn http_for_cfg(cfg: &TeamConfig, timeout: u64) -> Result<reqwest::Client, String> {
    let device = if cfg.device_name.trim().is_empty() {
        default_device_name()
    } else {
        cfg.device_name.clone()
    };
    http_with_device(&cfg.server_url, timeout, &device)
}

pub(super) fn bypasses_proxy_with(url: &str, override_value: Option<&str>) -> bool {
    match override_value.map(|value| value.trim().to_ascii_lowercase()).as_deref() {
        Some("1") | Some("true") | Some("yes") | Some("on") => false,
        Some("0") | Some("false") | Some("no") | Some("off") => true,
        _ => should_bypass_proxy(url),
    }
}

/// 判定某个 URL 是否属于应绕开系统代理的地址（localhost / 回环 / RFC1918 /
/// Tailscale CGNAT / 链路本地 IPv6）。
pub(super) fn should_bypass_proxy(url: &str) -> bool {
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

pub(super) fn is_local_ipv4(ip: std::net::Ipv4Addr) -> bool {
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

pub(super) fn normalize_server_url(raw: &str) -> Result<String, String> {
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

/// 上传大体积密文：Cloudflare/Nginx 偶发的 502/503/504/524 与连接中断最多重试 3 次。
/// 4xx（含 409 版本冲突、413 超限）绝不重试。
pub(crate) async fn put_octets_with_retry(
    client: &reqwest::Client,
    url: &str,
    authorization: &str,
    query: &[(&str, String)],
    body: Vec<u8>,
) -> Result<reqwest::Response, String> {
    const BACKOFF_SECS: [u64; 2] = [2, 6];
    let mut attempt = 0usize;
    loop {
        let result = client
            .put(url)
            .header("authorization", authorization)
            .query(query)
            .header("content-type", "application/octet-stream")
            .body(body.clone())
            .send()
            .await;
        let retryable = match &result {
            Ok(resp) => matches!(resp.status().as_u16(), 502 | 503 | 504 | 524),
            Err(_) => true,
        };
        if !retryable || attempt >= BACKOFF_SECS.len() {
            return result.map_err(|error| format!("上传团队快照失败：{error}"));
        }
        tokio::time::sleep(std::time::Duration::from_secs(BACKOFF_SECS[attempt])).await;
        attempt += 1;
    }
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

pub(super) async fn probe_health(server_url: &str) -> Result<Health, String> {
    let resp = http(server_url, 3)?
        .get(format!("{}/health", base_url(server_url)))
        .send()
        .await
        .map_err(|error| format!("{error}"))?;
    decode(resp).await
}

pub(super) async fn fetch_profiles(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<ProfileMeta>, String> {
    let resp = client
        .get(format!("{}/api/v1/sync/profiles", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: ProfilesResponse = decode(resp).await?;
    Ok(response.profiles)
}

pub(super) async fn fetch_locks(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<Lease>, String> {
    let resp = client
        .get(format!("{}/api/v1/locks", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: LocksResponse = decode(resp).await?;
    Ok(response.locks)
}

pub(super) async fn fetch_members(client: &reqwest::Client, cfg: &TeamConfig) -> Result<Vec<TeamUser>, String> {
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
