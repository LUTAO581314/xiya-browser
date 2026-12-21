//! K30 代理请求校验与 `cbs_proxy_set` 请求体构造（现代 + 旧版兼容双形态）。

use serde_json::{Map, Value};

use super::models::{K30Error, K30ProxyRequest};

// ============================================================
// 纯函数：代理 URI -> K30ProxyRequest
// ============================================================

const ALLOWED_URI_SCHEMES: [&str; 6] = [
    "socks5://",
    "http://",
    "https://",
    "ss://",
    "vmess://",
    "vless://",
];

const PROXY_URL_SCHEME_ERROR: &str = "proxyUrl 仅支持 socks5/http/https/ss/vmess/vless";

/// 解析单条代理 URI，返回直通模式的 `K30ProxyRequest`（仅填 `proxyUrl`）。
pub fn parse_proxy_uri_to_request(
    uri: &str,
    name: Option<String>,
) -> Result<K30ProxyRequest, K30Error> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("代理 URI 不能为空"));
    }
    validate_k30_proxy_url_value(trimmed)?;
    Ok(K30ProxyRequest {
        name,
        proxy_url: Some(trimmed.to_string()),
        ..Default::default()
    })
}

// ============================================================
// 纯函数：K30 代理请求校验（MCP / 前端本地预检 / 客户端入口共用）
// ============================================================

/// K30 `proxyType` 白名单。
/// - OpenAPI 1.1.9.3.1 枚举：shadowsocks / vmess / vless / socks5 / http；
/// - `ss` 是 shadowsocks 的别名（仓库内 `map_proxy_type` 与前端 `normalizeK30ProxyType` 均输出 `ss`）；
/// - `hysteria2` 在实机双形态请求下已实测可用；
/// - `trojan` / `anytls` 实测不受支持或形成黑洞，提前拒绝。
pub const K30_ALLOWED_PROXY_TYPES: [&str; 7] = [
    "socks5",
    "http",
    "ss",
    "shadowsocks",
    "vmess",
    "vless",
    "hysteria2",
];

/// 判断 `proxyType` 是否在 K30 固件支持的白名单内（大小写不敏感、忽略首尾空白）。
pub fn is_allowed_k30_proxy_type(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    K30_ALLOWED_PROXY_TYPES.contains(&lower.as_str())
}

/// 从原始 URL 的 authority 中提取显式端口。
/// 不依赖 `Url::port()`（对特殊 scheme 的默认端口可能返回 None），并拒绝 0 / 非法端口。
fn explicit_port_from_authority(trimmed: &str) -> Result<Option<u16>, K30Error> {
    let Some((_, rest)) = trimmed.split_once("://") else {
        return Ok(None);
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, host_port)| host_port)
        .unwrap_or(authority);
    let port_part = if let Some(ipv6) = host_port.strip_prefix('[') {
        match ipv6.find(']') {
            Some(end) => ipv6[end + 1..].strip_prefix(':'),
            None => None,
        }
    } else {
        host_port.rsplit_once(':').map(|(_, port)| port)
    };
    let Some(port_part) = port_part else {
        return Ok(None);
    };
    if port_part.is_empty() || !port_part.chars().all(|c| c.is_ascii_digit()) {
        return Err(K30Error::invalid_input("proxyUrl 端口格式无效"));
    }
    let port = port_part
        .parse::<u16>()
        .map_err(|_| K30Error::invalid_input("proxyUrl 端口必须在 1-65535 之间"))?;
    if port == 0 {
        return Err(K30Error::invalid_input("proxyUrl 端口必须在 1-65535 之间"));
    }
    Ok(Some(port))
}

pub(crate) fn validate_k30_proxy_url_value(raw: &str) -> Result<(), K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("proxyUrl 不能为空"));
    }
    let lower = trimmed.to_ascii_lowercase();
    let Some(scheme) = ALLOWED_URI_SCHEMES
        .iter()
        .find(|scheme| lower.starts_with(**scheme))
        .copied()
    else {
        // 错误信息不回显 proxyUrl，避免把其中口令写入日志 / UI。
        return Err(K30Error::invalid_input(PROXY_URL_SCHEME_ERROR));
    };
    if trimmed
        .chars()
        .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err(K30Error::invalid_input("proxyUrl 不能包含空白或控制字符"));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| K30Error::invalid_input("proxyUrl 格式无效"))?;
    match parsed.host_str().map(str::trim) {
        Some(host) if !host.is_empty() => {}
        _ => return Err(K30Error::invalid_input("proxyUrl 缺少主机信息")),
    }
    if matches!(scheme, "socks5://" | "http://" | "https://") {
        let explicit_port = explicit_port_from_authority(trimmed)?;
        if explicit_port.is_none() {
            return Err(K30Error::invalid_input(format!(
                "{} proxyUrl 必须包含显式端口",
                scheme.trim_end_matches("://")
            )));
        }
    }
    Ok(())
}

fn validate_k30_proxy_type_field(raw: &str, label: &str) -> Result<(), K30Error> {
    if raw.trim().is_empty() {
        return Err(K30Error::invalid_input(format!("{label}缺少 proxyType")));
    }
    if !is_allowed_k30_proxy_type(raw) {
        let prefix = if label.starts_with("中转") {
            "中转节点"
        } else {
            ""
        };
        return Err(K30Error::invalid_input(format!(
            "{prefix}不支持的代理类型，仅支持 {}",
            K30_ALLOWED_PROXY_TYPES.join("/")
        )));
    }
    Ok(())
}

fn extra_string<'a>(extra: Option<&'a Map<String, Value>>, keys: &[&str]) -> Option<&'a str> {
    let extra = extra?;
    keys.iter().find_map(|key| {
        extra
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn validate_k30_protocol_required_fields(
    proxy_type: &str,
    extra: Option<&Map<String, Value>>,
    label: &str,
) -> Result<(), K30Error> {
    let kind = proxy_type.trim().to_ascii_lowercase();
    if kind == "vless" {
        let Some(reality) = extra
            .and_then(|obj| obj.get("reality-opts"))
            .and_then(Value::as_object)
        else {
            return Ok(());
        };
        if extra_string(Some(reality), &["public-key", "public_key"]).is_none() {
            return Err(K30Error::invalid_input(format!(
                "{label}的 Reality 缺少 public-key"
            )));
        }
        if extra_string(extra, &["servername", "sni"]).is_none() {
            return Err(K30Error::invalid_input(format!(
                "{label}的 Reality 缺少 servername"
            )));
        }
        if extra_string(extra, &["uuid"]).is_none() {
            return Err(K30Error::invalid_input(format!(
                "{label}缺少 VLESS 必填字段 uuid"
            )));
        }
    }
    Ok(())
}

/// 校验即将发送给 K30 `cbs_proxy_set` 的代理请求（供前端 / MCP 在调用 K30 前本地预检）。
///
/// 两种模式二选一：
/// - `proxyUrl`：scheme 必须为 socks5/http/https/ss/vmess/vless，主机部分非空；
///   http/https/socks5 必须显式携带有效端口（`Url::parse` 校验）；
/// - 结构化：`proxyType` ∈ [`K30_ALLOWED_PROXY_TYPES`] + 非空 `server` + `port > 0`。
///
/// 若带 `transit`，同样校验其类型 / server / port。错误信息不回显代理口令或完整 URL。
pub fn validate_k30_proxy_request(req: &K30ProxyRequest) -> Result<(), K30Error> {
    let proxy_url = req
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match proxy_url {
        Some(uri) => {
            validate_k30_proxy_url_value(uri)?;
            if let Some(proxy_type) = req
                .proxy_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                // 同时携带结构化字段时也要求类型合法，避免 K30 采用未支持协议。
                validate_k30_proxy_type_field(proxy_type, "代理")?;
            }
        }
        None => {
            let proxy_type = req.proxy_type.as_deref().unwrap_or("");
            if proxy_type.trim().is_empty() {
                return Err(K30Error::invalid_input(
                    "代理配置必须提供 proxyUrl，或提供 proxyType + server + port",
                ));
            }
            validate_k30_proxy_type_field(proxy_type, "代理")?;
            let server = req.server.as_deref().map(str::trim).unwrap_or("");
            if server.is_empty() {
                return Err(K30Error::invalid_input("代理 server 不能为空"));
            }
            match req.port {
                Some(port) if port > 0 => {}
                _ => return Err(K30Error::invalid_input("代理 port 必须为 1-65535")),
            }
            validate_k30_protocol_required_fields(
                proxy_type,
                req.extra.as_ref(),
                "代理",
            )?;
        }
    }
    if let Some(transit) = &req.transit {
        validate_k30_proxy_type_field(&transit.proxy_type, "中转代理")?;
        if transit.server.trim().is_empty() {
            return Err(K30Error::invalid_input("中转代理 server 不能为空"));
        }
        if transit.port == 0 {
            return Err(K30Error::invalid_input("中转代理 port 必须为 1-65535"));
        }
        validate_k30_protocol_required_fields(
            &transit.proxy_type,
            transit.extra.as_ref(),
            "中转代理",
        )?;
    }
    Ok(())
}

// ============================================================
// 纯函数：K30 cbs_proxy_set 请求体（现代 + 旧版兼容双形态）
// ============================================================

const PROXY_TOP_LEVEL_PROTECTED_KEYS: [&str; 16] = [
    "name",
    "proxyType",
    "proxyName",
    "type",
    "ip",
    "server",
    "port",
    "udp",
    "udpDisabled",
    "extra",
    "transit",
    "nodes",
    "bypassIpList",
    "bypassDomainList",
    "rules",
    "proxyUrl",
];

const PROXY_NODE_PROTECTED_KEYS: [&str; 6] =
    ["name", "ip", "server", "port", "proxyName", "type"];

fn is_blank_extra_text(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.is_empty()
        || trimmed == "~"
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("undefined")
        || trimmed.eq_ignore_ascii_case("none")
}

/// `extra` 中的空值：null、空字符串/纯空白、字面量 `"null"` / `"undefined"` / `"none"` / `"~"`。
fn is_blank_extra_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => is_blank_extra_text(text),
        _ => false,
    }
}

fn is_blank_container(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.is_empty(),
        Value::Array(items) => items.is_empty(),
        _ => false,
    }
}

/// 递归清理 `extra` 值：嵌套对象丢弃空值键，数组过滤空值元素，并丢弃清空后的容器。
pub(crate) fn sanitize_extra_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, val) in map {
                if key.is_empty() || is_blank_extra_value(val) {
                    continue;
                }
                let cleaned = sanitize_extra_value(val);
                if is_blank_container(&cleaned) {
                    continue;
                }
                out.insert(key.clone(), cleaned);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|item| !is_blank_extra_value(item))
                .map(sanitize_extra_value)
                .filter(|item| !is_blank_container(item))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 从旧缓存中损坏的类 YAML 字符串里提取单个标量字段，例如
/// `{ path: /3021/index` 或 `{ Host: example.com } }`。
fn extract_scalar_field(raw: &str, field: &str) -> Option<String> {
    let lower = raw.to_ascii_lowercase();
    let needle = field.to_ascii_lowercase();
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find(&needle) {
        let idx = from + pos;
        let after = &raw[idx + field.len()..];
        let trimmed = after.trim_start();
        if let Some(rest) = trimmed.strip_prefix(':') {
            let value = rest.trim_start();
            let end = value
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | '}' | ']' | '{' | '['))
                .unwrap_or(value.len());
            let candidate = value[..end].trim_matches(|c| c == '"' || c == '\'');
            if !candidate.is_empty() && !is_blank_extra_text(candidate) {
                return Some(candidate.to_string());
            }
        }
        from = idx + field.len();
    }
    None
}

fn merge_headers(
    target: &mut Map<String, Value>,
    source: &Value,
) {
    match source {
        Value::Object(map) => {
            for (key, val) in map {
                if key.is_empty() || is_blank_extra_value(val) {
                    continue;
                }
                let already = target
                    .keys()
                    .any(|existing| existing.eq_ignore_ascii_case(key));
                if !already {
                    target.insert(key.clone(), val.clone());
                }
            }
        }
        Value::String(text) => {
            if let Some(host) = extract_scalar_field(text, "host") {
                if !target.keys().any(|key| key.eq_ignore_ascii_case("host")) {
                    target.insert("Host".to_string(), Value::String(host));
                }
            }
        }
        _ => {}
    }
}

/// 修复旧缓存节点：把字符串形态的 `ws-opts` / `headers` 归一化为 mihomo 原生对象，
/// 无 `flow` 等占位串，确保 K30 FFI 的 `nodes[0]` 可直接作为 mihomo proxy 配置。
fn normalize_ws_extra(extra: &mut Map<String, Value>) {
    let network = extra
        .get("network")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let original_ws = extra.remove("ws-opts");
    let mut ws_opts: Map<String, Value> = Map::new();
    let mut path: Option<String> = None;
    let mut headers = Map::new();
    let mut had_ws_opts = false;

    match original_ws {
        Some(Value::Object(map)) => {
            had_ws_opts = true;
            for (key, val) in map {
                if key.is_empty() || is_blank_extra_value(&val) {
                    continue;
                }
                if key == "path" {
                    if let Some(text) = val.as_str() {
                        if !is_blank_extra_text(text) {
                            path = Some(text.trim().to_string());
                        }
                    }
                    continue;
                }
                if key == "headers" {
                    merge_headers(&mut headers, &val);
                    continue;
                }
                ws_opts.insert(key, val);
            }
        }
        Some(Value::String(text)) => {
            had_ws_opts = true;
            if let Some(found) = extract_scalar_field(&text, "path") {
                path = Some(found);
            }
            if let Some(host) = extract_scalar_field(&text, "host") {
                headers.insert("Host".to_string(), Value::String(host));
            }
        }
        _ => {}
    }

    if path.is_none() {
        if let Some(found) = extra
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !is_blank_extra_text(text))
        {
            path = Some(found.to_string());
        }
    }
    let legacy_headers = extra.remove("headers");
    if let Some(value) = legacy_headers.as_ref() {
        merge_headers(&mut headers, value);
    }
    if let Some(found) = path {
        ws_opts.insert("path".to_string(), Value::String(found));
    }
    if !headers.is_empty() {
        ws_opts.insert("headers".to_string(), Value::Object(headers));
    }
    if had_ws_opts || (network == "ws" && !ws_opts.is_empty()) {
        if !ws_opts.is_empty() {
            extra.insert("ws-opts".to_string(), Value::Object(ws_opts));
        }
    }
}

fn normalize_auth_extra(proxy_type: &str, extra: &mut Map<String, Value>) {
    let lower = proxy_type.trim().to_ascii_lowercase();
    if !matches!(lower.as_str(), "socks5" | "http" | "https") {
        return;
    }
    let username = extra
        .get("username")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    match username {
        Some(user) => {
            extra.insert("username".to_string(), Value::String(user.clone()));
            extra.insert("account".to_string(), Value::String(user));
        }
        None => {
            extra.remove("username");
            extra.remove("password");
            extra.insert("account".to_string(), Value::String(String::new()));
        }
    }
}

fn protocol_names(proxy_type: &str) -> (String, String) {
    let trimmed = proxy_type.trim();
    if trimmed.eq_ignore_ascii_case("ss") || trimmed.eq_ignore_ascii_case("shadowsocks") {
        ("ss".to_string(), "shadowsocks".to_string())
    } else {
        (trimmed.to_string(), trimmed.to_string())
    }
}

fn sanitize_protocol_extra(
    extra: Option<&Map<String, Value>>,
    proxy_type: &str,
) -> Map<String, Value> {
    let mut cleaned: Map<String, Value> = extra
        .map(|extra| {
            extra
                .iter()
                .filter(|(key, val)| {
                    !key.is_empty()
                        && !PROXY_TOP_LEVEL_PROTECTED_KEYS.contains(&key.as_str())
                        && !is_blank_extra_value(val)
                })
                .map(|(key, val)| (key.clone(), sanitize_extra_value(val)))
                .filter(|(_, val)| !is_blank_container(val))
                .collect()
        })
        .unwrap_or_default();
    normalize_ws_extra(&mut cleaned);
    normalize_auth_extra(proxy_type, &mut cleaned);
    cleaned
}

fn build_proxy_node(
    display_name: &str,
    proxy_type: &str,
    server: &str,
    port: u16,
    extra_entries: &[(String, Value)],
) -> Value {
    let (legacy_type, legacy_proxy_name) = protocol_names(proxy_type);
    let mut node = Map::new();
    node.insert("name".to_string(), Value::String(display_name.to_string()));
    node.insert("server".to_string(), Value::String(server.to_string()));
    node.insert("ip".to_string(), Value::String(server.to_string()));
    node.insert("port".to_string(), Value::from(port));
    node.insert(
        "proxyName".to_string(),
        Value::String(legacy_proxy_name),
    );
    node.insert("type".to_string(), Value::String(legacy_type));
    for (key, val) in extra_entries {
        if PROXY_NODE_PROTECTED_KEYS.contains(&key.as_str()) {
            continue;
        }
        node.insert(key.clone(), val.clone());
    }
    Value::Object(node)
}

/// 构造 K30 `cbs_proxy_set` 请求体。
///
/// 实机（CBS 1.1.9.3.1，bridge 网络为 engineType=1 的 FFI 单实例 mihomo）验证：
/// - `mihomo.json` 的 `proxies[0]` 直接取自 `nodes[0]`，因此 `nodes` 必须携带
///   mihomo 原生字段（`ws-opts` / `skip-cert-verify` / `username` 等）；
/// - 链式代理时 `nodes` 顺序为 `[transit, exit]`，K30 会为 exit 自动写入 `dialer-proxy`；
/// - 顶层继续保留现代字段与旧版兼容字段（`proxyName` / `type` / `ip` 等）用于回读与兼容；
/// - `extra` 递归剔除 null / 空串 / `"null"` / `"undefined"` / `"none"` / `"~"`；
/// - `socks5` / `http` 同时写入 `username` 与 `account`，无用户名时显式清空 `account`；
/// - shadowsocks 兼容实机已验证形态：`proxyType` 保持请求原值，旧版 `type` 与
///   `nodes[].type` 使用 `ss`，`proxyName` 与 `nodes[].proxyName` 使用 `shadowsocks`。
///
/// 仅 `proxyUrl` 模式（无结构化 `proxyType/server/port`）时保持原样，不伪造兼容节点。
/// 构造前统一校验请求，确保任何调用方都无法绕过入口校验。
pub fn build_k30_proxy_set_body(req: &K30ProxyRequest) -> Result<Value, K30Error> {
    validate_k30_proxy_request(req)?;
    let mut value = serde_json::to_value(req)
        .map_err(|_| K30Error::invalid_input("序列化代理设置请求失败"))?;
    let Some(obj) = value.as_object_mut() else {
        return Err(K30Error::invalid_input("序列化代理设置请求失败"));
    };

    let proxy_type = req
        .proxy_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let server = req
        .server
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let port = req.port.filter(|p| *p > 0);
    let (Some(proxy_type), Some(server), Some(port)) = (proxy_type, server, port) else {
        return Ok(value);
    };

    let display_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(proxy_type)
        .to_string();
    let (legacy_type, legacy_proxy_name) = protocol_names(proxy_type);

    let sanitized_extra = sanitize_protocol_extra(req.extra.as_ref(), proxy_type);
    if sanitized_extra.is_empty() {
        obj.remove("extra");
    } else {
        obj.insert(
            "extra".to_string(),
            Value::Object(sanitized_extra.clone()),
        );
    }
    let extra_entries: Vec<(String, Value)> = sanitized_extra
        .iter()
        .map(|(key, val)| (key.clone(), val.clone()))
        .collect();

    obj.entry("name".to_string())
        .or_insert_with(|| Value::String(display_name.clone()));
    obj.entry("proxyName".to_string())
        .or_insert_with(|| Value::String(legacy_proxy_name.clone()));
    obj.entry("type".to_string())
        .or_insert_with(|| Value::String(legacy_type.clone()));
    obj.entry("ip".to_string())
        .or_insert_with(|| Value::String(server.to_string()));
    obj.entry("udp".to_string()).or_insert(Value::Bool(true));
    obj.entry("udpDisabled".to_string())
        .or_insert(Value::Bool(false));

    for (key, val) in &extra_entries {
        if PROXY_TOP_LEVEL_PROTECTED_KEYS.contains(&key.as_str()) {
            continue;
        }
        if !obj.contains_key(key) {
            obj.insert(key.clone(), val.clone());
        }
    }

    // 顶层账号字段必须与 extra / nodes[0] 一致；无用户名时显式清空 account。
    if matches!(proxy_type.to_ascii_lowercase().as_str(), "socks5" | "http" | "https") {
        match sanitized_extra.get("account") {
            Some(Value::String(account)) if !account.is_empty() => {
                obj.insert("account".to_string(), Value::String(account.clone()));
                obj.insert("username".to_string(), Value::String(account.clone()));
                if let Some(password) = sanitized_extra.get("password") {
                    obj.insert("password".to_string(), password.clone());
                } else {
                    obj.remove("password");
                }
            }
            _ => {
                obj.insert("account".to_string(), Value::String(String::new()));
                obj.remove("username");
                obj.remove("password");
            }
        }
    }

    let exit_node = build_proxy_node(&display_name, proxy_type, server, port, &extra_entries);
    let mut nodes = Vec::new();
    if let Some(transit) = req.transit.as_ref() {
        let transit_type = transit.proxy_type.trim();
        let transit_server = transit.server.trim();
        let transit_port = transit.port;
        let base_transit_name = transit
            .name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{display_name}-transit"));
        let transit_name = if base_transit_name == display_name {
            format!("{base_transit_name}-transit")
        } else {
            base_transit_name
        };
        let transit_extra = sanitize_protocol_extra(transit.extra.as_ref(), transit_type);
        let transit_entries: Vec<(String, Value)> = transit_extra
            .iter()
            .map(|(key, val)| (key.clone(), val.clone()))
            .collect();
        let transit_node = build_proxy_node(
            &transit_name,
            transit_type,
            transit_server,
            transit_port,
            &transit_entries,
        );
        let (transit_legacy_type, _) = protocol_names(transit_type);
        let mut transit_value = Map::new();
        transit_value.insert("name".to_string(), Value::String(transit_name.clone()));
        transit_value.insert(
            "type".to_string(),
            Value::String(transit_legacy_type),
        );
        transit_value.insert(
            "server".to_string(),
            Value::String(transit_server.to_string()),
        );
        transit_value.insert("port".to_string(), Value::from(transit_port));
        if !transit_extra.is_empty() {
            transit_value.insert("extra".to_string(), Value::Object(transit_extra));
        }
        obj.insert("transit".to_string(), Value::Object(transit_value));
        nodes.push(transit_node);
    }
    nodes.push(exit_node);
    obj.insert("nodes".to_string(), Value::Array(nodes));
    Ok(value)
}
