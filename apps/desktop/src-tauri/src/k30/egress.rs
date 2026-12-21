//! Unified Relay + Exit helpers for K30: convert subscription nodes into K30 proxy requests.

use serde_json::{json, Map, Value};

use super::models::{K30Error, K30ProxyRequest, K30ProxyTransit};
use super::vpn::K30VpnNode;

fn invalid(message: impl Into<String>) -> K30Error {
    K30Error::invalid_input(message.into())
}

fn string_field(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        obj.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    })
}

fn port_field(obj: &Map<String, Value>) -> Option<u16> {
    obj.get("port")
        .and_then(|port| {
            port.as_u64()
                .or_else(|| port.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
        .and_then(|port| u16::try_from(port).ok())
        .filter(|port| *port > 0)
}

fn normalize_protocol(raw: &str) -> Result<String, K30Error> {
    let lower = raw.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "https" => "http",
        "shadowsocks" | "ss" => "ss",
        "socks" | "socks5" => "socks5",
        "http" => "http",
        "vless" => "vless",
        "vmess" => "vmess",
        "hysteria2" | "hy2" => "hysteria2",
        other => other,
    };
    if super::proxy_payload::is_allowed_k30_proxy_type(mapped) {
        Ok(mapped.to_string())
    } else {
        Err(invalid(format!(
            "不支持的代理类型，仅支持 {}",
            super::proxy_payload::K30_ALLOWED_PROXY_TYPES.join("/")
        )))
    }
}

fn sanitize_extra(mut extra: Map<String, Value>) -> Map<String, Value> {
    for key in ["name", "type", "proxyType", "server", "port", "udp"] {
        extra.remove(key);
    }
    extra
}

fn build_extra_from_relay_uri(uri: &str) -> Result<(String, u16, Map<String, Value>, String), K30Error> {
    let parsed = crate::proxy_relay::parse_relay_node("relay", uri)
        .map_err(|err| invalid(format!("VLESS + Reality 节点格式无效：{err}")))?;
    let mut extra = Map::new();
    extra.insert("uuid".to_string(), Value::String(parsed.uuid.clone()));
    extra.insert("flow".to_string(), Value::String(parsed.flow.clone()));
    extra.insert("network".to_string(), Value::String("tcp".to_string()));
    extra.insert("tls".to_string(), Value::Bool(true));
    extra.insert("servername".to_string(), Value::String(parsed.sni.clone()));
    extra.insert(
        "client-fingerprint".to_string(),
        Value::String(parsed.fingerprint.clone()),
    );
    let mut reality = Map::new();
    reality.insert(
        "public-key".to_string(),
        Value::String(parsed.public_key.clone()),
    );
    if !parsed.short_id.is_empty() {
        reality.insert("short-id".to_string(), Value::String(parsed.short_id.clone()));
    }
    extra.insert("reality-opts".to_string(), Value::Object(reality));
    Ok((parsed.server, parsed.port, extra, parsed.name))
}

fn parse_proxy_uri(uri: &str) -> Result<(String, u16, Map<String, Value>, String), K30Error> {
    let parsed = reqwest::Url::parse(uri).map_err(|_| invalid("代理节点 URI 格式无效"))?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if !matches!(scheme.as_str(), "socks5" | "socks5h" | "http" | "https") {
        return Err(invalid("节点缺少可用结构化字段，且 URI 协议暂不支持"));
    }
    let host = parsed
        .host_str()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| invalid("代理节点 URI 缺少服务器地址"))?;
    let port = parsed
        .port()
        .ok_or_else(|| invalid("代理节点 URI 缺少显式端口"))?;
    let mut extra = Map::new();
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let username = parsed.username().to_string();
        let password = parsed.password().unwrap_or("").to_string();
        extra.insert("username".to_string(), Value::String(username.clone()));
        extra.insert("account".to_string(), Value::String(username));
        if !password.is_empty() {
            extra.insert("password".to_string(), Value::String(password));
        }
    }
    let fragment = parsed
        .fragment()
        .map(percent_decode)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Relay Exit".to_string());
    Ok((host.to_string(), port, extra, fragment))
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Build a `cbs_proxy_set` request from a VPN subscription node, supporting VLESS + Reality
/// (raw mihomo fields or `vless://` URI) and SOCKS5/HTTP exit nodes.
pub fn vpn_node_to_proxy_request(node: &K30VpnNode) -> Result<K30ProxyRequest, K30Error> {
    if node.is_info {
        return Err(invalid("信息伪节点不能绑定为代理"));
    }
    let protocol = normalize_protocol(&node.protocol)?;
    let raw = node
        .raw_config
        .as_ref()
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let raw_protocol = string_field(&raw, &["proxyType", "type"])
        .map(|p| normalize_protocol(&p))
        .transpose()?;
    let effective_protocol = raw_protocol.unwrap_or(protocol);
    let name = node
        .name
        .trim()
        .to_string();
    let name = if name.is_empty() {
        string_field(&raw, &["name"]).unwrap_or_else(|| format!("VPN {}", effective_protocol.to_uppercase()))
    } else {
        name
    };

    let mut server = string_field(&raw, &["server"])
        .or_else(|| (!node.server.trim().is_empty()).then(|| node.server.trim().to_string()));
    let mut port = port_field(&raw).or_else(|| (node.port > 0).then_some(node.port));
    let mut extra = sanitize_extra(raw.clone());
    let mut extra_name = name.clone();

    if effective_protocol == "vless" && raw.is_empty() {
        let (uri_host, uri_port, uri_extra, uri_name) = build_extra_from_relay_uri(&node.uri)?;
        server = Some(uri_host);
        port = Some(uri_port);
        extra = uri_extra;
        extra_name = if node.name.trim().is_empty() { uri_name } else { node.name.trim().to_string() };
    } else if effective_protocol == "vless"
        && (server.is_none()
            || port.is_none()
            || !extra.contains_key("uuid")
            || !extra.contains_key("tls"))
    {
        // Fill missing VLESS Reality fields from the original URI when available.
        if let Ok((uri_host, uri_port, uri_extra, _)) = build_extra_from_relay_uri(&node.uri) {
            if server.is_none() {
                server = Some(uri_host);
            }
            if port.is_none() {
                port = Some(uri_port);
            }
            for (key, value) in uri_extra {
                extra.entry(key).or_insert(value);
            }
        }
    } else if matches!(effective_protocol.as_str(), "socks5" | "http")
        && (server.is_none() || port.is_none())
    {
        let (uri_host, uri_port, uri_extra, uri_name) = parse_proxy_uri(&node.uri)?;
        server = Some(uri_host);
        port = Some(uri_port);
        for (key, value) in uri_extra {
            extra.entry(key).or_insert(value);
        }
        if node.name.trim().is_empty() {
            extra_name = uri_name;
        }
    }

    let server = server
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("代理节点缺少服务器地址"))?;
    let port = port.ok_or_else(|| invalid("代理节点缺少端口"))?;
    if port == 0 {
        return Err(invalid("代理节点端口必须在 1-65535 之间"));
    }

    if effective_protocol == "vless" {
        let uuid = string_field(&extra, &["uuid"])
            .ok_or_else(|| invalid("VLESS 节点缺少 uuid"))?;
        if uuid.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(invalid("VLESS 节点 uuid 格式无效"));
        }
        let reality_enabled = extra
            .get("reality-opts")
            .and_then(Value::as_object)
            .is_some();
        if reality_enabled {
            let public_key = extra
                .get("reality-opts")
                .and_then(Value::as_object)
                .and_then(|opts| string_field(opts, &["public-key", "public_key"]))
                .ok_or_else(|| invalid("Reality 节点缺少 public-key"))?;
            if public_key.is_empty() {
                return Err(invalid("Reality 节点缺少 public-key"));
            }
            if string_field(&extra, &["servername", "sni"]).is_none() {
                return Err(invalid("Reality 节点缺少 servername/SNI"));
            }
            // short-id is optional, but if present it must be valid hex.
            if let Some(sid) = extra
                .get("reality-opts")
                .and_then(Value::as_object)
                .and_then(|opts| string_field(opts, &["short-id", "short_id"]))
            {
                if sid.len() > 16 || !sid.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(invalid("Reality 节点 short-id 格式无效"));
                }
            }
        }
        if string_field(&extra, &["network"]).is_none() {
            extra.insert("network".to_string(), Value::String("tcp".to_string()));
        }
        if !extra.contains_key("tls") {
            extra.insert("tls".to_string(), Value::Bool(true));
        }
    }

    Ok(K30ProxyRequest {
        name: Some(extra_name),
        proxy_type: Some(effective_protocol),
        server: Some(server),
        port: Some(port),
        proxy_url: None,
        udp: None,
        extra: if extra.is_empty() { None } else { Some(extra) },
        transit: None,
        bypass_ip_list: Vec::new(),
        bypass_domain_list: Vec::new(),
        rules: Vec::new(),
        udp_disabled: None,
    })
}

/// Build a two-hop request: transit Relay node (VLESS + Reality) → exit node.
pub fn build_relay_exit_request(
    relay_node: &K30VpnNode,
    exit_node: &K30VpnNode,
) -> Result<K30ProxyRequest, K30Error> {
    let mut exit = vpn_node_to_proxy_request(exit_node)?;
    let relay = vpn_node_to_proxy_request(relay_node)?;
    let transit = K30ProxyTransit {
        name: relay.name,
        proxy_type: relay.proxy_type.unwrap_or_default(),
        server: relay.server.unwrap_or_default(),
        port: relay.port.unwrap_or(0),
        extra: relay.extra,
    };
    exit.transit = Some(transit);
    Ok(exit)
}

pub fn vless_reality_uri_from_parts(
    name: &str,
    uuid: &str,
    server: &str,
    port: u16,
    sni: &str,
    public_key: &str,
    short_id: &str,
) -> String {
    let mut query = format!(
        "security=reality&encryption=none&flow=xtls-rprx-vision&sni={}&fp=chrome&pbk={}&type=tcp",
        url_encode(sni),
        url_encode(public_key)
    );
    if !short_id.is_empty() {
        query.push_str(&format!("&sid={}", url_encode(short_id)));
    }
    format!(
        "vless://{}@{}:{}?{}#{}",
        url_encode(uuid),
        server,
        port,
        query,
        url_encode(name)
    )
}

fn url_encode(raw: &str) -> String {
    let mut out = String::new();
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Helper for tests/builders: a JSON object summary of a binding without credentials.
pub fn binding_metadata(label: Option<&str>, proxy_type: &str) -> Value {
    json!({
        "label": label,
        "proxyType": proxy_type,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::k30::vpn::K30VpnNode;

    fn vpn_node(protocol: &str, uri: &str, raw: Option<Value>) -> K30VpnNode {
        K30VpnNode {
            id: "n1".to_string(),
            name: "test-node".to_string(),
            protocol: protocol.to_string(),
            uri: uri.to_string(),
            group: String::new(),
            subscription_id: String::new(),
            subscription_name: String::new(),
            server: String::new(),
            port: 0,
            latency_ms: None,
            last_checked_at: None,
            probe_error: None,
            is_info: false,
            raw_config: raw,
        }
    }

    #[test]
    fn vless_reality_raw_config_builds_structured_k30_request() {
        let raw = json!({
            "type": "vless",
            "name": "relay-dummy",
            "server": "relay.example.com",
            "port": 443,
            "uuid": "00000000-0000-0000-0000-000000000000",
            "flow": "xtls-rprx-vision",
            "network": "tcp",
            "tls": true,
            "servername": "www.apple.com",
            "client-fingerprint": "chrome",
            "reality-opts": {
                "public-key": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                "short-id": "0123456789abcdef"
            }
        });
        let node = vpn_node("vless", "vless://ignored", Some(raw));
        let req = vpn_node_to_proxy_request(&node).expect("valid vless reality node");
        assert_eq!(req.proxy_type.as_deref(), Some("vless"));
        assert_eq!(req.server.as_deref(), Some("relay.example.com"));
        assert_eq!(req.port, Some(443));
        let extra = req.extra.expect("extra");
        assert_eq!(
            extra.get("uuid").and_then(Value::as_str),
            Some("00000000-0000-0000-0000-000000000000")
        );
        assert_eq!(
            extra
                .get("reality-opts")
                .and_then(Value::as_object)
                .and_then(|o| o.get("public-key"))
                .and_then(Value::as_str),
            Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        );
        assert_eq!(
            extra.get("servername").and_then(Value::as_str),
            Some("www.apple.com")
        );
    }

    #[test]
    fn vless_reality_uri_fallback_supports_relay_node() {
        let uri = "vless://00000000-0000-0000-0000-000000000000@relay.example.com:443?security=reality&encryption=none&flow=xtls-rprx-vision&sni=www.apple.com&fp=chrome&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=0123456789abcdef&type=tcp#relay-uri";
        let node = vpn_node("vless", uri, None);
        let req = vpn_node_to_proxy_request(&node).expect("valid vless reality uri");
        assert_eq!(req.server.as_deref(), Some("relay.example.com"));
        assert_eq!(req.port, Some(443));
        let extra = req.extra.expect("extra");
        assert_eq!(extra.get("flow").and_then(Value::as_str), Some("xtls-rprx-vision"));
        assert!(extra.get("reality-opts").is_some());
    }

    #[test]
    fn socks5_exit_uri_builds_credentials_without_exposing_them_in_errors() {
        let node = vpn_node("socks5", "socks5://user:pass@exit.example.com:1080#exit", None);
        let req = vpn_node_to_proxy_request(&node).expect("valid socks5 uri");
        assert_eq!(req.proxy_type.as_deref(), Some("socks5"));
        assert_eq!(req.server.as_deref(), Some("exit.example.com"));
        assert_eq!(req.port, Some(1080));
        let extra = req.extra.expect("extra");
        assert_eq!(extra.get("username").and_then(Value::as_str), Some("user"));
        assert_eq!(extra.get("password").and_then(Value::as_str), Some("pass"));
    }

    #[test]
    fn rejects_info_node_and_unknown_protocol_without_echoing_credentials() {
        let mut info = vpn_node("vless", "vless://secret@host:443", None);
        info.is_info = true;
        assert!(vpn_node_to_proxy_request(&info).is_err());

        let bad = vpn_node("trojan", "trojan://secret@host:443", None);
        let err = vpn_node_to_proxy_request(&bad).expect_err("unsupported protocol");
        assert!(!err.message.contains("secret"));
        assert!(!err.message.contains("trojan://"));
    }
}
