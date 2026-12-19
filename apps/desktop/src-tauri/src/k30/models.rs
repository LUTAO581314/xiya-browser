use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fmt;

use crate::models::ProxyConfig;

// ============================================================
// K30 Host 配置
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct K30HostConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub is_default: bool,
}

// ============================================================
// 错误码 / 错误结构
// ============================================================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum K30ErrorCode {
    InvalidInput,
    HostNotFound,
    Network,
    HttpStatus,
    ApiBusinessError,
    LegacyProxyConflict,
    InvalidResponse,
    Storage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct K30Error {
    pub code: K30ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_code: Option<i64>,
}

impl K30Error {
    pub fn new(code: K30ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            http_status: None,
            api_code: None,
        }
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::InvalidInput, message)
    }

    pub fn host_not_found(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::HostNotFound, message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::Network, message)
    }

    pub fn http_status(status: u16, message: impl Into<String>) -> Self {
        Self {
            code: K30ErrorCode::HttpStatus,
            message: message.into(),
            http_status: Some(status),
            api_code: None,
        }
    }

    pub fn business(api_code: i64, message: impl Into<String>) -> Self {
        Self {
            code: K30ErrorCode::ApiBusinessError,
            message: message.into(),
            http_status: None,
            api_code: Some(api_code),
        }
    }

    pub fn legacy_conflict(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::LegacyProxyConflict, message)
    }

    pub fn invalid_response(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::InvalidResponse, message)
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self::new(K30ErrorCode::Storage, message)
    }

    /// 返回稳定的错误字符串 `"SCREAMING_SNAKE_CASE: message"`，便于日志与持久化。
    pub fn to_string_code(&self) -> String {
        let code_str = match serde_json::to_value(self.code) {
            Ok(Value::String(s)) => s,
            Ok(other) => other.to_string(),
            Err(_) => format!("{:?}", self.code),
        };
        format!("{}: {}", code_str, self.message)
    }

    /// 序列化为前端可消费的 JSON 值。
    pub fn to_value(&self) -> Value {
        match serde_json::to_value(self) {
            Ok(v) => v,
            Err(_) => serde_json::json!({
                "code": "STORAGE",
                "message": self.message.clone(),
            }),
        }
    }
}

impl fmt::Display for K30Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.to_string_code())
    }
}

impl std::error::Error for K30Error {}

// ============================================================
// K30 代理请求 DTO
// 对应 POST /android_api/v1/cbs_proxy_set/{db_id}
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct K30ProxyTransit {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// K30 侧字段名为 `type`；为兼容旧前端/历史数据，反序列化同时接受 `proxyType`。
    #[serde(rename = "type", alias = "proxyType")]
    pub proxy_type: String,
    pub server: String,
    pub port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct K30ProxyRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub udp: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extra: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transit: Option<K30ProxyTransit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypass_ip_list: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypass_domain_list: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub udp_disabled: Option<bool>,
}

/// `proxy_probe_egress` 的结构化结果（camelCase 序列化给前端 / MCP）。
/// - `controlPlaneHealthy` 仅来自 `cbs_proxy_get` 的 `healthy` 字段；
/// - `engineType` / `applied_rev` 为固件上报值，仅作诊断参考，不作为出口成功依据；
/// - `egressOk` 是唯一权威的成功标记（真实容器出口 curl 成功且返回合法 IP）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K30ProxyProbeResult {
    pub control_plane_healthy: bool,
    pub engine_type: i64,
    pub applied_rev: i64,
    pub egress_ok: bool,
    pub exit_ip: Option<String>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

// ============================================================
// K30 实例操作枚举
// ============================================================

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum K30InstanceAction {
    Run,
    Stop,
    Reboot,
    Reset,
    Delete,
    ReplaceDevinfo,
}

impl K30InstanceAction {
    pub fn endpoint(&self) -> &'static str {
        match self {
            K30InstanceAction::Run => "/container_api/v1/run",
            K30InstanceAction::Stop => "/container_api/v1/stop",
            K30InstanceAction::Reboot => "/container_api/v1/reboot",
            K30InstanceAction::Reset => "/container_api/v1/reset",
            K30InstanceAction::Delete => "/container_api/v1/delete",
            K30InstanceAction::ReplaceDevinfo => "/container_api/v1/replace_devinfo",
        }
    }
}

// ============================================================
// K30 创建实例输入
// 前置：Tauri 前端使用 camelCase；K30 body 由 to_api_body 输出
// ============================================================

fn default_count() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct K30CreateInstanceInput {
    pub user_name: String,
    pub image_repository: String,
    #[serde(default)]
    pub adi_id: Option<u64>,
    #[serde(default = "default_count")]
    pub count: u32,
    #[serde(default)]
    pub bool_start: bool,
    #[serde(default)]
    pub bool_macvlan: bool,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub resolution: Option<Value>,
    #[serde(default)]
    pub user_prop: Option<String>,
}

impl K30CreateInstanceInput {
    /// 输出 K30 `/container_api/v1/create` 请求体。
    /// 注意 K30 对 `adi_id` 使用 `adiID`，对 `user_prop` 使用 `userProp`，其余为 snake_case。
    pub fn to_api_body(&self) -> Value {
        let mut map = Map::new();
        map.insert("user_name".into(), Value::String(self.user_name.clone()));
        map.insert(
            "image_repository".into(),
            Value::String(self.image_repository.clone()),
        );
        if let Some(adi) = self.adi_id {
            map.insert("adiID".into(), Value::from(adi));
        }
        map.insert("count".into(), Value::from(self.count));
        map.insert("bool_start".into(), Value::Bool(self.bool_start));
        map.insert("bool_macvlan".into(), Value::Bool(self.bool_macvlan));
        if let Some(ref v) = self.country {
            map.insert("country".into(), Value::String(v.clone()));
        }
        if let Some(ref v) = self.locale {
            map.insert("locale".into(), Value::String(v.clone()));
        }
        if let Some(ref v) = self.timezone {
            map.insert("timezone".into(), Value::String(v.clone()));
        }
        if let Some(ref v) = self.resolution {
            map.insert("resolution".into(), v.clone());
        }
        if let Some(ref v) = self.user_prop {
            map.insert("userProp".into(), Value::String(v.clone()));
        }
        Value::Object(map)
    }
}

// ============================================================
// K30 克隆实例输入
// ============================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct K30CloneInstanceInput {
    pub db_id: String,
    pub user_name: String,
    #[serde(default = "default_count")]
    pub count: u32,
    #[serde(default)]
    pub update_prop: bool,
}

impl K30CloneInstanceInput {
    /// 输出 K30 `clone` 请求体（snake_case，与主 API 约定一致）。
    pub fn to_api_body(&self) -> Value {
        let mut map = Map::new();
        map.insert("user_name".into(), Value::String(self.user_name.clone()));
        map.insert("count".into(), Value::from(self.count));
        map.insert("update_prop".into(), Value::Bool(self.update_prop));
        Value::Object(map)
    }

    /// 若 K30 使用 `/clone/{db_id}` 路径可由调用方取用。
    pub fn db_id_segment(&self) -> &str {
        &self.db_id
    }
}

// ============================================================
// 纯函数：URL / db_id 校验
// ============================================================

/// 规范化 K30 Host 的 Base URL：
/// - 仅接受 `http://` 或 `https://`
/// - 去尾部 `/`
/// - 拒绝空值、非 http(s)、以及 authority 中含 `@`（userinfo）
pub fn normalize_base_url(raw: &str) -> Result<String, K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("Base URL 不能为空"));
    }

    let lower = trimmed.to_ascii_lowercase();
    let rest = if lower.starts_with("http://") {
        &trimmed[7..]
    } else if lower.starts_with("https://") {
        &trimmed[8..]
    } else {
        return Err(K30Error::invalid_input("Base URL 必须以 http:// 或 https:// 开头"));
    };

    // 提取 authority（第一个 / ? # 之前的部分）
    let authority = rest
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    if authority.is_empty() {
        return Err(K30Error::invalid_input("Base URL 缺少主机地址"));
    }
    if authority.contains('@') {
        return Err(K30Error::invalid_input("Base URL 不允许内嵌凭据"));
    }

    let cleaned = trimmed.trim_end_matches('/').to_string();
    if cleaned.ends_with("://") {
        return Err(K30Error::invalid_input("Base URL 缺少主机地址"));
    }
    Ok(cleaned)
}

/// 校验 K30 实例 `db_id`：非空、≤128 字符、仅允许字母数字与 `_ - .`、禁止 `/` 与 `..`。
pub fn validate_db_id(raw: &str) -> Result<String, K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("实例 db_id 不能为空"));
    }
    if trimmed.len() > 128 {
        return Err(K30Error::invalid_input("实例 db_id 长度超过上限"));
    }
    if trimmed.contains('/') || trimmed.contains("..") {
        return Err(K30Error::invalid_input("实例 db_id 含非法路径字符"));
    }
    let ok = trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !ok {
        return Err(K30Error::invalid_input("实例 db_id 仅允许字母数字与 _ - ."));
    }
    Ok(trimmed.to_string())
}

// ============================================================
// 纯函数：脱敏
// ============================================================

/// 对代理 URI 中的口令进行脱敏：
/// - `scheme://user:pass@host:port` -> `scheme://user:***@host:port`
/// - `vmess://` / `ss://` / `vless://` / `trojan://`（通常为 base64 编码） -> `scheme://***REDACTED***`
/// - 其他情况原样返回
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let lower = trimmed.to_ascii_lowercase();
    for scheme in [
        "vmess://",
        "ss://",
        "ssr://",
        "vless://",
        "trojan://",
        "hysteria2://",
        "hy2://",
        "anytls://",
    ] {
        if lower.starts_with(scheme) {
            return format!("{}***REDACTED***", scheme);
        }
    }

    if let Some(scheme_idx) = trimmed.find("://") {
        let scheme_end = scheme_idx + 3;
        let scheme = &trimmed[..scheme_end];
        let rest = &trimmed[scheme_end..];
        if let Some(at_pos) = rest.find('@') {
            let userinfo = &rest[..at_pos];
            let host_part = &rest[at_pos..];
            let user = match userinfo.find(':') {
                Some(colon) => &userinfo[..colon],
                None => userinfo,
            };
            return format!("{}{}:***{}", scheme, user, host_part);
        }
    }

    trimmed.to_string()
}

/// 递归脱敏 JSON 中的敏感字段（password/uuid/secret/token/key/auth/proxyUrl）。
pub fn redact_json_secrets(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                if lower == "proxyurl" {
                    match v {
                        Value::String(s) => {
                            out.insert(k.clone(), Value::String(redact_proxy_url(s)));
                        }
                        _ => {
                            out.insert(k.clone(), Value::String("***REDACTED***".into()));
                        }
                    }
                    continue;
                }
                let is_secret = lower.contains("password")
                    || lower.contains("passwd")
                    || lower.contains("pwd")
                    || lower.contains("uuid")
                    || lower.contains("secret")
                    || lower.contains("token")
                    || lower.contains("auth")
                    || lower.contains("key")
                    || lower == "adi_pass"
                    || lower == "adipass"
                    || lower == "s5_text"
                    || lower == "s5text";
                if is_secret {
                    out.insert(k.clone(), Value::String("***REDACTED***".into()));
                } else {
                    out.insert(k.clone(), redact_json_secrets(v));
                }
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(redact_json_secrets).collect()),
        other => other.clone(),
    }
}

/// 对 K30 实例 JSON 进行脱敏，并移除内部机型包解压口令 `adi_pass` 与旧代理明文 `s5_text`。
pub fn sanitize_instance_json(val: &Value) -> Value {
    let redacted = redact_json_secrets(val);
    if let Value::Object(mut obj) = redacted {
        obj.remove("adi_pass");
        obj.remove("adiPass");
        obj.remove("s5_text");
        obj.remove("s5Text");
        Value::Object(obj)
    } else {
        redacted
    }
}

/// 返回一份脱敏后的 `K30ProxyRequest` JSON 视图，用于日志与 UI 回显。
pub fn redact_proxy_request(req: &K30ProxyRequest) -> Value {
    match serde_json::to_value(req) {
        Ok(v) => redact_json_secrets(&v),
        Err(_) => Value::Null,
    }
}

// ============================================================
// 纯函数：ProxyConfig -> K30ProxyRequest
// ============================================================

fn map_proxy_type(raw: &str) -> Result<String, K30Error> {
    let lower = raw.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "http" | "https" => "http",
        "socks5" | "socks" => "socks5",
        "ss" | "shadowsocks" => "ss",
        "vmess" => "vmess",
        "vless" => "vless",
        "trojan" => "trojan",
        "hysteria2" | "hy2" => "hysteria2",
        "anytls" => "anytls",
        _ => {
            return Err(K30Error::invalid_input(format!(
                "不支持的代理类型：{}",
                raw
            )));
        }
    };
    Ok(mapped.to_string())
}

fn build_extra(username: Option<&str>, password: Option<&str>) -> Option<Map<String, Value>> {
    let mut extra = Map::new();
    if let Some(u) = username {
        if !u.is_empty() {
            extra.insert("username".into(), Value::String(u.to_string()));
        }
    }
    if let Some(p) = password {
        if !p.is_empty() {
            extra.insert("password".into(), Value::String(p.to_string()));
        }
    }
    if extra.is_empty() {
        None
    } else {
        Some(extra)
    }
}

/// 将仓库内的 `ProxyConfig` 转换为 K30 `cbs_proxy_set` 请求。
/// - 出口：`exit`
/// - 中继：`transit`（可为 None）
/// - `username` / `password` 非空时写入 `extra`
pub fn proxy_config_to_k30_request(
    exit: &ProxyConfig,
    transit: Option<&ProxyConfig>,
    bypass_ip_list: Vec<String>,
    bypass_domain_list: Vec<String>,
) -> Result<K30ProxyRequest, K30Error> {
    let proxy_type = map_proxy_type(&exit.proxy_type)?;

    let server = exit.host.trim();
    if server.is_empty() {
        return Err(K30Error::invalid_input("出口代理 host 不能为空"));
    }
    if exit.port == 0 {
        return Err(K30Error::invalid_input("出口代理 port 无效"));
    }

    let extra = build_extra(Some(exit.username.as_str()), Some(exit.password.as_str()));

    let transit_req = match transit {
        Some(t) => {
            let t_type = map_proxy_type(&t.proxy_type)?;
            let t_server = t.host.trim();
            if t_server.is_empty() {
                return Err(K30Error::invalid_input("中转代理 host 不能为空"));
            }
            if t.port == 0 {
                return Err(K30Error::invalid_input("中转代理 port 无效"));
            }
            let t_extra = build_extra(Some(t.username.as_str()), Some(t.password.as_str()));
            Some(K30ProxyTransit {
                name: Some(t.label.clone()),
                proxy_type: t_type,
                server: t_server.to_string(),
                port: t.port,
                extra: t_extra,
            })
        }
        None => None,
    };

    Ok(K30ProxyRequest {
        name: Some(exit.label.clone()),
        proxy_type: Some(proxy_type),
        server: Some(server.to_string()),
        port: Some(exit.port),
        proxy_url: None,
        udp: None,
        extra,
        transit: transit_req,
        bypass_ip_list,
        bypass_domain_list,
        rules: Vec::new(),
        udp_disabled: None,
    })
}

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

/// 解析单条代理 URI，返回直通模式的 `K30ProxyRequest`（仅填 `proxyUrl`）。
pub fn parse_proxy_uri_to_request(
    uri: &str,
    name: Option<String>,
) -> Result<K30ProxyRequest, K30Error> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("代理 URI 不能为空"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !ALLOWED_URI_SCHEMES.iter().any(|s| lower.starts_with(s)) {
        return Err(K30Error::invalid_input(
            "代理 URI 必须以 socks5/http/https/ss/vmess/vless 开头",
        ));
    }
    Ok(K30ProxyRequest {
        name,
        proxy_url: Some(trimmed.to_string()),
        ..Default::default()
    })
}

// ============================================================
// 纯函数：K30 代理请求校验（MCP / 前端本地预检）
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

fn validate_k30_proxy_url_value(raw: &str) -> Result<(), K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("proxyUrl 不能为空"));
    }
    let lower = trimmed.to_ascii_lowercase();
    let some_scheme = ALLOWED_URI_SCHEMES
        .iter()
        .find(|scheme| lower.starts_with(**scheme));
    let Some(scheme) = some_scheme else {
        // 错误信息不回显 proxyUrl，避免把其中口令写入日志 / UI。
        return Err(K30Error::invalid_input(
            "proxyUrl 必须以 socks5/http/https/ss/vmess/vless 开头",
        ));
    };
    let rest = &trimmed[scheme.len()..];
    if rest.trim().is_empty() {
        return Err(K30Error::invalid_input("proxyUrl 缺少主机信息"));
    }
    if rest.chars().any(|c| c.is_ascii_control() || c.is_whitespace()) {
        return Err(K30Error::invalid_input("proxyUrl 不能包含空白或控制字符"));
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
/// - `proxyUrl`：scheme 必须为 socks5/http/https/ss/vmess/vless 且主机部分非空；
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
fn sanitize_extra_value(value: &Value) -> Value {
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
pub fn build_k30_proxy_set_body(req: &K30ProxyRequest) -> Result<Value, K30Error> {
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

// ============================================================
// 纯函数：userProp 归一化
// ============================================================

/// `userProp` 参数无效时的统一错误消息（MCP / Tauri / REST 共用）。
pub const USER_PROP_INVALID_MESSAGE: &str = "userProp 必须是 JSON 对象，或内容为 JSON 对象的字符串";

/// 将 `userProp` 归一化为紧凑 JSON 对象字符串：
/// 接受 JSON 对象，或内容为 JSON 对象的字符串；其余类型（数组 / 数字 / 布尔 / null / 非法字符串）统一拒绝。
pub fn normalize_user_prop_value(user_prop: &Value) -> Result<String, K30Error> {
    let parsed: Value = match user_prop {
        Value::Object(_) => user_prop.clone(),
        Value::String(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(K30Error::invalid_input(USER_PROP_INVALID_MESSAGE));
            }
            serde_json::from_str(trimmed)
                .map_err(|_| K30Error::invalid_input(USER_PROP_INVALID_MESSAGE))?
        }
        _ => return Err(K30Error::invalid_input(USER_PROP_INVALID_MESSAGE)),
    };
    if !parsed.is_object() {
        return Err(K30Error::invalid_input(USER_PROP_INVALID_MESSAGE));
    }
    serde_json::to_string(&parsed)
        .map_err(|_| K30Error::invalid_input(USER_PROP_INVALID_MESSAGE))
}
