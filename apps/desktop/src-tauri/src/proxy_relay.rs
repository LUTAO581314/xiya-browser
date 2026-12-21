//! Unified Relay (VLESS + Reality) + Exit model for browser and K30.
//! Implemented in v0.5.2; see relay_sidecar for the managed sing-box process.

use std::fmt;
use std::net::Ipv6Addr;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const DEFAULT_FLOW: &str = "xtls-rprx-vision";
const DEFAULT_FINGERPRINT: &str = "chrome";
const DEFAULT_NODE_NAME: &str = "Relay";
const MAX_HOST_LEN: usize = 253;
const MAX_NODE_NAME_CHARS: usize = 80;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct RelayNodeConfig {
    #[serde(default)]
    pub name: String,
    /// Raw `vless://` URI. Contains credentials: encrypted at rest, never log or expose.
    pub uri: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub port: u16,
}

/// `uri` 含中继凭据，Debug 输出必须脱敏，禁止直接打印原始 URI。
impl fmt::Debug for RelayNodeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayNodeConfig")
            .field("name", &self.name)
            .field("uri", &"<redacted>")
            .field("server", &self.server)
            .field("port", &self.port)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProxyRelayConfig {
    pub primary: RelayNodeConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup: Option<RelayNodeConfig>,
    /// `"relay"`: the Relay server selects the exit (lsj1 routes by auth_user UUID).
    /// `"chain"`: the client chains the Relay to a local SOCKS5/HTTP exit.
    #[serde(default = "default_exit_mode")]
    pub exit_mode: String,
}

pub fn default_exit_mode() -> String {
    "relay".to_string()
}

impl Default for ProxyRelayConfig {
    fn default() -> Self {
        Self {
            primary: RelayNodeConfig::default(),
            backup: None,
            exit_mode: default_exit_mode(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProxyRelayView {
    pub exit_mode: String,
    pub primary_name: String,
    pub primary_server: String,
    pub primary_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_port: Option<u16>,
    pub has_primary_uri: bool,
    pub has_backup_uri: bool,
}

#[derive(Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RelayInput {
    #[serde(default)]
    pub primary_uri: Option<String>,
    #[serde(default)]
    pub backup_uri: Option<String>,
    #[serde(default)]
    pub primary_name: Option<String>,
    #[serde(default)]
    pub backup_name: Option<String>,
    #[serde(default)]
    pub exit_mode: Option<String>,
}

/// `RelayInput` 携带原始 URI 凭据，Debug 输出仅保留是否填写。
impl fmt::Debug for RelayInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayInput")
            .field("has_primary_uri", &self.primary_uri.as_deref().is_some_and(|v| !v.trim().is_empty()))
            .field("has_backup_uri", &self.backup_uri.as_deref().is_some_and(|v| !v.trim().is_empty()))
            .field("primary_name", &self.primary_name)
            .field("backup_name", &self.backup_name)
            .field("exit_mode", &self.exit_mode)
            .finish()
    }
}

/// 中继角色：主节点或备用节点。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelayRole {
    Primary,
    Backup,
}

impl RelayRole {
    /// 角色短标签：`"primary"` / `"backup"`。
    pub fn role_tag(self) -> &'static str {
        match self {
            RelayRole::Primary => "primary",
            RelayRole::Backup => "backup",
        }
    }

    /// 中继出站 tag：`"relay-primary"` / `"relay-backup"`。
    pub fn relay_outbound_tag(self) -> &'static str {
        match self {
            RelayRole::Primary => "relay-primary",
            RelayRole::Backup => "relay-backup",
        }
    }

    /// 链式出口出站 tag：`"exit-primary"` / `"exit-backup"`。
    pub fn exit_outbound_tag(self) -> &'static str {
        match self {
            RelayRole::Primary => "exit-primary",
            RelayRole::Backup => "exit-backup",
        }
    }
}

/// 角色短标签的独立函数形式。
pub fn role_tag(role: RelayRole) -> &'static str {
    role.role_tag()
}

/// 用于错误与界面提示的角色中文标签（不含任何密钥信息）。
pub fn relay_role_label(role: RelayRole) -> &'static str {
    match role {
        RelayRole::Primary => "主节点",
        RelayRole::Backup => "备用节点",
    }
}

/// 解析后的 VLESS + Reality 节点（含凭据，禁止 Debug 打印原始值）。
#[derive(Clone, PartialEq, Eq)]
pub struct ParsedRelayNode {
    pub name: String,
    pub server: String,
    pub port: u16,
    pub uuid: String,
    pub flow: String,
    pub sni: String,
    pub public_key: String,
    pub short_id: String,
    pub fingerprint: String,
}

impl fmt::Debug for ParsedRelayNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ParsedRelayNode")
            .field("name", &self.name)
            .field("server", &self.server)
            .field("port", &self.port)
            .field("uuid", &"<redacted>")
            .field("flow", &self.flow)
            .field("sni", &self.sni)
            .field("public_key", &"<redacted>")
            .field("short_id", &"<redacted>")
            .field("fingerprint", &self.fingerprint)
            .finish()
    }
}

/// Non-secret summary for ProxyView / MCP responses.
pub fn relay_view(cfg: Option<&ProxyRelayConfig>) -> Option<ProxyRelayView> {
    let cfg = cfg?;
    Some(ProxyRelayView {
        exit_mode: cfg.exit_mode.clone(),
        primary_name: cfg.primary.name.clone(),
        primary_server: cfg.primary.server.clone(),
        primary_port: cfg.primary.port,
        backup_name: cfg.backup.as_ref().map(|n| n.name.clone()),
        backup_server: cfg.backup.as_ref().map(|n| n.server.clone()),
        backup_port: cfg.backup.as_ref().map(|n| n.port),
        has_primary_uri: !cfg.primary.uri.is_empty(),
        has_backup_uri: cfg.backup.as_ref().is_some_and(|n| !n.uri.is_empty()),
    })
}

/// 非敏感节点摘要（名称 + 服务器:端口），不读取、不回显 URI。
pub fn relay_node_summary(node: &RelayNodeConfig) -> String {
    let sanitized = sanitize_node_name(&node.name);
    let display = if sanitized.is_empty() {
        DEFAULT_NODE_NAME.to_string()
    } else {
        sanitized
    };
    let server = node.server.trim();
    if server.is_empty() || node.port == 0 {
        display
    } else {
        format!("{display} ({server}:{})", node.port)
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 百分号解码。与 `application/x-www-form-urlencoded` 不同，不把 `+` 转成空格
/// （Reality 公钥为标准 base64，可能包含 `+`、`/`、`=`）。
fn percent_decode(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(());
            }
            let hi = hex_val(bytes[i + 1]).ok_or(())?;
            let lo = hex_val(bytes[i + 2]).ok_or(())?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn sanitize_node_name(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    trimmed.chars().take(MAX_NODE_NAME_CHARS).collect()
}

fn validate_hostname(host: &str, field: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > MAX_HOST_LEN {
        return Err(format!("{field} 字段无效"));
    }
    if host.starts_with('.') || host.ends_with('.') {
        return Err(format!("{field} 字段无效"));
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("{field} 字段无效"));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(format!("{field} 字段无效"));
        }
    }
    Ok(())
}

/// 校验并规范化主机地址：去掉 IPv6 方括号，域名转小写；不合法时返回字段级错误。
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() {
        return Err("服务器地址不能为空".to_string());
    }
    let bare = if host.starts_with('[') && host.ends_with(']') && host.len() > 2 {
        &host[1..host.len() - 1]
    } else {
        host
    };
    if bare.is_empty() || bare.len() > MAX_HOST_LEN {
        return Err("服务器地址无效".to_string());
    }
    if bare.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("服务器地址无效".to_string());
    }
    if let Ok(ip) = bare.parse::<Ipv6Addr>() {
        return Ok(ip.to_string());
    }
    validate_hostname(bare, "服务器地址")?;
    Ok(bare.to_ascii_lowercase())
}

/// 校验主机地址（接受裸 IPv6 与 `[IPv6]` 形式）。
pub fn validate_host(raw: &str) -> Result<(), String> {
    normalize_host(raw).map(|_| ())
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port_str = raw.trim();
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("端口字段无效（需为 1..=65535）".to_string());
    }
    let port = port_str
        .parse::<u32>()
        .map_err(|_| "端口字段无效（需为 1..=65535）".to_string())?;
    if port == 0 || port > u16::MAX as u32 {
        return Err("端口字段无效（需为 1..=65535）".to_string());
    }
    Ok(port as u16)
}

fn parse_host_port(hostport: &str) -> Result<(String, u16), String> {
    let hostport = hostport.trim();
    if hostport.is_empty() {
        return Err("缺少服务器地址与端口".to_string());
    }
    let (host, port_str) = if let Some(rest) = hostport.strip_prefix('[') {
        let close = rest
            .find(']')
            .ok_or_else(|| "IPv6 地址缺少右方括号".to_string())?;
        let inner = &rest[..close];
        let after = &rest[close + 1..];
        let port = after.strip_prefix(':').ok_or_else(|| "缺少端口".to_string())?;
        if inner.is_empty() || inner.contains('[') || inner.contains(']') {
            return Err("服务器地址无效".to_string());
        }
        (inner, port)
    } else {
        if hostport.matches(':').count() > 1 {
            return Err("IPv6 地址必须使用方括号".to_string());
        }
        let (h, p) = hostport
            .rsplit_once(':')
            .ok_or_else(|| "缺少端口".to_string())?;
        (h, p)
    };
    let normalized = normalize_host(host).map_err(|_| "服务器地址无效".to_string())?;
    let port = parse_port(port_str)?;
    Ok((normalized, port))
}

fn validate_public_key(value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > 256 {
        return Err("pbk 字段无效".to_string());
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=' || b == b'-' || b == b'_')
    {
        return Err("pbk 字段无效".to_string());
    }
    Ok(())
}

fn validate_short_id(value: &str) -> Result<String, String> {
    if value.is_empty() {
        return Ok(String::new());
    }
    if value.len() > 16 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("sid 字段无效（需为 0..=16 位十六进制）".to_string());
    }
    Ok(value.to_ascii_lowercase())
}

fn validate_fingerprint(value: &str) -> Result<String, String> {
    if value.is_empty() || value.len() > 32 {
        return Err("fp 字段无效".to_string());
    }
    let lower = value.to_ascii_lowercase();
    if !lower
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("fp 字段无效".to_string());
    }
    Ok(lower)
}

/// 解析 `vless://` Reality 节点 URI。错误信息只包含字段名/索引，绝不回显 URI、UUID、pbk、sid 或口令。
pub fn parse_relay_node(name: &str, uri: &str) -> Result<ParsedRelayNode, String> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err("中继节点 URI 为空".to_string());
    }
    let (scheme, after_scheme) = trimmed
        .split_once("://")
        .ok_or_else(|| "中继节点 URI 缺少 vless:// 前缀".to_string())?;
    if !scheme.eq_ignore_ascii_case("vless") {
        return Err("仅支持 vless:// 中继节点 URI".to_string());
    }
    let (without_fragment, fragment) = match after_scheme.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (after_scheme, None),
    };
    let (authority, query) = match without_fragment.split_once('?') {
        Some((head, q)) => (head, Some(q)),
        None => (without_fragment, None),
    };

    let (userinfo_raw, hostport) = authority
        .rsplit_once('@')
        .ok_or_else(|| "中继节点 URI 缺少 UUID（userinfo）".to_string())?;
    let uuid = percent_decode(userinfo_raw).map_err(|_| "UUID 字段包含无效的百分号编码".to_string())?;
    if uuid.is_empty() {
        return Err("UUID 字段不能为空".to_string());
    }
    if uuid.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("UUID 字段包含空白或控制字符".to_string());
    }
    if uuid.len() > 128 {
        return Err("UUID 字段过长".to_string());
    }
    let (server, port) = parse_host_port(hostport)?;

    let mut security: Option<String> = None;
    let mut public_key: Option<String> = None;
    let mut sni: Option<String> = None;
    let mut transport_type: Option<String> = None;
    let mut network: Option<String> = None;
    let mut flow: Option<String> = None;
    let mut fingerprint: Option<String> = None;
    let mut short_id: Option<String> = None;
    let mut encryption: Option<String> = None;
    let mut header_type: Option<String> = None;
    let mut spider_x: Option<String> = None;
    let mut alpn: Option<String> = None;

    if let Some(q) = query {
        for pair in q.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (raw_key, raw_val) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            let key = percent_decode(raw_key)
                .map_err(|_| "查询参数名包含无效的百分号编码".to_string())?
                .to_ascii_lowercase();
            if key.is_empty() {
                return Err("查询参数名为空".to_string());
            }
            let val = percent_decode(raw_val)
                .map_err(|_| "查询参数值包含无效的百分号编码".to_string())?;
            if val.chars().any(|c| c.is_control()) {
                return Err(format!("查询参数 {key} 包含控制字符"));
            }
            match key.as_str() {
                "security" => {
                    if let Some(prev) = &security {
                        if !prev.eq_ignore_ascii_case(&val) {
                            return Err("查询参数 security 重复且不一致".to_string());
                        }
                    }
                    security = Some(val);
                }
                "pbk" => {
                    if public_key.is_some() {
                        return Err("查询参数 pbk 重复".to_string());
                    }
                    public_key = Some(val);
                }
                "sni" | "servername" => {
                    if sni.is_some() {
                        return Err("查询参数 sni 重复".to_string());
                    }
                    sni = Some(val);
                }
                "type" => {
                    if transport_type.is_some() {
                        return Err("查询参数 type 重复".to_string());
                    }
                    transport_type = Some(val);
                }
                "network" => {
                    if network.is_some() {
                        return Err("查询参数 network 重复".to_string());
                    }
                    network = Some(val);
                }
                "flow" => {
                    if flow.is_some() {
                        return Err("查询参数 flow 重复".to_string());
                    }
                    flow = Some(val);
                }
                "fp" => {
                    if fingerprint.is_some() {
                        return Err("查询参数 fp 重复".to_string());
                    }
                    fingerprint = Some(val);
                }
                "sid" => {
                    if short_id.is_some() {
                        return Err("查询参数 sid 重复".to_string());
                    }
                    short_id = Some(val);
                }
                "encryption" => {
                    if encryption.is_some() {
                        return Err("查询参数 encryption 重复".to_string());
                    }
                    encryption = Some(val);
                }
                "headertype" => {
                    if header_type.is_some() {
                        return Err("查询参数 headerType 重复".to_string());
                    }
                    header_type = Some(val);
                }
                "spx" => {
                    if spider_x.is_some() {
                        return Err("查询参数 spx 重复".to_string());
                    }
                    spider_x = Some(val);
                }
                "alpn" => {
                    if alpn.is_some() {
                        return Err("查询参数 alpn 重复".to_string());
                    }
                    alpn = Some(val);
                }
                _ => {
                    return Err("中继节点 URI 包含不支持的查询参数（仅支持 Reality TCP 参数）".to_string());
                }
            }
        }
    }

    let security = security.ok_or_else(|| "缺少查询参数 security=reality".to_string())?;
    if !security.trim().eq_ignore_ascii_case("reality") {
        return Err("查询参数 security 必须为 reality".to_string());
    }
    let public_key = public_key.ok_or_else(|| "缺少查询参数 pbk".to_string())?;
    validate_public_key(&public_key)?;
    let sni = sni.ok_or_else(|| "缺少查询参数 sni".to_string())?;
    if sni.is_empty() || sni.len() > MAX_HOST_LEN {
        return Err("sni 字段无效".to_string());
    }
    validate_hostname(&sni, "sni")?;

    for transport in [transport_type.as_deref(), network.as_deref()].into_iter().flatten() {
        let lowered = transport.trim().to_ascii_lowercase();
        if !lowered.is_empty() && lowered != "tcp" {
            return Err("仅支持 TCP 传输层（type/network 只能为空或 tcp）".to_string());
        }
    }

    let flow = match flow {
        Some(value) if !value.trim().is_empty() => {
            let lowered = value.trim().to_ascii_lowercase();
            if lowered != DEFAULT_FLOW {
                return Err(format!("flow 字段无效（仅支持 {DEFAULT_FLOW}）"));
            }
            lowered
        }
        _ => DEFAULT_FLOW.to_string(),
    };

    let fingerprint = match fingerprint {
        Some(value) if !value.trim().is_empty() => validate_fingerprint(value.trim())?,
        _ => DEFAULT_FINGERPRINT.to_string(),
    };

    let short_id = match short_id {
        Some(value) => validate_short_id(value.trim())?,
        None => String::new(),
    };

    if let Some(value) = encryption {
        let lowered = value.trim().to_ascii_lowercase();
        if !lowered.is_empty() && lowered != "none" {
            return Err("encryption 字段仅支持 none".to_string());
        }
    }
    if let Some(value) = header_type {
        let lowered = value.trim().to_ascii_lowercase();
        if !lowered.is_empty() && lowered != "none" {
            return Err("headerType 字段仅支持 none".to_string());
        }
    }
    if let Some(value) = spider_x {
        if value.len() > 256 || !value.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
            return Err("spx 字段无效".to_string());
        }
    }
    if let Some(value) = alpn {
        if value.len() > 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b',' || b == b'.' || b == b'/' || b == b'-' || b == b'_')
        {
            return Err("alpn 字段无效".to_string());
        }
    }

    let fragment_name = match fragment {
        Some(raw) => {
            let decoded = percent_decode(raw)
                .map_err(|_| "节点名称包含无效的百分号编码".to_string())?;
            sanitize_node_name(&decoded)
        }
        None => String::new(),
    };
    let resolved_name = if !fragment_name.is_empty() {
        fragment_name
    } else {
        let from_arg = sanitize_node_name(name);
        if from_arg.is_empty() {
            DEFAULT_NODE_NAME.to_string()
        } else {
            from_arg
        }
    };

    Ok(ParsedRelayNode {
        name: resolved_name,
        server,
        port,
        uuid,
        flow,
        sni,
        public_key,
        short_id,
        fingerprint,
    })
}

/// 校验 URI 是否为受支持的 VLESS + Reality 节点。
pub fn validate_relay_uri(uri: &str) -> Result<(), String> {
    parse_relay_node("", uri).map(|_| ())
}

/// 解析并规范化节点配置：写入解析出的名称/服务器/端口，URI 去除首尾空白后原样保留。
pub fn normalize_relay_node(name: Option<&str>, uri: &str) -> Result<RelayNodeConfig, String> {
    let trimmed = uri.trim();
    let parsed = parse_relay_node(name.unwrap_or(""), trimmed)?;
    Ok(RelayNodeConfig {
        name: parsed.name,
        uri: trimmed.to_string(),
        server: parsed.server,
        port: parsed.port,
    })
}

/// 规范化 exit_mode，只接受 `"relay"` 与 `"chain"`（忽略大小写与首尾空白）。
pub fn normalize_exit_mode(mode: &str) -> Result<&'static str, String> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "relay" => Ok("relay"),
        "chain" => Ok("chain"),
        _ => Err("exit_mode 必须为 relay 或 chain".to_string()),
    }
}

fn validate_exit_rule(
    exit_mode: &str,
    proxy_type: &str,
    host: &str,
    port: u16,
) -> Result<&'static str, String> {
    let mode = normalize_exit_mode(exit_mode)?;
    let ptype = proxy_type.trim().to_ascii_lowercase();
    let host = host.trim();
    if mode == "relay" {
        if ptype != "direct" {
            return Err("relay 模式要求出口类型为 direct".to_string());
        }
        if !host.is_empty() || port != 0 {
            return Err("relay 模式要求出口地址与端口为空".to_string());
        }
    } else {
        if ptype != "socks5" && ptype != "http" {
            return Err("chain 模式要求出口类型为 socks5 或 http".to_string());
        }
        if host.is_empty() {
            return Err("chain 模式要求填写出口地址".to_string());
        }
        validate_host(host).map_err(|_| "chain 模式出口地址无效".to_string())?;
        if port == 0 {
            return Err("chain 模式要求填写有效出口端口".to_string());
        }
    }
    Ok(mode)
}

fn validate_node(node: &RelayNodeConfig, role: RelayRole) -> Result<ParsedRelayNode, String> {
    let label = relay_role_label(role);
    let parsed = parse_relay_node(&node.name, &node.uri).map_err(|e| format!("{label}：{e}"))?;
    let stored_server = node.server.trim();
    if !stored_server.is_empty() {
        let normalized = normalize_host(stored_server).map_err(|_| format!("{label}：server 字段无效"))?;
        if normalized != parsed.server {
            return Err(format!("{label}：server 字段与 URI 不一致"));
        }
    }
    if node.port != 0 && node.port != parsed.port {
        return Err(format!("{label}：port 字段与 URI 不一致"));
    }
    Ok(parsed)
}

/// 校验中继配置与出口模式是否匹配。`exit_mode` 可为 `"relay"` 或 `"chain"`（忽略大小写）。
pub fn validate_relay_config(
    cfg: &ProxyRelayConfig,
    exit_mode: &str,
    proxy_type: &str,
    host: &str,
    port: u16,
) -> Result<(), String> {
    validate_exit_rule(exit_mode, proxy_type, host, port)?;
    validate_node(&cfg.primary, RelayRole::Primary)?;
    if let Some(backup) = &cfg.backup {
        validate_node(backup, RelayRole::Backup)?;
    }
    Ok(())
}

fn validate_inbound_credentials(username: &str, password: &str) -> Result<(), String> {
    let valid = |value: &str| -> bool {
        !value.is_empty()
            && value.len() <= 255
            && !value.chars().any(|c| c.is_control())
    };
    if !valid(username) || !valid(password) {
        return Err("本地 SOCKS 认证凭据无效".to_string());
    }
    Ok(())
}

/// 生成 sing-box 配置。仅监听本机回环地址，不生成 TUN / auto_route / 系统代理字段。
/// 错误信息只包含字段名或角色标签，不回显 UUID、pbk、sid、URI 或出口口令。
pub fn build_sing_box_config(
    proxy: &crate::models::ProxyConfig,
    role: RelayRole,
    mixed_port: u16,
    username: &str,
    password: &str,
) -> Result<Value, String> {
    if mixed_port == 0 {
        return Err("本地混合监听端口无效".to_string());
    }
    validate_inbound_credentials(username, password)?;
    let relay_cfg = proxy
        .relay
        .as_ref()
        .ok_or_else(|| "未配置中继节点".to_string())?;
    let exit_mode = validate_exit_rule(&relay_cfg.exit_mode, &proxy.proxy_type, &proxy.host, proxy.port)?;
    let node = match role {
        RelayRole::Primary => &relay_cfg.primary,
        RelayRole::Backup => relay_cfg
            .backup
            .as_ref()
            .ok_or_else(|| "未配置备用中继节点".to_string())?,
    };
    let parsed = validate_node(node, role)?;

    let relay_tag = role.relay_outbound_tag();
    let mut reality = Map::new();
    reality.insert("enabled".to_string(), Value::Bool(true));
    reality.insert(
        "public_key".to_string(),
        Value::String(parsed.public_key.clone()),
    );
    if !parsed.short_id.is_empty() {
        reality.insert(
            "short_id".to_string(),
            Value::String(parsed.short_id.clone()),
        );
    }

    let mut relay_outbound = Map::new();
    relay_outbound.insert("type".to_string(), Value::String("vless".to_string()));
    relay_outbound.insert("tag".to_string(), Value::String(relay_tag.to_string()));
    relay_outbound.insert("server".to_string(), Value::String(parsed.server.clone()));
    relay_outbound.insert("server_port".to_string(), json!(parsed.port));
    relay_outbound.insert("uuid".to_string(), Value::String(parsed.uuid.clone()));
    relay_outbound.insert("flow".to_string(), Value::String(parsed.flow.clone()));
    relay_outbound.insert(
        "tls".to_string(),
        json!({
            "enabled": true,
            "server_name": parsed.sni,
            "utls": {
                "enabled": true,
                "fingerprint": parsed.fingerprint,
            },
            "reality": Value::Object(reality),
        }),
    );

    let mut outbounds: Vec<Value> = vec![Value::Object(relay_outbound)];

    let final_tag = if exit_mode == "chain" {
        let exit_host = normalize_host(&proxy.host).map_err(|_| "出口地址无效".to_string())?;
        let ptype = proxy.proxy_type.trim().to_ascii_lowercase();
        let exit_tag = role.exit_outbound_tag();
        let mut exit_outbound = Map::new();
        if ptype == "socks5" {
            exit_outbound.insert("type".to_string(), Value::String("socks".to_string()));
            exit_outbound.insert("version".to_string(), Value::String("5".to_string()));
        } else {
            exit_outbound.insert("type".to_string(), Value::String("http".to_string()));
        }
        exit_outbound.insert("tag".to_string(), Value::String(exit_tag.to_string()));
        exit_outbound.insert("server".to_string(), Value::String(exit_host));
        exit_outbound.insert("server_port".to_string(), json!(proxy.port));
        if !proxy.username.is_empty() {
            exit_outbound.insert(
                "username".to_string(),
                Value::String(proxy.username.clone()),
            );
        }
        if !proxy.password.is_empty() {
            exit_outbound.insert(
                "password".to_string(),
                Value::String(proxy.password.clone()),
            );
        }
        exit_outbound.insert("detour".to_string(), Value::String(relay_tag.to_string()));
        outbounds.push(Value::Object(exit_outbound));
        exit_tag
    } else {
        relay_tag
    };

    outbounds.push(json!({ "type": "direct", "tag": "direct" }));

    Ok(json!({
        "log": { "level": "warn", "timestamp": false },
        "inbounds": [{
            "type": "socks",
            "tag": "in-browser",
            "listen": "127.0.0.1",
            "listen_port": mixed_port,
            "users": [{ "username": username, "password": password }],
        }],
        "outbounds": outbounds,
        "route": { "final": final_tag },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value as Json;

    const TEST_UUID: &str = "11111111-2222-3333-4444-555555555555";
    const TEST_PBK_RAW: &str = "AbCdEfGhIjKlMnOpQrStUv+WxYz0123456789/=";
    const TEST_PBK_ENCODED: &str = "AbCdEfGhIjKlMnOpQrStUv%2BWxYz0123456789%2F%3D";
    const TEST_SID: &str = "A1b2C3d4E5f60718";

    fn valid_uri() -> String {
        format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&type=tcp&flow=xtls-rprx-vision&fp=chrome&sid={TEST_SID}#Tokyo%20Relay"
        )
    }

    fn make_node(name: &str, uri: &str) -> RelayNodeConfig {
        normalize_relay_node(Some(name), uri).expect("normalize node")
    }

    fn make_proxy(
        relay: Option<ProxyRelayConfig>,
        proxy_type: &str,
        host: &str,
        port: u16,
        username: &str,
        password: &str,
    ) -> crate::models::ProxyConfig {
        crate::models::ProxyConfig {
            id: "proxy-1".to_string(),
            label: "Test Proxy".to_string(),
            proxy_type: proxy_type.to_string(),
            host: host.to_string(),
            port,
            username: username.to_string(),
            password: password.to_string(),
            expected_country: String::new(),
            last_check: None,
            relay,
        }
    }

    fn relay_config(exit_mode: &str, backup: bool) -> ProxyRelayConfig {
        ProxyRelayConfig {
            primary: make_node("", &valid_uri()),
            backup: if backup {
                Some(make_node(
                    "Backup",
                    &format!(
                        "vless://{TEST_UUID}@backup.example.com:8443?security=reality&pbk={TEST_PBK_ENCODED}&sni=backup.example.com&sid={}#Backup",
                        ""
                    ),
                ))
            } else {
                None
            },
            exit_mode: exit_mode.to_string(),
        }
    }

    fn collect_keys(value: &Json, keys: &mut Vec<String>) {
        match value {
            Json::Object(map) => {
                for (k, v) in map {
                    keys.push(k.clone());
                    collect_keys(v, keys);
                }
            }
            Json::Array(items) => {
                for item in items {
                    collect_keys(item, keys);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn parses_valid_vless_reality_uri_with_encoded_values() {
        let parsed = parse_relay_node("Fallback", &valid_uri()).expect("valid uri");
        assert_eq!(parsed.name, "Tokyo Relay");
        assert_eq!(parsed.server, "relay.example.com");
        assert_eq!(parsed.port, 443);
        assert_eq!(parsed.uuid, TEST_UUID);
        assert_eq!(parsed.flow, "xtls-rprx-vision");
        assert_eq!(parsed.sni, "relay.example.com");
        assert_eq!(parsed.public_key, TEST_PBK_RAW);
        assert_eq!(parsed.short_id, TEST_SID.to_ascii_lowercase());
        assert_eq!(parsed.fingerprint, "chrome");
    }

    #[test]
    fn plus_in_query_value_is_not_converted_to_space() {
        let uri = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk=AbC+Def%2F%3D&sni=relay.example.com&flow=xtls-rprx-vision"
        );
        let parsed = parse_relay_node("", &uri).expect("valid uri");
        assert_eq!(parsed.public_key, "AbC+Def/=");
    }

    #[test]
    fn applies_defaults_and_name_fallbacks() {
        let uri = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        let parsed = parse_relay_node("Provided Name", &uri).expect("valid uri");
        assert_eq!(parsed.name, "Provided Name");
        assert_eq!(parsed.flow, "xtls-rprx-vision");
        assert_eq!(parsed.fingerprint, "chrome");
        assert_eq!(parsed.short_id, "");

        let parsed_default = parse_relay_node("", &uri).expect("valid uri");
        assert_eq!(parsed_default.name, "Relay");

        let uri_network = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=Reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&network=tcp&flow=&fp="
        );
        let parsed_network = parse_relay_node("", &uri_network).expect("valid uri");
        assert_eq!(parsed_network.flow, "xtls-rprx-vision");
        assert_eq!(parsed_network.fingerprint, "chrome");
    }

    #[test]
    fn accepts_server_name_alias_for_sni() {
        let uri = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&serverName=alias.example.com"
        );
        let parsed = parse_relay_node("", &uri).expect("valid uri");
        assert_eq!(parsed.sni, "alias.example.com");
    }

    #[test]
    fn parses_bracketed_ipv6_host_and_rejects_bare_ipv6() {
        let ok_uri = format!(
            "vless://{TEST_UUID}@[2001:db8::1]:8443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        let parsed = parse_relay_node("", &ok_uri).expect("valid ipv6 uri");
        assert_eq!(parsed.server, "2001:db8::1");
        assert_eq!(parsed.port, 8443);

        let bad_uri = format!(
            "vless://{TEST_UUID}@2001:db8::1:8443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        let err = parse_relay_node("", &bad_uri).unwrap_err();
        assert!(err.contains("IPv6"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_invalid_uris_with_field_level_errors() {
        let no_pbk = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &no_pbk).unwrap_err().contains("pbk"));

        let no_sni = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}"
        );
        assert!(parse_relay_node("", &no_sni).unwrap_err().contains("sni"));

        let no_uuid = format!(
            "vless://relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &no_uuid).unwrap_err().contains("UUID"));

        let empty_uuid = format!(
            "vless://@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &empty_uuid).unwrap_err().contains("UUID"));

        let ws_uuid = format!(
            "vless://%20{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &ws_uuid).unwrap_err().contains("UUID"));

        for bad_port in ["0", "65536", "abc", ""] {
            let uri = format!(
                "vless://{TEST_UUID}@relay.example.com:{bad_port}?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
            );
            let err = parse_relay_node("", &uri).unwrap_err();
            assert!(err.contains("端口"), "port={bad_port} err={err}");
        }

        let no_security = format!(
            "vless://{TEST_UUID}@relay.example.com:443?pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &no_security).unwrap_err().contains("security"));

        let not_reality = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=tls&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &not_reality).unwrap_err().contains("reality"));

        let ws_type = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&type=ws"
        );
        let ws_err = parse_relay_node("", &ws_type).unwrap_err();
        assert!(ws_err.contains("TCP"), "ws err={ws_err}");

        let grpc_network = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&network=grpc"
        );
        assert!(parse_relay_node("", &grpc_network).unwrap_err().contains("TCP"));

        let bad_flow = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&flow=xtls-rprx-direct"
        );
        assert!(parse_relay_node("", &bad_flow).unwrap_err().contains("flow"));

        let bad_sid_hex = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&sid=zzzz"
        );
        assert!(parse_relay_node("", &bad_sid_hex).unwrap_err().contains("sid"));

        let long_sid = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&sid=0123456789abcdef0"
        );
        assert!(parse_relay_node("", &long_sid).unwrap_err().contains("sid"));

        let bad_scheme = format!(
            "vmess://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &bad_scheme).unwrap_err().contains("vless"));

        let unknown_param = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&allowInsecure=1"
        );
        assert!(parse_relay_node("", &unknown_param).unwrap_err().contains("不支持的查询参数"));

        let bad_percent = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk=%ZZ&sni=relay.example.com"
        );
        assert!(parse_relay_node("", &bad_percent).unwrap_err().contains("百分号编码"));
    }

    #[test]
    fn errors_and_debug_outputs_never_leak_secrets() {
        let secrets = [
            TEST_UUID,
            TEST_PBK_RAW,
            TEST_SID,
            "vless://",
            "AbCdEfGhIjKlMnOpQrStUv",
        ];
        let candidates = [
            format!(
                "vless://{TEST_UUID}@relay.example.com:99999?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&sid={TEST_SID}"
            ),
            format!(
                "vless://{TEST_UUID}@relay.example.com:443?security=tls&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&sid={TEST_SID}"
            ),
            format!(
                "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&type=ws&sid={TEST_SID}"
            ),
            format!(
                "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&flow=bad&sid={TEST_SID}"
            ),
            format!(
                "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sid={TEST_SID}"
            ),
        ];
        for uri in &candidates {
            let err = parse_relay_node("", uri).unwrap_err();
            for secret in secrets {
                assert!(
                    !err.contains(secret),
                    "error leaked secret {secret}: {err}"
                );
            }
        }

        let parsed = parse_relay_node("", &valid_uri()).expect("valid uri");
        let parsed_debug = format!("{parsed:?}");
        for secret in [TEST_UUID, TEST_PBK_RAW, TEST_SID] {
            assert!(!parsed_debug.contains(secret), "parsed Debug leaked secret");
        }
        let node = make_node("", &valid_uri());
        let node_debug = format!("{node:?}");
        assert!(!node_debug.contains("vless://"));
        assert!(!node_debug.contains(TEST_UUID));
        assert!(node_debug.contains("<redacted>"));

        let input = RelayInput {
            primary_uri: Some(valid_uri()),
            backup_uri: Some(valid_uri()),
            ..RelayInput::default()
        };
        let input_debug = format!("{input:?}");
        assert!(!input_debug.contains("vless://"));
        assert!(!input_debug.contains(TEST_UUID));
    }

    #[test]
    fn normalize_sets_parsed_fields_and_trims_uri() {
        let padded = format!("  {}\n", valid_uri());
        let node = normalize_relay_node(Some("Ignored"), &padded).expect("normalize");
        assert_eq!(node.name, "Tokyo Relay");
        assert_eq!(node.server, "relay.example.com");
        assert_eq!(node.port, 443);
        assert_eq!(node.uri, valid_uri());
        assert_eq!(validate_relay_uri(&node.uri), Ok(()));

        let without_fragment = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com"
        );
        let node = normalize_relay_node(Some("Provided"), &without_fragment).expect("normalize");
        assert_eq!(node.name, "Provided");

        let node = normalize_relay_node(None, &without_fragment).expect("normalize");
        assert_eq!(node.name, "Relay");
    }

    #[test]
    fn validate_relay_config_enforces_exit_mode_contract() {
        let cfg_relay = relay_config("relay", false);
        assert!(validate_relay_config(&cfg_relay, "relay", "direct", "", 0).is_ok());
        assert!(validate_relay_config(&cfg_relay, "RELAY", "DIRECT", "  ", 0).is_ok());
        assert!(validate_relay_config(&cfg_relay, "relay", "socks5", "127.0.0.1", 1080).is_err());
        assert!(validate_relay_config(&cfg_relay, "relay", "direct", "127.0.0.1", 0).is_err());
        assert!(validate_relay_config(&cfg_relay, "relay", "direct", "", 1080).is_err());

        let cfg_chain = relay_config("chain", true);
        assert!(validate_relay_config(&cfg_chain, "chain", "socks5", "127.0.0.1", 1080).is_ok());
        assert!(validate_relay_config(&cfg_chain, "Chain", "HTTP", "exit.example.com", 8080).is_ok());
        assert!(validate_relay_config(&cfg_chain, "chain", "direct", "", 0).is_err());
        assert!(validate_relay_config(&cfg_chain, "chain", "socks5", "", 1080).is_err());
        assert!(validate_relay_config(&cfg_chain, "chain", "socks5", "127.0.0.1", 0).is_err());
        assert!(validate_relay_config(&cfg_chain, "chain", "socks5", "bad host", 1080).is_err());

        assert!(validate_relay_config(&cfg_relay, "direct", "direct", "", 0).is_err());
        assert!(validate_relay_config(&cfg_relay, "", "direct", "", 0).is_err());

        let mut invalid_primary = relay_config("relay", false);
        invalid_primary.primary.uri = "vless://bad".to_string();
        let err = validate_relay_config(&invalid_primary, "relay", "direct", "", 0).unwrap_err();
        assert!(err.contains("主节点"), "err={err}");
        assert!(!err.contains("vless://"));

        let mut invalid_backup = relay_config("relay", true);
        if let Some(backup) = invalid_backup.backup.as_mut() {
            backup.uri = format!(
                "vless://{TEST_UUID}@backup.example.com:8443?security=reality&sni=backup.example.com&pbk={TEST_PBK_ENCODED}&type=ws"
            );
        }
        let err = validate_relay_config(&invalid_backup, "relay", "direct", "", 0).unwrap_err();
        assert!(err.contains("备用节点"), "err={err}");
        assert!(!err.contains(TEST_UUID));
    }

    #[test]
    fn validate_relay_config_rejects_stale_parsed_fields() {
        let mut cfg = relay_config("relay", false);
        cfg.primary.server = "other.example.com".to_string();
        assert!(validate_relay_config(&cfg, "relay", "direct", "", 0)
            .unwrap_err()
            .contains("server"));

        let mut cfg = relay_config("relay", false);
        cfg.primary.port = 8443;
        assert!(validate_relay_config(&cfg, "relay", "direct", "", 0)
            .unwrap_err()
            .contains("port"));
    }

    #[test]
    fn build_config_relay_mode_uses_primary_or_backup_without_exit() {
        let cfg = relay_config("relay", true);
        let proxy = make_proxy(Some(cfg), "direct", "", 0, "", "");
        let config = build_sing_box_config(&proxy, RelayRole::Primary, 18080, "local-user", "local-pass")
            .expect("config");

        assert_eq!(config["log"]["level"], "warn");
        assert_eq!(config["log"]["timestamp"], false);
        assert_eq!(config["inbounds"][0]["type"], "socks");
        assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(config["inbounds"][0]["listen_port"], 18080);
        assert_eq!(config["inbounds"][0]["users"][0]["username"], "local-user");
        assert_eq!(config["inbounds"][0]["users"][0]["password"], "local-pass");

        let outbounds = config["outbounds"].as_array().expect("outbounds array");
        let tags: Vec<&str> = outbounds
            .iter()
            .filter_map(|o| o["tag"].as_str())
            .collect();
        assert_eq!(tags, vec!["relay-primary", "direct"]);
        let relay = &outbounds[0];
        assert_eq!(relay["type"], "vless");
        assert_eq!(relay["server"], "relay.example.com");
        assert_eq!(relay["server_port"], 443);
        assert_eq!(relay["uuid"], TEST_UUID);
        assert_eq!(relay["flow"], "xtls-rprx-vision");
        assert_eq!(relay["tls"]["enabled"], true);
        assert_eq!(relay["tls"]["server_name"], "relay.example.com");
        assert_eq!(relay["tls"]["utls"]["enabled"], true);
        assert_eq!(relay["tls"]["utls"]["fingerprint"], "chrome");
        assert_eq!(relay["tls"]["reality"]["enabled"], true);
        assert_eq!(relay["tls"]["reality"]["public_key"], TEST_PBK_RAW);
        assert_eq!(
            relay["tls"]["reality"]["short_id"],
            TEST_SID.to_ascii_lowercase()
        );
        assert!(relay.get("detour").is_none());
        assert!(outbounds.iter().all(|o| !o["tag"].as_str().unwrap_or("").starts_with("exit-")));
        assert_eq!(config["route"]["final"], "relay-primary");

        let backup_config =
            build_sing_box_config(&proxy, RelayRole::Backup, 18080, "local-user", "local-pass")
                .expect("backup config");
        let backup_outbounds = backup_config["outbounds"].as_array().expect("outbounds");
        assert_eq!(backup_outbounds[0]["tag"], "relay-backup");
        assert_eq!(backup_outbounds[0]["server"], "backup.example.com");
        assert_eq!(backup_outbounds[0]["server_port"], 8443);
        assert_eq!(backup_config["route"]["final"], "relay-backup");
        assert!(backup_outbounds[0]["tls"]["reality"].get("short_id").is_none());
        assert!(backup_outbounds.iter().all(|o| !o["tag"].as_str().unwrap_or("").starts_with("exit-")));

        let mut keys = Vec::new();
        collect_keys(&config, &mut keys);
        collect_keys(&backup_config, &mut keys);
        for forbidden in ["tun", "auto_route", "set_system_proxy", "stack", "strict_route"] {
            assert!(!keys.iter().any(|k| k == forbidden), "forbidden key {forbidden}");
        }
    }

    #[test]
    fn build_config_chain_mode_socks5_with_credentials() {
        let cfg = relay_config("chain", false);
        let proxy = make_proxy(
            Some(cfg),
            "socks5",
            "exit.example.net",
            1080,
            "exit-user",
            "exit-secret-pass",
        );
        let config = build_sing_box_config(&proxy, RelayRole::Primary, 18081, "u1", "p1")
            .expect("chain config");
        let outbounds = config["outbounds"].as_array().expect("outbounds");
        assert_eq!(outbounds.len(), 3);
        assert_eq!(outbounds[0]["tag"], "relay-primary");
        let exit = &outbounds[1];
        assert_eq!(exit["type"], "socks");
        assert_eq!(exit["version"], "5");
        assert_eq!(exit["tag"], "exit-primary");
        assert_eq!(exit["server"], "exit.example.net");
        assert_eq!(exit["server_port"], 1080);
        assert_eq!(exit["username"], "exit-user");
        assert_eq!(exit["password"], "exit-secret-pass");
        assert_eq!(exit["detour"], "relay-primary");
        assert_eq!(outbounds[2]["type"], "direct");
        assert_eq!(outbounds[2]["tag"], "direct");
        assert_eq!(config["route"]["final"], "exit-primary");
        // detour 方向：exit -> relay，而不是 relay -> exit
        assert!(outbounds[0].get("detour").is_none());
    }

    #[test]
    fn build_config_chain_mode_http_backup_without_credentials() {
        let cfg = relay_config("chain", true);
        let proxy = make_proxy(Some(cfg), "http", "127.0.0.1", 8080, "", "");
        let config = build_sing_box_config(&proxy, RelayRole::Backup, 18082, "u2", "p2")
            .expect("chain backup config");
        let outbounds = config["outbounds"].as_array().expect("outbounds");
        assert_eq!(outbounds[0]["tag"], "relay-backup");
        let exit = &outbounds[1];
        assert_eq!(exit["type"], "http");
        assert_eq!(exit["tag"], "exit-backup");
        assert_eq!(exit["server"], "127.0.0.1");
        assert_eq!(exit["server_port"], 8080);
        assert!(exit.get("version").is_none());
        assert!(exit.get("username").is_none());
        assert!(exit.get("password").is_none());
        assert_eq!(exit["detour"], "relay-backup");
        assert_eq!(config["route"]["final"], "exit-backup");
    }

    #[test]
    fn build_config_errors_never_leak_secrets() {
        let no_relay = make_proxy(None, "direct", "", 0, "", "");
        let err = build_sing_box_config(&no_relay, RelayRole::Primary, 18080, "u", "p").unwrap_err();
        assert!(err.contains("未配置中继节点"));

        let cfg = relay_config("relay", false);
        let proxy = make_proxy(Some(cfg.clone()), "direct", "", 0, "", "");
        let err = build_sing_box_config(&proxy, RelayRole::Backup, 18080, "u", "p").unwrap_err();
        assert!(err.contains("备用中继节点"));

        let chain_proxy = make_proxy(
            Some(relay_config("chain", false)),
            "socks5",
            "exit.example.net",
            1080,
            "exit-user",
            "exit-secret-pass",
        );
        let err = build_sing_box_config(&chain_proxy, RelayRole::Primary, 0, "u", "p").unwrap_err();
        assert!(err.contains("端口"));
        for secret in [TEST_UUID, TEST_PBK_RAW, TEST_SID, "exit-secret-pass", "vless://"] {
            assert!(!err.contains(secret), "error leaked {secret}: {err}");
        }

        let bad_credentials =
            build_sing_box_config(&proxy, RelayRole::Primary, 18080, "", "local-secret-pass")
                .unwrap_err();
        assert!(!bad_credentials.contains("local-secret-pass"));

        let bad_mode = make_proxy(Some(cfg), "socks5", "127.0.0.1", 1080, "", "");
        let err = build_sing_box_config(&bad_mode, RelayRole::Primary, 18080, "u", "p").unwrap_err();
        assert!(err.contains("direct"));
        for secret in [TEST_UUID, TEST_PBK_RAW, TEST_SID, "vless://"] {
            assert!(!err.contains(secret));
        }
        let invalid_node = format!(
            "vless://{TEST_UUID}@relay.example.com:443?security=reality&pbk={TEST_PBK_ENCODED}&sni=relay.example.com&type=ws"
        );
        let mut cfg_bad = relay_config("relay", false);
        cfg_bad.primary = RelayNodeConfig {
            name: String::new(),
            uri: invalid_node,
            server: String::new(),
            port: 0,
        };
        let proxy_bad = make_proxy(Some(cfg_bad), "direct", "", 0, "", "");
        let err = build_sing_box_config(&proxy_bad, RelayRole::Primary, 18080, "u", "p").unwrap_err();
        for secret in [TEST_UUID, TEST_PBK_RAW, TEST_SID, "vless://"] {
            assert!(!err.contains(secret), "error leaked {secret}: {err}");
        }
    }

    #[test]
    fn relay_config_serde_roundtrip_and_view_hide_uri() {
        let cfg = relay_config("chain", true);
        let json = serde_json::to_string(&cfg).expect("serialize");
        let decoded: ProxyRelayConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, cfg);

        let minimal = serde_json::json!({
            "primary": { "name": "A", "uri": valid_uri() }
        });
        let decoded: ProxyRelayConfig = serde_json::from_value(minimal).expect("deserialize minimal");
        assert_eq!(decoded.exit_mode, "relay");
        assert!(decoded.backup.is_none());
        assert_eq!(decoded.primary.server, "");
        assert_eq!(decoded.primary.port, 0);

        let view = relay_view(Some(&cfg)).expect("view");
        assert_eq!(view.primary_name, cfg.primary.name);
        assert_eq!(view.primary_server, cfg.primary.server);
        assert_eq!(view.primary_port, cfg.primary.port);
        assert!(view.has_primary_uri);
        assert!(view.has_backup_uri);
        let view_json = serde_json::to_string(&view).expect("serialize view");
        assert!(!view_json.contains("vless://"));
        assert!(!view_json.contains(TEST_UUID));
        assert!(!view_json.contains("AbCdEf"));
        assert!(!view_json.contains("uri"));
        assert!(relay_view(None).is_none());

        let summary = relay_node_summary(&cfg.primary);
        assert!(summary.contains("Tokyo Relay"));
        assert!(summary.contains("relay.example.com:443"));
        assert!(!summary.contains("vless://"));
        assert!(!summary.contains(TEST_UUID));
    }

    #[test]
    fn role_tags_are_stable() {
        assert_eq!(RelayRole::Primary.role_tag(), "primary");
        assert_eq!(RelayRole::Backup.role_tag(), "backup");
        assert_eq!(role_tag(RelayRole::Backup), "backup");
        assert_eq!(RelayRole::Primary.relay_outbound_tag(), "relay-primary");
        assert_eq!(RelayRole::Backup.relay_outbound_tag(), "relay-backup");
        assert_eq!(RelayRole::Primary.exit_outbound_tag(), "exit-primary");
        assert_eq!(RelayRole::Backup.exit_outbound_tag(), "exit-backup");
        assert_eq!(relay_role_label(RelayRole::Primary), "主节点");
        assert_eq!(relay_role_label(RelayRole::Backup), "备用节点");
    }
}
