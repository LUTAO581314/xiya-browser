//! Member-side client for shared K30 hosts reached through Team Server's
//! `/api/v1/relay/edge/*` endpoints.
//!
//! Logical host ids have the form `relay::<relayHostId>::<edgeHostId>`.
//! Every request uses the logged-in team's Bearer token in the Authorization
//! header; no token is ever placed in a URL. The Team Server validates team
//! membership and the host's explicit sharing opt-in.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::models::{K30Error, K30ErrorCode, K30HostConfig};
use crate::AppContext;

pub const RELAY_HOST_PREFIX: &str = "relay::";
pub const REQUIRED_TEAM_SERVER_VERSION: &str = "0.8.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayHostRef {
    pub relay_host_id: String,
    pub edge_host_id: String,
}

#[derive(Debug, Clone)]
pub struct TeamSession {
    pub server_url: String,
    pub token: String,
    pub role: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamRelayHostsResult {
    pub logged_in: bool,
    pub hosts: Vec<K30HostConfig>,
    pub upgrade_required: bool,
    pub server_version: Option<String>,
    pub required_version: String,
    pub message: Option<String>,
}

fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn logical_relay_host_id(relay_host_id: &str, edge_host_id: &str) -> Option<String> {
    if !valid_component(relay_host_id) || !valid_component(edge_host_id) {
        return None;
    }
    Some(format!(
        "{RELAY_HOST_PREFIX}{relay_host_id}::{edge_host_id}"
    ))
}

pub fn parse_relay_host_id(raw: &str) -> Option<RelayHostRef> {
    let rest = raw.trim().strip_prefix(RELAY_HOST_PREFIX)?;
    let mut parts = rest.splitn(3, "::");
    let relay_host_id = parts.next()?;
    let edge_host_id = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if !valid_component(relay_host_id) || !valid_component(edge_host_id) {
        return None;
    }
    Some(RelayHostRef {
        relay_host_id: relay_host_id.to_string(),
        edge_host_id: edge_host_id.to_string(),
    })
}

pub fn is_relay_host_id(raw: &str) -> bool {
    parse_relay_host_id(raw).is_some()
}

pub(crate) fn team_session(ctx: &AppContext) -> Result<Option<TeamSession>, K30Error> {
    let session = ctx
        .read(|state| {
            Ok(if !state.team.enabled
                || state.team.session_token.trim().is_empty()
                || state.team.server_url.trim().is_empty()
            {
                None
            } else {
                Some(TeamSession {
                    server_url: state.team.server_url.trim().trim_end_matches('/').to_string(),
                    token: state.team.session_token.trim().to_string(),
                    role: state.team.role.trim().to_string(),
                    username: state.team.username.trim().to_string(),
                })
            })
        })
        .map_err(|err| K30Error::storage(format!("读取团队登录状态失败: {err}")))?;
    Ok(session)
}

fn http_client() -> Result<reqwest::Client, K30Error> {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(35))
        .build()
        .map_err(|err| K30Error::network(format!("创建团队中继客户端失败: {err}")))
}

fn map_relay_error(status: reqwest::StatusCode, value: &Value, fallback: &str) -> K30Error {
    let error = value.get("error");
    let code = error
        .and_then(|error| error.get("code"))
        .and_then(Value::as_str)
        .filter(|code| !code.is_empty())
        .unwrap_or("");
    let message = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or_else(|| error.and_then(Value::as_str))
        .unwrap_or(fallback);
    match code {
        "REMOTE_ROLE_FORBIDDEN" => {
            K30Error::new(K30ErrorCode::RemoteRoleForbidden, message)
        }
        "REMOTE_ADMIN_REQUIRED" => K30Error::new(K30ErrorCode::RemoteAdminRequired, message),
        "EDGE_RELAY_UNSUPPORTED" => {
            K30Error::new(K30ErrorCode::EdgeRelayUnsupported, message)
        }
        "EDGE_LOCK_CONFLICT" => K30Error::new(K30ErrorCode::EdgeLockConflict, message),
        "ordered_stream_unsupported" | "team_server_upgrade_required" => {
            K30Error::new(K30ErrorCode::TeamRelayUpgradeRequired, message)
        }
        "host_offline" => K30Error::new(
            K30ErrorCode::HostNotFound,
            format!("团队中继宿主机离线: {message}"),
        ),
        "edge_host_not_shared" | "EDGE_RELAY_NOT_SHARED" | "missing_host_id" => {
            K30Error::invalid_input(message)
        }
        _ if status == reqwest::StatusCode::UNAUTHORIZED => {
            K30Error::new(K30ErrorCode::Network, "团队登录已失效，请重新登录 Team Server")
        }
        _ => K30Error::new(
            K30ErrorCode::Network,
            format!("团队中继请求失败（HTTP {}）: {message}", status.as_u16()),
        ),
    }
}

async fn parse_response(response: reqwest::Response) -> Result<Value, K30Error> {
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| K30Error::network(format!("读取团队中继响应失败: {err}")))?;
    let value = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        return Err(map_relay_error(status, &value, "团队中继请求被拒绝"));
    }
    if value.is_null() {
        return Err(K30Error::invalid_response("团队中继返回了无效 JSON"));
    }
    Ok(value)
}

async fn health_version(client: &reqwest::Client, base_url: &str) -> Option<String> {
    let response = match client
        .get(format!("{base_url}/health"))
        .timeout(Duration::from_secs(5))
        .send()
        .await
    {
        Ok(response) => response,
        Err(_) => return None,
    };
    let value = match response.json::<Value>().await {
        Ok(value) => value,
        Err(_) => return None,
    };
    value
        .get("version")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Fetch online shared K30 hosts for the current team login.
/// Old Team Server versions (< 0.8.0) are reported as a structured upgrade
/// requirement instead of a silent failure.
pub async fn list_relay_hosts(ctx: &AppContext) -> Result<TeamRelayHostsResult, K30Error> {
    let empty = |logged_in: bool,
                 upgrade_required: bool,
                 server_version: Option<String>,
                 message: Option<String>| TeamRelayHostsResult {
        logged_in,
        hosts: Vec::new(),
        upgrade_required,
        server_version,
        required_version: REQUIRED_TEAM_SERVER_VERSION.to_string(),
        message,
    };
    let Some(session) = team_session(ctx)? else {
        return Ok(empty(false, false, None, None));
    };
    let client = http_client()?;
    let discovery_url = format!("{}/api/v1/relay/edge/hosts", session.server_url);
    let response = client
        .get(&discovery_url)
        .bearer_auth(&session.token)
        .send()
        .await
        .map_err(|err| K30Error::network(format!("连接 Team Server 失败: {err}")))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        let version = health_version(&client, &session.server_url).await;
        let message = match &version {
            Some(version) => format!(
                "团队中继云手机需要 Team Server v{REQUIRED_TEAM_SERVER_VERSION}，当前服务端为 v{version}，请先升级 Team Server"
            ),
            None => format!(
                "团队中继云手机需要 Team Server v{REQUIRED_TEAM_SERVER_VERSION}，当前服务端不支持该接口，请先升级 Team Server"
            ),
        };
        return Ok(empty(true, true, version, Some(message)));
    }
    let value = parse_response(response).await?;
    let mut hosts = Vec::new();
    if let Some(items) = value.get("hosts").and_then(Value::as_array) {
        for item in items {
            let Some(relay_host_id) = item
                .get("relayHostId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| valid_component(value))
            else {
                continue;
            };
            let owner_username = item
                .get("ownerUsername")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("team")
                .to_string();
            let supports_ordered = item
                .get("supportsOrderedStream")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let Some(shared) = item.get("sharedEdgeHosts").and_then(Value::as_array) else {
                continue;
            };
            for edge in shared {
                let Some(edge_host_id) = edge
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| valid_component(value))
                else {
                    continue;
                };
                let Some(logical_id) = logical_relay_host_id(relay_host_id, edge_host_id) else {
                    continue;
                };
                let name = edge
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .unwrap_or(edge_host_id)
                    .to_string();
                let instance_count = edge
                    .get("instanceCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                hosts.push(K30HostConfig {
                    id: logical_id.clone(),
                    name,
                    base_url: format!("relay://{relay_host_id}/{edge_host_id}"),
                    note: format!("中继 · @{owner_username} · {instance_count} 台"),
                    is_default: false,
                    share_via_relay: true,
                    mode: Some("team_relay".to_string()),
                    owner_username: Some(owner_username.clone()),
                    supports_ordered_stream: Some(supports_ordered),
                    relay_host_id: Some(relay_host_id.to_string()),
                    edge_host_id: Some(edge_host_id.to_string()),
                });
            }
        }
    }
    Ok(TeamRelayHostsResult {
        logged_in: true,
        hosts,
        upgrade_required: false,
        server_version: None,
        required_version: REQUIRED_TEAM_SERVER_VERSION.to_string(),
        message: None,
    })
}

pub async fn relay_request(
    ctx: &AppContext,
    target: &RelayHostRef,
    method: reqwest::Method,
    path_suffix: &str,
    extra_query: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Value, K30Error> {
    let Some(session) = team_session(ctx)? else {
        return Err(K30Error::new(
            K30ErrorCode::Network,
            "请先在团队管理中连接 Team Server 并登录",
        ));
    };
    let client = http_client()?;
    let mut url = reqwest::Url::parse(&format!(
        "{}/api/v1/relay/edge/{}{}",
        session.server_url, target.relay_host_id, path_suffix
    ))
    .map_err(|err| K30Error::invalid_input(format!("团队中继地址无效: {err}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("hostId", &target.edge_host_id);
        for (name, value) in extra_query {
            pairs.append_pair(name, value);
        }
    }
    let mut request = client
        .request(method, url)
        .bearer_auth(&session.token);
    if let Some(body) = body {
        let mut body = body.clone();
        if let Some(object) = body.as_object_mut() {
            object
                .entry("hostId".to_string())
                .or_insert_with(|| Value::String(target.edge_host_id.clone()));
        }
        request = request.json(&body);
    }
    let response = request
        .send()
        .await
        .map_err(|err| K30Error::network(format!("团队中继请求失败: {err}")))?;
    parse_response(response).await
}

pub async fn relay_request_data(
    ctx: &AppContext,
    target: &RelayHostRef,
    method: reqwest::Method,
    path_suffix: &str,
    extra_query: &[(&str, &str)],
    body: Option<&Value>,
) -> Result<Value, K30Error> {
    let value = relay_request(ctx, target, method, path_suffix, extra_query, body).await?;
    Ok(value.get("data").cloned().unwrap_or(value))
}

pub async fn relay_host_supports_ordered(
    ctx: &AppContext,
    target: &RelayHostRef,
) -> Result<bool, K30Error> {
    let result = list_relay_hosts(ctx).await?;
    if result.upgrade_required {
        return Err(K30Error::new(
            K30ErrorCode::TeamRelayUpgradeRequired,
            result
                .message
                .unwrap_or_else(|| format!("需要 Team Server v{REQUIRED_TEAM_SERVER_VERSION}")),
        ));
    }
    let logical_id = logical_relay_host_id(&target.relay_host_id, &target.edge_host_id)
        .ok_or_else(|| K30Error::invalid_input("团队中继宿主机标识无效"))?;
    let host = result
        .hosts
        .iter()
        .find(|host| host.id == logical_id)
        .ok_or_else(|| K30Error::host_not_found("团队共享云手机宿主机不在线或未共享"))?;
    Ok(host.supports_ordered_stream.unwrap_or(false))
}

/// Inspect the current touch lease holder (display username) for one instance.
pub async fn relay_lock_holder(
    ctx: &AppContext,
    target: &RelayHostRef,
    db_id: &str,
) -> Result<Option<String>, K30Error> {
    let overview = relay_request_data(
        ctx,
        target,
        reqwest::Method::GET,
        "/host/status",
        &[],
        None,
    )
    .await?;
    let Some(instances) = overview.get("instances").and_then(Value::as_array) else {
        return Ok(None);
    };
    let holder = instances
        .iter()
        .find(|instance| {
            instance
                .get("db_id")
                .or_else(|| instance.get("dbId"))
                .and_then(Value::as_str)
                == Some(db_id)
        })
        .and_then(|instance| instance.get("lockHolder"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    Ok(holder)
}

pub async fn relay_unlock(
    ctx: &AppContext,
    target: &RelayHostRef,
    db_id: &str,
) -> Result<(), K30Error> {
    let _ = relay_request(
        ctx,
        target,
        reqwest::Method::POST,
        &format!("/instances/{db_id}/unlock"),
        &[],
        Some(&serde_json::json!({})),
    )
    .await?;
    Ok(())
}

pub fn relay_ws_url(
    session: &TeamSession,
    target: &RelayHostRef,
    db_id: &str,
    channel: &str,
) -> Result<String, K30Error> {
    if !valid_component(db_id) || !matches!(channel, "video" | "touch") {
        return Err(K30Error::invalid_input("投屏通道参数无效"));
    }
    let ws_base = if let Some(rest) = session.server_url.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = session.server_url.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err(K30Error::invalid_input("团队服务端地址必须以 http:// 或 https:// 开头"));
    };
    Ok(format!(
        "{ws_base}/api/v1/relay/edge/{}/ws/edge/{db_id}/{channel}?hostId={}",
        target.relay_host_id, target.edge_host_id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use axum::routing::get;
    use axum::{Json as AxumJson, Router};
    use tokio::net::TcpListener;

    fn test_context(server_url: &str, token: &str) -> AppContext {
        let mut state = crate::storage::default_state();
        state.team.enabled = true;
        state.team.server_url = server_url.to_string();
        state.team.session_token = token.to_string();
        state.team.role = "operator".to_string();
        state.team.username = "edge-op".to_string();
        AppContext {
            data_dir: std::env::temp_dir().join(format!(
                "xiya-relay-test-{}",
                uuid::Uuid::new_v4()
            )),
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: Default::default(),
            profile_lifecycle: Default::default(),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        }
    }

    #[test]
    fn logical_ids_round_trip_and_reject_traversal() {
        let logical = logical_relay_host_id("office-pc", "k30-a").expect("valid id");
        assert_eq!(logical, "relay::office-pc::k30-a");
        let parsed = parse_relay_host_id(&logical).expect("parse");
        assert_eq!(parsed.relay_host_id, "office-pc");
        assert_eq!(parsed.edge_host_id, "k30-a");
        assert!(is_relay_host_id(&logical));
        assert!(parse_relay_host_id("relay::../etc::k30").is_none());
        assert!(parse_relay_host_id("relay::office-pc::").is_none());
        assert!(parse_relay_host_id("office-pc").is_none());
        assert!(logical_relay_host_id("office pc", "k30-a").is_none());
    }

    #[test]
    fn ws_url_uses_bearer_compatible_endpoint_without_token() {
        let session = TeamSession {
            server_url: "https://team.example.com".to_string(),
            token: "secret-token".to_string(),
            role: "operator".to_string(),
            username: "alice".to_string(),
        };
        let target = RelayHostRef {
            relay_host_id: "office-pc".to_string(),
            edge_host_id: "k30-a".to_string(),
        };
        let url = relay_ws_url(&session, &target, "EDGE1", "video").expect("ws url");
        assert_eq!(
            url,
            "wss://team.example.com/api/v1/relay/edge/office-pc/ws/edge/EDGE1/video?hostId=k30-a"
        );
        assert!(!url.contains("secret-token"));
        assert!(relay_ws_url(&session, &target, "EDGE1", "audio").is_err());
    }

    #[tokio::test]
    async fn old_team_server_071_returns_structured_upgrade_requirement() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind old server");
        let addr = listener.local_addr().expect("addr");
        let router = Router::new()
            .route(
                "/api/v1/relay/edge/hosts",
                get(|| async { (reqwest::StatusCode::NOT_FOUND, "") }),
            )
            .route(
                "/health",
                get(|| async {
                    AxumJson(serde_json::json!({
                        "version": "0.7.1",
                        "bootstrapped": true
                    }))
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let ctx = test_context(&format!("http://{addr}"), "team-token");
        let result = list_relay_hosts(&ctx).await.expect("structured result");
        assert!(result.logged_in);
        assert!(result.upgrade_required);
        assert!(result.hosts.is_empty());
        assert_eq!(result.server_version.as_deref(), Some("0.7.1"));
        assert_eq!(result.required_version, "0.8.0");
        assert!(result
            .message
            .unwrap_or_default()
            .contains("Team Server v0.8.0"));
        server.abort();
    }
}
