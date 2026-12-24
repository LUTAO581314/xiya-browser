use serde_json::{json, Value};
use tauri::{AppHandle, State};
use uuid::Uuid;

use super::client::K30Client;
use super::models::*;
use super::probe_store::{
    self, error_probe_record, K30EdgeBindingRecord, K30EdgeProbeRecord, K30GpsRecord,
};
use super::relay_client::{
    self, parse_relay_host_id, relay_request_data, RelayHostRef, TeamRelayHostsResult,
};
use super::vpn::K30VpnNode;
use crate::egress::EgressConflict;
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

#[derive(Debug, Clone, Default)]
pub(crate) struct BindingMeta {
    pub proxy_id: Option<String>,
    pub relay_node_id: Option<String>,
    pub exit_node_id: Option<String>,
    pub label: Option<String>,
}

/// Stable host key for persisted probe/binding records (local host id or relay::<relay>::<edge>).
pub(crate) fn probe_host_key_in(ctx: &AppContext, host_id: Option<&str>) -> String {
    if let Ok(Some(target)) = relay_target(host_id) {
        return relay_client::logical_relay_host_id(&target.relay_host_id, &target.edge_host_id)
            .unwrap_or_else(|| {
                format!(
                    "relay::{}::{}",
                    target.relay_host_id, target.edge_host_id
                )
            });
    }
    resolve_host_in(ctx, host_id)
        .map(|host| host.id)
        .unwrap_or_else(|_| host_id.unwrap_or("default").trim().to_string())
}

pub(crate) fn resolve_vpn_node_in(
    ctx: &AppContext,
    node_id: &str,
) -> Result<K30VpnNode, K30Error> {
    ctx.read(|state| {
        state
            .k30_vpn_nodes
            .iter()
            .find(|node| node.id == node_id)
            .cloned()
            .ok_or_else(|| format!("未找到 VPN 节点: {node_id}"))
    })
    .map_err(|message| K30Error::invalid_input(message))
}

fn request_fingerprint(request: &K30ProxyRequest) -> String {
    serde_json::to_value(request)
        .map(|value| probe_store::binding_fingerprint(&value))
        .unwrap_or_default()
}

fn put_fields(value: &mut Value, fields: &Value) {
    if let Some(obj) = value.as_object_mut() {
        if let Some(fields_obj) = fields.as_object() {
            for (key, val) in fields_obj {
                obj.insert(key.clone(), val.clone());
            }
        }
    }
    if let Some(data) = value.get_mut("data").and_then(Value::as_object_mut) {
        if let Some(fields_obj) = fields.as_object() {
            for (key, val) in fields_obj {
                data.insert(key.clone(), val.clone());
            }
        }
    }
}

fn augment_bind_value(
    value: &mut Value,
    record: Option<&K30EdgeProbeRecord>,
    probe_value: Option<&Value>,
    skipped: bool,
    conflicts: &[EgressConflict],
) {
    let fields = json!({
        "probeSkipped": skipped,
        "latestProbe": record,
        "probe": probe_value,
        "warnings": conflicts,
        "egressConflicts": conflicts,
    });
    put_fields(value, &fields);
}

async fn run_probe_k30_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
) -> Result<Value, K30Error> {
    if let Some(target) = relay_target(host_id)? {
        return relay_request_data(
            ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/probe"),
            &[],
            Some(&json!({})),
        )
        .await;
    }
    let client = client_for(ctx, host_id)?;
    client.proxy_probe_egress(db_id).await
}

/// Probe, persist the latest result, and return the probe JSON augmented with conflicts.
pub(crate) async fn probe_and_persist_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
) -> Result<Value, K30Error> {
    let db_id_owned = validate_db_id(db_id)?;
    let db_id = db_id_owned.as_str();
    let host_key = probe_host_key_in(ctx, host_id);
    let binding = ctx
        .read(|state| {
            Ok(state
                .k30_edge_bindings
                .iter()
                .find(|b| b.host_key == host_key && b.db_id == db_id)
                .cloned())
        })
        .ok()
        .flatten();
    let fingerprint = binding
        .as_ref()
        .map(|b| b.binding_fingerprint.clone())
        .unwrap_or_default();
    let proxy_id = binding.as_ref().and_then(|b| b.proxy_id.as_deref());
    let (mut probe_value, record) = match run_probe_k30_in(ctx, host_id, db_id).await {
        Ok(value) => {
            let record = probe_store::probe_record_from_value(&host_key, db_id, &value, &fingerprint);
            (value, record)
        }
        Err(err) => {
            let record = error_probe_record(
                &host_key,
                db_id,
                "PROBE_FAILED",
                &err.message,
                &fingerprint,
            );
            let mut value = serde_json::to_value(&record).unwrap_or_else(|_| json!({}));
            if let Some(obj) = value.as_object_mut() {
                obj.insert("egressOk".to_string(), Value::Bool(false));
                obj.insert("exitIp".to_string(), Value::Null);
                obj.insert("latencyMs".to_string(), json!(0));
                obj.insert("errorCode".to_string(), json!("PROBE_FAILED"));
                obj.insert("status".to_string(), json!("egress_failed"));
            }
            (value, record)
        }
    };
    probe_store::save_probe_in(ctx, record.clone())?;
    if !record.egress_ok {
        crate::logging::warn(
            "k30_proxy",
            "egress_probe_failed",
            json!({
                "status": record.status,
                "errorCode": record.error_code,
                "protocol": record.active_protocol,
            }),
        );
    }
    let conflicts = ctx
        .read(|state| {
            Ok(probe_store::detect_conflicts(
                state,
                &host_key,
                db_id,
                record.exit_ip.as_deref(),
                proxy_id,
            ))
        })
        .unwrap_or_default();
    let fields = json!({
        "checkedAt": record.checked_at,
        "persisted": true,
        "conflicts": conflicts,
        "warnings": conflicts,
        "egressConflicts": conflicts,
    });
    put_fields(&mut probe_value, &fields);
    Ok(probe_value)
}

async fn finalize_bind_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
    mut bind_value: Value,
    skip_probe: bool,
    request: &K30ProxyRequest,
    meta: BindingMeta,
) -> Result<Value, K30Error> {
    let host_key = probe_host_key_in(ctx, host_id);
    let fingerprint = request_fingerprint(request);
    let binding = K30EdgeBindingRecord {
        host_key: host_key.clone(),
        db_id: db_id.to_string(),
        proxy_id: meta.proxy_id.clone(),
        relay_node_id: meta.relay_node_id.clone(),
        exit_node_id: meta.exit_node_id.clone(),
        label: meta.label.clone().or_else(|| request.name.clone()),
        binding_fingerprint: fingerprint.clone(),
        updated_at: probe_store::now_unix_secs(),
    };
    // A new binding invalidates any previous probe before we persist new state.
    ctx.change(|state| {
        state
            .k30_probe_results
            .retain(|r| !(r.host_key == host_key && r.db_id == db_id));
        state
            .k30_edge_bindings
            .retain(|r| !(r.host_key == host_key && r.db_id == db_id));
        state.k30_edge_bindings.push(binding.clone());
        Ok(())
    })
    .map_err(K30Error::storage)?;

    if skip_probe {
        let conflicts = ctx
            .read(|state| {
                Ok(probe_store::detect_conflicts(
                    state,
                    &host_key,
                    db_id,
                    None,
                    meta.proxy_id.as_deref(),
                ))
            })
            .unwrap_or_default();
        augment_bind_value(&mut bind_value, None, None, true, &conflicts);
        return Ok(bind_value);
    }

    match run_probe_k30_in(ctx, host_id, db_id).await {
        Ok(probe_value) => {
            let record =
                probe_store::probe_record_from_value(&host_key, db_id, &probe_value, &fingerprint);
            probe_store::save_probe_in(ctx, record.clone())?;
            let conflicts = ctx
                .read(|state| {
                    Ok(probe_store::detect_conflicts(
                        state,
                        &host_key,
                        db_id,
                        record.exit_ip.as_deref(),
                        meta.proxy_id.as_deref(),
                    ))
                })
                .unwrap_or_default();
            augment_bind_value(
                &mut bind_value,
                Some(&record),
                Some(&probe_value),
                false,
                &conflicts,
            );
        }
        Err(err) => {
            let record = error_probe_record(
                &host_key,
                db_id,
                "PROBE_FAILED",
                &err.message,
                &fingerprint,
            );
            probe_store::save_probe_in(ctx, record.clone())?;
            let conflicts = ctx
                .read(|state| {
                    Ok(probe_store::detect_conflicts(
                        state,
                        &host_key,
                        db_id,
                        None,
                        meta.proxy_id.as_deref(),
                    ))
                })
                .unwrap_or_default();
            let probe_value = serde_json::to_value(&record).unwrap_or_else(|_| json!({}));
            augment_bind_value(
                &mut bind_value,
                Some(&record),
                Some(&probe_value),
                false,
                &conflicts,
            );
        }
    }
    Ok(bind_value)
}

/// Unified local/relay bind + optional auto-probe orchestration (MCP/REST/Tauri).
pub(crate) async fn bind_request_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
    mut request: K30ProxyRequest,
    transit_proxy_id: Option<&str>,
    switch_legacy: bool,
    skip_probe: bool,
    meta: BindingMeta,
) -> Result<Value, K30Error> {
    let db_id_owned = validate_db_id(db_id)?;
    let db_id = db_id_owned.as_str();
    if let Some(target) = relay_target(host_id)? {
        validate_k30_proxy_request(&request)?;
        let mut payload = serde_json::to_value(&request)
            .map_err(|err| K30Error::invalid_input(err.to_string()))?;
        if let Some(object) = payload.as_object_mut() {
            if let Some(transit_id) = transit_proxy_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                object.insert(
                    "transitProxyId".to_string(),
                    Value::String(transit_id.to_string()),
                );
            }
        }
        let value = relay_request_data(
            ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy"),
            &[],
            Some(&payload),
        )
        .await?;
        return finalize_bind_in(ctx, host_id, db_id, value, skip_probe, &request, meta).await;
    }
    if let Some(transit_id) = transit_proxy_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if request.transit.is_some() {
            return Err(K30Error::invalid_input(
                "不能同时指定 Xiya 中转节点与自定义中转请求",
            ));
        }
        let transit = {
            let guard = ctx
                .persisted
                .lock()
                .map_err(|_| K30Error::storage("状态锁不可用"))?;
            let state = guard
                .as_ref()
                .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
            state
                .proxies
                .iter()
                .find(|proxy| proxy.id == transit_id)
                .cloned()
                .ok_or_else(|| K30Error::invalid_input(format!("未找到中转代理节点: {transit_id}")))?
        };
        request.transit = Some(proxy_config_to_k30_transit(&transit)?);
    }
    validate_k30_proxy_request(&request)?;
    let client = client_for(ctx, host_id)?;
    let value = if switch_legacy {
        client.switch_from_legacy_proxy(db_id, &request).await?
    } else {
        client.proxy_replace(db_id, &request).await?
    };
    finalize_bind_in(ctx, host_id, db_id, value, skip_probe, &request, meta).await
}

pub(crate) async fn get_proxy_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
) -> Result<Value, K30Error> {
    let db_id_owned = validate_db_id(db_id)?;
    let db_id = db_id_owned.as_str();
    let mut value = if let Some(target) = relay_target(host_id)? {
        relay_request_data(
            ctx,
            &target,
            reqwest::Method::GET,
            &format!("/instances/{db_id}/proxy"),
            &[],
            None,
        )
        .await?
    } else {
        let client = client_for(ctx, host_id)?;
        client.proxy_get(db_id).await?
    };
    let host_key = probe_host_key_in(ctx, host_id);
    probe_store::attach_latest_probe(ctx, &host_key, db_id, &mut value);
    Ok(value)
}

pub(crate) async fn stop_proxy_in(
    ctx: &AppContext,
    host_id: Option<&str>,
    db_id: &str,
    legacy: bool,
) -> Result<Value, K30Error> {
    let db_id_owned = validate_db_id(db_id)?;
    let db_id = db_id_owned.as_str();
    let value = if let Some(target) = relay_target(host_id)? {
        relay_request_data(
            ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/stop"),
            &[],
            Some(&json!({"legacy": legacy})),
        )
        .await?
    } else {
        let client = client_for(ctx, host_id)?;
        client.proxy_stop(db_id, legacy).await?
    };
    let host_key = probe_host_key_in(ctx, host_id);
    probe_store::invalidate_host_in(ctx, &host_key, Some(db_id))?;
    Ok(value)
}

/// Hydrate K30 instance rows with persisted latest probe and live conflict warnings.
pub(crate) fn attach_probes_to_instances(
    ctx: &AppContext,
    host_id: Option<&str>,
    items: &mut [Value],
) {
    let host_key = probe_host_key_in(ctx, host_id);
    let snapshot = ctx
        .read(|state| {
            let records = state
                .k30_probe_results
                .iter()
                .filter(|r| r.host_key == host_key)
                .cloned()
                .collect::<Vec<_>>();
            let bindings = state
                .k30_edge_bindings
                .iter()
                .filter(|b| b.host_key == host_key)
                .cloned()
                .collect::<Vec<_>>();
            let conflicts = records
                .iter()
                .map(|record| {
                    let proxy_id = bindings
                        .iter()
                        .find(|b| b.db_id == record.db_id)
                        .and_then(|b| b.proxy_id.as_deref());
                    (
                        record.db_id.clone(),
                        probe_store::detect_conflicts(
                            state,
                            &host_key,
                            &record.db_id,
                            record.exit_ip.as_deref(),
                            proxy_id,
                        ),
                    )
                })
                .collect::<Vec<_>>();
            Ok((records, conflicts))
        })
        .unwrap_or_default();
    for item in items {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        let db_id = obj
            .get("db_id")
            .or_else(|| obj.get("dbId"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let Some(db_id) = db_id else {
            continue;
        };
        if let Some(record) = snapshot.0.iter().find(|r| r.db_id == db_id) {
            obj.insert(
                "latestProbe".to_string(),
                serde_json::to_value(record).unwrap_or(Value::Null),
            );
        } else {
            obj.insert("latestProbe".to_string(), Value::Null);
        }
        if let Some((_, conflicts)) = snapshot.1.iter().find(|(id, _)| id == &db_id) {
            obj.insert(
                "egressConflicts".to_string(),
                serde_json::to_value(conflicts).unwrap_or_else(|_| json!([])),
            );
        }
    }
}

pub(crate) fn attach_probes_to_overview(
    ctx: &AppContext,
    host_id: Option<&str>,
    value: &mut Value,
) {
    if let Some(items) = value.get_mut("instances").and_then(Value::as_array_mut) {
        attach_probes_to_instances(ctx, host_id, items);
    }
    if let Some(items) = value
        .get_mut("data")
        .and_then(|data| data.get_mut("instances"))
        .and_then(Value::as_array_mut)
    {
        attach_probes_to_instances(ctx, host_id, items);
    }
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

pub(crate) async fn host_overview_in(
    ctx: &AppContext,
    host_id: Option<&str>,
) -> Result<Value, K30Error> {
    if let Some(target) = relay_target(host_id)? {
        let value = relay_request_data(
            ctx,
            &target,
            reqwest::Method::GET,
            "/host/status",
            &[],
            None,
        )
        .await?;
        let mut value = sanitize_overview_json(relay_overview_value(value, &target));
        attach_probes_to_overview(ctx, host_id, &mut value);
        return Ok(value);
    }
    let client = client_for(ctx, host_id)?;
    let mut value = sanitize_overview_json(client.host_overview().await?);
    attach_probes_to_overview(ctx, host_id, &mut value);
    Ok(value)
}

#[tauri::command]
pub async fn k30_host_overview(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
) -> Result<Value, String> {
    host_overview_in(&ctx, host_id.as_deref())
        .await
        .map_err(ipc_err)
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
            .map(|items| items.iter().map(sanitize_instance_json).collect())
            .unwrap_or_default());
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    let items = client.list_adi().await.map_err(ipc_err)?;
    Ok(items.iter().map(sanitize_instance_json).collect())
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
        let mut items: Vec<Value> = match value {
            Value::Array(items) => items.iter().map(sanitize_instance_json).collect(),
            Value::Object(mut object) => object
                .remove("instances")
                .and_then(|value| value.as_array().cloned())
                .map(|items| items.iter().map(sanitize_instance_json).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        attach_probes_to_instances(&ctx, host_id.as_deref(), &mut items);
        return Ok(items);
    }
    let client = client_for(&ctx, host_id.as_deref()).map_err(ipc_err)?;
    let mut items: Vec<Value> = client
        .list_instances()
        .await
        .map_err(ipc_err)?
        .iter()
        .map(sanitize_instance_json)
        .collect();
    attach_probes_to_instances(&ctx, host_id.as_deref(), &mut items);
    Ok(items)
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
    get_proxy_in(&ctx, host_id.as_deref(), &db_id)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_set(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    request: K30ProxyRequest,
    transit_proxy_id: Option<String>,
    skip_probe: Option<bool>,
) -> Result<Value, String> {
    let meta = BindingMeta {
        label: request.name.clone(),
        ..Default::default()
    };
    bind_request_in(
        &ctx,
        host_id.as_deref(),
        &db_id,
        request,
        transit_proxy_id.as_deref(),
        false,
        skip_probe.unwrap_or(false),
        meta,
    )
    .await
    .map_err(ipc_err)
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
    skip_probe: Option<bool>,
) -> Result<Value, String> {
    let meta = BindingMeta {
        proxy_id: Some(proxy_id.clone()),
        label: Some(proxy_id.clone()),
        ..Default::default()
    };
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
        let value = relay_request_data(
            &ctx,
            &target,
            reqwest::Method::POST,
            &format!("/instances/{db_id}/proxy/from-xiya"),
            &[],
            Some(&payload),
        )
        .await
        .map_err(ipc_err)?;
        let request = K30ProxyRequest {
            name: Some(proxy_id.clone()),
            ..Default::default()
        };
        return finalize_bind_in(
            &ctx,
            host_id.as_deref(),
            &db_id,
            value,
            skip_probe.unwrap_or(false),
            &request,
            meta,
        )
        .await
        .map_err(ipc_err);
    }
    let req = build_xiya_proxy_request_with_transit_in(
        &ctx,
        &proxy_id,
        transit_proxy_id.as_deref(),
        transit_request.as_ref(),
        bypass_ip_list.unwrap_or_default(),
        bypass_domain_list.unwrap_or_default(),
    )
    .map_err(ipc_err)?;
    bind_request_in(
        &ctx,
        host_id.as_deref(),
        &db_id,
        req,
        None,
        false,
        skip_probe.unwrap_or(false),
        meta,
    )
    .await
    .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_probe_egress(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
) -> Result<Value, String> {
    probe_and_persist_in(&ctx, host_id.as_deref(), &db_id)
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_stop(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    legacy: Option<bool>,
) -> Result<Value, String> {
    stop_proxy_in(&ctx, host_id.as_deref(), &db_id, legacy.unwrap_or(false))
        .await
        .map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_proxy_switch_from_legacy(
    ctx: State<'_, AppContext>,
    host_id: Option<String>,
    db_id: String,
    request: K30ProxyRequest,
    skip_probe: Option<bool>,
) -> Result<Value, String> {
    let meta = BindingMeta {
        label: request.name.clone(),
        ..Default::default()
    };
    bind_request_in(
        &ctx,
        host_id.as_deref(),
        &db_id,
        request,
        None,
        true,
        skip_probe.unwrap_or(false),
        meta,
    )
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
    let value = client.gps_inject(&db_id, &payload).await.map_err(ipc_err)?;
    if let (Some(latitude), Some(longitude)) = (
        payload.get("latitude").and_then(Value::as_f64),
        payload.get("longitude").and_then(Value::as_f64),
    ) {
        let host_key = probe_host_key_in(&ctx, host_id.as_deref());
        let _ = probe_store::save_gps_in(
            &ctx,
            K30GpsRecord {
                host_key,
                db_id: db_id.clone(),
                latitude,
                longitude,
                updated_at: probe_store::now_unix_secs(),
            },
        );
    }
    Ok(value)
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
