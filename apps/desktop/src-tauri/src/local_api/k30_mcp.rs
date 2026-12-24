// K30 边缘实机（edge_*）MCP 工具定义与分发
use serde_json::{json, Map, Value};

use crate::k30::client::K30Client;
use crate::k30::commands::{
    attach_probes_to_instances, attach_probes_to_overview, bind_request_in,
    build_xiya_proxy_request_in, get_proxy_in, list_hosts_in, probe_and_persist_in,
    probe_host_key_in, resolve_host_in, resolve_vpn_node_in, stop_proxy_in, BindingMeta,
};
use crate::k30::egress::{build_relay_exit_request, vpn_node_to_proxy_request};
use crate::k30::models::{
    normalize_user_prop_value, sanitize_instance_json, sanitize_overview_json, validate_db_id,
    validate_k30_proxy_request, K30CreateInstanceInput, K30Error, K30InstanceAction,
    K30ProxyRequest,
};
use crate::k30::validation::{join_clean_db_ids, validate_gps_payload, validate_http_url, validate_upload_target_path};
use crate::k30::probe_store::{self, K30GpsRecord};
use crate::AppContext;

pub(super) const EDGE_TOOL_NAMES: [&str; 16] = [
    "edge_list_hosts",
    "edge_host_status",
    "edge_list_instances",
    "edge_create_instance",
    "edge_instance_action",
    "edge_proxy_get",
    "edge_proxy_set",
    "edge_proxy_stop",
    "edge_proxy_probe_egress",
    "edge_screenshot",
    "edge_adb_info",
    "edge_exec_shell",
    "edge_gps_inject",
    "edge_install_apk_batch",
    "edge_upload_file_batch",
    "edge_update_user_prop",
];

fn edge_tool(name: &str, description: &str, properties: Value, required: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        }
    })
}

pub(super) fn edge_tools() -> Vec<Value> {
    vec![
        edge_tool(
            "edge_list_hosts",
            "列出已在 Xiya 中配置的 VMOS Edge K30 边缘实机宿主机列表。",
            json!({}),
            json!([]),
        ),
        edge_tool(
            "edge_host_status",
            "查询指定或默认 K30 宿主机的心跳、系统资源、网络、存储、镜像、ADI 与实例概览。",
            json!({
                "hostId": { "type": "string", "description": "可选，K30 宿主机 ID；省略时取默认宿主机。" }
            }),
            json!([]),
        ),
        edge_tool(
            "edge_list_instances",
            "列出指定或默认 K30 宿主机上的虚拟 Android 实例详情。",
            json!({
                "hostId": { "type": "string" }
            }),
            json!([]),
        ),
        edge_tool(
            "edge_create_instance",
            "在 K30 宿主机上创建一个或多个虚拟 Android 实例（异步任务）。",
            json!({
                "hostId": { "type": "string" },
                "userName": { "type": "string" },
                "imageRepository": { "type": "string" },
                "adiId": { "type": "integer" },
                "count": { "type": "integer", "minimum": 1, "maximum": 12, "description": "创建数量，取值 1..=12（本地校验）。" },
                "boolStart": { "type": "boolean" },
                "boolMacvlan": { "type": "boolean" },
                "country": { "type": "string" },
                "locale": { "type": "string" },
                "timezone": { "type": "string" },
                "resolution": { "type": "object" },
                "userProp": {
                    "description": "可选。自定义 Android 系统属性：JSON 对象，或内容为 JSON 对象的字符串（两种形式等价）。",
                    "oneOf": [{ "type": "object" }, { "type": "string" }]
                }
            }),
            json!(["userName", "imageRepository"]),
        ),
        edge_tool(
            "edge_instance_action",
            "对 K30 实例批量执行 run / stop / reboot / reset / delete / replace_devinfo（一键新机）。",
            json!({
                "hostId": { "type": "string" },
                "action": {
                    "type": "string",
                    "enum": ["run", "stop", "reboot", "reset", "delete", "replace_devinfo"]
                },
                "dbIds": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1
                }
            }),
            json!(["action", "dbIds"]),
        ),
        edge_tool(
            "edge_proxy_get",
            "查询指定 K30 实例的脱敏代理状态。`healthy` 仅代表控制面状态，`latestProbe` 才是真实出网结论（egressOk/exitIp/exitCountry/latencyMs/checkedAt/errorCode/conflicts）。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_proxy_set",
            "为 K30 实例绑定或覆盖代理（engineType=1 先清理旧绑定再设置，engineType=2 原子覆盖）。支持 proxyUrl（socks5/http/https/ss/vmess/vless）、结构化 proxyType+server+port、Xiya 代理库（proxyId/transitProxyId）、VPN 订阅节点（relayNodeId 单跳 Relay direct，或 relayNodeId+exitNodeId 双跳 Relay + Exit）。默认绑定成功后自动执行真实出网拨测并持久化 latestProbe（skipProbe=true 可跳过）；仅 egressOk=true 表示真实出口验证成功，控制面 healthy 不等于出网成功。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" },
                "proxyId": { "type": "string", "description": "可选，引用 Xiya 已保存的出口代理 ID。" },
                "transitProxyId": { "type": "string", "description": "可选，引用 Xiya 已保存的中转节点 ID。" },
                "proxyUrl": { "type": "string" },
                "name": { "type": "string" },
                "proxyType": { "type": "string", "enum": ["socks5", "http", "ss", "shadowsocks", "vmess", "vless", "hysteria2"] },
                "server": { "type": "string" },
                "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
                "udp": { "type": "boolean", "description": "可选，UDP 转发开关；结构化请求缺省为 true。" },
                "extra": { "type": "object" },
                "transit": { "type": "object" },
                "bypassIpList": { "type": "array", "items": { "type": "string" } },
                "bypassDomainList": { "type": "array", "items": { "type": "string" } },
                "switchFromLegacy": { "type": "boolean", "description": "若为 true，先停止旧版 legacy 代理再切换至 shared-mihomo。" },
                "skipProbe": { "type": "boolean", "default": false, "description": "可选；默认绑定后自动执行真实出网拨测并持久化，true 时仅下发不拨测。" },
                "relayNodeId": { "type": "string", "description": "可选；VPN 订阅节点库中的 Relay 节点 ID（VLESS + Reality），自动转为 K30 代理请求。" },
                "exitNodeId": { "type": "string", "description": "可选；VPN 订阅节点库中的 Exit 节点 ID；与 relayNodeId 同时提供时构成双跳，仅提供时作为单跳出口。" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_proxy_stop",
            "停止指定 K30 实例代理（注意：fail-open 语义，停止后回退宿主机直连；同时清除该实例的 latestProbe）。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" },
                "legacy": { "type": "boolean" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_proxy_probe_egress",
            "探测指定 K30 实例经当前代理绑定的真实容器出口：通过 K30 shell 端点同步执行 curl 并解析 stdout（`data.message` 中的 `XIYA_PROBE:<code>:<ip>` 标记，ipify 失败或为空时回退 icanhazip）收集出口 IP、退出码与耗时，返回 controlPlaneHealthy / engineType / appliedRev / egressOk / exitIp / latencyMs / error。仅真实容器出口成功并返回合法 IP 时 egressOk 才为 true；无代理绑定返回 NO_ACTIVE_PROXY；控制面不可用返回 CONTROL_PLANE_UNAVAILABLE；shell 提交失败返回 SHELL_SUBMIT_FAILED；stdout 缺失或无法解析返回 SHELL_OUTPUT_UNAVAILABLE；curl 非零退出返回 CURL_EXIT_<n>；IP 非法返回 INVALID_EXIT_IP。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_screenshot",
            "获取指定 K30 实例的实时截图。MCP 返回标准 MCP image content block（`mimeType` 规范化为 `image/jpeg` 或 `image/png`，并剥离 `data:image/...;base64,` 前缀）以及一个精简的文本元数据块（mimeType / bytes / width / height）。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_adb_info",
            "获取指定 K30 实例的 ADB 连接命令。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" }
            }),
            json!(["dbId"]),
        ),
        edge_tool(
            "edge_exec_shell",
            "在指定 K30 云手机实例内执行 ADB Shell 命令（返回 data.message 输出）。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" },
                "cmd": { "type": "string", "description": "要执行的 shell 命令（无需 adb shell 前缀）。" }
            }),
            json!(["dbId", "cmd"]),
        ),
        edge_tool(
            "edge_gps_inject",
            "向指定 K30 云手机实例注入 GPS 定位坐标。",
            json!({
                "hostId": { "type": "string" },
                "dbId": { "type": "string" },
                "latitude": { "type": "number" },
                "longitude": { "type": "number" },
                "altitude": { "type": "number" },
                "speed": { "type": "number" },
                "bearing": { "type": "number" },
                "horizontalAccuracyMeters": { "type": "number" }
            }),
            json!(["dbId", "latitude", "longitude"]),
        ),
        edge_tool(
            "edge_install_apk_batch",
            "通过 HTTP(S) URL 向多台 K30 云手机批量安装 APK。",
            json!({
                "hostId": { "type": "string" },
                "dbIds": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "url": { "type": "string" }
            }),
            json!(["dbIds", "url"]),
        ),
        edge_tool(
            "edge_upload_file_batch",
            "通过 HTTP(S) URL 向多台 K30 云手机批量上传文件。",
            json!({
                "hostId": { "type": "string" },
                "dbIds": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "url": { "type": "string" },
                "path": { "type": "string", "description": "可选，目标目录，默认 /storage/emulated/0/Download。" }
            }),
            json!(["dbIds", "url"]),
        ),
        edge_tool(
            "edge_update_user_prop",
            "批量更新指定 K30 云手机的自定义 Android 系统属性。",
            json!({
                "hostId": { "type": "string" },
                "dbIds": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                "userProp": {
                    "description": "自定义 Android 系统属性：JSON 对象，或内容为 JSON 对象的字符串（两种形式等价）。",
                    "oneOf": [{ "type": "object" }, { "type": "string" }]
                },
                "isRestart": { "type": "boolean" }
            }),
            json!(["dbIds", "userProp"]),
        ),
    ]
}

fn err_str(err: K30Error) -> String {
    serde_json::to_string(&err.to_value()).unwrap_or_else(|_| err.message)
}

fn opt_str(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn req_str(args: &Map<String, Value>, key: &str) -> Result<String, String> {
    opt_str(args, key)
        .ok_or_else(|| err_str(K30Error::invalid_input(format!("缺少必填参数: {key}"))))
}

fn opt_str_list(args: &Map<String, Value>, key: &str) -> Vec<String> {
    args.get(key)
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

/// 统一解析 MCP `userProp` 参数：接受 JSON 对象或内容为 JSON 对象的字符串；
/// 缺失/null 视为未提供；其余类型使用统一错误消息拒绝。
fn normalize_user_prop_arg(args: &Map<String, Value>) -> Result<Option<String>, String> {
    match args.get("userProp") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => normalize_user_prop_value(value).map(Some).map_err(err_str),
    }
}

fn client_for(ctx: &AppContext, args: &Map<String, Value>) -> Result<K30Client, String> {
    let host_id = opt_str(args, "hostId");
    let host = resolve_host_in(ctx, host_id.as_deref()).map_err(err_str)?;
    K30Client::new(&host.base_url).map_err(err_str)
}

fn host_and_client_for(
    ctx: &AppContext,
    args: &Map<String, Value>,
) -> Result<(crate::k30::models::K30HostConfig, K30Client), String> {
    let host_id = opt_str(args, "hostId");
    let host = resolve_host_in(ctx, host_id.as_deref()).map_err(err_str)?;
    let client = K30Client::new(&host.base_url).map_err(err_str)?;
    Ok((host, client))
}

/// 根据 K30 宿主机地址与实例信息生成官方 VMOS Edge Control MCP SSE 端点。
/// - Macvlan 实例：`http://{device_ip}:18185/mcp/sse`
/// - Bridge/NAT 实例：`http://{host_base_url}/android_api/v2/{db_id}/mcp/sse`
pub(crate) fn build_vmos_mcp_sse_url(base_url: &str, db_id: &str, macvlan_ip: Option<&str>) -> String {
    if let Some(ip) = macvlan_ip.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("http://{ip}:18185/mcp/sse");
    }
    let trimmed = base_url.trim().trim_end_matches('/');
    format!("{trimmed}/android_api/v2/{}/mcp/sse", db_id.trim())
}

fn attach_mcp_sse_url(mut item: Value, base_url: &str) -> Value {
    if let Some(obj) = item.as_object_mut() {
        let db_id = obj
            .get("db_id")
            .or_else(|| obj.get("dbId"))
            .or_else(|| obj.get("name"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let is_macvlan = obj
            .get("network_mode")
            .or_else(|| obj.get("networkMode"))
            .and_then(Value::as_str)
            .map(|s| s.eq_ignore_ascii_case("macvlan"))
            .unwrap_or(false)
            || obj
                .get("is_macvlan")
                .or_else(|| obj.get("isMacvlan"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let macvlan_ip = if is_macvlan {
            obj.get("macvlan_ip")
                .or_else(|| obj.get("macvlanIp"))
                .or_else(|| obj.get("ip"))
                .and_then(Value::as_str)
        } else {
            None
        };
        if let Some(id) = db_id.filter(|s| !s.trim().is_empty()) {
            let url = build_vmos_mcp_sse_url(base_url, &id, macvlan_ip);
            obj.insert("mcpSseUrl".to_string(), Value::String(url));
        }
    }
    item
}

pub(super) async fn dispatch_edge_tool(
    ctx: &AppContext,
    name: &str,
    args: &Map<String, Value>,
) -> Option<Result<Value, String>> {
    if !EDGE_TOOL_NAMES.contains(&name) {
        return None;
    }
    let result = match name {
        "edge_list_hosts" => list_hosts_in(ctx).map(|h| json!(h)).map_err(err_str),
        "edge_host_status" => match client_for(ctx, args) {
            Ok(client) => client
                .host_overview()
                .await
                .map(|ov| {
                    let mut ov = sanitize_overview_json(ov);
                    attach_probes_to_overview(ctx, opt_str(args, "hostId").as_deref(), &mut ov);
                    ov
                })
                .map_err(err_str),
            Err(e) => Err(e),
        },
        "edge_list_instances" => match host_and_client_for(ctx, args) {
            Ok((host, client)) => client
                .list_instances()
                .await
                .map(|v| {
                    let mut sanitized: Vec<Value> = v
                        .iter()
                        .map(|item| attach_mcp_sse_url(sanitize_instance_json(item), &host.base_url))
                        .collect();
                    attach_probes_to_instances(
                        ctx,
                        opt_str(args, "hostId").as_deref(),
                        &mut sanitized,
                    );
                    json!(sanitized)
                })
                .map_err(err_str),
            Err(e) => Err(e),
        },
        "edge_create_instance" => {
            let user_prop = match normalize_user_prop_arg(args) {
                Ok(value) => value,
                Err(e) => return Some(Err(e)),
            };
            let mut body = Value::Object(args.clone());
            if let Some(obj) = body.as_object_mut() {
                obj.remove("hostId");
                obj.remove("userProp");
            }
            let mut input: K30CreateInstanceInput = match serde_json::from_value(body) {
                Ok(v) => v,
                Err(err) => {
                    return Some(Err(err_str(K30Error::invalid_input(format!(
                        "创建实例参数无效: {err}"
                    )))));
                }
            };
            if !(1..=12).contains(&input.count) {
                return Some(Err(err_str(K30Error::invalid_input(
                    "count 必须在 1 到 12 之间",
                ))));
            }
            input.user_prop = user_prop;
            match client_for(ctx, args) {
                Ok(client) => client.create_instance(&input).await.map_err(err_str),
                Err(e) => Err(e),
            }
        }
        "edge_instance_action" => {
            let action_val = match args.get("action") {
                Some(v) => v.clone(),
                None => {
                    return Some(Err(err_str(K30Error::invalid_input(
                        "缺少必填参数: action",
                    ))));
                }
            };
            let action: K30InstanceAction = match serde_json::from_value(action_val) {
                Ok(a) => a,
                Err(err) => {
                    return Some(Err(err_str(K30Error::invalid_input(format!(
                        "无效的 action 参数: {err}"
                    )))));
                }
            };
            let db_ids = opt_str_list(args, "dbIds");
            if let Err(err) = join_clean_db_ids(&db_ids) {
                return Some(Err(err_str(err)));
            }
            for id in &db_ids {
                if let Err(err) = validate_db_id(id) {
                    return Some(Err(err_str(err)));
                }
            }
            match client_for(ctx, args) {
                Ok(client) => client.instance_action(action, &db_ids).await.map_err(err_str),
                Err(e) => Err(e),
            }
        }
        "edge_proxy_get" => match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
            Ok(db_id) => get_proxy_in(ctx, opt_str(args, "hostId").as_deref(), &db_id)
                .await
                .map_err(err_str),
            Err(e) => Err(e),
        },
        "edge_proxy_set" => {
            let db_id = match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let host_id = opt_str(args, "hostId");
            let switch_legacy = args
                .get("switchFromLegacy")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let skip_probe = args
                .get("skipProbe")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let relay_node_id = opt_str(args, "relayNodeId");
            let exit_node_id = opt_str(args, "exitNodeId");
            let proxy_id = opt_str(args, "proxyId");
            let has_raw = opt_str(args, "proxyUrl").is_some()
                || opt_str(args, "proxyType").is_some()
                || opt_str(args, "server").is_some();
            if (relay_node_id.is_some() || exit_node_id.is_some())
                && (proxy_id.is_some() || has_raw)
            {
                return Some(Err(err_str(K30Error::invalid_input(
                    "relayNodeId/exitNodeId 不能与 proxyId/proxyUrl/结构化代理字段同时使用",
                ))));
            }
            let node_binding = relay_node_id.is_some() || exit_node_id.is_some();
            let (req_res, meta, transit_id): (Result<K30ProxyRequest, String>, BindingMeta, Option<String>) =
                if node_binding {
                    let relay_node = match relay_node_id.as_deref() {
                        Some(id) => match resolve_vpn_node_in(ctx, id) {
                            Ok(node) => Some(node),
                            Err(err) => return Some(Err(err_str(err))),
                        },
                        None => None,
                    };
                    let exit_node = match exit_node_id.as_deref() {
                        Some(id) => match resolve_vpn_node_in(ctx, id) {
                            Ok(node) => Some(node),
                            Err(err) => return Some(Err(err_str(err))),
                        },
                        None => None,
                    };
                    let built = match (relay_node.as_ref(), exit_node.as_ref()) {
                        (Some(relay), Some(exit)) => build_relay_exit_request(relay, exit),
                        (Some(relay), None) => vpn_node_to_proxy_request(relay),
                        (None, Some(exit)) => vpn_node_to_proxy_request(exit),
                        (None, None) => Err(K30Error::invalid_input(
                            "请提供 relayNodeId 或 exitNodeId",
                        )),
                    }
                    .map_err(err_str);
                    let label = built
                        .as_ref()
                        .ok()
                        .and_then(|req| req.name.clone());
                    (
                        built,
                        BindingMeta {
                            relay_node_id: relay_node_id.clone(),
                            exit_node_id: exit_node_id.clone(),
                            label,
                            ..Default::default()
                        },
                        None,
                    )
                } else if let Some(proxy_id) = proxy_id {
                    let transit_id = opt_str(args, "transitProxyId");
                    let built = build_xiya_proxy_request_in(
                        ctx,
                        &proxy_id,
                        transit_id.as_deref(),
                        opt_str_list(args, "bypassIpList"),
                        opt_str_list(args, "bypassDomainList"),
                    )
                    .map_err(err_str);
                    (
                        built,
                        BindingMeta {
                            proxy_id: Some(proxy_id.clone()),
                            label: Some(proxy_id),
                            ..Default::default()
                        },
                        transit_id,
                    )
                } else {
                    let mut body = Value::Object(args.clone());
                    if let Some(obj) = body.as_object_mut() {
                        for key in [
                            "hostId",
                            "dbId",
                            "switchFromLegacy",
                            "skipProbe",
                            "relayNodeId",
                            "exitNodeId",
                            "proxyId",
                            "transitProxyId",
                        ] {
                            obj.remove(key);
                        }
                    }
                    let built = serde_json::from_value::<K30ProxyRequest>(body).map_err(|err| {
                        err_str(K30Error::invalid_input(format!("代理参数无效: {err}")))
                    });
                    let label = built.as_ref().ok().and_then(|req| req.name.clone());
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
                Ok(req) => req,
                Err(e) => return Some(Err(e)),
            };
            if let Err(err) = validate_k30_proxy_request(&req) {
                return Some(Err(err_str(err)));
            }
            bind_request_in(
                ctx,
                host_id.as_deref(),
                &db_id,
                req,
                transit_id.as_deref(),
                switch_legacy,
                skip_probe,
                meta,
            )
            .await
            .map_err(err_str)
        }
        "edge_proxy_stop" => {
            let legacy = args.get("legacy").and_then(Value::as_bool).unwrap_or(false);
            match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
                Ok(db_id) => stop_proxy_in(
                    ctx,
                    opt_str(args, "hostId").as_deref(),
                    &db_id,
                    legacy,
                )
                .await
                .map_err(err_str),
                Err(e) => Err(e),
            }
        }
        "edge_proxy_probe_egress" => match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
            Ok(db_id) => probe_and_persist_in(ctx, opt_str(args, "hostId").as_deref(), &db_id)
                .await
                .map_err(err_str),
            Err(e) => Err(e),
        },
        "edge_screenshot" => match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
            Ok(db_id) => match client_for(ctx, args) {
                Ok(client) => client.screenshot_data_url(&db_id).await.map_err(err_str),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "edge_adb_info" => match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
            Ok(db_id) => match host_and_client_for(ctx, args) {
                Ok((host, client)) => client
                    .adb_info(&db_id)
                    .await
                    .map(|mut val| {
                        let url = build_vmos_mcp_sse_url(&host.base_url, &db_id, None);
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("mcpSseUrl".to_string(), Value::String(url));
                        }
                        val
                    })
                    .map_err(err_str),
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        },
        "edge_exec_shell" => match (
            req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)),
            req_str(args, "cmd"),
        ) {
            (Ok(db_id), Ok(cmd)) => match client_for(ctx, args) {
                Ok(client) => client.exec_shell(&db_id, &cmd).await.map_err(err_str),
                Err(e) => Err(e),
            },
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        "edge_gps_inject" => {
            let db_id = match req_str(args, "dbId").and_then(|d| validate_db_id(&d).map_err(err_str)) {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let mut payload = Value::Object(args.clone());
            if let Some(obj) = payload.as_object_mut() {
                obj.remove("hostId");
                obj.remove("dbId");
            }
            if let Err(err) = validate_gps_payload(&payload) {
                return Some(Err(err_str(err)));
            }
            match client_for(ctx, args) {
                Ok(client) => match client.gps_inject(&db_id, &payload).await {
                    Ok(value) => {
                        if let (Some(latitude), Some(longitude)) = (
                            payload.get("latitude").and_then(Value::as_f64),
                            payload.get("longitude").and_then(Value::as_f64),
                        ) {
                            let host_id = opt_str(args, "hostId");
                            let host_key = probe_host_key_in(ctx, host_id.as_deref());
                            let _ = probe_store::save_gps_in(
                                ctx,
                                K30GpsRecord {
                                    host_key,
                                    db_id,
                                    latitude,
                                    longitude,
                                    updated_at: probe_store::now_unix_secs(),
                                },
                            );
                        }
                        Ok(value)
                    }
                    Err(err) => Err(err_str(err)),
                },
                Err(e) => Err(e),
            }
        }
        "edge_install_apk_batch" => {
            let db_ids = opt_str_list(args, "dbIds");
            if let Err(err) = join_clean_db_ids(&db_ids) {
                return Some(Err(err_str(err)));
            }
            for id in &db_ids {
                if let Err(err) = validate_db_id(id) {
                    return Some(Err(err_str(err)));
                }
            }
            let url = match req_str(args, "url")
                .and_then(|u| validate_http_url(&u, "APK URL").map_err(err_str))
            {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            match client_for(ctx, args) {
                Ok(client) => client
                    .install_apk_from_url_batch(&db_ids, &url)
                    .await
                    .map_err(err_str),
                Err(e) => Err(e),
            }
        }
        "edge_upload_file_batch" => {
            let db_ids = opt_str_list(args, "dbIds");
            if let Err(err) = join_clean_db_ids(&db_ids) {
                return Some(Err(err_str(err)));
            }
            for id in &db_ids {
                if let Err(err) = validate_db_id(id) {
                    return Some(Err(err_str(err)));
                }
            }
            let url = match req_str(args, "url")
                .and_then(|u| validate_http_url(&u, "文件 URL").map_err(err_str))
            {
                Ok(v) => v,
                Err(e) => return Some(Err(e)),
            };
            let path = opt_str(args, "path");
            if let Err(err) = validate_upload_target_path(path.as_deref()) {
                return Some(Err(err_str(err)));
            }
            match client_for(ctx, args) {
                Ok(client) => client
                    .upload_file_from_url_batch(&db_ids, &url, path.as_deref())
                    .await
                    .map_err(err_str),
                Err(e) => Err(e),
            }
        }
        "edge_update_user_prop" => {
            let db_ids = opt_str_list(args, "dbIds");
            if let Err(err) = join_clean_db_ids(&db_ids) {
                return Some(Err(err_str(err)));
            }
            for id in &db_ids {
                if let Err(err) = validate_db_id(id) {
                    return Some(Err(err_str(err)));
                }
            }
            let user_prop = match normalize_user_prop_arg(args) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    return Some(Err(err_str(K30Error::invalid_input(
                        "缺少必填参数: userProp",
                    ))));
                }
                Err(e) => return Some(Err(e)),
            };
            let is_restart = args.get("isRestart").and_then(Value::as_bool).unwrap_or(false);
            match client_for(ctx, args) {
                Ok(client) => client
                    .update_user_prop(&db_ids, &Value::String(user_prop), is_restart)
                    .await
                    .map_err(err_str),
                Err(e) => Err(e),
            }
        }
        _ => return None,
    };
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_vmos_mcp_sse_url_for_bridge_and_macvlan() {
        assert_eq!(
            build_vmos_mcp_sse_url("http://192.168.1.106:18182/", "EDGE_TEST_01", None),
            "http://192.168.1.106:18182/android_api/v2/EDGE_TEST_01/mcp/sse"
        );
        assert_eq!(
            build_vmos_mcp_sse_url("http://192.168.1.106:18182", "EDGE1", Some("192.168.1.210")),
            "http://192.168.1.210:18185/mcp/sse"
        );
    }

    #[test]
    fn attach_mcp_sse_url_handles_bridge_and_macvlan_objects() {
        let bridge = attach_mcp_sse_url(
            json!({ "db_id": "EDGEB1", "network_mode": "bridge", "ip": "172.17.0.3" }),
            "http://192.168.1.106:18182",
        );
        assert_eq!(
            bridge["mcpSseUrl"],
            "http://192.168.1.106:18182/android_api/v2/EDGEB1/mcp/sse"
        );

        let mac = attach_mcp_sse_url(
            json!({ "db_id": "EDGEM1", "network_mode": "macvlan", "macvlan_ip": "192.168.1.220" }),
            "http://192.168.1.106:18182",
        );
        assert_eq!(mac["mcpSseUrl"], "http://192.168.1.220:18185/mcp/sse");
    }

    #[test]
    fn edge_tool_catalog_exposes_proxy_probe_and_matching_schemas() {
        assert_eq!(EDGE_TOOL_NAMES.len(), 16);
        assert!(EDGE_TOOL_NAMES.contains(&"edge_proxy_probe_egress"));
        let tools = edge_tools();
        assert_eq!(tools.len(), 16);

        let probe = tools
            .iter()
            .find(|tool| tool["name"] == "edge_proxy_probe_egress")
            .expect("应存在 edge_proxy_probe_egress 工具");
        assert_eq!(probe["inputSchema"]["required"], json!(["dbId"]));
        assert_eq!(probe["inputSchema"]["additionalProperties"], false);
        assert!(probe["inputSchema"]["properties"]["hostId"].is_object());

        let proxy_set = tools
            .iter()
            .find(|tool| tool["name"] == "edge_proxy_set")
            .expect("应存在 edge_proxy_set 工具");
        let enum_values = proxy_set["inputSchema"]["properties"]["proxyType"]["enum"]
            .as_array()
            .expect("proxyType enum")
            .clone();
        let expected: Vec<Value> = crate::k30::models::K30_ALLOWED_PROXY_TYPES
            .iter()
            .map(|value| Value::String((*value).to_string()))
            .collect();
        assert_eq!(enum_values, expected);
        assert!(proxy_set["inputSchema"]["properties"]["udp"].is_object());

        for tool_name in ["edge_create_instance", "edge_update_user_prop"] {
            let tool = tools
                .iter()
                .find(|tool| tool["name"] == tool_name)
                .unwrap_or_else(|| panic!("应存在 {tool_name} 工具"));
            assert_eq!(
                tool["inputSchema"]["properties"]["userProp"]["oneOf"],
                json!([{ "type": "object" }, { "type": "string" }]),
                "{tool_name} 的 userProp schema 应接受对象或字符串"
            );
        }
    }

    #[test]
    fn user_prop_arg_accepts_object_and_object_string_with_consistent_errors() {
        let object_form = json!({ "userProp": { "a": "b" } });
        let string_form = json!({ "userProp": " {\"a\":\"b\"} " });
        assert_eq!(
            normalize_user_prop_arg(object_form.as_object().expect("args 对象"))
                .expect("对象形式"),
            Some("{\"a\":\"b\"}".to_string())
        );
        assert_eq!(
            normalize_user_prop_arg(string_form.as_object().expect("args 对象"))
                .expect("字符串形式"),
            Some("{\"a\":\"b\"}".to_string())
        );
        assert_eq!(
            normalize_user_prop_arg(json!({}).as_object().expect("args 对象")).expect("缺省"),
            None
        );
        assert_eq!(
            normalize_user_prop_arg(json!({ "userProp": null }).as_object().expect("args 对象"))
                .expect("null 视为缺省"),
            None
        );

        let expected_error = err_str(K30Error::invalid_input(
            crate::k30::models::USER_PROP_INVALID_MESSAGE,
        ));
        for bad in [
            json!({ "userProp": "not-json" }),
            json!({ "userProp": "[1,2]" }),
            json!({ "userProp": [1, 2] }),
            json!({ "userProp": 12 }),
            json!({ "userProp": true }),
        ] {
            assert_eq!(
                normalize_user_prop_arg(bad.as_object().expect("args 对象")).expect_err("应拒绝"),
                expected_error
            );
        }
    }
}
