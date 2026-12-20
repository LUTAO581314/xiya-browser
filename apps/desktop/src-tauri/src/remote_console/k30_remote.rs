//! 远程监工台的 K30 边缘实机团队接入路由（`/remote/api/edge/*`）。
//!
//! - 全部接口复用既有 `check_auth`（口令/会话 Cookie）鉴权；写操作同时受 `post_csrf_middleware` 保护。
//! - 经 Team Server 反向中继（`/relay/<hostId>/remote/api/edge/*`）时自动生效，无需暴露 `18182`/`18185` 到公网。
//! - 当主机启用了团队协作且当前登录角色为 `viewer` 时，拒绝写操作（`403`）。
//! - 内置内存级设备独占锁（默认 TTL 90s），防止多名远程成员同时操作同一台 K30 实例。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, State};
use axum::http::{header::CONTENT_LENGTH, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::k30::client::K30Client;
use crate::k30::commands::{build_xiya_proxy_request_in, list_hosts_in, resolve_host_in};
use crate::k30::models::{
    redact_json_secrets, K30Error, K30ErrorCode, K30InstanceAction, K30ProxyRequest,
};
use crate::AppContext;

use super::{
    check_auth, error_response, json_response, parse_body, resolve_team_identity, ServerState,
    TeamIdentity,
};

const DEFAULT_LEASE_TTL_SECS: u64 = 90;
const MAX_LEASE_TTL_SECS: u64 = 600;
const MAX_EDGE_DB_ID_LEN: usize = 64;

fn is_valid_edge_db_id(db_id: &str) -> bool {
    !db_id.is_empty()
        && db_id.len() <= MAX_EDGE_DB_ID_LEN
        && db_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn invalid_db_id_response() -> Response {
    json_response(
        StatusCode::BAD_REQUEST,
        json!({
            "ok": false,
            "error": {
                "code": "INVALID_INPUT",
                "message": "云手机 db_id 只能包含字母、数字、- 和 _，且长度不超过 64"
            }
        }),
    )
}

fn role_forbidden_response() -> Response {
    json_response(
        StatusCode::FORBIDDEN,
        json!({
            "ok": false,
            "error": {
                "code": "REMOTE_ROLE_FORBIDDEN",
                "message": "当前团队角色为只读（viewer），禁止执行远程 K30 写操作"
            }
        }),
    )
}

fn admin_required_response() -> Response {
    json_response(
        StatusCode::FORBIDDEN,
        json!({
            "ok": false,
            "error": {
                "code": "REMOTE_ADMIN_REQUIRED",
                "message": "仅团队 owner/admin 可执行云手机 Shell 命令"
            }
        }),
    )
}

fn relay_adb_unsupported_response() -> Response {
    json_response(
        StatusCode::FORBIDDEN,
        json!({
            "ok": false,
            "error": {
                "code": "EDGE_RELAY_UNSUPPORTED",
                "message": "团队中继模式不支持 ADB 连接：宿主内网地址不会下发给成员，请改由宿主机本机或局域网内使用 ADB"
            }
        }),
    )
}

fn relay_adb_blocked(identity: Option<&TeamIdentity>) -> bool {
    identity.is_some()
}

fn team_role_allows_shell(role: &str) -> bool {
    let normalized = role.trim();
    normalized.eq_ignore_ascii_case("owner") || normalized.eq_ignore_ascii_case("admin")
}

fn authorize_edge(state: &ServerState, headers: &HeaderMap) -> Result<Option<TeamIdentity>, Response> {
    if let Some(identity) = resolve_team_identity(headers) {
        return Ok(Some(identity));
    }
    check_auth(state, headers).map(|()| None)
}

fn require_edge_write(
    state: &ServerState,
    identity: Option<&TeamIdentity>,
) -> Result<(), Response> {
    if let Some(identity) = identity {
        if identity.is_viewer() {
            return Err(role_forbidden_response());
        }
        return Ok(());
    }
    require_write_permission(&state.ctx)
}

fn edge_holder(identity: Option<&TeamIdentity>, fallback: Option<&str>) -> String {
    if let Some(identity) = identity {
        return identity.user_id.clone();
    }
    fallback
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("remote")
        .to_string()
}

fn edge_actor(identity: Option<&TeamIdentity>, fallback: Option<&str>) -> String {
    identity
        .map(|identity| identity.username.clone())
        .or_else(|| fallback.map(str::trim).filter(|value| !value.is_empty()).map(ToString::to_string))
        .unwrap_or_else(|| "remote".to_string())
}

fn ensure_shared_for_team(
    ctx: &AppContext,
    host_id: &str,
    identity: Option<&TeamIdentity>,
) -> Result<(), Response> {
    if identity.is_none() {
        return Ok(());
    }
    let host = resolve_host_in(ctx, Some(host_id)).map_err(k30_error_response)?;
    if !host.share_via_relay {
        return Err(json_response(
            StatusCode::FORBIDDEN,
            json!({
                "ok": false,
                "error": {
                    "code": "EDGE_RELAY_NOT_SHARED",
                    "message": "该 K30 宿主机尚未开启团队中继共享"
                }
            }),
        ));
    }
    Ok(())
}

fn resolve_client_for(
    ctx: &AppContext,
    host_id: Option<&str>,
    identity: Option<&TeamIdentity>,
) -> Result<(String, K30Client), Response> {
    if identity.is_some()
        && host_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        return Err(k30_error_response(K30Error::invalid_input(
            "缺少目标云手机宿主机 hostId",
        )));
    }
    let host = resolve_host_in(ctx, host_id).map_err(k30_error_response)?;
    ensure_shared_for_team(ctx, &host.id, identity)?;
    let client = K30Client::new(&host.base_url).map_err(k30_error_response)?;
    Ok((host.id, client))
}

/// 远程操作 K30 实例时的轻量独占租约。
#[derive(Debug, Clone)]
pub(super) struct K30Lease {
    pub holder: String,
    pub holder_username: String,
    pub expires_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LeaseConflict {
    pub holder: String,
    pub holder_username: String,
}

#[derive(Debug, Default)]
pub(super) struct K30LeaseStore {
    leases: Mutex<HashMap<String, K30Lease>>,
}

impl K30LeaseStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn key(host_id: &str, db_id: &str) -> String {
        format!("{host_id}::{db_id}")
    }

    fn prune_expired(map: &mut HashMap<String, K30Lease>, now: Instant) {
        map.retain(|_, lease| lease.expires_at > now);
    }

    pub fn snapshot(&self, now: Instant) -> HashMap<String, String> {
        let mut map = match self.leases.lock() {
            Ok(guard) => guard,
            Err(_) => return HashMap::new(),
        };
        Self::prune_expired(&mut map, now);
        map.iter()
            .map(|(k, v)| (k.clone(), v.holder_username.clone()))
            .collect()
    }

    #[cfg(test)]
    pub fn acquire(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        ttl_secs: u64,
        now: Instant,
    ) -> Result<u64, String> {
        self.acquire_team(host_id, db_id, holder, holder, ttl_secs, now)
            .map_err(|conflict| conflict.holder)
    }

    pub fn acquire_team(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        holder_username: &str,
        ttl_secs: u64,
        now: Instant,
    ) -> Result<u64, LeaseConflict> {
        let ttl = ttl_secs.clamp(15, MAX_LEASE_TTL_SECS);
        let mut map = self
            .leases
            .lock()
            .map_err(|_| LeaseConflict {
                holder: holder.to_string(),
                holder_username: holder_username.to_string(),
            })?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            if existing.holder != holder {
                return Err(LeaseConflict {
                    holder: existing.holder.clone(),
                    holder_username: existing.holder_username.clone(),
                });
            }
        }
        map.insert(
            key,
            K30Lease {
                holder: holder.to_string(),
                holder_username: holder_username.to_string(),
                expires_at: now + Duration::from_secs(ttl),
            },
        );
        Ok(ttl)
    }

    #[cfg(test)]
    pub fn release(&self, host_id: &str, db_id: &str, holder: &str, now: Instant) -> Result<(), String> {
        self.release_team(host_id, db_id, holder, now)
            .map_err(|conflict| conflict.holder)
    }

    pub fn release_team(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        now: Instant,
    ) -> Result<(), LeaseConflict> {
        let mut map = self
            .leases
            .lock()
            .map_err(|_| LeaseConflict {
                holder: holder.to_string(),
                holder_username: holder.to_string(),
            })?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            if existing.holder != holder {
                return Err(LeaseConflict {
                    holder: existing.holder.clone(),
                    holder_username: existing.holder_username.clone(),
                });
            }
        }
        map.remove(&key);
        Ok(())
    }

    /// Admin `owner`/`admin` forced takeover: replace any existing lease.
    pub fn force_acquire_team(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        holder_username: &str,
        ttl_secs: u64,
        now: Instant,
    ) -> Result<u64, ()> {
        let ttl = ttl_secs.clamp(15, MAX_LEASE_TTL_SECS);
        let mut map = self.leases.lock().map_err(|_| ())?;
        Self::prune_expired(&mut map, now);
        map.insert(
            Self::key(host_id, db_id),
            K30Lease {
                holder: holder.to_string(),
                holder_username: holder_username.to_string(),
                expires_at: now + Duration::from_secs(ttl),
            },
        );
        Ok(ttl)
    }

    pub fn force_release(&self, host_id: &str, db_id: &str, now: Instant) -> Option<K30Lease> {
        let mut map = match self.leases.lock() {
            Ok(map) => map,
            Err(_) => {
                eprintln!("[remote_console::k30] force_release lease lock unavailable");
                return None;
            }
        };
        Self::prune_expired(&mut map, now);
        map.remove(&Self::key(host_id, db_id))
    }

    pub fn is_owner(&self, host_id: &str, db_id: &str, holder: &str, now: Instant) -> bool {
        let Ok(mut map) = self.leases.lock() else {
            return false;
        };
        Self::prune_expired(&mut map, now);
        map.get(&Self::key(host_id, db_id))
            .is_some_and(|lease| lease.holder == holder)
    }

    pub fn has_active_lease(&self, host_id: &str, db_id: &str, now: Instant) -> bool {
        let Ok(mut map) = self.leases.lock() else {
            return false;
        };
        Self::prune_expired(&mut map, now);
        map.contains_key(&Self::key(host_id, db_id))
    }

    /// Read-only conflict probe used by the WS stream handler before it opens
    /// the upstream K30 socket. The actual lease is acquired only after the
    /// upstream touch channel is live, so members observing a lock can rely on
    /// the touch path being ready.
    pub fn check_conflict(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        now: Instant,
    ) -> Option<LeaseConflict> {
        let Ok(mut map) = self.leases.lock() else {
            return None;
        };
        Self::prune_expired(&mut map, now);
        map.get(&Self::key(host_id, db_id)).and_then(|lease| {
            if lease.holder == holder {
                None
            } else {
                Some(LeaseConflict {
                    holder: lease.holder.clone(),
                    holder_username: lease.holder_username.clone(),
                })
            }
        })
    }

    /// 校验调用方是否可以操作目标实例（若被他人持锁则拒绝）。
    #[cfg(test)]
    pub fn check_allowed(
        &self,
        host_id: &str,
        db_id: &str,
        holder: Option<&str>,
        now: Instant,
    ) -> Result<(), String> {
        self.check_allowed_team(host_id, db_id, holder, now)
            .map_err(|conflict| conflict.holder)
    }

    pub fn check_allowed_team(
        &self,
        host_id: &str,
        db_id: &str,
        holder: Option<&str>,
        now: Instant,
    ) -> Result<(), LeaseConflict> {
        let mut map = self
            .leases
            .lock()
            .map_err(|_| LeaseConflict {
                holder: holder.unwrap_or_default().to_string(),
                holder_username: holder.unwrap_or_default().to_string(),
            })?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            let caller = holder.unwrap_or("").trim();
            if caller.is_empty() || existing.holder != caller {
                return Err(LeaseConflict {
                    holder: existing.holder.clone(),
                    holder_username: existing.holder_username.clone(),
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostQuery {
    host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActionBody {
    host_id: Option<String>,
    action: K30InstanceAction,
    holder: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockBody {
    host_id: Option<String>,
    holder: Option<String>,
    ttl_secs: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProxyStopBody {
    host_id: Option<String>,
    legacy: Option<bool>,
    holder: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EdgeInputBody {
    host_id: Option<String>,
    holder: Option<String>,
    kind: String,
    x: Option<i32>,
    y: Option<i32>,
    x2: Option<i32>,
    y2: Option<i32>,
    duration_ms: Option<u32>,
    key_code: Option<u32>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EdgeShellBody {
    host_id: Option<String>,
    holder: Option<String>,
    cmd: String,
}

fn build_remote_input_shell_cmd(body: &EdgeInputBody) -> Result<String, K30Error> {
    let kind = body.kind.trim().to_ascii_lowercase();
    match kind.as_str() {
        "tap" => {
            let x = body
                .x
                .ok_or_else(|| K30Error::invalid_input("tap 缺少 x 坐标"))?
                .clamp(0, 10000);
            let y = body
                .y
                .ok_or_else(|| K30Error::invalid_input("tap 缺少 y 坐标"))?
                .clamp(0, 10000);
            Ok(format!("input tap {x} {y}"))
        }
        "swipe" => {
            let x1 = body
                .x
                .ok_or_else(|| K30Error::invalid_input("swipe 缺少起点 x"))?
                .clamp(0, 10000);
            let y1 = body
                .y
                .ok_or_else(|| K30Error::invalid_input("swipe 缺少起点 y"))?
                .clamp(0, 10000);
            let x2 = body
                .x2
                .ok_or_else(|| K30Error::invalid_input("swipe 缺少终点 x2"))?
                .clamp(0, 10000);
            let y2 = body
                .y2
                .ok_or_else(|| K30Error::invalid_input("swipe 缺少终点 y2"))?
                .clamp(0, 10000);
            let dur = body.duration_ms.unwrap_or(280).clamp(50, 3000);
            Ok(format!("input swipe {x1} {y1} {x2} {y2} {dur}"))
        }
        "keyevent" => {
            let code = body
                .key_code
                .ok_or_else(|| K30Error::invalid_input("keyevent 缺少 keyCode"))?;
            if code > 500 {
                return Err(K30Error::invalid_input("keyCode 超出有效范围"));
            }
            Ok(format!("input keyevent {code}"))
        }
        "text" => {
            let raw = body
                .text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| K30Error::invalid_input("text 不能为空"))?;
            if raw.len() > 512 {
                return Err(K30Error::invalid_input("单次发送文本不能超过 512 字节"));
            }
            let escaped = raw.replace('\'', "'\\''").replace(' ', "%s");
            Ok(format!("input text '{escaped}'"))
        }
        _ => Err(K30Error::invalid_input(format!(
            "不支持的远程输入类型: {}",
            body.kind
        ))),
    }
}

/// 挂载 GET 路由（仅需登录鉴权）。
pub(super) fn edge_get_router() -> Router<Arc<ServerState>> {
    Router::new()
        .route("/remote/api/edge/hosts", get(api_edge_hosts))
        .route("/remote/api/edge/host/status", get(api_edge_host_status))
        .route("/remote/api/edge/host/hardware", get(api_edge_host_hardware))
        .route("/remote/api/edge/proxies", get(api_edge_proxies))
        .route("/remote/api/edge/instances", get(api_edge_instances))
        .route(
            "/remote/api/edge/instances/{db_id}/screenshot",
            get(api_edge_screenshot),
        )
        .route("/remote/api/edge/instances/{db_id}/adb", get(api_edge_adb))
        .route(
            "/remote/api/edge/instances/{db_id}/proxy",
            get(api_edge_proxy_get),
        )
}

/// 挂载 POST 路由（同时受 `check_auth` 与 `post_csrf_middleware` 保护）。
pub(super) fn edge_post_router() -> Router<Arc<ServerState>> {
    Router::new()
        .route(
            "/remote/api/edge/instances/{db_id}/action",
            post(api_edge_action),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/proxy",
            post(api_edge_proxy_set),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/proxy/stop",
            post(api_edge_proxy_stop),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/proxy/probe",
            post(api_edge_proxy_probe),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/proxy/from-xiya",
            post(api_edge_proxy_set_from_xiya),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/lock",
            post(api_edge_lock),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/unlock",
            post(api_edge_unlock),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/input",
            post(api_edge_input),
        )
        .route(
            "/remote/api/edge/instances/{db_id}/shell",
            post(api_edge_shell),
        )
}

fn require_write_permission(ctx: &AppContext) -> Result<(), Response> {
    let role_opt = match ctx.read(|state| {
            if !state.team.enabled {
                return Ok(None);
            }
            Ok(Some(state.team.role.clone()))
        }) {
        Ok(role) => role,
        Err(_) => {
            return Err(json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "ok": false,
                    "error": {
                        "code": "TEAM_STATE_UNAVAILABLE",
                        "message": "无法读取团队角色状态，已拒绝写操作"
                    }
                }),
            ));
        }
    };
    if let Some(role) = role_opt {
        if role.trim().eq_ignore_ascii_case("viewer") {
            return Err(json_response(
                StatusCode::FORBIDDEN,
                json!({
                    "ok": false,
                    "error": {
                        "code": "REMOTE_ROLE_FORBIDDEN",
                        "message": "当前团队角色为只读（viewer），禁止执行远程 K30 写操作"
                    }
                }),
            ));
        }
    }
    Ok(())
}

fn k30_error_response(err: K30Error) -> Response {
    let status = match err.code {
        K30ErrorCode::LegacyProxyConflict => StatusCode::CONFLICT,
        K30ErrorCode::HostNotFound => StatusCode::NOT_FOUND,
        K30ErrorCode::InvalidInput => StatusCode::BAD_REQUEST,
        K30ErrorCode::Network
            | K30ErrorCode::HttpStatus
            | K30ErrorCode::ApiBusinessError
            | K30ErrorCode::InvalidResponse
            | K30ErrorCode::ProxyClearedRebindFailed
            | K30ErrorCode::TeamRelayUpgradeRequired => StatusCode::BAD_GATEWAY,
        K30ErrorCode::RemoteRoleForbidden => StatusCode::FORBIDDEN,
        K30ErrorCode::RemoteAdminRequired => StatusCode::FORBIDDEN,
        K30ErrorCode::EdgeRelayUnsupported => StatusCode::FORBIDDEN,
        K30ErrorCode::EdgeLockConflict => StatusCode::CONFLICT,
        K30ErrorCode::Storage => StatusCode::INTERNAL_SERVER_ERROR,
    };
    json_response(status, json!({ "ok": false, "error": err.to_value() }))
}

fn lock_conflict_response(holder: &str) -> Response {
    json_response(
        StatusCode::CONFLICT,
        json!({
            "ok": false,
            "error": {
                "code": "EDGE_LOCK_CONFLICT",
                "message": format!("该 K30 实例当前由「{holder}」占用"),
                "holder": holder
            }
        }),
    )
}

fn sanitize_instance_value(val: Value) -> Value {
    let redacted = redact_json_secrets(&val);
    if let Value::Object(mut obj) = redacted {
        // 移除内部机型包解压口令，避免通过远程接口回传
        obj.remove("adi_pass");
        obj.remove("adiPass");
        Value::Object(obj)
    } else {
        redacted
    }
}

/// Strip host LAN/device metadata and proxy credentials from values returned
/// to team-relay members. Exit-node IPs remain available through the explicit
/// proxy probe endpoint.
fn sanitize_team_sensitive_keys(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for key in [
                "account",
                "password",
                "pass",
                "uuid",
                "secret",
                "token",
                "adi_pass",
                "adiPass",
                "host_ip",
                "hostIp",
                "container_ip",
                "containerIp",
                "macvlan_ip",
                "mac",
                "gateway",
                "dns",
                "real_data_path",
                "edge_id",
                "short_id",
            ] {
                object.remove(key);
            }
            for child in object.values_mut() {
                sanitize_team_sensitive_keys(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                sanitize_team_sensitive_keys(item);
            }
        }
        Value::String(text) => {
            let redacted = redact_private_ipv4_text(text);
            if redacted != *text {
                *text = redacted;
            }
        }
        _ => {}
    }
}

fn is_private_ipv4(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let mut octets = [0u16; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 3 {
            return false;
        }
        let Ok(value) = part.parse::<u16>() else {
            return false;
        };
        if value > 255 {
            return false;
        }
        octets[index] = value;
    }
    let [a, b, _, _] = octets;
    a == 0
        || a == 10
        || a == 127
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 169 && b == 254)
}

pub(super) fn redact_private_ipv4_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
                index += 1;
            }
            let token = &text[start..index];
            let candidate = token.trim_end_matches('.');
            let trailing = &token[candidate.len()..];
            if is_private_ipv4(candidate) {
                out.push_str("[redacted-ip]");
                out.push_str(trailing);
            } else {
                out.push_str(token);
            }
        } else {
            let Some(ch) = text[index..].chars().next() else {
                break;
            };
            out.push(ch);
            index += ch.len_utf8();
        }
    }
    out
}

/// Middleware: sanitize every JSON response to a relayed team member so no
/// handler can accidentally return LAN addresses or proxy credentials.
pub(super) async fn sanitize_team_response(
    request: axum::http::Request<Body>,
    next: Next,
) -> Response {
    let is_team = resolve_team_identity(request.headers()).is_some();
    let response = next.run(request).await;
    if !is_team {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return Response::from_parts(parts, Body::empty()),
    };
    let bytes = match serde_json::from_slice::<Value>(&bytes) {
        Ok(mut value) => {
            sanitize_team_sensitive_keys(&mut value);
            match serde_json::to_vec(&value) {
                Ok(serialized) => Bytes::from(serialized),
                Err(_) => bytes,
            }
        }
        Err(_) => bytes,
    };
    parts.headers.remove(CONTENT_LENGTH);
    Response::from_parts(parts, Body::from(bytes))
}

fn sanitize_team_instance(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        for key in [
            "host_ip",
            "hostIp",
            "ip",
            "macvlan_ip",
            "mac",
            "gateway",
            "dns",
            "data",
            "real_data_path",
            "adi_pass",
            "adiPass",
            "edge_id",
            "short_id",
        ] {
            object.remove(key);
        }
        if let Some(proxy_config) = object.get_mut("proxy_config") {
            sanitize_team_sensitive_keys(proxy_config);
        }
    }
    value
}

fn sanitize_team_host_overview(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("netInfo");
        object.remove("networkConfig");
        object.insert("baseUrl".to_string(), json!("relay://shared"));
        for key in ["hardwareCfg", "systemInfo", "heartbeat", "storageStatus"] {
            if let Some(section) = object.get_mut(key) {
                if let Some(section_obj) = section.as_object_mut() {
                    section_obj.remove("ip");
                    section_obj.remove("host_ip");
                    section_obj.remove("hostIp");
                    section_obj.remove("edge_id");
                    if let Some(data) = section_obj.get_mut("data").and_then(Value::as_object_mut) {
                        data.remove("ip");
                        data.remove("host_ip");
                        data.remove("hostIp");
                        data.remove("edge_id");
                    }
                }
                sanitize_team_sensitive_keys(section);
            }
        }
        if let Some(instances) = object.get_mut("instances").and_then(Value::as_array_mut) {
            for item in instances.iter_mut() {
                let cleaned = sanitize_team_instance(std::mem::take(item));
                *item = cleaned;
            }
        }
        sanitize_team_sensitive_keys(&mut object["images"]);
        sanitize_team_sensitive_keys(&mut object["adiList"]);
    }
    value
}

fn parse_string_list(body: &Value, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn audit_edge_op(op: &str, host_id: &str, db_id: &str, actor: &str, ok: bool) {
    eprintln!("[remote_console::k30] op={op} host={host_id} db_id={db_id} actor={actor} ok={ok}");
}

async fn api_edge_hosts(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    match list_hosts_in(&state.ctx) {
        Ok(hosts) => {
            if identity.is_some() {
                let shared: Vec<Value> = hosts
                    .into_iter()
                    .filter(|host| host.share_via_relay)
                    .map(|host| {
                        json!({
                            "id": host.id,
                            "name": host.name,
                            "shareViaRelay": true,
                        })
                    })
                    .collect();
                return json_response(StatusCode::OK, json!({ "ok": true, "data": shared }));
            }
            json_response(StatusCode::OK, json!({ "ok": true, "data": hosts }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_proxies(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = authorize_edge(&state, &headers) {
        return response;
    }
    // 仅返回脱敏后的代理摘要（绝不下发 username/password）
    match state.ctx.read(|persisted| {
        let items: Vec<Value> = persisted
            .proxies
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "label": p.label,
                    "proxyType": p.proxy_type,
                    "expectedCountry": p.expected_country
                })
            })
            .collect();
        Ok(items)
    }) {
        Ok(items) => json_response(StatusCode::OK, json!({ "ok": true, "data": items })),
        Err(err) => error_response(StatusCode::INTERNAL_SERVER_ERROR, err),
    }
}

async fn api_edge_host_status(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<HostQuery>,
) -> Response {
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.host_overview().await {
        Ok(mut overview) => {
            if let Some(arr) = overview.get_mut("instances").and_then(Value::as_array_mut) {
                let leases = state.k30_leases.snapshot(Instant::now());
                for item in arr.iter_mut() {
                    let clean = sanitize_instance_value(std::mem::take(item));
                    let db_id = clean
                        .get("db_id")
                        .or_else(|| clean.get("dbId"))
                        .or_else(|| clean.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let mut final_item = clean;
                    if let Some(obj) = final_item.as_object_mut() {
                        if let Some(holder) = leases.get(&K30LeaseStore::key(&host_id, &db_id)) {
                            obj.insert("lockHolder".to_string(), json!(holder));
                        }
                    }
                    *item = final_item;
                }
            }
            if identity.is_some() {
                overview = sanitize_team_host_overview(overview);
            }
            json_response(StatusCode::OK, json!({ "ok": true, "hostId": host_id, "data": overview }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_host_hardware(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<HostQuery>,
) -> Response {
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.host_overview().await {
        Ok(overview) => {
            let overview = if identity.is_some() {
                sanitize_team_host_overview(overview)
            } else {
                overview
            };
            let data = json!({
                "hardwareCfg": overview.get("hardwareCfg"),
                "storageStatus": overview.get("storageStatus"),
                "systemInfo": overview.get("systemInfo"),
                "heartbeat": overview.get("heartbeat"),
                "warnings": overview.get("warnings"),
            });
            json_response(StatusCode::OK, json!({ "ok": true, "hostId": host_id, "data": data }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_instances(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<HostQuery>,
) -> Response {
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.list_instances().await {
        Ok(list) => {
            let leases = state.k30_leases.snapshot(Instant::now());
            let sanitized: Vec<Value> = list
                .into_iter()
                .map(|raw| {
                    let mut clean = sanitize_instance_value(raw);
                    let db_id = clean
                        .get("db_id")
                        .or_else(|| clean.get("dbId"))
                        .or_else(|| clean.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if let Some(obj) = clean.as_object_mut() {
                        if let Some(holder) = leases.get(&K30LeaseStore::key(&host_id, &db_id)) {
                            obj.insert("lockHolder".to_string(), json!(holder));
                        }
                    }
                    if identity.is_some() {
                        clean = sanitize_team_instance(clean);
                    }
                    clean
                })
                .collect();
            json_response(StatusCode::OK, json!({ "ok": true, "hostId": host_id, "data": sanitized }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_screenshot(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    Query(query): Query<HostQuery>,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let (_, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.screenshot_data_url(&db_id).await {
        Ok(data) => json_response(StatusCode::OK, json!({ "ok": true, "data": data })),
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_adb(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    Query(query): Query<HostQuery>,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if relay_adb_blocked(identity.as_ref()) {
        return relay_adb_unsupported_response();
    }
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let (_, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.adb_info(&db_id).await {
        Ok(data) => json_response(StatusCode::OK, json!({ "ok": true, "data": data })),
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_proxy_get(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    Query(query): Query<HostQuery>,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let (_, client) =
        match resolve_client_for(&state.ctx, query.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.proxy_get(&db_id).await {
        Ok(mut data) => {
            if identity.is_some() {
                sanitize_team_sensitive_keys(&mut data);
            }
            json_response(StatusCode::OK, json!({ "ok": true, "data": data }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_proxy_probe(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    Query(query): Query<HostQuery>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: Value = if body.is_empty() {
        json!({})
    } else {
        match parse_body(&body) {
            Ok(p) => p,
            Err(resp) => return resp,
        }
    };
    let holder_opt = payload.get("holder").and_then(Value::as_str);
    let host_id_opt = query
        .host_id
        .as_deref()
        .or_else(|| payload.get("hostId").and_then(Value::as_str));
    let (host_id, client) = match resolve_client_for(&state.ctx, host_id_opt, identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), holder_opt);
    let actor = edge_actor(identity.as_ref(), holder_opt);
    if let Err(conflict) = state
        .k30_leases
        .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    match client.proxy_probe_egress(&db_id).await {
        Ok(data) => {
            audit_edge_op("proxy_probe", &host_id, &db_id, &actor, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op("proxy_probe", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_proxy_set_from_xiya(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: Value = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let host_id_opt = payload.get("hostId").and_then(Value::as_str);
    let holder_opt = payload.get("holder").and_then(Value::as_str);
    let (host_id, client) = match resolve_client_for(&state.ctx, host_id_opt, identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), holder_opt);
    let actor = edge_actor(identity.as_ref(), holder_opt);
    if let Err(conflict) = state
        .k30_leases
        .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    let Some(proxy_id) = payload.get("proxyId").and_then(Value::as_str) else {
        return k30_error_response(K30Error::invalid_input("缺少 proxyId"));
    };
    let transit_id = payload.get("transitProxyId").and_then(Value::as_str);
    let req = match build_xiya_proxy_request_in(
        &state.ctx,
        proxy_id,
        transit_id,
        parse_string_list(&payload, "bypassIpList"),
        parse_string_list(&payload, "bypassDomainList"),
    ) {
        Ok(req) => req,
        Err(err) => return k30_error_response(err),
    };
    match client.proxy_replace(&db_id, &req).await {
        Ok(data) => {
            audit_edge_op("proxy_set_from_xiya", &host_id, &db_id, &actor, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op("proxy_set_from_xiya", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_lock(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: LockBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if identity.is_some()
        && payload
            .host_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        return k30_error_response(K30Error::invalid_input(
            "缺少目标云手机宿主机 hostId",
        ));
    }
    let host = match resolve_host_in(&state.ctx, payload.host_id.as_deref()) {
        Ok(h) => h,
        Err(err) => return k30_error_response(err),
    };
    if let Err(resp) = ensure_shared_for_team(&state.ctx, &host.id, identity.as_ref()) {
        return resp;
    }
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let holder_username = edge_actor(identity.as_ref(), payload.holder.as_deref());
    let ttl_secs = payload.ttl_secs.unwrap_or(DEFAULT_LEASE_TTL_SECS);
    match state
        .k30_leases
        .acquire_team(
            &host.id,
            &db_id,
            &holder,
            &holder_username,
            ttl_secs,
            Instant::now(),
        )
    {
        Ok(ttl) => {
            audit_edge_op("lock", &host.id, &db_id, &holder_username, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "holder": holder_username, "ttlSecs": ttl }),
            )
        }
        Err(conflict) => {
            audit_edge_op("lock", &host.id, &db_id, &holder_username, false);
            lock_conflict_response(&conflict.holder_username)
        }
    }
}

async fn api_edge_unlock(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: LockBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    if identity.is_some()
        && payload
            .host_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_none()
    {
        return k30_error_response(K30Error::invalid_input(
            "缺少目标云手机宿主机 hostId",
        ));
    }
    let host = match resolve_host_in(&state.ctx, payload.host_id.as_deref()) {
        Ok(h) => h,
        Err(err) => return k30_error_response(err),
    };
    if let Err(resp) = ensure_shared_for_team(&state.ctx, &host.id, identity.as_ref()) {
        return resp;
    }
    let now = Instant::now();
    if let Some(identity) = identity.as_ref() {
        if identity.is_admin() {
            state.k30_leases.force_release(&host.id, &db_id, now);
            audit_edge_op("unlock", &host.id, &db_id, &identity.username, true);
            return json_response(StatusCode::OK, json!({ "ok": true, "forced": true }));
        }
    }
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let actor = edge_actor(identity.as_ref(), payload.holder.as_deref());
    match state.k30_leases.release_team(&host.id, &db_id, &holder, now) {
        Ok(()) => {
            audit_edge_op("unlock", &host.id, &db_id, &actor, true);
            json_response(StatusCode::OK, json!({ "ok": true }))
        }
        Err(conflict) => {
            audit_edge_op("unlock", &host.id, &db_id, &actor, false);
            lock_conflict_response(&conflict.holder_username)
        }
    }
}

async fn api_edge_action(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: ActionBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, payload.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let actor = edge_actor(identity.as_ref(), payload.holder.as_deref());
    if let Err(conflict) =
        state
            .k30_leases
            .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    let op = format!("action:{:?}", payload.action);
    match client
        .instance_action(payload.action, std::slice::from_ref(&db_id))
        .await
    {
        Ok(data) => {
            audit_edge_op(&op, &host_id, &db_id, &actor, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op(&op, &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_proxy_set(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: Value = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let host_id_opt = payload.get("hostId").and_then(Value::as_str);
    let holder_opt = payload.get("holder").and_then(Value::as_str);
    let (host_id, client) =
        match resolve_client_for(&state.ctx, host_id_opt, identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), holder_opt);
    let actor = edge_actor(identity.as_ref(), holder_opt);
    if let Err(conflict) = state
        .k30_leases
        .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    let req_res = if let Some(proxy_id) = payload.get("proxyId").and_then(Value::as_str) {
        let transit_id = payload.get("transitProxyId").and_then(Value::as_str);
        build_xiya_proxy_request_in(
            &state.ctx,
            proxy_id,
            transit_id,
            parse_string_list(&payload, "bypassIpList"),
            parse_string_list(&payload, "bypassDomainList"),
        )
    } else {
        serde_json::from_value::<K30ProxyRequest>(payload.clone())
            .map_err(|err| K30Error::invalid_input(format!("代理配置参数无效: {err}")))
    };
    let req = match req_res {
        Ok(r) => r,
        Err(err) => return k30_error_response(err),
    };
    // Both legacy and shared-mihomo bindings must be cleared before a rebind:
    // K30 CBS 1.1.9.3.1 acknowledges hot rebinding but leaves traffic on the
    // direct path. `switchFromLegacy` is retained as a compatibility flag.
    let out = client.proxy_replace(&db_id, &req).await;
    match out {
        Ok(data) => {
            audit_edge_op("proxy_set", &host_id, &db_id, &actor, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op("proxy_set", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_proxy_stop(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: ProxyStopBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, payload.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let actor = edge_actor(identity.as_ref(), payload.holder.as_deref());
    if let Err(conflict) =
        state
            .k30_leases
            .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    let legacy = payload.legacy.unwrap_or(false);
    match client.proxy_stop(&db_id, legacy).await {
        Ok(data) => {
            audit_edge_op("proxy_stop", &host_id, &db_id, &actor, true);
            json_response(StatusCode::OK, json!({ "ok": true, "data": data }))
        }
        Err(err) => {
            audit_edge_op("proxy_stop", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_input(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    let payload: EdgeInputBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let shell_cmd = match build_remote_input_shell_cmd(&payload) {
        Ok(cmd) => cmd,
        Err(err) => return k30_error_response(err),
    };
    let (host_id, client) =
        match resolve_client_for(&state.ctx, payload.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let actor = edge_actor(identity.as_ref(), payload.holder.as_deref());
    if let Err(conflict) =
        state
            .k30_leases
            .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    match client.exec_shell(&db_id, &shell_cmd).await {
        Ok(data) => {
            audit_edge_op("input", &host_id, &db_id, &actor, true);
            json_response(StatusCode::OK, json!({ "ok": true, "data": data }))
        }
        Err(err) => {
            audit_edge_op("input", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

async fn api_edge_shell(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if !is_valid_edge_db_id(&db_id) {
        return invalid_db_id_response();
    }
    let identity = match authorize_edge(&state, &headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    if let Err(response) = require_edge_write(&state, identity.as_ref()) {
        return response;
    }
    if let Some(identity) = identity.as_ref() {
        if !team_role_allows_shell(&identity.role) {
            return admin_required_response();
        }
    } else {
        let role = match state.ctx.read(|persisted| {
            if !persisted.team.enabled {
                return Ok(None);
            }
            Ok(Some(persisted.team.role.clone()))
        }) {
            Ok(role) => role,
            Err(_) => {
                return json_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({
                        "ok": false,
                        "error": {
                            "code": "TEAM_STATE_UNAVAILABLE",
                            "message": "无法读取团队角色状态，已拒绝 Shell 操作"
                        }
                    }),
                );
            }
        };
        if let Some(role) = role {
            if !team_role_allows_shell(&role) {
                return admin_required_response();
            }
        }
    }
    let payload: EdgeShellBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let cmd = payload.cmd.trim();
    if cmd.is_empty() || cmd.len() > 512 || cmd.contains('\0') {
        return k30_error_response(K30Error::invalid_input(
            "远程 shell 命令不能为空、不能超过 512 字节或包含 NUL",
        ));
    }
    let (host_id, client) =
        match resolve_client_for(&state.ctx, payload.host_id.as_deref(), identity.as_ref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let holder = edge_holder(identity.as_ref(), payload.holder.as_deref());
    let actor = edge_actor(identity.as_ref(), payload.holder.as_deref());
    if let Err(conflict) = state
        .k30_leases
        .check_allowed_team(&host_id, &db_id, Some(&holder), Instant::now())
    {
        return lock_conflict_response(&conflict.holder_username);
    }
    match client.exec_shell(&db_id, cmd).await {
        Ok(data) => {
            audit_edge_op("shell", &host_id, &db_id, &actor, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op("shell", &host_id, &db_id, &actor, false);
            k30_error_response(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_store_enforces_exclusivity_expiry_and_release() {
        let store = K30LeaseStore::new();
        let t0 = Instant::now();

        assert_eq!(store.acquire("h1", "EDGE1", "alice", 60, t0), Ok(60));
        assert_eq!(store.acquire("h1", "EDGE1", "bob", 60, t0), Err("alice".to_string()));
        assert_eq!(store.check_allowed("h1", "EDGE1", None, t0), Err("alice".to_string()));
        assert_eq!(store.check_allowed("h1", "EDGE1", Some("bob"), t0), Err("alice".to_string()));
        assert_eq!(store.check_allowed("h1", "EDGE1", Some("alice"), t0), Ok(()));
        assert_eq!(store.release("h1", "EDGE1", "bob", t0), Err("alice".to_string()));
        assert_eq!(store.release("h1", "EDGE1", "alice", t0), Ok(()));
        assert_eq!(store.acquire("h1", "EDGE1", "bob", 60, t0), Ok(60));

        // 过期后自动释放
        let t_later = t0 + Duration::from_secs(61);
        assert_eq!(store.check_allowed("h1", "EDGE1", Some("carol"), t_later), Ok(()));
        assert!(store.snapshot(t_later).is_empty());
    }

    #[test]
    fn sanitize_instance_value_strips_adi_pass_and_masks_secrets() {
        let raw = json!({
            "db_id": "EDGE1",
            "user_name": "demo",
            "adi_pass": "secret-pass",
            "proxy_config": {
                "proxyUrl": "socks5://alice:topsecret@1.2.3.4:1080",
                "password": "hidden"
            }
        });
        let clean = sanitize_instance_value(raw);
        let serialized = clean.to_string();
        assert!(!serialized.contains("secret-pass"));
        assert!(!serialized.contains("topsecret"));
        assert!(!serialized.contains("hidden"));
        assert!(clean.get("adi_pass").is_none());
        assert_eq!(clean["db_id"], "EDGE1");
    }

    #[test]
    fn team_sanitizer_keeps_data_envelopes_and_redacts_private_ips() {
        let mut value = json!({
            "code": 200,
            "data": {
                "host_ip": "192.168.1.104",
                "warnings": ["connect http://192.168.1.104:18182 failed for 172.17.0.2"],
                "proxy_config": {
                    "account": "proxy-user",
                    "password": "proxy-pass",
                    "uuid": "some-uuid",
                    "ip": "23.159.100.123",
                    "name": "TH node"
                }
            },
            "adi_pass": "device-pass"
        });
        sanitize_team_sensitive_keys(&mut value);
        let serialized = value.to_string();
        assert!(value.get("data").is_some(), "data envelope must stay intact");
        assert!(value["data"].get("host_ip").is_none());
        assert!(value["data"]["proxy_config"].get("account").is_none());
        assert!(value["data"]["proxy_config"].get("password").is_none());
        assert!(value["data"]["proxy_config"].get("uuid").is_none());
        assert_eq!(value["data"]["proxy_config"]["ip"], "23.159.100.123");
        assert!(!serialized.contains("192.168.1.104"));
        assert!(!serialized.contains("172.17.0.2"));
        assert!(!serialized.contains("proxy-user"));
        assert!(!serialized.contains("proxy-pass"));
        assert!(!serialized.contains("some-uuid"));
        assert!(!serialized.contains("device-pass"));
    }

    #[test]
    fn relay_adb_and_shell_permissions_are_restricted() {
        let owner = TeamIdentity {
            user_id: "u1".to_string(),
            username: "owner".to_string(),
            role: "owner".to_string(),
        };
        let operator = TeamIdentity {
            user_id: "u2".to_string(),
            username: "operator".to_string(),
            role: "operator".to_string(),
        };
        let viewer = TeamIdentity {
            user_id: "u3".to_string(),
            username: "viewer".to_string(),
            role: "viewer".to_string(),
        };
        assert!(relay_adb_blocked(Some(&owner)));
        assert!(relay_adb_blocked(Some(&viewer)));
        assert!(!relay_adb_blocked(None));
        assert!(team_role_allows_shell("owner"));
        assert!(team_role_allows_shell("ADMIN"));
        assert!(!team_role_allows_shell("operator"));
        assert!(!team_role_allows_shell("viewer"));
        assert!(owner.is_admin());
        assert!(!operator.is_admin());
        assert!(!viewer.is_admin());
    }

    #[test]
    fn remote_input_shell_builder_validates_and_escapes() {
        let tap = build_remote_input_shell_cmd(&EdgeInputBody {
            host_id: None,
            holder: None,
            kind: "tap".to_string(),
            x: Some(360),
            y: Some(640),
            x2: None,
            y2: None,
            duration_ms: None,
            key_code: None,
            text: None,
        })
        .expect("tap cmd");
        assert_eq!(tap, "input tap 360 640");

        let text = build_remote_input_shell_cmd(&EdgeInputBody {
            host_id: None,
            holder: None,
            kind: "text".to_string(),
            x: None,
            y: None,
            x2: None,
            y2: None,
            duration_ms: None,
            key_code: None,
            text: Some("hello 'world'".to_string()),
        })
        .expect("text cmd");
        assert_eq!(text, "input text 'hello%s'\\''world'\\'''");

        let bad = build_remote_input_shell_cmd(&EdgeInputBody {
            host_id: None,
            holder: None,
            kind: "rm".to_string(),
            x: None,
            y: None,
            x2: None,
            y2: None,
            duration_ms: None,
            key_code: None,
            text: None,
        })
        .expect_err("reject unsupported kind");
        assert_eq!(bad.code, K30ErrorCode::InvalidInput);
    }
}
