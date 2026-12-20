use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Instant;

use axum::http::header::{AUTHORIZATION, COOKIE};
use axum::http::HeaderMap;
use subtle::ConstantTimeEq;

use super::{new_token, LOGIN_FAIL_WINDOW, LOGIN_LOCK, LOGIN_MAX_FAILS, SESSION_COOKIE, SESSION_TTL};

// ---------------------------------------------------------------------------
// 会话与登录限流（纯逻辑，便于单测）
// ---------------------------------------------------------------------------

pub(crate) struct SessionStore {
    inner: Mutex<HashMap<String, Instant>>,
}

impl SessionStore {
    pub(super) fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn create(&self, now: Instant) -> String {
        let sid = new_token();
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.retain(|_, expires| *expires > now);
            sessions.insert(sid.clone(), now + SESSION_TTL);
        }
        sid
    }

    pub(super) fn validate(&self, sid: &str, now: Instant) -> bool {
        let Ok(mut sessions) = self.inner.lock() else {
            return false;
        };
        sessions.retain(|_, expires| *expires > now);
        sessions.get(sid).is_some_and(|expires| *expires > now)
    }

    pub(super) fn remove(&self, sid: &str) {
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.remove(sid);
        }
    }

    pub(super) fn clear(&self) {
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.clear();
        }
    }
}

#[derive(Default)]
struct Attempts {
    fails: u32,
    window_start: Option<Instant>,
    locked_until: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LimiterKey {
    Direct(IpAddr),
    Relay(IpAddr),
}

impl From<IpAddr> for LimiterKey {
    fn from(ip: IpAddr) -> Self {
        Self::Direct(ip)
    }
}

pub(crate) fn extract_client_limiter_key(peer: IpAddr, headers: &HeaderMap) -> LimiterKey {
    if peer.is_loopback()
        && headers
            .get("x-xiya-relay-via")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "1")
    {
        let client_ip = headers
            .get("x-xiya-relay-client-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
            .unwrap_or(peer);
        return LimiterKey::Relay(client_ip);
    }
    LimiterKey::Direct(peer)
}

pub(crate) struct LoginLimiter {
    inner: Mutex<HashMap<LimiterKey, Attempts>>,
}

impl LoginLimiter {
    pub(super) fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn prune_stale(attempts: &mut HashMap<LimiterKey, Attempts>, now: Instant) {
        if attempts.len() <= 512 {
            return;
        }
        attempts.retain(|_, entry| {
            entry.locked_until.is_some_and(|until| until > now)
                || entry
                    .window_start
                    .is_some_and(|started| now.duration_since(started) < LOGIN_FAIL_WINDOW)
        });
    }

    /// 返回剩余锁定秒数；`None` 表示当前可以尝试。
    pub(super) fn locked_seconds(&self, key: impl Into<LimiterKey>, now: Instant) -> Option<u64> {
        let key = key.into();
        let Ok(mut attempts) = self.inner.lock() else {
            return None;
        };
        Self::prune_stale(&mut attempts, now);
        let entry = attempts.entry(key).or_default();
        match entry.locked_until {
            Some(until) if until > now => Some((until - now).as_secs().max(1)),
            Some(_) => {
                entry.locked_until = None;
                entry.fails = 0;
                entry.window_start = None;
                None
            }
            None => None,
        }
    }

    /// 记录一次失败；首次触发锁定时返回锁定秒数。
    pub(super) fn record_failure(&self, key: impl Into<LimiterKey>, now: Instant) -> Option<u64> {
        let key = key.into();
        let Ok(mut attempts) = self.inner.lock() else {
            return None;
        };
        Self::prune_stale(&mut attempts, now);
        let entry = attempts.entry(key).or_default();
        if entry.locked_until.is_some_and(|until| until > now) {
            return entry
                .locked_until
                .map(|until| (until - now).as_secs().max(1));
        }
        match entry.window_start {
            Some(started) if now.duration_since(started) < LOGIN_FAIL_WINDOW => {
                entry.fails += 1;
            }
            _ => {
                entry.fails = 1;
                entry.window_start = Some(now);
            }
        }
        if entry.fails >= LOGIN_MAX_FAILS {
            entry.locked_until = Some(now + LOGIN_LOCK);
            entry.fails = 0;
            entry.window_start = None;
            return Some(LOGIN_LOCK.as_secs());
        }
        None
    }

    pub(super) fn record_success(&self, key: impl Into<LimiterKey>) {
        let key = key.into();
        if let Ok(mut attempts) = self.inner.lock() {
            attempts.remove(&key);
        }
    }
}

pub(super) fn session_cookie(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let mut pair = part.trim().splitn(2, '=');
        let name = pair.next()?.trim();
        if name == SESSION_COOKIE {
            return pair.next().map(|value| value.trim().to_string());
        }
    }
    None
}

pub(super) fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let token = value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("bearer "))?;
    Some(token.trim().to_string())
}

pub(super) fn tokens_match(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthError {
    Missing,
    Invalid,
}

pub(crate) fn verify_post_csrf(headers: &HeaderMap) -> Result<(), String> {
    if bearer_token(headers).is_some() {
        return Ok(());
    }
    let has_xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("XiyaRemote"));
    if has_xhr {
        Ok(())
    } else {
        Err("缺少安全请求头，已拦截跨站请求".to_string())
    }
}

pub(crate) fn verify_ws_origin(peer: IpAddr, headers: &HeaderMap) -> Result<(), String> {
    if bearer_token(headers).is_some() && headers.get(axum::http::header::ORIGIN).is_none() {
        return Ok(());
    }
    let raw_origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少 Origin 请求头，已拒绝 WebSocket 连接".to_string())?;
    let origin_url =
        reqwest::Url::parse(raw_origin).map_err(|_| "Origin 格式无效".to_string())?;
    let origin_host = origin_url
        .host_str()
        .ok_or_else(|| "Origin 缺少主机名".to_string())?;
    let via_relay = peer.is_loopback()
        && headers
            .get("x-xiya-relay-via")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "1");
    let raw_host = if via_relay {
        headers
            .get("x-xiya-forwarded-host")
            .or_else(|| headers.get(axum::http::header::HOST))
    } else {
        headers.get(axum::http::header::HOST)
    }
    .and_then(|v| v.to_str().ok())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .ok_or_else(|| "缺少 Host 请求头，已拒绝 WebSocket 连接".to_string())?;
    let target_url = reqwest::Url::parse(&format!("http://{raw_host}"))
        .map_err(|_| "Host 格式无效".to_string())?;
    let target_host = target_url
        .host_str()
        .ok_or_else(|| "Host 缺少主机名".to_string())?;
    if !origin_host.eq_ignore_ascii_case(target_host) {
        return Err("WebSocket Origin 与访问域名不一致，已拦截跨站连接".to_string());
    }
    if let Some(target_port) = target_url.port() {
        if origin_url.port_or_known_default() != Some(target_port) {
            return Err("WebSocket Origin 端口与访问端口不一致，已拦截跨站连接".to_string());
        }
    } else if origin_url.port().is_some() {
        return Err("WebSocket Origin 包含额外端口，已拦截跨站连接".to_string());
    }
    Ok(())
}

/// 校验 `Authorization: Bearer <accessToken>` 或 `xiya_remote` 会话 Cookie。
pub(crate) fn authorize_headers(
    headers: &HeaderMap,
    token: &str,
    sessions: &SessionStore,
    now: Instant,
) -> Result<(), AuthError> {
    if let Some(bearer) = bearer_token(headers) {
        return if tokens_match(&bearer, token) {
            Ok(())
        } else {
            Err(AuthError::Invalid)
        };
    }
    match session_cookie(headers) {
        Some(sid) if sessions.validate(&sid, now) => Ok(()),
        Some(_) => Err(AuthError::Invalid),
        None => Err(AuthError::Missing),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TeamIdentity {
    pub user_id: String,
    pub username: String,
    pub role: String,
}

impl TeamIdentity {
    pub(crate) fn is_viewer(&self) -> bool {
        self.role == "viewer"
    }

    pub(crate) fn is_admin(&self) -> bool {
        matches!(self.role.as_str(), "owner" | "admin")
    }
}

/// Trusted member identity injected by Team Server for `/relay/edge/*` calls.
/// It is accepted only when the loopback relay bridge marker and the
/// per-process internal token both match. Direct browser cookies/Bearer tokens
/// never take this path.
pub(crate) fn resolve_team_identity(headers: &HeaderMap) -> Option<TeamIdentity> {
    let relay_via = headers
        .get("x-xiya-relay-via")
        .and_then(|value| value.to_str().ok())?;
    if relay_via.trim() != "1" {
        return None;
    }
    let internal = headers
        .get("x-xiya-relay-internal")
        .and_then(|value| value.to_str().ok())?;
    if !tokens_match(internal.trim(), super::relay_internal_token()) {
        return None;
    }
    let user_id = headers
        .get("x-xiya-team-user-id")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let username = headers
        .get("x-xiya-team-username")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    let role = headers
        .get("x-xiya-team-role")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_string();
    if !matches!(role.as_str(), "owner" | "admin" | "operator" | "viewer") {
        return None;
    }
    Some(TeamIdentity {
        user_id,
        username,
        role,
    })
}
