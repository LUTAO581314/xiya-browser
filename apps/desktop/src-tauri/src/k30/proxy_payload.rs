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
        return Err(K30Error::invalid_input(format!(
            "{label}不支持的代理类型，仅支持 {}",
            K30_ALLOWED_PROXY_TYPES.join("/")
        )));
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

/// `extra` 中的空值：null、空字符串/纯空白、字面量 `"null"` / `"undefined"`（大小写不敏感）。
fn is_blank_extra_value(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => {
            let trimmed = text.trim();
            trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("null")
                || trimmed.eq_ignore_ascii_case("undefined")
        }
        _ => false,
    }
}

/// 递归清理 `extra` 值：嵌套对象丢弃空值键，数组过滤空值元素。
pub(crate) fn sanitize_extra_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, val) in map {
                if key.is_empty() || is_blank_extra_value(val) {
                    continue;
                }
                out.insert(key.clone(), sanitize_extra_value(val));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .filter(|item| !is_blank_extra_value(item))
                .map(sanitize_extra_value)
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 构造 K30 `cbs_proxy_set` 请求体。
///
/// 实机（CBS 1.1.9.3.1）上仅现代结构化字段对 VLESS / hysteria2 不生效，需要同时携带旧版兼容字段：
/// - 顶层：保留现代 `name` / `proxyType` / `server` / `port` / `extra` / `transit` 等字段，
///   额外补充 `proxyName` / `type` / `ip`，默认 `udp: true`、`udpDisabled: false`；
/// - `extra` 先递归清理空值（null / 空字符串 / `"null"` / `"undefined"`）并剔除与保留字段冲突的键，
///   再将协议字段同时展开到顶层（不覆盖受保护的现代/兼容字段）与 `nodes[0]`；
/// - `nodes[0]`：`{ name, server, ip, port, proxyName, type, ...extra }`；
/// - `transit` 保持现代结构并序列化为 `type` 字段。
/// - shadowsocks 兼容实机已验证形态：现代 `proxyType` 保持请求原值（如 `ss` / `shadowsocks`），
///   旧版 `type` 与 `nodes[0].type` 使用 `ss`，`proxyName` 与 `nodes[0].proxyName` 使用 `shadowsocks`。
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
    let is_shadowsocks =
        proxy_type.eq_ignore_ascii_case("ss") || proxy_type.eq_ignore_ascii_case("shadowsocks");
    let (legacy_type, legacy_proxy_name): (String, String) = if is_shadowsocks {
        ("ss".to_string(), "shadowsocks".to_string())
    } else {
        (proxy_type.to_string(), proxy_type.to_string())
    };

    // 递归清理 extra，并剔除会与顶层现代/兼容字段冲突的键（与前端 buildK30ProxyRequestFromVpnNode 行为一致）。
    let sanitized_extra: Map<String, Value> = req
        .extra
        .as_ref()
        .map(|extra| {
            extra
                .iter()
                .filter(|(key, val)| {
                    !key.is_empty()
                        && !PROXY_TOP_LEVEL_PROTECTED_KEYS.contains(&key.as_str())
                        && !is_blank_extra_value(val)
                })
                .map(|(key, val)| (key.clone(), sanitize_extra_value(val)))
                .collect()
        })
        .unwrap_or_default();
    if sanitized_extra.is_empty() {
        obj.remove("extra");
    } else {
        obj.insert("extra".to_string(), Value::Object(sanitized_extra.clone()));
    }

    // 使用 entry 保证绝不覆盖调用方已有的 name / proxyType / server / port。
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

    let extra_entries: Vec<(String, Value)> = sanitized_extra
        .iter()
        .map(|(key, val)| (key.clone(), val.clone()))
        .collect();

    for (key, val) in &extra_entries {
        if PROXY_TOP_LEVEL_PROTECTED_KEYS.contains(&key.as_str()) {
            continue;
        }
        if !obj.contains_key(key) {
            obj.insert(key.clone(), val.clone());
        }
    }

    let mut node = Map::new();
    node.insert("name".to_string(), Value::String(display_name));
    node.insert("server".to_string(), Value::String(server.to_string()));
    node.insert("ip".to_string(), Value::String(server.to_string()));
    node.insert("port".to_string(), Value::from(port));
    node.insert(
        "proxyName".to_string(),
        Value::String(legacy_proxy_name.clone()),
    );
    node.insert("type".to_string(), Value::String(legacy_type.clone()));
    for (key, val) in extra_entries {
        if PROXY_NODE_PROTECTED_KEYS.contains(&key.as_str()) {
            continue;
        }
        node.insert(key, val);
    }
    obj.insert("nodes".to_string(), Value::Array(vec![Value::Object(node)]));
    Ok(value)
}
