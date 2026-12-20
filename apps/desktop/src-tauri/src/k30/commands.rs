use serde_json::{json, Value};
use tauri::{AppHandle, State};
use uuid::Uuid;

use super::client::K30Client;
use super::models::*;
use super::relay_client::{
    self, parse_relay_host_id, relay_request_data, RelayHostRef, TeamRelayHostsResult,
};
use crate::models::ProxyConfig;
use crate::storage::save_state;
use crate::AppContext;

/// 将结构化 K30 错误序列化为 JSON 字符串，供前端无歧义解析 `code`。
fn ipc_err(err: K30Error) -> String {
    serde_json::to_string(&err.to_value()).unwrap_or_else(|_| err.message)
}

/// 生成简短宿主机 ID（`k30-<8hex>`）。
fn generate_host_id() -> String {
    let raw = Uuid::new_v4().simple().to_string();
    format!("k30-{}", &raw[..8])
}

/// 在持锁范围内读取已保存的 K30 宿主机列表。
pub(crate) fn list_hosts_in(ctx: &AppContext) -> Result<Vec<K30HostConfig>, K30Error> {
    let guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_ref()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
    Ok(state.k30_hosts.clone())
}

/// 解析目标宿主机：未指定 `host_id` 时优先取默认项，其次取首项。
pub(crate) fn resolve_host_in(
    ctx: &AppContext,
    host_id: Option<&str>,
) -> Result<K30HostConfig, K30Error> {
    let hosts = list_hosts_in(ctx)?;
    if hosts.is_empty() {
        return Err(K30Error::host_not_found("尚未配置任何 K30 宿主机"));
    }
    let trimmed = host_id.map(str::trim).filter(|s| !s.is_empty());
    match trimmed {
        Some(target) => hosts
            .into_iter()
            .find(|h| h.id == target)
            .ok_or_else(|| K30Error::host_not_found(format!("未找到 K30 宿主机: {target}"))),
        None => hosts
            .iter()
            .find(|h| h.is_default)
            .cloned()
            .or_else(|| hosts.into_iter().next())
            .ok_or_else(|| K30Error::host_not_found("尚未配置任何 K30 宿主机")),
    }
}

/// 新增或更新 K30 宿主机配置并持久化到加密 `state.json`。
pub(crate) fn save_host_in(
    ctx: &AppContext,
    mut input: K30HostConfig,
) -> Result<Vec<K30HostConfig>, K30Error> {
    input.base_url = normalize_base_url(&input.base_url)?;
    input.name = input.name.trim().to_string();
    if input.name.is_empty() {
        return Err(K30Error::invalid_input("宿主机名称不能为空"));
    }
    input.note = input.note.trim().to_string();
    input.id = input.id.trim().to_string();
    if input.id.is_empty() {
        input.id = generate_host_id();
    }
    // Relay host view fields are never persisted into the local direct-host
    // configuration. Only the explicit sharing opt-in is stored.
    input.mode = None;
    input.owner_username = None;
    input.supports_ordered_stream = None;
    input.relay_host_id = None;
    input.edge_host_id = None;

    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let mut hosts = state.k30_hosts.clone();
    if let Some(pos) = hosts.iter().position(|h| h.id == input.id) {
        hosts[pos] = input.clone();
    } else {
        hosts.push(input.clone());
    }

    if input.is_default || hosts.iter().all(|h| !h.is_default) {
        let default_id = if input.is_default {
            input.id.clone()
        } else {
            hosts[0].id.clone()
        };
        for host in &mut hosts {
            host.is_default = host.id == default_id;
        }
    }

    let mut next_state = state.clone();
    next_state.k30_hosts = hosts.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 K30 宿主机配置失败: {err}")))?;
    *state = next_state;
    Ok(hosts)
}

/// 删除指定 K30 宿主机配置并保持默认项有效。
pub(crate) fn delete_host_in(
    ctx: &AppContext,
    host_id: &str,
) -> Result<Vec<K30HostConfig>, K30Error> {
    let target = host_id.trim();
    if target.is_empty() {
        return Err(K30Error::invalid_input("host_id 不能为空"));
    }

    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let before = state.k30_hosts.len();
    let mut hosts: Vec<K30HostConfig> = state
        .k30_hosts
        .iter()
        .filter(|h| h.id != target)
        .cloned()
        .collect();
    if hosts.len() == before {
        return Err(K30Error::host_not_found(format!("未找到 K30 宿主机: {target}")));
    }
    if !hosts.is_empty() && hosts.iter().all(|h| !h.is_default) {
        hosts[0].is_default = true;
    }

    let mut next_state = state.clone();
    next_state.k30_hosts = hosts.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 K30 宿主机配置失败: {err}")))?;
    *state = next_state;
    Ok(hosts)
}

/// 将前端构建的中转请求（例如 VPN 订阅节点）转为 K30 `transit` 结构。
pub(crate) fn proxy_request_to_transit(
    req: &K30ProxyRequest,
) -> Result<K30ProxyTransit, K30Error> {
    if req.transit.is_some() {
        return Err(K30Error::invalid_input("中转节点不能再嵌套 transit"));
    }
    let proxy_type = req
        .proxy_type
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| K30Error::invalid_input("中转节点必须提供结构化 proxyType/server/port"))?;
    let server = req
        .server
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| K30Error::invalid_input("中转节点必须提供结构化 proxyType/server/port"))?;
    let port = req
        .port
        .filter(|value| *value > 0)
        .ok_or_else(|| K30Error::invalid_input("中转节点必须提供结构化 proxyType/server/port"))?;
    if req.proxy_url.is_some() {
        return Err(K30Error::invalid_input("中转节点不支持 proxyUrl，请使用结构化字段"));
    }
    let mapped_type = super::models::map_proxy_type(proxy_type)?;
    Ok(K30ProxyTransit {
        name: req.name.clone(),
        proxy_type: mapped_type,
        server: server.to_string(),
        port,
        extra: req.extra.clone(),
    })
}

/// 从 Xiya 已保存代理库构建 K30 `cbs_proxy_set` 请求（不跨 `.await` 持锁）。
/// 出口凭据始终从加密状态读取；可选 `transit_request` 允许前端传入 VPN 订阅节点作为中转。
pub(crate) fn build_xiya_proxy_request_with_transit_in(
    ctx: &AppContext,
    proxy_id: &str,
    transit_proxy_id: Option<&str>,
    transit_request: Option<&K30ProxyRequest>,
    bypass_ip_list: Vec<String>,
    bypass_domain_list: Vec<String>,
) -> Result<K30ProxyRequest, K30Error> {
    let effective_transit_id = transit_proxy_id.map(str::trim).filter(|s| !s.is_empty());
    if effective_transit_id.is_some() && transit_request.is_some() {
        return Err(K30Error::invalid_input(
            "不能同时指定 Xiya 中转节点与自定义中转请求",
        ));
    }
    let (exit, transit): (ProxyConfig, Option<ProxyConfig>) = {
        let guard = ctx
            .persisted
            .lock()
            .map_err(|_| K30Error::storage("状态锁不可用"))?;
        let state = guard
            .as_ref()
            .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
        let exit = state
            .proxies
            .iter()
            .find(|p| p.id == proxy_id)
            .cloned()
            .ok_or_else(|| K30Error::invalid_input(format!("未找到出口代理节点: {proxy_id}")))?;
        let transit = match effective_transit_id {
            Some(tid) => Some(
                state
                    .proxies
                    .iter()
                    .find(|p| p.id == tid)
                    .cloned()
                    .ok_or_else(|| K30Error::invalid_input(format!("未找到中转代理节点: {tid}")))?,
            ),
            None => None,
        };
        (exit, transit)
    };
    let mut request =
        proxy_config_to_k30_request(&exit, transit.as_ref(), bypass_ip_list, bypass_domain_list)?;
    if let Some(transit_req) = transit_request {
        validate_k30_proxy_request(transit_req)?;
        request.transit = Some(proxy_request_to_transit(transit_req)?);
    }
    Ok(request)
}

pub(crate) fn build_xiya_proxy_request_in(
    ctx: &AppContext,
    proxy_id: &str,
    transit_proxy_id: Option<&str>,
    bypass_ip_list: Vec<String>,
    bypass_domain_list: Vec<String>,
) -> Result<K30ProxyRequest, K30Error> {
    build_xiya_proxy_request_with_transit_in(
        ctx,
        proxy_id,
        transit_proxy_id,
        None,
        bypass_ip_list,
        bypass_domain_list,
    )
}

fn client_for(ctx: &AppContext, host_id: Option<&str>) -> Result<K30Client, K30Error> {
    let host = resolve_host_in(ctx, host_id)?;
    K30Client::new(&host.base_url)
}

fn relay_target(host_id: Option<&str>) -> Result<Option<RelayHostRef>, K30Error> {
    let Some(raw) = host_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !raw.starts_with(relay_client::RELAY_HOST_PREFIX) {
        return Ok(None);
    }
    parse_relay_host_id(raw)
        .map(Some)
        .ok_or_else(|| K30Error::invalid_input("团队中继宿主机标识无效"))
}

fn relay_overview_value(mut value: Value, target: &RelayHostRef) -> Value {
    if let Some(object) = value.as_object_mut() {
        let logical = relay_client::logical_relay_host_id(&target.relay_host_id, &target.edge_host_id)
            .unwrap_or_else(|| format!(
                "relay::{}::{}",
                target.relay_host_id, target.edge_host_id
            ));
        object.insert("baseUrl".to_string(), Value::String(logical));
    }
    value
}

#[tauri::command]
pub async fn k30_list_hosts(ctx: State<'_, AppContext>) -> Result<Vec<K30HostConfig>, String> {
    list_hosts_in(&ctx).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_relay_hosts(
    ctx: State<'_, AppContext>,
) -> Result<TeamRelayHostsResult, String> {
    relay_client::list_relay_hosts(&ctx)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_save_host(
    app: AppHandle,
    ctx: State<'_, AppContext>,
    input: K30HostConfig,
) -> Result<Vec<K30HostConfig>, String> {
    let hosts = save_host_in(&ctx, input).map_err(ipc_err)?;
    crate::relay::restart(&app);
    Ok(hosts)
}

#[tauri::command]
pub async fn k30_delete_host(
    app: AppHandle,
    ctx: State<'_, AppContext>,
    host_id: String,
) -> Result<Vec<K30HostConfig>, String> {
    let hosts = delete_host_in(&ctx, &host_id).map_err(ipc_err)?;
    crate::relay::restart(&app);
    Ok(hosts)
}

#[tauri::command]
pub async fn k30_host_overview(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let value = relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            "/host/status",
            &[],
            None,
        )
        .await
        .map_err(ipc_err)?;
        return Ok(relay_overview_value(value, &target));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.host_overview().await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_images(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
) -> Result<Vec<Value>, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let overview = relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            "/host/status",
            &[],
            None,
        )
        .await
        .map_err(ipc_err)?;
        return Ok(overview
            .get("images")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default());
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.list_images().await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_adi(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
) -> Result<Vec<Value>, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let overview = relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            "/host/status",
            &[],
            None,
        )
        .await
        .map_err(ipc_err)?;
        return Ok(overview
            .get("adiList")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default());
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.list_adi().await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_instances(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
) -> Result<Vec<Value>, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let value = relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            "/instances",
            &[],
            None,
        )
        .await
        .map_err(ipc_err)?;
        return match value {
            Value::Array(items) => Ok(items),
            Value::Object(mut object) => Ok(object
                .remove("instances")
                .and_then(|value| value.as_array().cloned())
                .unwrap_or_default()),
            _ => Ok(Vec::new()),
        };
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.list_instances().await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_create_instance(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    input: K30CreateInstanceInput,
) -> Result<Value, String> {
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.create_instance(&input).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_clone_instance(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    input: K30CloneInstanceInput,
) -> Result<Value, String> {
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.clone_instance(&input).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_instance_action(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    action: K30InstanceAction,
    db_ids: Vec<String>,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let action_value = serde_json::to_value(action).map_err(|err| ipc_err(K30Error::invalid_input(err.to_string())))?;
        let mut results = Vec::new();
        for db_id in &db_ids {
            let value = relay_request_data(
                &ctx,
                &target,
                reqwest::Method::POST,
                &format!("/instances/{db_id}/action"),
                &[],
                Some(&json!({ "action": action_value })),
            )
            .await
            .map_err(ipc_err)?;
            results.push(value);
        }
        return Ok(match results.len() {
            0 => Value::Null,
            1 => results.remove(0),
            _ => Value::Array(results),
        });
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.instance_action(action, &db_ids).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_adb_info(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            &format!("/instances/{db_id}/adb"),
            &[],
            None,
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.adb_info(&db_id).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_screenshot(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            &format!("/instances/{db_id}/screenshot"),
            &[],
            None,
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.screenshot_data_url(&db_id).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_get(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::GET,
            &format!("/instances/{db_id}/proxy"),
            &[],
            None,
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.proxy_get(&db_id).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_set(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    request: K30ProxyRequest,
    transit_proxy_id: Option<String>,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let mut payload = serde_json::to_value(&request)
            .map_err(|err| ipc_err(K30Error::invalid_input(err.to_string())))?;
        if let Some(object) = payload.as_object_mut() {
            if let Some(transit_id) = transit_proxy_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                object.insert("transitProxyId".to_string(), Value::String(transit_id.to_string()));
            }
        }
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy"),
            &[],
            Some(&payload),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    let mut request = request;
    if let Some(transit_id) = transit_proxy_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if request.transit.is_some() {
            return Err(ipc_err(K30Error::invalid_input(
                "不能同时指定 Xiya 中转节点与自定义中转请求",
            )));
        }
        let transit = {
            let guard = ctx
                .persisted
                .lock()
                .map_err(|_| ipc_err(K30Error::storage("状态锁不可用")))?;
            let state = guard
                .as_ref()
                .map_err(|err| ipc_err(K30Error::storage(format!("本地状态不可用: {err}"))))?;
            state
                .proxies
                .iter()
                .find(|proxy| proxy.id == transit_id)
                .cloned()
                .ok_or_else(|| {
                    ipc_err(K30Error::invalid_input(format!(
                        "未找到中转代理节点: {transit_id}"
                    )))
                })?
        };
        request.transit = Some(proxy_config_to_k30_transit(&transit).map_err(ipc_err)?);
    }
    validate_k30_proxy_request(&request).map_err(ipc_err)?;
    client.proxy_replace(&db_id, &request).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_set_from_xiya(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    proxy_id: String,
    transit_proxy_id: Option<String>,
    transit_request: Option<K30ProxyRequest>,
    bypass_ip_list: Option<Vec<String>>,
    bypass_domain_list: Option<Vec<String>>,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        if transit_request.is_some() {
            return Err(ipc_err(K30Error::invalid_input(
                "团队中继模式请选择宿主共享的代理节点，不能传本地自定义中转请求",
            )));
        }
        let payload = json!({
            "proxyId": proxy_id,
            "transitProxyId": transit_proxy_id,
            "bypassIpList": bypass_ip_list.unwrap_or_default(),
            "bypassDomainList": bypass_domain_list.unwrap_or_default(),
        });
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/from-xiya"),
            &[],
            Some(&payload),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    let req = build_xiya_proxy_request_with_transit_in(
        &ctx,
        &proxy_id,
        transit_proxy_id.as_deref(),
        transit_request.as_ref(),
        bypass_ip_list.unwrap_or_default(),
        bypass_domain_list.unwrap_or_default(),
    )
    .map_err(ipc_err)?;
    client.proxy_replace(&db_id, &req).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_probe_egress(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/probe"),
            &[],
            Some(&json!({})),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.proxy_probe_egress(&db_id).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_stop(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    legacy: Option<bool>,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/stop"),
            &[],
            Some(&json!({ "legacy": legacy.unwrap_or(false) })),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .proxy_stop(&db_id, legacy.unwrap_or(false))
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_switch_from_legacy(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    request: K30ProxyRequest,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        let payload = serde_json::to_value(&request)
            .map_err(|err| ipc_err(K30Error::invalid_input(err.to_string())))?;
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy"),
            &[],
            Some(&payload),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .switch_from_legacy_proxy(&db_id, &request)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_control_forward(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    method: String,
    api_path: String,
    body: Option<Value>,
) -> Result<Value, String> {
    if relay_target(host_id.as_deref()).map_err(ipc_err)?.is_some() {
        return Err(ipc_err(K30Error::invalid_input(
            "团队中继模式暂不支持原始 control_forward，请使用中继提供的受控接口",
        )));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .control_forward(&db_id, &method, &api_path, body)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_exec_shell(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    cmd: String,
) -> Result<Value, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/shell"),
            &[],
            Some(&json!({ "cmd": cmd })),
        )
        .await
        .map_err(ipc_err);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.exec_shell(&db_id, &cmd).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_relay_input(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    input: Value,
) -> Result<Value, String> {
    let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? else {
        return Err(ipc_err(K30Error::invalid_input(
            "仅团队中继模式使用受控输入接口",
        )));
    };
    relay_request_data(
        &ctx,
        &target,
        reqwest::Method::POST,
        &format!("/instances/{db_id}/input"),
        &[],
        Some(&input),
    )
    .await
    .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_gps_inject(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    payload: Value,
) -> Result<Value, String> {
    if relay_target(host_id.as_deref()).map_err(ipc_err)?.is_some() {
        return Err(ipc_err(K30Error::invalid_input(
            "团队中继模式暂不支持 GPS 注入，请由宿主本机操作",
        )));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client.gps_inject(&db_id, &payload).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_install_apk_batch(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_ids: Vec<String>,
    url: String,
) -> Result<Value, String> {
    if relay_target(host_id.as_deref()).map_err(ipc_err)?.is_some() {
        return Err(ipc_err(K30Error::invalid_input(
            "团队中继模式暂不支持批量安装 APK",
        )));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .install_apk_from_url_batch(&db_ids, &url)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_upload_file_batch(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_ids: Vec<String>,
    url: String,
    path: Option<String>,
) -> Result<Value, String> {
    if relay_target(host_id.as_deref()).map_err(ipc_err)?.is_some() {
        return Err(ipc_err(K30Error::invalid_input(
            "团队中继模式暂不支持批量上传文件",
        )));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .upload_file_from_url_batch(&db_ids, &url, path.as_deref())
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_update_user_prop(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_ids: Vec<String>,
    user_prop: Value,
    is_restart: Option<bool>,
) -> Result<Value, String> {
    if relay_target(host_id.as_deref()).map_err(ipc_err)?.is_some() {
        return Err(ipc_err(K30Error::invalid_input(
            "团队中继模式暂不支持修改云机系统属性",
        )));
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    client
        .update_user_prop(&db_ids, &user_prop, is_restart.unwrap_or(false))
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_open_stream_session(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    touch_only: Option<bool>,
) -> Result<super::stream_bridge::K30StreamSessionInfo, String> {
    if let Some(target) = relay_target(host_id.as_deref()).map_err(ipc_err)? {
        return super::stream_bridge::global_stream_bridge()
            .open_for_relay(&ctx, target, &db_id, touch_only.unwrap_or(false))
            .await
            .map_err(ipc_err);
    }
    let host = resolve_host_in(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    super::stream_bridge::global_stream_bridge()
        .open_for_host(&host, &db_id, touch_only.unwrap_or(false))
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_close_stream_session(session_id: String) -> Result<bool, String> {
    super::stream_bridge::global_stream_bridge()
        .close_session(&session_id)
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_stream_sessions(
) -> Result<Vec<super::stream_bridge::K30StreamSessionInfo>, String> {
    super::stream_bridge::global_stream_bridge()
        .list_sessions()
        .map_err(ipc_err)
}

#[tauri::command]
pub fn k30_stream_relay_rtt(session_id: String) -> Result<Option<u64>, String> {
    super::stream_bridge::global_stream_bridge()
        .relay_rtt_ms(&session_id)
        .map_err(ipc_err)
}
