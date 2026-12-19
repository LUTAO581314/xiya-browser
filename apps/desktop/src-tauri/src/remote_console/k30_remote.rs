//! 远程监工台的 K30 边缘实机团队接入路由（`/remote/api/edge/*`）。
//!
//! - 全部接口复用既有 `check_auth`（口令/会话 Cookie）鉴权；写操作同时受 `post_csrf_middleware` 保护。
//! - 经 Team Server 反向中继（`/relay/<hostId>/remote/api/edge/*`）时自动生效，无需暴露 `18182`/`18185` 到公网。
//! - 当主机启用了团队协作且当前登录角色为 `viewer` 时，拒绝写操作（`403`）。
//! - 内置内存级设备独占锁（默认 TTL 90s），防止多名远程成员同时操作同一台 K30 实例。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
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

use super::{check_auth, error_response, json_response, parse_body, ServerState};

const DEFAULT_LEASE_TTL_SECS: u64 = 90;
const MAX_LEASE_TTL_SECS: u64 = 600;

/// 远程操作 K30 实例时的轻量独占租约。
#[derive(Debug, Clone)]
pub(super) struct K30Lease {
    pub holder: String,
    pub expires_at: Instant,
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
            .map(|(k, v)| (k.clone(), v.holder.clone()))
            .collect()
    }

    pub fn acquire(
        &self,
        host_id: &str,
        db_id: &str,
        holder: &str,
        ttl_secs: u64,
        now: Instant,
    ) -> Result<u64, String> {
        let ttl = ttl_secs.clamp(15, MAX_LEASE_TTL_SECS);
        let mut map = self
            .leases
            .lock()
            .map_err(|_| "K30 租约锁不可用".to_string())?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            if existing.holder != holder {
                return Err(existing.holder.clone());
            }
        }
        map.insert(
            key,
            K30Lease {
                holder: holder.to_string(),
                expires_at: now + Duration::from_secs(ttl),
            },
        );
        Ok(ttl)
    }

    pub fn release(&self, host_id: &str, db_id: &str, holder: &str, now: Instant) -> Result<(), String> {
        let mut map = self
            .leases
            .lock()
            .map_err(|_| "K30 租约锁不可用".to_string())?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            if existing.holder != holder {
                return Err(existing.holder.clone());
            }
        }
        map.remove(&key);
        Ok(())
    }

    /// 校验调用方是否可以操作目标实例（若被他人持锁则拒绝）。
    pub fn check_allowed(
        &self,
        host_id: &str,
        db_id: &str,
        holder: Option<&str>,
        now: Instant,
    ) -> Result<(), String> {
        let mut map = self
            .leases
            .lock()
            .map_err(|_| "K30 租约锁不可用".to_string())?;
        Self::prune_expired(&mut map, now);
        let key = Self::key(host_id, db_id);
        if let Some(existing) = map.get(&key) {
            let caller = holder.unwrap_or("").trim();
            if caller.is_empty() || existing.holder != caller {
                return Err(existing.holder.clone());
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
}

fn require_write_permission(ctx: &AppContext) -> Result<(), Response> {
    let role_opt = ctx
        .read(|state| {
            if !state.team.enabled {
                return Ok(None);
            }
            Ok(Some(state.team.role.clone()))
        })
        .unwrap_or(None);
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
        | K30ErrorCode::ProxyClearedRebindFailed => StatusCode::BAD_GATEWAY,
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

fn resolve_client(ctx: &AppContext, host_id: Option<&str>) -> Result<(String, K30Client), Response> {
    let host = resolve_host_in(ctx, host_id).map_err(k30_error_response)?;
    let client = K30Client::new(&host.base_url).map_err(k30_error_response)?;
    Ok((host.id, client))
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

fn audit_edge_op(op: &str, host_id: &str, db_id: &str, holder: Option<&str>, ok: bool) {
    let actor = holder.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("remote");
    eprintln!("[remote_console::k30] op={op} host={host_id} db_id={db_id} actor={actor} ok={ok}");
}

async fn api_edge_hosts(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    match list_hosts_in(&state.ctx) {
        Ok(hosts) => json_response(StatusCode::OK, json!({ "ok": true, "data": hosts })),
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_proxies(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let (host_id, client) = match resolve_client(&state.ctx, query.host_id.as_deref()) {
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
            json_response(StatusCode::OK, json!({ "ok": true, "hostId": host_id, "data": overview }))
        }
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_instances(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<HostQuery>,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let (host_id, client) = match resolve_client(&state.ctx, query.host_id.as_deref()) {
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let (_, client) = match resolve_client(&state.ctx, query.host_id.as_deref()) {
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let (_, client) = match resolve_client(&state.ctx, query.host_id.as_deref()) {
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let (_, client) = match resolve_client(&state.ctx, query.host_id.as_deref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match client.proxy_get(&db_id).await {
        Ok(data) => json_response(StatusCode::OK, json!({ "ok": true, "data": data })),
        Err(err) => k30_error_response(err),
    }
}

async fn api_edge_lock(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
        return response;
    }
    let payload: LockBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let host = match resolve_host_in(&state.ctx, payload.host_id.as_deref()) {
        Ok(h) => h,
        Err(err) => return k30_error_response(err),
    };
    let holder = payload
        .holder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("remote");
    let ttl_secs = payload.ttl_secs.unwrap_or(DEFAULT_LEASE_TTL_SECS);
    match state
        .k30_leases
        .acquire(&host.id, &db_id, holder, ttl_secs, Instant::now())
    {
        Ok(ttl) => {
            audit_edge_op("lock", &host.id, &db_id, Some(holder), true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "holder": holder, "ttlSecs": ttl }),
            )
        }
        Err(owner) => {
            audit_edge_op("lock", &host.id, &db_id, Some(holder), false);
            lock_conflict_response(&owner)
        }
    }
}

async fn api_edge_unlock(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
        return response;
    }
    let payload: LockBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let host = match resolve_host_in(&state.ctx, payload.host_id.as_deref()) {
        Ok(h) => h,
        Err(err) => return k30_error_response(err),
    };
    let holder = payload
        .holder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("remote");
    match state
        .k30_leases
        .release(&host.id, &db_id, holder, Instant::now())
    {
        Ok(()) => {
            audit_edge_op("unlock", &host.id, &db_id, Some(holder), true);
            json_response(StatusCode::OK, json!({ "ok": true }))
        }
        Err(owner) => {
            audit_edge_op("unlock", &host.id, &db_id, Some(holder), false);
            lock_conflict_response(&owner)
        }
    }
}

async fn api_edge_action(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Path(db_id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
        return response;
    }
    let payload: ActionBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (host_id, client) = match resolve_client(&state.ctx, payload.host_id.as_deref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(owner) =
        state
            .k30_leases
            .check_allowed(&host_id, &db_id, payload.holder.as_deref(), Instant::now())
    {
        return lock_conflict_response(&owner);
    }
    let op = format!("action:{:?}", payload.action);
    match client
        .instance_action(payload.action, std::slice::from_ref(&db_id))
        .await
    {
        Ok(data) => {
            audit_edge_op(&op, &host_id, &db_id, payload.holder.as_deref(), true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op(&op, &host_id, &db_id, payload.holder.as_deref(), false);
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
        return response;
    }
    let payload: Value = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let host_id_opt = payload.get("hostId").and_then(Value::as_str);
    let holder_opt = payload.get("holder").and_then(Value::as_str);
    let (host_id, client) = match resolve_client(&state.ctx, host_id_opt) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(owner) = state
        .k30_leases
        .check_allowed(&host_id, &db_id, holder_opt, Instant::now())
    {
        return lock_conflict_response(&owner);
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
            audit_edge_op("proxy_set", &host_id, &db_id, holder_opt, true);
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "data": redact_json_secrets(&data) }),
            )
        }
        Err(err) => {
            audit_edge_op("proxy_set", &host_id, &db_id, holder_opt, false);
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
        return response;
    }
    let payload: ProxyStopBody = match parse_body(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let (host_id, client) = match resolve_client(&state.ctx, payload.host_id.as_deref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(owner) =
        state
            .k30_leases
            .check_allowed(&host_id, &db_id, payload.holder.as_deref(), Instant::now())
    {
        return lock_conflict_response(&owner);
    }
    let legacy = payload.legacy.unwrap_or(false);
    match client.proxy_stop(&db_id, legacy).await {
        Ok(data) => {
            audit_edge_op("proxy_stop", &host_id, &db_id, payload.holder.as_deref(), true);
            json_response(StatusCode::OK, json!({ "ok": true, "data": data }))
        }
        Err(err) => {
            audit_edge_op("proxy_stop", &host_id, &db_id, payload.holder.as_deref(), false);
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
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(response) = require_write_permission(&state.ctx) {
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
    let (host_id, client) = match resolve_client(&state.ctx, payload.host_id.as_deref()) {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    if let Err(owner) =
        state
            .k30_leases
            .check_allowed(&host_id, &db_id, payload.holder.as_deref(), Instant::now())
    {
        return lock_conflict_response(&owner);
    }
    match client.exec_shell(&db_id, &shell_cmd).await {
        Ok(data) => {
            audit_edge_op("input", &host_id, &db_id, payload.holder.as_deref(), true);
            json_response(StatusCode::OK, json!({ "ok": true, "data": data }))
        }
        Err(err) => {
            audit_edge_op("input", &host_id, &db_id, payload.holder.as_deref(), false);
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
