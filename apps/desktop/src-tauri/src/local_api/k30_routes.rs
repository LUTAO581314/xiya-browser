use hyper::StatusCode;
use serde_json::{json, Value};

use super::rest::query_param;
use super::{respond, success, HttpResponse};
use crate::k30::client::K30Client;
use crate::k30::commands::{
    attach_probes_to_instances, attach_probes_to_overview, bind_request_in,
    build_xiya_proxy_request_in, get_proxy_in, list_hosts_in, probe_and_persist_in,
    resolve_host_in, resolve_vpn_node_in, stop_proxy_in, BindingMeta,
};
use crate::k30::egress::{build_relay_exit_request, vpn_node_to_proxy_request};
use crate::k30::models::{
    sanitize_instance_json, K30CreateInstanceInput, K30Error, K30ErrorCode, K30InstanceAction,
    K30ProxyRequest,
};
use crate::AppContext;

fn k30_http_error(err: K30Error) -> HttpResponse {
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
    respond(status, json!({ "ok": false, "error": err.to_value() }))
}

fn take_host_id(query: &str, body: &Value) -> Option<String> {
    query_param(Some(query), "hostId")
        .map(ToString::to_string)
        .or_else(|| body.get("hostId").and_then(Value::as_str).map(ToString::to_string))
}

fn client_for(ctx: &AppContext, host_id: Option<&str>) -> Result<K30Client, K30Error> {
    let host = resolve_host_in(ctx, host_id)?;
    K30Client::new(&host.base_url)
}

fn parse_string_list(body: &Value, key: &str) -> Vec<String> {
    body.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// 处理 `/api/v1/edge/*` 路由，未命中时返回 `None` 交给既有 REST 表处理。
pub(super) async fn handle_edge_rest(
    ctx: &AppContext,
    method: &str,
    parts: &[&str],
    query: &str,
    body: &Value,
) -> Option<HttpResponse> {
    let host_id = take_host_id(query, body);
    let response = match (method, parts) {
        ("GET", ["", "api", "v1", "edge", "hosts"]) => match list_hosts_in(ctx) {
            Ok(hosts) => success(json!(hosts)),
            Err(err) => k30_http_error(err),
        },
        ("GET", ["", "api", "v1", "edge", "host", "status"]) => {
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.host_overview().await {
                    Ok(mut data) => {
                        if let Some(arr) = data.get_mut("instances").and_then(Value::as_array_mut) {
                            for item in arr.iter_mut() {
                                *item = sanitize_instance_json(item);
                            }
                        }
                        attach_probes_to_overview(ctx, host_id.as_deref(), &mut data);
                        success(data)
                    }
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("GET", ["", "api", "v1", "edge", "instances"]) => {
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.list_instances().await {
                    Ok(list) => {
                        let mut sanitized: Vec<Value> =
                            list.iter().map(sanitize_instance_json).collect();
                        attach_probes_to_instances(ctx, host_id.as_deref(), &mut sanitized);
                        success(json!(sanitized))
                    }
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("POST", ["", "api", "v1", "edge", "instances"]) => {
            let input: K30CreateInstanceInput = match serde_json::from_value(body.clone()) {
                Ok(v) => v,
                Err(err) => {
                    return Some(k30_http_error(K30Error::invalid_input(format!(
                        "创建实例参数无效: {err}"
                    ))));
                }
            };
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.create_instance(&input).await {
                    Ok(data) => success(data),
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("POST", ["", "api", "v1", "edge", "instances", "action"]) => {
            let action: K30InstanceAction = match body
                .get("action")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
            {
                Ok(Some(v)) => v,
                _ => {
                    return Some(k30_http_error(K30Error::invalid_input(
                        "缺少或无效的 action 参数",
                    )));
                }
            };
            let db_ids = parse_string_list(body, "dbIds");
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.instance_action(action, &db_ids).await {
                    Ok(data) => success(data),
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("GET", ["", "api", "v1", "edge", "instances", db_id, "adb"]) => {
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.adb_info(db_id).await {
                    Ok(data) => success(data),
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("GET", ["", "api", "v1", "edge", "instances", db_id, "screenshot"]) => {
            match client_for(ctx, host_id.as_deref()) {
                Ok(client) => match client.screenshot_data_url(db_id).await {
                    Ok(data) => success(data),
                    Err(err) => k30_http_error(err),
                },
                Err(err) => k30_http_error(err),
            }
        }
        ("GET", ["", "api", "v1", "edge", "instances", db_id, "proxy"]) => {
            match get_proxy_in(ctx, host_id.as_deref(), db_id).await {
                Ok(data) => success(data),
                Err(err) => k30_http_error(err),
            }
        }
        ("POST", ["", "api", "v1", "edge", "instances", db_id, "proxy"]) => {
            let skip_probe = body
                .get("skipProbe")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let switch_legacy = body
                .get("switchFromLegacy")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let relay_node_id = body
                .get("relayNodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let exit_node_id = body
                .get("exitNodeId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let node_binding = relay_node_id.is_some() || exit_node_id.is_some();
            let (req_res, meta, transit_id): (Result<K30ProxyRequest, K30Error>, BindingMeta, Option<String>) =
                if node_binding {
                    let relay = match relay_node_id.as_deref() {
                        Some(id) => match resolve_vpn_node_in(ctx, id) {
                            Ok(node) => Some(node),
                            Err(err) => return Some(k30_http_error(err)),
                        },
                        None => None,
                    };
                    let exit = match exit_node_id.as_deref() {
                        Some(id) => match resolve_vpn_node_in(ctx, id) {
                            Ok(node) => Some(node),
                            Err(err) => return Some(k30_http_error(err)),
                        },
                        None => None,
                    };
                    let built = match (relay.as_ref(), exit.as_ref()) {
                        (Some(relay), Some(exit)) => build_relay_exit_request(relay, exit),
                        (Some(relay), None) => vpn_node_to_proxy_request(relay),
                        (None, Some(exit)) => vpn_node_to_proxy_request(exit),
                        (None, None) => Err(K30Error::invalid_input(
                            "请提供 relayNodeId 或 exitNodeId",
                        )),
                    };
                    let label = built.as_ref().ok().and_then(|r| r.name.clone());
                    (
                        built,
                        BindingMeta {
                            relay_node_id,
                            exit_node_id,
                            label,
                            ..Default::default()
                        },
                        None,
                    )
                } else if let Some(proxy_id) = body.get("proxyId").and_then(Value::as_str) {
                let transit_id = body.get("transitProxyId").and_then(Value::as_str);
                    (
                        build_xiya_proxy_request_in(
                            ctx,
                            proxy_id,
                            transit_id,
                            parse_string_list(body, "bypassIpList"),
                            parse_string_list(body, "bypassDomainList"),
                        ),
                        BindingMeta {
                            proxy_id: Some(proxy_id.to_string()),
                            label: Some(proxy_id.to_string()),
                            ..Default::default()
                        },
                        transit_id.map(ToString::to_string),
                    )
                } else {
                    let mut clean = body.clone();
                    if let Some(obj) = clean.as_object_mut() {
                        for key in [
                            "hostId",
                            "skipProbe",
                            "switchFromLegacy",
                            "relayNodeId",
                            "exitNodeId",
                        ] {
                            obj.remove(key);
                        }
                    }
                    let built = serde_json::from_value::<K30ProxyRequest>(clean).map_err(|err| {
                        K30Error::invalid_input(format!("代理配置参数无效: {err}"))
                    });
                    let label = built.as_ref().ok().and_then(|r| r.name.clone());
                    (
                        built,
                        BindingMeta {
                            label,
                            ..Default::default()
                        },
                        None,
                    )
                };
            let req = match req_res {
                Ok(r) => r,
                Err(err) => return Some(k30_http_error(err)),
            };
            match bind_request_in(
                ctx,
                host_id.as_deref(),
                db_id,
                req,
                transit_id.as_deref(),
                switch_legacy,
                skip_probe,
                meta,
            )
            .await
            {
                Ok(data) => success(data),
                Err(err) => k30_http_error(err),
            }
        }
        ("POST", ["", "api", "v1", "edge", "instances", db_id, "proxy", "probe"]) => {
            match probe_and_persist_in(ctx, host_id.as_deref(), db_id).await {
                Ok(data) => success(data),
                Err(err) => k30_http_error(err),
            }
        }
        ("POST", ["", "api", "v1", "edge", "instances", db_id, "proxy", "stop"]) => {
            let legacy = body.get("legacy").and_then(Value::as_bool).unwrap_or(false);
            match stop_proxy_in(ctx, host_id.as_deref(), db_id, legacy).await {
                Ok(data) => success(data),
                Err(err) => k30_http_error(err),
            }
        }
        _ => return None,
    };
    Some(response)
}
