//! Team-authenticated discovery and forwarding for shared K30 devices.
//!
//! Unlike the legacy `/relay/<host>/remote` mount (which authenticates with the
//! host's remote access token), these routes authenticate team members with
//! their normal `AuthedUser` Bearer session. Team Server strips any inbound
//! `x-xiya-team-*` headers and injects the trusted member identity before
//! forwarding to the host. Tokens are never placed in URLs.

use std::collections::HashMap;
use std::net::SocketAddr;

use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, OriginalUri, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Map, Value};

use crate::api::extract_actor_ip_from_headers;
use crate::audit;
use crate::auth::AuthedUser;
use crate::rbac;
use crate::relay::{self, TeamRelayIdentity};
use crate::state::AppState;

const EDGE_DB_ID_MAX_LEN: usize = 64;

fn edge_error(status: StatusCode, code: &str, message: &str) -> Response {
    let mut response = (
        status,
        Json(json!({
            "ok": false,
            "error": { "code": code, "message": message }
        })),
    )
        .into_response();
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap_or_else(|_| "no-store".parse().unwrap()));
    response
}

fn is_valid_edge_db_id(db_id: &str) -> bool {
    !db_id.is_empty()
        && db_id.len() <= EDGE_DB_ID_MAX_LEN
        && db_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn normalized_edge_ws_rest(raw: &str) -> Option<(String, String, String)> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('\\') {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|part| !part.is_empty()).collect();
    let (db_id, channel) = match parts.as_slice() {
        ["edge", db_id, channel] => (*db_id, *channel),
        [db_id, channel] => (*db_id, *channel),
        _ => return None,
    };
    if !is_valid_edge_db_id(db_id) {
        return None;
    }
    if channel != "video" && channel != "touch" {
        return None;
    }
    Some((
        format!("edge/{db_id}/{channel}"),
        db_id.to_string(),
        channel.to_string(),
    ))
}

fn validate_edge_http_rest(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('\\')
        || trimmed.contains("//")
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn query_host_id(query: &HashMap<String, String>) -> Result<String, Response> {
    if query.len() != 1 || !query.contains_key("hostId") {
        return Err(edge_error(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "云手机中继接口仅支持单个 hostId 查询参数",
        ));
    }
    let host_id = query
        .get("hostId")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    match host_id {
        Some(host_id) => Ok(host_id),
        None => Err(edge_error(
            StatusCode::BAD_REQUEST,
            "missing_host_id",
            "缺少目标云手机宿主机 hostId",
        )),
    }
}

/// Extract the member's trusted identity headers from a sanitized header map.
/// The external header map has already had all `x-xiya-team-*` keys removed.
fn team_headers(user: &crate::auth::User) -> Vec<(&'static str, String)> {
    vec![
        ("x-xiya-team-user-id", user.id.clone()),
        ("x-xiya-team-username", user.username.clone()),
        ("x-xiya-team-role", user.role.clone()),
    ]
}

fn build_edge_headers(headers: &HeaderMap, user: &crate::auth::User) -> Value {
    let mut value = relay::forwarded_headers(headers);
    let Some(object) = value.as_object_mut() else {
        return Value::Object(Map::new());
    };
    // A relayed member's team bearer token / remote cookie must not be copied
    // into the host's remote console. Host auth uses the trusted identity.
    object.remove("authorization");
    object.remove("cookie");
    object.remove("origin");
    object.remove("referer");
    for (name, header_value) in team_headers(user) {
        object.insert(name.to_string(), Value::String(header_value));
    }
    // Host POST routes enforce the existing CSRF guard; Team Server is the
    // authenticated caller and explicitly marks forwarded writes.
    object.insert(
        "x-requested-with".to_string(),
        Value::String("XiyaRemote".to_string()),
    );
    value
}

/// `GET /api/v1/relay/edge/hosts` — online hosts that explicitly share K30
/// devices. Response contains no LAN URLs, IPs, proxy credentials, or tokens.
pub(crate) async fn relay_edge_hosts(
    _authed: AuthedUser,
    State(state): State<AppState>,
) -> Response {
    let hosts = state.relay.edge_hosts();
    let mut response = Json(json!({ "hosts": hosts })).into_response();
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap_or_else(|_| "no-store".parse().unwrap()));
    response
}

/// `ANY /api/v1/relay/edge/:relay_host_id/*rest` — authenticated member HTTP
/// forwarding to `/remote/api/edge/*rest` on the host.
pub(crate) async fn relay_edge_http(
    authed: AuthedUser,
    State(state): State<AppState>,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(_uri): OriginalUri,
    Path(params): Path<HashMap<String, String>>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let relay_host_id = params.get("relay_host_id").cloned().unwrap_or_default();
    if !relay::is_valid_host_id(&relay_host_id) {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_host_id", "中继宿主机标识无效");
    }
    let Some(handle) = state.relay.resolve(&relay_host_id) else {
        return edge_error(StatusCode::NOT_FOUND, "host_offline", "目标宿主机当前离线");
    };
    let edge_host_id = match query_host_id(&query) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if !relay::is_valid_host_id(&edge_host_id) {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_host_id", "云手机宿主机标识无效");
    }
    if handle.shared_edge_host(&edge_host_id).is_none() {
        return edge_error(
            StatusCode::FORBIDDEN,
            "edge_host_not_shared",
            "目标云手机宿主机未通过该中继宿主机共享",
        );
    }
    let raw_rest = params.get("rest").cloned().unwrap_or_default();
    let Some(rest) = validate_edge_http_rest(&raw_rest) else {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_edge_path", "云手机接口路径无效");
    };
    if rbac::is_viewer(&authed.user) && !matches!(method, Method::GET | Method::HEAD) {
        return edge_error(
            StatusCode::FORBIDDEN,
            "REMOTE_ROLE_FORBIDDEN",
            "当前团队角色为只读（viewer），禁止执行远程 K30 写操作",
        );
    }
    if body.len() > 2 * 1024 * 1024 {
        return edge_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large", "请求体过大");
    }

    let forward_body = if matches!(
        method,
        Method::GET | Method::HEAD | Method::OPTIONS
    ) || body.is_empty()
    {
        body
    } else {
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => {
                return edge_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_json",
                    "请求体不是合法 JSON",
                );
            }
        };
        let Value::Object(mut map) = value else {
            return edge_error(
                StatusCode::BAD_REQUEST,
                "invalid_body",
                "请求体必须为 JSON 对象",
            );
        };
        if let Some(existing) = map.get("hostId") {
            if existing.as_str().map(str::trim) != Some(edge_host_id.as_str()) {
                return edge_error(
                    StatusCode::BAD_REQUEST,
                    "host_id_mismatch",
                    "请求体 hostId 必须与查询参数一致",
                );
            }
        }
        map.insert(
            "hostId".to_string(),
            Value::String(edge_host_id.clone()),
        );
        match serde_json::to_vec(&Value::Object(map)) {
            Ok(bytes) => Bytes::from(bytes),
            Err(_) => {
                return edge_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_body",
                    "请求体无法序列化",
                );
            }
        }
    };
    let path = format!("/remote/api/edge/{rest}?hostId={edge_host_id}");
    let headers_json = build_edge_headers(&headers, &authed.user);
    let peer_ip = connect_info.map(|ConnectInfo(addr)| addr.ip());
    let actor_ip = extract_actor_ip_from_headers(&headers, peer_ip);

    if let Some((action, target_id)) = audit_action_for(&rest, &method) {
        let ctx = audit::RequestContext {
            actor_ip: actor_ip.clone(),
            device_name: None,
        };
        let conn = match state.conn() {
            Ok(conn) => conn,
            Err(error) => {
                eprintln!("[relay-edge] audit connection failed: {error:?}");
                return edge_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "audit_failed",
                    "无法写入团队审计日志",
                );
            }
        };
        let detail = json!({
            "relayHostId": relay_host_id,
            "edgeHostId": edge_host_id,
            "method": method.as_str(),
            "path": rest,
        });
        if let Err(error) =
            audit::record_ctx(&conn, action, Some(&authed.user), Some(&target_id), Some(detail), &ctx)
        {
            eprintln!("[relay-edge] audit write failed action={action}: {error:?}");
            return edge_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "audit_failed",
                "无法写入团队审计日志",
            );
        }
    }

    relay::forward_http_request(
        &state,
        &relay_host_id,
        &method,
        path,
        headers_json,
        actor_ip,
        &forward_body,
        relay::forwarded_proto_is_https(&headers),
    )
    .await
}

fn audit_action_for(rest: &str, method: &Method) -> Option<(&'static str, String)> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return None;
    }
    let parts: Vec<&str> = rest.trim_matches('/').split('/').collect();
    let db_id = if parts.len() >= 3 && parts[0] == "instances" && is_valid_edge_db_id(parts[1]) {
        Some(parts[1].to_string())
    } else {
        None
    };
    let action = match parts.as_slice() {
        ["instances", _, "action"] => "edge_instance_action",
        ["instances", _, "proxy"] => "edge_proxy_set",
        ["instances", _, "proxy", "from-xiya"] => "edge_proxy_set",
        ["instances", _, "proxy", "stop"] => "edge_proxy_stop",
        ["instances", _, "proxy", "probe"] => "edge_proxy_probe",
        ["instances", _, "lock"] => "edge_lock",
        ["instances", _, "unlock"] => "edge_unlock",
        ["instances", _, "input"] => "edge_input",
        ["instances", _, "screenshot"] => "edge_screenshot",
        _ => "edge_relay_write",
    };
    Some((action, db_id.unwrap_or_else(|| "relay-edge".to_string())))
}

/// `GET /api/v1/relay/edge/:relay_host_id/ws/*rest` — ordered binary stream
/// relay for K30 video/touch WebSockets. Requires the member's Bearer token in
/// the `Authorization` header (never in the URL).
pub(crate) async fn relay_edge_ws(
    authed: AuthedUser,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    OriginalUri(_uri): OriginalUri,
    Path(params): Path<HashMap<String, String>>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let relay_host_id = params.get("relay_host_id").cloned().unwrap_or_default();
    if !relay::is_valid_host_id(&relay_host_id) {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_host_id", "中继宿主机标识无效");
    }
    let Some(handle) = state.relay.resolve(&relay_host_id) else {
        return edge_error(StatusCode::NOT_FOUND, "host_offline", "目标宿主机当前离线");
    };
    let edge_host_id = match query_host_id(&query) {
        Ok(value) => value,
        Err(response) => return response,
    };
    if !relay::is_valid_host_id(&edge_host_id) {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_host_id", "云手机宿主机标识无效");
    }
    if handle.shared_edge_host(&edge_host_id).is_none() {
        return edge_error(
            StatusCode::FORBIDDEN,
            "edge_host_not_shared",
            "目标云手机宿主机未通过该中继宿主机共享",
        );
    }
    let Some((normalized_rest, _db_id, channel)) =
        normalized_edge_ws_rest(params.get("rest").map(String::as_str).unwrap_or_default())
    else {
        return edge_error(StatusCode::BAD_REQUEST, "invalid_edge_path", "云手机流通道路径无效");
    };
    if !handle.supports_ordered() {
        return edge_error(
            StatusCode::CONFLICT,
            "ordered_stream_unsupported",
            "宿主机尚不支持 ws_bin_v2 有序流，请升级宿主机桌面端后重试",
        );
    }
    if rbac::is_viewer(&authed.user) && channel == "touch" {
        return edge_error(
            StatusCode::FORBIDDEN,
            "REMOTE_ROLE_FORBIDDEN",
            "当前团队角色为只读（viewer），仅可观看画面，禁止建立触控写通道",
        );
    }

    let path = format!("/remote/ws/{normalized_rest}?hostId={edge_host_id}");
    let mut headers_json = relay::forwarded_headers(&headers);
    if let Some(object) = headers_json.as_object_mut() {
        object.remove("authorization");
        object.remove("cookie");
        object.remove("origin");
        object.remove("referer");
    }
    let identity = TeamRelayIdentity {
        user_id: authed.user.id.clone(),
        username: authed.user.username.clone(),
        role: authed.user.role.clone(),
    };
    let relay = state.relay.clone();
    eprintln!(
        "[relay-edge] ws open relayHostId={relay_host_id} edgeHostId={edge_host_id} channel={channel} user={} role={}",
        identity.username, identity.role
    );
    ws.on_upgrade(move |socket| {
        relay::public_ws(
            socket,
            relay,
            relay_host_id,
            path,
            headers_json,
            true,
            Some(identity),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ws_rest_requires_edge_db_and_channel() {
        assert_eq!(
            normalized_edge_ws_rest("edge/EDGE1/video"),
            Some(("edge/EDGE1/video".to_string(), "EDGE1".to_string(), "video".to_string()))
        );
        assert_eq!(
            normalized_edge_ws_rest("EDGE1/touch"),
            Some(("edge/EDGE1/touch".to_string(), "EDGE1".to_string(), "touch".to_string()))
        );
        assert!(normalized_edge_ws_rest("edge/../video").is_none());
        assert!(normalized_edge_ws_rest("edge/EDGE1/audio").is_none());
        assert!(normalized_edge_ws_rest("edge/EDGE1").is_none());
        assert!(normalized_edge_ws_rest("").is_none());
    }

    #[test]
    fn audit_action_maps_critical_edge_writes() {
        assert_eq!(
            audit_action_for("instances/EDGE1/action", &Method::POST),
            Some(("edge_instance_action", "EDGE1".to_string()))
        );
        assert_eq!(
            audit_action_for("instances/EDGE1/proxy/from-xiya", &Method::POST),
            Some(("edge_proxy_set", "EDGE1".to_string()))
        );
        assert_eq!(
            audit_action_for("instances/EDGE1/proxy/probe", &Method::POST),
            Some(("edge_proxy_probe", "EDGE1".to_string()))
        );
        assert_eq!(
            audit_action_for("instances/EDGE1/unlock", &Method::POST),
            Some(("edge_unlock", "EDGE1".to_string()))
        );
        assert_eq!(audit_action_for("instances/EDGE1/action", &Method::GET), None);
    }
}
