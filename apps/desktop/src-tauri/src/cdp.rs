//! 本机 CDP（Chrome DevTools Protocol）轻量客户端。
//!
//! 只面向 `127.0.0.1:<cdpPort>`。注意 CDP 的目标层级：
//! - `/json/version` 返回**浏览器级** WebSocket（`/devtools/browser/...`）：
//!   Cookie 读写走浏览器级的 `Storage.setCookies` / `Storage.getCookies`，
//!   **不能**直接调用 `Network.*` / `Page.*` / `Runtime.*`。
//! - `/json/list` 或 `/json/new` 返回**页面级** WebSocket（`/devtools/page/...`）：
//!   `Page.navigate`、`Runtime.evaluate`、`Network.setCookies` 必须在这里调用。
//!
//! 同时负责把用户粘贴的 Cookie（JSON 数组或 Header 字符串）规范化成 CDP
//! 可接受的结构。所有网络请求均绕过系统代理。

use std::path::Path;
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::humanizer;
use crate::launcher::SessionManager;

/// 等待 CDP 端口就绪的默认超时时间。
pub const DEFAULT_CDP_TIMEOUT: Duration = Duration::from_secs(8);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_COOKIES: usize = 3000;
const MAX_COOKIE_VALUE: usize = 16 * 1024;
const MAX_RAW_INPUT: usize = 512 * 1024;

/// 规范化后的 CDP Cookie 参数，可直接序列化为 `Network.setCookies` 的
/// `CookieParam`（camelCase 字段名与 CDP 一致）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieSpec {
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secure: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<f64>,
}

/// 兼容 EditThisCookie / Cookie-Editor / Playwright 的原始 Cookie 结构。
#[derive(Debug, Deserialize)]
struct RawCookie {
    #[serde(default)]
    name: Value,
    #[serde(default)]
    value: Value,
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    secure: Option<bool>,
    #[serde(default, rename = "httpOnly", alias = "http_only")]
    http_only: Option<bool>,
    #[serde(default, rename = "sameSite", alias = "same_site")]
    same_site: Option<String>,
    #[serde(default, rename = "expirationDate", alias = "expiration_date")]
    expiration_date: Option<f64>,
    #[serde(default)]
    expires: Option<f64>,
}

fn scalar_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// 判断字符串是否为可用的 http(s) 绝对地址。
pub fn is_http_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let rest = lower
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or_default();
    let host = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .split('@')
        .next_back()
        .unwrap_or_default();
    !host.is_empty()
        && !host.contains(char::is_whitespace)
        && url.chars().all(|c| !c.is_control())
}

fn clean_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_http_url(trimmed) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

fn clean_domain(input: &str) -> Option<String> {
    let domain = input.trim().trim_end_matches('.').to_string();
    if domain.is_empty()
        || domain.contains(char::is_whitespace)
        || domain.contains('/')
        || domain.contains(':')
        || domain.chars().all(|c| c == '.')
    {
        return None;
    }
    Some(domain)
}

/// CDP 只接受 `Strict` / `Lax` / `None`，其余扩展字段值统一归零（表示不设置）。
pub fn normalize_same_site(input: Option<&str>) -> Option<&'static str> {
    let lowered = input?.trim().to_ascii_lowercase();
    match lowered.as_str() {
        "strict" => Some("Strict"),
        "lax" => Some("Lax"),
        "none" | "no_restriction" | "no-restriction" => Some("None"),
        _ => None,
    }
}

fn normalize_expires(seconds: Option<f64>) -> Option<f64> {
    let value = seconds?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    // 部分导出工具使用毫秒时间戳。
    let normalized = if value > 1e12 { value / 1000.0 } else { value };
    if normalized < 1.0 {
        None
    } else {
        Some(normalized)
    }
}

fn normalize_cookie(raw: RawCookie, default_url: &str) -> Result<CookieSpec, String> {
    let name = scalar_to_string(&raw.name).trim().to_string();
    if name.is_empty() {
        return Err("Cookie 缺少 name 字段".to_string());
    }
    if name.len() > 256 || name.contains(char::is_control) {
        return Err(format!("Cookie 名称非法: {name}"));
    }
    let value = scalar_to_string(&raw.value);
    if value.len() > MAX_COOKIE_VALUE {
        return Err(format!("Cookie「{name}」的值超过 {} 字节上限", MAX_COOKIE_VALUE));
    }

    let domain = raw.domain.as_deref().and_then(clean_domain);
    let path = raw
        .path
        .as_deref()
        .map(str::trim)
        .filter(|p| p.starts_with('/'))
        .map(|p| p.to_string())
        .or_else(|| Some("/".to_string()));
    let raw_url = raw.url.as_deref().and_then(clean_url);
    let fallback_url = clean_url(default_url);

    let (url, domain, path) = if let Some(url) = raw_url {
        // 有显式 url 时优先使用 url，避免 domain/path 与 url 冲突。
        (Some(url), None, None)
    } else if let Some(domain) = domain {
        (None, Some(domain), path)
    } else if let Some(url) = fallback_url {
        // JSON Cookie 单条缺失 domain/url 时，用调用方提供的目标页面地址兜底。
        (Some(url), None, None)
    } else {
        return Err(format!(
            "Cookie「{name}」缺少 domain 或 url，无法确定注入目标"
        ));
    };

    let same_site = normalize_same_site(raw.same_site.as_deref());
    let mut secure = raw.secure;
    if same_site == Some("None") {
        // SameSite=None 必须搭配 Secure，否则 Chrome 会直接丢弃。
        secure = Some(true);
    }

    Ok(CookieSpec {
        name,
        value,
        url,
        domain,
        path,
        secure,
        http_only: raw.http_only,
        same_site: same_site.map(|s| s.to_string()),
        expires: normalize_expires(raw.expiration_date).or_else(|| normalize_expires(raw.expires)),
    })
}

fn parse_cookie_json(raw: &str, default_url: &str) -> Result<Vec<CookieSpec>, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|e| format!("Cookie JSON 解析失败: {e}"))?;
    let list = match parsed {
        Value::Array(items) => items,
        Value::Object(ref map) if map.contains_key("cookies") => map
            .get("cookies")
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| "Cookie JSON 的 cookies 字段必须是数组".to_string())?,
        Value::Object(_) => vec![parsed],
        _ => return Err("Cookie JSON 必须是数组或对象".to_string()),
    };
    if list.len() > MAX_COOKIES {
        return Err(format!("Cookie 数量超过 {MAX_COOKIES} 条上限"));
    }
    let mut specs = Vec::with_capacity(list.len());
    for item in list {
        let raw: RawCookie = serde_json::from_value(item)
            .map_err(|e| format!("Cookie JSON 条目结构无法识别: {e}"))?;
        specs.push(normalize_cookie(raw, default_url)?);
    }
    if specs.is_empty() {
        return Err("Cookie JSON 数组为空".to_string());
    }
    Ok(specs)
}

fn parse_cookie_header(raw: &str, default_url: &str) -> Result<Vec<CookieSpec>, String> {
    let base = clean_url(default_url).ok_or_else(|| {
        "Header 格式 Cookie 缺少可用的目标 URL：请填写以 https:// 开头的巡检/起始网址".to_string()
    })?;
    let secure = base.to_ascii_lowercase().starts_with("https://");
    let mut specs = Vec::new();
    for pair in raw.split(';') {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let Some((name, value)) = pair.split_once('=') else {
            return Err(format!("Header 格式 Cookie「{pair}」缺少等号，无法解析"));
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            continue;
        }
        if name.starts_with('$') {
            // $Path / $Domain 等 RFC 6265 属性，不作为 Cookie 注入。
            continue;
        }
        if name.len() > 256 || name.contains(char::is_control) {
            return Err(format!("Cookie 名称非法: {name}"));
        }
        specs.push(CookieSpec {
            name: name.to_string(),
            value: value.to_string(),
            url: Some(base.clone()),
            domain: None,
            path: None,
            secure: Some(secure),
            http_only: None,
            same_site: None,
            expires: None,
        });
    }
    if specs.is_empty() {
        return Err("Header 格式 Cookie 未解析出任何 k=v 项".to_string());
    }
    if specs.len() > MAX_COOKIES {
        return Err(format!("Cookie 数量超过 {MAX_COOKIES} 条上限"));
    }
    Ok(specs)
}

/// 解析用户输入的 Cookie：JSON 数组（兼容扩展导出 / Playwright）或 Header 字符串。
///
/// `default_url` 仅在 Header 字符串或 JSON 条目缺失 url/domain 时用于推导目标 URL。
pub fn parse_cookies_input(raw: &str, default_url: &str) -> Result<Vec<CookieSpec>, String> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');
    if trimmed.is_empty() {
        return Err("Cookie 内容为空".to_string());
    }
    if trimmed.len() > MAX_RAW_INPUT {
        return Err(format!(
            "Cookie 内容超过 {} KiB 上限",
            MAX_RAW_INPUT / 1024
        ));
    }
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        parse_cookie_json(trimmed, default_url)
    } else {
        parse_cookie_header(trimmed, default_url)
    }
}

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// 本机 CDP WebSocket 客户端。
pub struct CdpClient {
    sink: SplitSink<WsStream, Message>,
    stream: SplitStream<WsStream>,
    next_id: u64,
}

impl CdpClient {
    pub async fn connect(ws_endpoint: &str) -> Result<Self, String> {
        let endpoint = ws_endpoint.trim();
        if !(endpoint.starts_with("ws://") || endpoint.starts_with("wss://")) {
            return Err(format!("CDP WebSocket 地址非法: {endpoint}"));
        }
        let (stream, _) = tokio::time::timeout(COMMAND_TIMEOUT, connect_async(endpoint))
            .await
            .map_err(|_| {
                format!(
                    "连接 CDP WebSocket 超时（{} 秒）",
                    COMMAND_TIMEOUT.as_secs()
                )
            })?
            .map_err(|e| format!("连接 CDP WebSocket 失败: {e}"))?;
        let (sink, stream) = stream.split();
        Ok(Self {
            sink,
            stream,
            next_id: 0,
        })
    }

    /// 发送一条 CDP 命令并等待同 id 的响应，自动跳过事件消息。
    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.call_with_timeout(method, params, COMMAND_TIMEOUT).await
    }

    /// 发送一条 CDP 命令并按指定超时等待同 id 的响应，自动跳过事件消息。
    pub async fn call_with_timeout(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let payload = json!({ "id": id, "method": method, "params": params });
        self.sink
            .send(Message::Text(payload.to_string()))
            .await
            .map_err(|e| format!("发送 CDP 命令 {method} 失败: {e}"))?;

        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!("CDP 命令 {method} 等待响应超时"));
            }
            let message = tokio::time::timeout(remaining, self.stream.next())
                .await
                .map_err(|_| format!("CDP 命令 {method} 等待响应超时"))?;
            let Some(message) = message else {
                return Err(format!("CDP 连接已关闭（命令 {method}）"));
            };
            let message = message.map_err(|e| format!("读取 CDP 消息失败: {e}"))?;
            match message {
                Message::Text(text) => {
                    let value: Value = match serde_json::from_str(&text) {
                        Ok(value) => value,
                        Err(_) => continue,
                    };
                    let Some(response_id) = value.get("id").and_then(Value::as_u64) else {
                        // 事件消息，继续等待目标响应。
                        continue;
                    };
                    if response_id != id {
                        continue;
                    }
                    if let Some(error) = value.get("error") {
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("未知错误");
                        return Err(format!("CDP 命令 {method} 执行失败: {message}"));
                    }
                    return Ok(value.get("result").cloned().unwrap_or(Value::Null));
                }
                Message::Ping(payload) => {
                    let _ = self.sink.send(Message::Pong(payload)).await;
                }
                Message::Close(_) => {
                    return Err(format!("CDP 连接已被关闭（命令 {method}）"));
                }
                _ => {}
            }
        }
    }
}

fn no_proxy_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| format!("创建本机 HTTP 客户端失败: {e}"))
}

/// 轮询本机 CDP 的 `/json/version`，就绪后返回 `webSocketDebuggerUrl`。
pub async fn wait_cdp_ready(cdp_port: u16, timeout: Duration) -> Result<String, String> {
    if cdp_port == 0 {
        return Err("CDP 端口非法".to_string());
    }
    let client = no_proxy_client()?;
    let url = format!("http://127.0.0.1:{cdp_port}/json/version");
    let deadline = Instant::now() + timeout;
    let mut last_error = format!("127.0.0.1:{cdp_port} 尚未开始监听");
    loop {
        match client.get(&url).send().await {
            Ok(response) if response.status().is_success() => {
                match response.json::<Value>().await {
                    Ok(body) => {
                        if let Some(ws) = body
                            .get("webSocketDebuggerUrl")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|ws| ws.starts_with("ws://") || ws.starts_with("wss://"))
                        {
                            return Ok(ws.to_string());
                        }
                        last_error = "/json/version 未返回可用的 webSocketDebuggerUrl".to_string();
                    }
                    Err(e) => last_error = format!("/json/version 响应解析失败: {e}"),
                }
            }
            Ok(response) => last_error = format!("/json/version 返回 HTTP {}", response.status()),
            Err(e) => last_error = format!("/json/version 请求失败: {e}"),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等待本机 CDP 就绪超时（端口 {cdp_port}，{} 秒）：{last_error}",
                timeout.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// 从 `/json/list` 的响应中挑选首个可操作的页面级 WebSocket 地址。
/// 跳过 `chrome://` / `devtools://` 内部页：后台的搜索设置标签不能成为脚本与远控页面。
fn page_ws_from_list(body: &Value) -> Option<String> {
    body.as_array()?.iter().find_map(|target| {
        if target.get("type").and_then(Value::as_str) != Some("page") {
            return None;
        }
        let url = target.get("url").and_then(Value::as_str).unwrap_or_default();
        if url.starts_with("chrome://")
            || url.starts_with("devtools://")
            || url.starts_with("chrome-extension://")
        {
            return None;
        }
        target_ws(target)
    })
}

/// 从单个 CDP target 对象中读取可用的 WebSocket 调试地址。
fn target_ws(target: &Value) -> Option<String> {
    target
        .get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|ws| ws.starts_with("ws://") || ws.starts_with("wss://"))
        .map(str::to_string)
}

/// 请求 Chrome 新建一个 `about:blank` 页面并返回其页面级 WebSocket 地址。
///
/// Chrome 111+ 只接受 `PUT /json/new`；更老的版本仍用 `GET`，这里依次尝试。
async fn create_page_target(client: &reqwest::Client, cdp_port: u16) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{cdp_port}/json/new?about:blank");
    let mut errors: Vec<String> = Vec::new();
    for method in [reqwest::Method::PUT, reqwest::Method::GET] {
        match client.request(method.clone(), &url).send().await {
            Ok(response) if response.status().is_success() => match response.json::<Value>().await {
                Ok(body) => {
                    if let Some(ws) = target_ws(&body) {
                        return Ok(ws);
                    }
                    errors.push(format!("{method} /json/new 未返回 webSocketDebuggerUrl"));
                }
                Err(error) => errors.push(format!("{method} /json/new 响应解析失败: {error}")),
            },
            Ok(response) => errors.push(format!("{method} /json/new 返回 HTTP {}", response.status())),
            Err(error) => errors.push(format!("{method} /json/new 请求失败: {error}")),
        }
    }
    Err(errors.join("；"))
}

/// 轮询本机 CDP 的 `/json/list`，返回首个页面级 WebSocket（`/devtools/page/...`）。
///
/// 若当前没有 `type == "page"` 目标，会调用 `PUT /json/new?about:blank`
/// （老版本回退 `GET`）创建页面，再返回其 `webSocketDebuggerUrl`。
pub async fn wait_page_ws(cdp_port: u16, timeout: Duration) -> Result<String, String> {
    if cdp_port == 0 {
        return Err("CDP 端口非法".to_string());
    }
    let client = no_proxy_client()?;
    let list_url = format!("http://127.0.0.1:{cdp_port}/json/list");
    let deadline = Instant::now() + timeout;
    let mut last_error = format!("127.0.0.1:{cdp_port} 暂无页面级 CDP 目标");
    let mut created = false;
    loop {
        match client.get(&list_url).send().await {
            Ok(response) if response.status().is_success() => {
                match response.json::<Value>().await {
                    Ok(body) => {
                        if let Some(ws) = page_ws_from_list(&body) {
                            return Ok(ws);
                        }
                        last_error = "/json/list 暂无 type=page 的 WebSocket 地址".to_string();
                        if !created {
                            created = true;
                            match create_page_target(&client, cdp_port).await {
                                Ok(ws) => return Ok(ws),
                                Err(error) => last_error = error,
                            }
                        }
                    }
                    Err(error) => last_error = format!("/json/list 响应解析失败: {error}"),
                }
            }
            Ok(response) => last_error = format!("/json/list 返回 HTTP {}", response.status()),
            Err(error) => last_error = format!("/json/list 请求失败: {error}"),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等待页面级 CDP 目标超时（端口 {cdp_port}，{} 秒）：{last_error}",
                timeout.as_secs()
            ));
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// 轮询 `/json/list`，查找指定 `target_id` 对应的页面级 WebSocket 地址。
pub async fn page_ws_for_target(
    cdp_port: u16,
    target_id: &str,
    timeout: Duration,
) -> Result<String, String> {
    if cdp_port == 0 {
        return Err("CDP 端口非法".to_string());
    }
    let client = no_proxy_client()?;
    let list_url = format!("http://127.0.0.1:{cdp_port}/json/list");
    let deadline = Instant::now() + timeout;
    let mut last_error = format!("未找到目标标签页 {target_id}");
    loop {
        match client.get(&list_url).send().await {
            Ok(response) if response.status().is_success() => {
                match response.json::<Value>().await {
                    Ok(body) => {
                        if let Some(ws) = body.as_array().and_then(|arr| {
                            arr.iter().find_map(|target| {
                                (target.get("id").and_then(Value::as_str) == Some(target_id))
                                    .then(|| target_ws(target))
                                    .flatten()
                            })
                        }) {
                            return Ok(ws);
                        }
                        last_error = format!("目标标签页 {target_id} 尚未暴露 webSocketDebuggerUrl");
                    }
                    Err(error) => last_error = format!("/json/list 响应解析失败: {error}"),
                }
            }
            Ok(response) => last_error = format!("/json/list 返回 HTTP {}", response.status()),
            Err(error) => last_error = format!("/json/list 请求失败: {error}"),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等待独立标签页 CDP 目标超时（{target_id}）：{last_error}"
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// 在已运行浏览器的隔离新标签页中开启 `about:blank`，返回 `(target_id, page_ws)`，避免覆盖用户原有标签页。
pub async fn create_isolated_page_ws(
    cdp_port: u16,
    timeout: Duration,
) -> Result<(String, String), String> {
    let browser_ws = wait_cdp_ready(cdp_port, timeout).await?;
    let mut browser = CdpClient::connect(&browser_ws).await?;
    let created = browser
        .call("Target.createTarget", json!({ "url": "about:blank" }))
        .await?;
    let target_id = created
        .get("targetId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "浏览器未返回新建标签页 targetId".to_string())?;
    let _ = browser
        .call("Target.activateTarget", json!({ "targetId": target_id }))
        .await;
    drop(browser);
    let page_ws = page_ws_for_target(cdp_port, &target_id, timeout).await?;
    Ok((target_id, page_ws))
}

/// 安全关闭临时隔离标签页：若仅剩最后一个网页标签则改为空白页导航，保持既有浏览器窗口不被意外关闭。
pub async fn close_isolated_page_target(cdp_port: u16, target_id: &str) {
    if cdp_port == 0 || target_id.trim().is_empty() {
        return;
    }
    let page_count = match no_proxy_client() {
        Ok(client) => {
            let list_url = format!("http://127.0.0.1:{cdp_port}/json/list");
            match client.get(&list_url).send().await {
                Ok(resp) if resp.status().is_success() => resp
                    .json::<Value>()
                    .await
                    .ok()
                    .and_then(|val| {
                        val.as_array().map(|arr| {
                            arr.iter()
                                .filter(|target| {
                                    if target.get("type").and_then(Value::as_str) != Some("page") {
                                        return false;
                                    }
                                    let url = target
                                        .get("url")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    !url.starts_with("chrome://")
                                        && !url.starts_with("devtools://")
                                        && !url.starts_with("chrome-extension://")
                                })
                                .count()
                        })
                    })
                    .unwrap_or(2),
                _ => 2,
            }
        }
        Err(_) => 2,
    };

    if page_count >= 2 {
        if let Ok(browser_ws) = wait_cdp_ready(cdp_port, Duration::from_secs(3)).await {
            if let Ok(mut browser) = CdpClient::connect(&browser_ws).await {
                let _ = browser
                    .call("Target.closeTarget", json!({ "targetId": target_id }))
                    .await;
            }
        }
    } else if let Ok(ws) = page_ws_for_target(cdp_port, target_id, Duration::from_secs(2)).await {
        if let Ok(mut page) = CdpClient::connect(&ws).await {
            let _ = page.call("Page.enable", json!({})).await;
            let _ = page
                .call("Page.navigate", json!({ "url": "about:blank" }))
                .await;
        }
    }
}

/// 浏览器级注入：`Storage.setCookies`。
///
/// 与 `export_cookies_ws` 的 `Storage.getCookies` 对称，适用于
/// `/devtools/browser/...` 目标；空 Cookie 列表直接返回 0。
pub async fn inject_cookies_ws(
    ws_endpoint: &str,
    cookies: &[CookieSpec],
) -> Result<usize, String> {
    if cookies.is_empty() {
        return Ok(0);
    }
    let mut client = CdpClient::connect(ws_endpoint).await?;
    client
        .call("Storage.setCookies", json!({ "cookies": cookies }))
        .await?;
    Ok(cookies.len())
}

/// 页面级注入：`Network.setCookies`（必须使用 `/devtools/page/...` 目标）。
pub async fn inject_cookies_via_page(
    page_ws: &str,
    cookies: &[CookieSpec],
) -> Result<usize, String> {
    if cookies.is_empty() {
        return Ok(0);
    }
    let mut client = CdpClient::connect(page_ws).await?;
    // 部分 Chrome 版本要求先开启 Network 域；开启失败也继续尝试注入。
    let _ = client.call("Network.enable", json!({})).await;
    client
        .call("Network.setCookies", json!({ "cookies": cookies }))
        .await?;
    Ok(cookies.len())
}

/// 浏览器级 `Storage.setCookies` 优先，失败后降级到页面级 `Network.setCookies`。
pub async fn inject_browser_then_page(
    browser_ws: &str,
    cdp_port: u16,
    cookies: &[CookieSpec],
) -> Result<usize, String> {
    if cookies.is_empty() {
        return Ok(0);
    }
    match inject_cookies_ws(browser_ws, cookies).await {
        Ok(count) => Ok(count),
        Err(storage_error) => {
            let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT)
                .await
                .map_err(|page_error| {
                    format!(
                        "浏览器级 Storage.setCookies 不可用（{storage_error}），且未能获取页面级目标（{page_error}）"
                    )
                })?;
            inject_cookies_via_page(&page_ws, cookies)
                .await
                .map_err(|page_error| {
                    format!(
                        "浏览器级 Storage.setCookies 不可用（{storage_error}），页面级 Network.setCookies 也失败（{page_error}）"
                    )
                })
        }
    }
}

/// 等待本机 CDP 就绪后批量注入 Cookie，返回注入条数。
pub async fn inject_cookies(cdp_port: u16, cookies: &[CookieSpec]) -> Result<usize, String> {
    let ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    inject_browser_then_page(&ws, cdp_port, cookies).await
}

/// 解析 Cookie 文本（JSON / Header）后注入，返回（注入条数）。
pub async fn inject_cookies_text(
    cdp_port: u16,
    raw: &str,
    default_url: &str,
) -> Result<usize, String> {
    let cookies = parse_cookies_input(raw, default_url)?;
    inject_cookies(cdp_port, &cookies).await
}

/// 启动时自动注入：返回 `(wsEndpoint, 注入条数)`。
pub async fn prepare_and_inject(
    cdp_port: u16,
    raw: &str,
    default_url: &str,
) -> Result<(String, usize), String> {
    let ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let cookies = parse_cookies_input(raw, default_url)?;
    let count = inject_browser_then_page(&ws, cdp_port, &cookies).await?;
    Ok((ws, count))
}

fn export_cookie(cookie: &Value) -> Option<Value> {
    let name = cookie.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let mut item = serde_json::Map::new();
    item.insert("name".to_string(), Value::String(name.to_string()));
    item.insert(
        "value".to_string(),
        Value::String(
            cookie
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
    );
    if let Some(domain) = cookie.get("domain").and_then(Value::as_str) {
        item.insert("domain".to_string(), Value::String(domain.to_string()));
    }
    if let Some(path) = cookie.get("path").and_then(Value::as_str) {
        item.insert("path".to_string(), Value::String(path.to_string()));
    }
    item.insert(
        "secure".to_string(),
        Value::Bool(cookie.get("secure").and_then(Value::as_bool).unwrap_or(false)),
    );
    item.insert(
        "httpOnly".to_string(),
        Value::Bool(
            cookie
                .get("httpOnly")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        ),
    );
    if let Some(same_site) = normalize_same_site(cookie.get("sameSite").and_then(Value::as_str)) {
        item.insert(
            "sameSite".to_string(),
            Value::String(same_site.to_string()),
        );
    }
    let expires = cookie.get("expires").and_then(Value::as_f64).unwrap_or(-1.0);
    let session = cookie
        .get("session")
        .and_then(Value::as_bool)
        .unwrap_or(expires <= 0.0);
    if !session && expires > 0.0 {
        item.insert("expirationDate".to_string(), json!(expires));
    }
    if let Some(host_only) = cookie.get("hostOnly").and_then(Value::as_bool) {
        item.insert("hostOnly".to_string(), Value::Bool(host_only));
    }
    Some(Value::Object(item))
}

/// 在给定 WebSocket 地址上导出浏览器当前全部 Cookie（标准 JSON 数组字符串）。
pub async fn export_cookies_ws(ws_endpoint: &str) -> Result<String, String> {
    let mut client = CdpClient::connect(ws_endpoint).await?;
    let result = match client.call("Storage.getCookies", json!({})).await {
        Ok(result) => result,
        Err(storage_error) => {
            client
                .call("Network.enable", json!({}))
                .await
                .map_err(|network_error| {
                    format!(
                        "读取 Cookie 失败：Storage.getCookies 不可用（{storage_error}），Network 通道也不可用（{network_error}）"
                    )
                })?;
            client.call("Network.getAllCookies", json!({})).await?
        }
    };
    let cookies = result
        .get("cookies")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let exported: Vec<Value> = cookies.iter().filter_map(export_cookie).collect();
    serde_json::to_string_pretty(&exported)
        .map_err(|e| format!("序列化导出 Cookie 失败: {e}"))
}

/// 等待本机 CDP 就绪后导出 Cookie（标准 JSON 数组字符串）。
pub async fn export_cookies(cdp_port: u16) -> Result<String, String> {
    let ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    export_cookies_ws(&ws).await
}

/// 统计导出 JSON 中的 Cookie 条数（解析失败时返回 0）。
pub fn count_exported_cookies(json_text: &str) -> usize {
    serde_json::from_str::<Value>(json_text)
        .ok()
        .and_then(|value| value.as_array().map(Vec::len))
        .unwrap_or(0)
}

/// 从 CDP `exceptionDetails` 中提取真实异常描述，避免仅显示 `"Uncaught"`。
pub(crate) fn extract_cdp_exception_message(exception: &Value) -> String {
    if let Some(desc) = exception
        .pointer("/exception/description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(first_line) = desc.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
            return first_line.to_string();
        }
        return desc.to_string();
    }
    if let Some(val) = exception.pointer("/exception/value") {
        if let Some(text) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return text.to_string();
        }
        if !val.is_null() {
            return val.to_string();
        }
    }
    exception
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("页面脚本执行异常")
        .to_string()
}

/// 统计当前浏览器实例中的 Cookie 总数（非致命，失败时返回 `None`）。
pub async fn count_browser_cookies(cdp_port: u16) -> Option<usize> {
    let browser_ws = wait_cdp_ready(cdp_port, Duration::from_secs(3)).await.ok()?;
    let mut browser = CdpClient::connect(&browser_ws).await.ok()?;
    let res = browser.call("Storage.getCookies", json!({})).await.ok()?;
    res.get("cookies").and_then(Value::as_array).map(Vec::len)
}

/// 执行一段内部页面脚本并返回 JSON 结果（仅限 `chrome://` 等内部设置页，禁止在目标网页主世界调用）。
pub(crate) async fn evaluate_json(client: &mut CdpClient, expression: &str) -> Result<Value, String> {
    let result = client
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true,
            }),
        )
        .await?;
    if let Some(exception) = result.get("exceptionDetails") {
        let text = extract_cdp_exception_message(exception);
        return Err(format!("页面脚本执行失败: {text}"));
    }
    let value = result
        .get("result")
        .and_then(|remote| remote.get("value"))
        .cloned()
        .ok_or_else(|| "页面脚本未返回可序列化结果".to_string())?;
    Ok(value)
}

/// 通过原生 CDP 物理输入事件（WindMouse 轨迹 + 分段惯性滚轮）模拟单步真实浏览，
/// 全程不向主世界注入脚本，避免严格 CSP 报错与行为风控检测。
pub async fn human_warmup_browse_step(
    client: &mut CdpClient,
    cursor: &mut (f64, f64),
    delta_y: f64,
) -> Result<(), String> {
    let mut rng = humanizer::SplitMix64::from_os();
    let target_x = 240.0 + (rng.next_u64() % 621) as f64;
    let target_y = 180.0 + (rng.next_u64() % 361) as f64;
    let path = humanizer::wind_mouse_path(*cursor, (target_x, target_y));
    for step in &path {
        if step.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(step.delay_ms.clamp(1, 6))).await;
        }
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseMoved",
                    "x": step.x,
                    "y": step.y,
                    "pointerType": "mouse"
                }),
            )
            .await?;
    }
    *cursor = (target_x, target_y);

    let cx = target_x.round() as i32;
    let cy = target_y.round() as i32;
    let scroll_steps = humanizer::inertial_scroll_steps(delta_y, 0.0);
    for step in &scroll_steps {
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": cx,
                    "y": cy,
                    "deltaX": step.dx,
                    "deltaY": step.dy
                }),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(step.delay_ms.clamp(8, 35))).await;
    }
    Ok(())
}

/// 有头窗口内按分段平滑滚动，模拟人工浏览（使用原生 CDP `mouseWheel` + `mouseMoved`）。
pub async fn smooth_scroll(client: &mut CdpClient, steps: usize) -> Result<(), String> {
    let mut cursor = (480.0_f64, 340.0_f64);
    let delta_y = (steps.clamp(1, 12) as f64) * 220.0;
    human_warmup_browse_step(client, &mut cursor, delta_y).await
}

/// Chromium does not persist a selection for the factory default. Once a profile
/// records a provider, preserve it, including an explicit choice of No Search.
pub(crate) fn default_search_engine_is_configured(user_data_dir: &Path) -> Result<bool, String> {
    let path = user_data_dir.join("Default").join("Preferences");
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("读取浏览器 Preferences 失败：{error}")),
    };
    let root: Value = serde_json::from_str(&raw)
        .map_err(|error| format!("解析浏览器 Preferences 失败：{error}"))?;
    let root = root
        .as_object()
        .ok_or("浏览器 Preferences 根节点格式异常")?;
    let mut configured = false;
    for key in ["default_search_provider", "default_search_provider_data"] {
        if let Some(provider) = root.get(key) {
            let provider = provider.as_object().ok_or("浏览器搜索引擎设置格式异常")?;
            configured |= !provider.is_empty();
        }
    }
    Ok(configured)
}

const SEARCH_SETTINGS_URL: &str = "chrome://settings/searchEngines";
const SEARCH_SETTINGS_TIMEOUT: Duration = Duration::from_secs(10);
const SEARCH_SETTINGS_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SearchInitialization {
    Configured,
    Preserved(String),
}

// Chromium's search-engine models are independent of the display language.
// Require Ungoogled Chromium's factory provider before modifying this setting.
const JS_INITIALIZE_SEARCH_ENGINE: &str = r#"(async () => {
  if (location.protocol !== 'chrome:' || location.hostname !== 'settings' ||
      location.pathname !== '/searchEngines') {
    return { error: '搜索设置页地址不符' };
  }

  function all(selector, root = document) {
    const matches = Array.from(root.querySelectorAll(selector));
    for (const element of root.querySelectorAll('*')) {
      if (element.shadowRoot) matches.push(...all(selector, element.shadowRoot));
    }
    return matches;
  }

  async function waitFor(check) {
    for (let attempt = 0; attempt < 50; attempt += 1) {
      const result = check();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    return null;
  }

  const searchUrl = 'https://www.google.com/search?q=%s';
  const normalizedUrl = url => (url || '').replace('{searchTerms}', '%s');
  const isGoogle = engine => engine && engine.keyword === 'google.com' &&
      normalizedUrl(engine.url) === searchUrl;
  const isFactoryNoSearch = engine => engine && engine.name === 'No Search' &&
      engine.keyword === 'nosearch' && normalizedUrl(engine.url) === 'http://%s';
  const entries = () => all('settings-search-engine-entry');
  const selected = () => {
    const searchPage = all('settings-search-page')[0];
    const defaultEngine = searchPage?.defaultSearchEngine_;
    return defaultEngine?.keyword ? defaultEngine :
        entries().map(entry => entry.engine).find(engine => engine?.default);
  };
  const googleRow = () => entries().find(entry => isGoogle(entry.engine));

  const active = await waitFor(selected);
  if (!active) return { error: '搜索设置页未显示当前默认项' };
  if (active.isManaged || !isFactoryNoSearch(active)) {
    return { status: 'already_set', name: active.name };
  }

  if (!googleRow()) {
    if (entries().some(entry => entry.engine?.keyword === 'google.com')) {
      return { error: '已有其他搜索引擎使用 google.com 快捷字词' };
    }
    const add = await waitFor(() => all('#addSearchEngine')[0]);
    if (!add || add.disabled) return { error: '找不到可用的添加搜索引擎按钮' };
    add.click();
    const fields = await waitFor(() => {
      const dialog = all('settings-search-engine-edit-dialog')[0]?.shadowRoot;
      if (!dialog) return null;
      const inputs = ['searchEngine', 'keyword', 'queryUrl']
          .map(id => dialog.getElementById(id));
      return inputs.every(field => field?.shadowRoot?.querySelector('input')) ?
          { dialog, inputs } : null;
    });
    if (!fields) return { error: '添加搜索引擎对话框未就绪' };
    for (const [field, value] of fields.inputs.map((field, index) =>
         [field, ['Google', 'google.com', searchUrl][index]])) {
      const input = field.shadowRoot.querySelector('input');
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    }
    const save = await waitFor(() => {
      const button = fields.dialog.getElementById('actionButton');
      return button && !button.disabled ? button : null;
    });
    if (!save) return { error: '搜索引擎信息未通过浏览器校验' };
    const current = selected();
    if (!current) return { error: '无法确认当前默认搜索引擎' };
    if (current.isManaged || !isFactoryNoSearch(current)) {
      return { status: 'already_set', name: current.name };
    }
    save.click();
  }

  const row = await waitFor(googleRow);
  if (!row) return { error: '未找到刚添加的 Google 搜索引擎' };
  if (row.engine.canBeDefault === false) return { error: '浏览器不允许选择该搜索引擎' };
  let makeDefault = row.shadowRoot?.getElementById('makeDefault');
  if (!makeDefault) {
    row.shadowRoot?.querySelector('.icon-more-vert')?.click();
    makeDefault = await waitFor(() => row.shadowRoot?.getElementById('makeDefault'));
  }
  if (!makeDefault || makeDefault.disabled) return { error: '找不到可用的设为默认按钮' };
  const current = selected();
  if (!current) return { error: '无法确认当前默认搜索引擎' };
  if (current.isManaged || !isFactoryNoSearch(current)) {
    return { status: 'already_set', name: current.name };
  }
  makeDefault.click();
  if (!await waitFor(() => isGoogle(selected()))) {
    return { error: '浏览器未采用 Google 作为默认搜索引擎' };
  }
  return { status: 'configured' };
})()"#;

/// Seed Google in an existing local Chromium session that still uses No Search.
/// Use one background settings tab and close only that tab when finished.
pub(crate) async fn configure_default_search_engine(
    cdp_port: u16,
    browser_ws: &str,
) -> Result<SearchInitialization, String> {
    let endpoint = reqwest::Url::parse(browser_ws).map_err(|_| "浏览器调试地址格式异常")?;
    if cdp_port == 0
        || endpoint.scheme() != "ws"
        || endpoint.host_str() != Some("127.0.0.1")
        || endpoint.port_or_known_default() != Some(cdp_port)
        || !endpoint.path().starts_with("/devtools/browser/")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err("搜索引擎初始化只接受当前会话的本机调试地址".to_string());
    }

    // Finish cleaning up the temporary tab even if the caller stops awaiting us.
    tokio::spawn(async move { seed_search_engine_in_settings(cdp_port, endpoint.as_str()).await })
        .await
        .map_err(|error| format!("搜索引擎初始化任务异常：{error}"))?
}

async fn seed_search_engine_in_settings(
    cdp_port: u16,
    browser_ws: &str,
) -> Result<SearchInitialization, String> {
    let deadline = tokio::time::Instant::now() + SEARCH_SETTINGS_TIMEOUT;
    let mut browser = tokio::time::timeout_at(deadline, CdpClient::connect(browser_ws))
        .await
        .map_err(|_| "连接搜索设置页超时")??;
    let created = tokio::time::timeout_at(
        deadline,
        browser.call(
            "Target.createTarget",
            json!({ "url": SEARCH_SETTINGS_URL, "background": true }),
        ),
    )
    .await
    .map_err(|_| "打开搜索设置页超时")??;
    let target_id = created
        .get("targetId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("浏览器未返回有效的搜索设置页标签")?;

    let result = tokio::time::timeout_at(deadline, async {
        if !target_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("浏览器返回的搜索设置页标签格式异常".to_string());
        }
        let page_ws = format!("ws://127.0.0.1:{cdp_port}/devtools/page/{target_id}");
        let mut page = CdpClient::connect(&page_ws).await?;
        let state = loop {
            let state = evaluate_json(&mut page, JS_INITIALIZE_SEARCH_ENGINE).await?;
            if state.get("error").and_then(Value::as_str) != Some("搜索设置页地址不符") {
                break state;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        match state.get("status").and_then(Value::as_str) {
            Some("configured") => Ok(SearchInitialization::Configured),
            Some("already_set") => {
                let name = state
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Ok(SearchInitialization::Preserved(name.to_string()))
            }
            _ => Err(state
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("浏览器未返回搜索引擎设置结果")
                .to_string()),
        }
    })
    .await
    .unwrap_or_else(|_| Err("搜索引擎初始化超时".to_string()));

    match close_search_settings_tab(&mut browser, target_id).await {
        Ok(()) => result,
        Err(cleanup_error) => match result {
            Ok(_) => Err(cleanup_error),
            Err(error) => Err(format!("{error}。{cleanup_error}")),
        },
    }
}

/// 在页面级目标上应用焦点/可见性伪装、地理位置覆盖与时区覆盖（绝不调用 `Runtime.enable`）。
pub async fn apply_emulation_overrides_on_client_full(
    client: &mut CdpClient,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<&str>,
) -> Result<(), String> {
    if spoof_focus {
        client
            .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
            .await?;
    }
    if let Some((latitude, longitude)) = geo {
        client
            .call(
                "Emulation.setGeolocationOverride",
                json!({
                    "latitude": latitude,
                    "longitude": longitude,
                    "accuracy": 35.0
                }),
            )
            .await?;
    }
    if let Some(tz) = timezone.map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(err) = client
            .call("Emulation.setTimezoneOverride", json!({ "timezoneId": tz }))
            .await
        {
            if !err.contains("Timezone override is already in effect") {
                return Err(err);
            }
        }
    }
    Ok(())
}

/// 在页面级目标上应用焦点/可见性伪装与地理位置覆盖（绝不调用 `Runtime.enable`）。
pub async fn apply_emulation_overrides_on_client(
    client: &mut CdpClient,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
) -> Result<(), String> {
    apply_emulation_overrides_on_client_full(client, spoof_focus, geo, None).await
}

pub async fn apply_emulation_overrides_full(
    page_ws: &str,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<&str>,
) -> Result<(), String> {
    let tz = timezone.map(str::trim).filter(|s| !s.is_empty());
    if !spoof_focus && geo.is_none() && tz.is_none() {
        return Ok(());
    }
    let mut client = CdpClient::connect(page_ws).await?;
    apply_emulation_overrides_on_client_full(&mut client, spoof_focus, geo, tz).await
}

pub async fn apply_emulation_overrides(
    page_ws: &str,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
) -> Result<(), String> {
    apply_emulation_overrides_full(page_ws, spoof_focus, geo, None).await
}

/// 为运行中的 agent 会话维持常驻 CDP 连接，确保 `Emulation.setFocusEmulationEnabled`、
/// 地理位置与时区覆盖在整个会话与新开标签页期间持续生效，不随单次工具调用结束而失效。
pub fn spawn_emulation_guardian(
    cdp_port: u16,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<String>,
) -> tokio::sync::watch::Sender<bool> {
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    if !spoof_focus
        && geo.is_none()
        && timezone.as_deref().map(str::trim).unwrap_or("").is_empty()
    {
        return shutdown_tx;
    }
    tokio::spawn(async move {
        let mut active_ws: Option<String> = None;
        let mut client: Option<CdpClient> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tick.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    let desired_ws = wait_page_ws(cdp_port, Duration::from_millis(800)).await.ok();
                    if desired_ws.is_some() && desired_ws != active_ws {
                        client = None;
                        if let Some(ref ws) = desired_ws {
                            if let Ok(mut c) = CdpClient::connect(ws).await {
                                let _ = apply_emulation_overrides_on_client_full(
                                    &mut c,
                                    spoof_focus,
                                    geo,
                                    timezone.as_deref(),
                                )
                                .await;
                                active_ws = Some(ws.clone());
                                client = Some(c);
                            }
                        }
                    } else if let Some(ref mut c) = client {
                        // Lightweight keepalive ping inside isolated protocol; reconnect if target closed.
                        if c.call("Target.getTargetInfo", json!({})).await.is_err() {
                            client = None;
                            active_ws = None;
                        }
                    }
                }
            }
        }
    });
    shutdown_tx
}

/// 在隔离执行上下文（Isolated World）中执行 JS 表达式，全程不触发主世界 `Runtime.enable`。
pub async fn eval_in_isolated_world_client(
    client: &mut CdpClient,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let frame_tree = client.call("Page.getFrameTree", json!({})).await?;
    let frame_id = frame_tree
        .pointer("/frameTree/frame/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "无法获取主文档 frameId".to_string())?;
    let world = client
        .call(
            "Page.createIsolatedWorld",
            json!({
                "frameId": frame_id,
                "worldName": "xiya_isolated",
                "grantUniveralAccess": true
            }),
        )
        .await?;
    let context_id = world
        .get("executionContextId")
        .and_then(Value::as_i64)
        .ok_or_else(|| "createIsolatedWorld 未返回 executionContextId".to_string())?;
    let eval_res = client
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": await_promise
            }),
        )
        .await?;
    if let Some(exception) = eval_res.get("exceptionDetails") {
        let text = extract_cdp_exception_message(exception);
        return Err(format!("页面隔离执行失败: {text}"));
    }
    Ok(eval_res
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null))
}

pub async fn eval_in_isolated_world(
    page_ws: &str,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let mut client = CdpClient::connect(page_ws).await?;
    eval_in_isolated_world_client(&mut client, expression, await_promise).await
}

async fn list_page_targets(cdp_port: u16) -> Result<Vec<(String, String)>, String> {
    let client = no_proxy_client()?;
    let url = format!("http://127.0.0.1:{cdp_port}/json/list");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("读取 CDP 页面列表失败: {e}"))?;
    let items: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 CDP 页面列表失败: {e}"))?;
    let mut pages = Vec::new();
    if let Some(arr) = items.as_array() {
        for item in arr {
            if item.get("type").and_then(Value::as_str) != Some("page") {
                continue;
            }
            let page_url = item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if !is_http_url(&page_url) {
                continue;
            }
            if let Some(ws) = target_ws(item) {
                pages.push((page_url, ws));
            }
        }
    }
    Ok(pages)
}

fn playwright_cookie_from_cdp(cookie: &Value) -> Option<Value> {
    let name = cookie.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let expires = cookie.get("expires").and_then(Value::as_f64).unwrap_or(-1.0);
    let session = cookie
        .get("session")
        .and_then(Value::as_bool)
        .unwrap_or(expires <= 0.0);
    let pw_expires = if session || expires <= 0.0 {
        -1.0
    } else {
        expires
    };
    let same_site = normalize_same_site(cookie.get("sameSite").and_then(Value::as_str))
        .unwrap_or("Lax");
    Some(json!({
        "name": name,
        "value": cookie.get("value").and_then(Value::as_str).unwrap_or_default(),
        "domain": cookie.get("domain").and_then(Value::as_str).unwrap_or_default(),
        "path": cookie.get("path").and_then(Value::as_str).unwrap_or("/"),
        "expires": pw_expires,
        "httpOnly": cookie.get("httpOnly").and_then(Value::as_bool).unwrap_or(false),
        "secure": cookie.get("secure").and_then(Value::as_bool).unwrap_or(false),
        "sameSite": same_site,
    }))
}

const JS_EXPORT_ORIGIN_STORAGE: &str = r#"(async (includeIdb) => {
  const readKv = (store) => {
    const out = [];
    try {
      for (let i = 0; i < store.length; i++) {
        const key = store.key(i);
        if (key !== null) out.push({ name: String(key), value: String(store.getItem(key) ?? '') });
      }
    } catch {}
    return out;
  };
  const indexedDBList = [];
  if (includeIdb && typeof indexedDB !== 'undefined' && typeof indexedDB.databases === 'function') {
    try {
      const dbs = await indexedDB.databases();
      for (const info of dbs) {
        if (!info?.name) continue;
        try {
          const db = await new Promise((resolve, reject) => {
            const req = indexedDB.open(info.name);
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => reject(req.error);
          });
          const stores = [];
          const names = Array.from(db.objectStoreNames || []);
          if (names.length > 0) {
            const tx = db.transaction(names, 'readonly');
            for (const storeName of names) {
              const store = tx.objectStore(storeName);
              const records = await new Promise((resolve) => {
                const all = [];
                const cursorReq = store.openCursor();
                cursorReq.onsuccess = (ev) => {
                  const cursor = ev.target.result;
                  if (!cursor || all.length >= 2000) { resolve(all); return; }
                  try {
                    all.push({ key: cursor.key, value: JSON.parse(JSON.stringify(cursor.value)) });
                  } catch {}
                  cursor.continue();
                };
                cursorReq.onerror = () => resolve(all);
              });
              stores.push({
                name: storeName,
                keyPath: store.keyPath,
                autoIncrement: Boolean(store.autoIncrement),
                records
              });
            }
          }
          indexedDBList.push({ name: info.name, version: db.version, stores });
          db.close();
        } catch {}
      }
    } catch {}
  }
  return {
    origin: location.origin,
    localStorage: readKv(localStorage),
    sessionStorage: readKv(sessionStorage),
    indexedDB: indexedDBList
  };
})"#;

/// 导出 Playwright/Patchright 兼容的完整 StorageState（Cookies + localStorage/sessionStorage/indexedDB）。
pub async fn export_storage_state(
    cdp_port: u16,
    include_indexed_db: bool,
) -> Result<Value, String> {
    let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut browser = CdpClient::connect(&browser_ws).await?;
    let raw_cookies = match browser.call("Storage.getCookies", json!({})).await {
        Ok(res) => res
            .get("cookies")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(_) => {
            if let Ok(page_ws) = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await {
                let mut page = CdpClient::connect(&page_ws).await?;
                let _ = page.call("Network.enable", json!({})).await;
                page.call("Network.getAllCookies", json!({}))
                    .await?
                    .get("cookies")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
    };
    let cookies: Vec<Value> = raw_cookies
        .iter()
        .filter_map(playwright_cookie_from_cdp)
        .collect();

    let pages = list_page_targets(cdp_port).await.unwrap_or_default();
    let mut seen_origins = std::collections::HashSet::new();
    let mut origins = Vec::new();
    let expr = format!(
        "({JS_EXPORT_ORIGIN_STORAGE})({})",
        if include_indexed_db { "true" } else { "false" }
    );
    for (page_url, ws_url) in pages {
        let Ok(parsed) = reqwest::Url::parse(&page_url) else {
            continue;
        };
        let origin = parsed.origin().ascii_serialization();
        if !seen_origins.insert(origin.clone()) {
            continue;
        }
        if let Ok(val) = eval_in_isolated_world(&ws_url, &expr, true).await {
            if val.is_object() {
                origins.push(val);
            }
        }
    }

    Ok(json!({
        "cookies": cookies,
        "origins": origins
    }))
}

const JS_IMPORT_ORIGIN_STORAGE: &str = r#"(async (payload) => {
  try {
    if (Array.isArray(payload.localStorage)) {
      for (const item of payload.localStorage) {
        if (item && typeof item.name === 'string') {
          localStorage.setItem(item.name, String(item.value ?? ''));
        }
      }
    }
    if (Array.isArray(payload.sessionStorage)) {
      for (const item of payload.sessionStorage) {
        if (item && typeof item.name === 'string') {
          sessionStorage.setItem(item.name, String(item.value ?? ''));
        }
      }
    }
    if (Array.isArray(payload.indexedDB) && typeof indexedDB !== 'undefined') {
      for (const dbSpec of payload.indexedDB) {
        if (!dbSpec?.name || !Array.isArray(dbSpec.stores)) continue;
        try {
          const version = Math.max(1, Number(dbSpec.version) || 1);
          const db = await new Promise((resolve, reject) => {
            const req = indexedDB.open(dbSpec.name, version);
            req.onupgradeneeded = () => {
              const d = req.result;
              for (const s of dbSpec.stores) {
                if (s?.name && !d.objectStoreNames.contains(s.name)) {
                  const opts = {};
                  if (s.keyPath !== undefined && s.keyPath !== null) opts.keyPath = s.keyPath;
                  if (s.autoIncrement) opts.autoIncrement = true;
                  d.createObjectStore(s.name, opts);
                }
              }
            };
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => reject(req.error);
          });
          const names = dbSpec.stores.map(s => s?.name).filter(n => n && db.objectStoreNames.contains(n));
          if (names.length > 0) {
            await new Promise((resolve, reject) => {
              const tx = db.transaction(names, 'readwrite');
              tx.oncomplete = () => resolve();
              tx.onerror = () => reject(tx.error || new Error('IndexedDB transaction error'));
              tx.onabort = () => reject(tx.error || new Error('IndexedDB transaction aborted'));
              for (const s of dbSpec.stores) {
                if (!s?.name || !db.objectStoreNames.contains(s.name) || !Array.isArray(s.records)) continue;
                const store = tx.objectStore(s.name);
                for (const rec of s.records) {
                  if (!rec) continue;
                  try {
                    if (store.keyPath !== null && store.keyPath !== undefined) {
                      store.put(rec.value);
                    } else {
                      store.put(rec.value, rec.key);
                    }
                  } catch {}
                }
              }
            });
          }
          db.close();
        } catch (err) {
          return { error: String(err) };
        }
      }
    }
    return true;
  } catch (err) {
    return { error: String(err) };
  }
})"#;

/// 导入 Playwright/Patchright 兼容的 StorageState（Cookies + origins）。
pub async fn import_storage_state(
    cdp_port: u16,
    state: &Value,
    navigate_origin: bool,
) -> Result<Value, String> {
    let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut cookies_injected = 0usize;
    if let Some(cookies_val) = state.get("cookies").and_then(Value::as_array) {
        if !cookies_val.is_empty() {
            let raw = serde_json::to_string(cookies_val)
                .map_err(|e| format!("序列化 StorageState cookies 失败: {e}"))?;
            let specs = parse_cookies_input(&raw, "")?;
            cookies_injected = inject_browser_then_page(&browser_ws, cdp_port, &specs).await?;
        }
    }

    let mut origins_restored = 0usize;
    if let Some(origins_arr) = state.get("origins").and_then(Value::as_array) {
        for origin_entry in origins_arr {
            let Some(origin) = origin_entry.get("origin").and_then(Value::as_str) else {
                continue;
            };
            if !is_http_url(origin) {
                continue;
            }
            let pages = list_page_targets(cdp_port).await.unwrap_or_default();
            let matching_ws = pages.into_iter().find_map(|(url, ws)| {
                reqwest::Url::parse(&url)
                    .ok()
                    .filter(|u| u.origin().ascii_serialization() == origin)
                    .map(|_| ws)
            });

            let target_ws = if let Some(ws) = matching_ws {
                Some(ws)
            } else if navigate_origin {
                let ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
                let mut page = CdpClient::connect(&ws).await?;
                let _ = page.call("Page.enable", json!({})).await;
                page.call("Page.navigate", json!({ "url": origin })).await?;
                let deadline = Instant::now() + Duration::from_secs(8);
                while Instant::now() < deadline {
                    if let Ok(ready) = eval_in_isolated_world_client(
                        &mut page,
                        "document.readyState === 'interactive' || document.readyState === 'complete'",
                        false,
                    )
                    .await
                    {
                        if ready.as_bool() == Some(true) {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                Some(ws)
            } else {
                None
            };

            if let Some(ws) = target_ws {
                let payload_json = serde_json::to_string(origin_entry)
                    .map_err(|e| format!("序列化 origin 存储状态失败: {e}"))?;
                let expr = format!("({JS_IMPORT_ORIGIN_STORAGE})({payload_json})");
                let res = eval_in_isolated_world(&ws, &expr, true).await?;
                if let Some(err_msg) = res.get("error").and_then(Value::as_str) {
                    return Err(format!("写入站点存储状态失败 ({origin})：{err_msg}"));
                }
                origins_restored += 1;
            }
        }
    }

    Ok(json!({
        "cookiesInjected": cookies_injected,
        "originsRestored": origins_restored
    }))
}

fn box_from_content_quad(quad: &[Value]) -> Option<Value> {
    if quad.len() < 8 {
        return None;
    }
    let xs = [
        quad[0].as_f64()?,
        quad[2].as_f64()?,
        quad[4].as_f64()?,
        quad[6].as_f64()?,
    ];
    let ys = [
        quad[1].as_f64()?,
        quad[3].as_f64()?,
        quad[5].as_f64()?,
        quad[7].as_f64()?,
    ];
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let width = (max_x - min_x).max(0.0);
    let height = (max_y - min_y).max(0.0);
    if width <= 0.5 || height <= 0.5 {
        return None;
    }
    Some(json!({
        "x": min_x.round(),
        "y": min_y.round(),
        "width": width.round(),
        "height": height.round()
    }))
}

fn is_interactive_ax_node(node: &Value) -> bool {
    if node.get("ignored").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    if node.get("backendDOMNodeId").and_then(Value::as_i64).is_none() {
        return false;
    }
    let role = node
        .pointer("/role/value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        role.as_str(),
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "combobox"
            | "checkbox"
            | "radio"
            | "switch"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "option"
            | "slider"
            | "spinbutton"
            | "textarea"
            | "listbox"
    ) {
        return true;
    }
    node.get("properties")
        .and_then(Value::as_array)
        .is_some_and(|props| {
            props.iter().any(|p| {
                p.get("name").and_then(Value::as_str) == Some("focusable")
                    && p.pointer("/value/value").and_then(Value::as_bool) == Some(true)
            })
        })
}

/// 通过 Accessibility.getFullAXTree + DOM.getBoxModel 采集页面语义快照（不触发 Runtime.enable）。
pub async fn capture_ax_snapshot(cdp_port: u16, max_nodes: usize) -> Result<Value, String> {
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = client.call("Accessibility.enable", json!({})).await;
    let _ = client.call("DOM.enable", json!({})).await;

    let page_meta = eval_in_isolated_world_client(
        &mut client,
        "(() => ({ url: location.href, title: document.title || '', textSample: (document.body ? (document.body.innerText || '') : '').slice(0, 4000) }))()",
        false,
    )
    .await
    .unwrap_or_else(|_| json!({ "url": "", "title": "", "textSample": "" }));

    let ax_tree = client.call("Accessibility.getFullAXTree", json!({})).await?;
    let limit = max_nodes.clamp(1, 300);
    let mut interactive_nodes = Vec::new();
    if let Some(nodes) = ax_tree.get("nodes").and_then(Value::as_array) {
        for node in nodes {
            if interactive_nodes.len() >= limit {
                break;
            }
            if !is_interactive_ax_node(node) {
                continue;
            }
            let Some(backend_node_id) = node.get("backendDOMNodeId").and_then(Value::as_i64) else {
                continue;
            };
            let bounds = client
                .call("DOM.getBoxModel", json!({ "backendNodeId": backend_node_id }))
                .await
                .ok()
                .and_then(|res| {
                    res.pointer("/model/content")
                        .and_then(Value::as_array)
                        .and_then(|q| box_from_content_quad(q))
                });
            let role = node
                .pointer("/role/value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = node
                .pointer("/name/value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let value = node
                .pointer("/value/value")
                .cloned()
                .unwrap_or(Value::Null);
            interactive_nodes.push(json!({
                "backendNodeId": backend_node_id,
                "role": role,
                "name": name,
                "value": value,
                "bounds": bounds,
            }));
        }
    }

    Ok(json!({
        "url": page_meta.get("url").and_then(Value::as_str).unwrap_or_default(),
        "title": page_meta.get("title").and_then(Value::as_str).unwrap_or_default(),
        "interactiveNodes": interactive_nodes,
        "textSample": page_meta.get("textSample").and_then(Value::as_str).unwrap_or_default(),
    }))
}

pub async fn capture_screenshot(
    cdp_port: u16,
    format: &str,
    quality: u8,
) -> Result<String, String> {
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let fmt = if format.eq_ignore_ascii_case("jpeg") || format.eq_ignore_ascii_case("jpg") {
        "jpeg"
    } else {
        "png"
    };
    let params = if fmt == "jpeg" {
        json!({ "format": "jpeg", "quality": quality.clamp(10, 100) })
    } else {
        json!({ "format": "png" })
    };
    let result = client.call("Page.captureScreenshot", params).await?;
    result
        .get("data")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "截图未返回 base64 数据".to_string())
}

async fn session_cdp_context(
    manager: &SessionManager,
    profile_id: &str,
) -> Result<(u16, bool, Option<(f64, f64)>, (f64, f64)), String> {
    let mut sessions = manager.sessions.lock().await;
    let session = sessions
        .get_mut(profile_id)
        .ok_or_else(|| "当前环境未在运行".to_string())?;
    if !session.mode.eq_ignore_ascii_case("agent") {
        return Err("当前环境未以自动化 CDP 模式运行".to_string());
    }
    if !matches!(session.child.try_wait(), Ok(None)) {
        return Err("当前环境进程已退出".to_string());
    }
    if session.needs_human {
        return Err("NEEDS_HUMAN_TAKEOVER: 当前环境正等待人工接管处理".to_string());
    }
    let port = session
        .cdp_port
        .ok_or_else(|| "当前会话未分配 CDP 端口".to_string())?;
    Ok((
        port,
        session.spoof_focus,
        session.resolved_geo,
        session.cursor_pos,
    ))
}

async fn update_session_cursor(manager: &SessionManager, profile_id: &str, pos: (f64, f64)) {
    let mut sessions = manager.sessions.lock().await;
    if let Some(session) = sessions.get_mut(profile_id) {
        session.cursor_pos = pos;
    }
}

pub async fn navigate_stealth(
    manager: &SessionManager,
    profile_id: &str,
    url: &str,
    timeout_ms: u64,
) -> Result<Value, String> {
    if !is_http_url(url) {
        return Err("导航地址必须以 http:// 或 https:// 开头".to_string());
    }
    let (cdp_port, spoof_focus, resolved_geo, _) = session_cdp_context(manager, profile_id).await?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = apply_emulation_overrides_on_client(&mut client, spoof_focus, resolved_geo).await;
    let _ = client.call("Page.enable", json!({})).await;
    client
        .call("Page.navigate", json!({ "url": url.trim() }))
        .await?;

    let wait_budget = Duration::from_millis(timeout_ms.clamp(1_000, 60_000));
    let deadline = Instant::now() + wait_budget;
    let mut meta = json!({ "url": url.trim(), "title": "", "readyState": "loading", "textSample": "" });
    while Instant::now() < deadline {
        if let Ok(state) = eval_in_isolated_world_client(
            &mut client,
            "(() => ({ url: location.href, title: document.title || '', readyState: document.readyState || 'loading', textSample: (document.body ? (document.body.innerText || '') : '').slice(0, 4000) }))()",
            false,
        )
        .await
        {
            meta = state;
            let rs = meta
                .get("readyState")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if rs == "complete" || rs == "interactive" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    Ok(meta)
}

async fn resolve_target_rect(
    client: &mut CdpClient,
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<(f64, f64, f64, f64), String> {
    if let Some(node_id) = backend_node_id {
        let _ = client.call("DOM.enable", json!({})).await;
        let _ = client
            .call(
                "DOM.scrollIntoViewIfNeeded",
                json!({ "backendNodeId": node_id }),
            )
            .await;
        let box_res = client
            .call("DOM.getBoxModel", json!({ "backendNodeId": node_id }))
            .await?;
        let quad = box_res
            .pointer("/model/content")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("节点 {node_id} 不可见或无布局盒模型"))?;
        let rect = box_from_content_quad(quad)
            .ok_or_else(|| format!("节点 {node_id} 宽高为 0，无法点击"))?;
        return Ok((
            rect["x"].as_f64().unwrap_or(0.0),
            rect["y"].as_f64().unwrap_or(0.0),
            rect["width"].as_f64().unwrap_or(1.0),
            rect["height"].as_f64().unwrap_or(1.0),
        ));
    }

    let sel = selector
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "必须提供 backendNodeId 或 selector".to_string())?;
    let sel_json = serde_json::to_string(sel).map_err(|e| e.to_string())?;
    let expr = format!(
        r#"(() => {{
          const el = document.querySelector({sel_json});
          if (!el) return {{ error: '未找到匹配元素' }};
          el.scrollIntoView({{ block: 'center', inline: 'center', behavior: 'instant' }});
          const r = el.getBoundingClientRect();
          if (!r || r.width <= 0 || r.height <= 0) return {{ error: '元素尺寸为 0 或不可见' }};
          return {{ x: r.left, y: r.top, width: r.width, height: r.height }};
        }})()"#
    );
    let rect = eval_in_isolated_world_client(client, &expr, false).await?;
    if let Some(err) = rect.get("error").and_then(Value::as_str) {
        return Err(err.to_string());
    }
    Ok((
        rect["x"].as_f64().ok_or("元素缺少 x 坐标")?,
        rect["y"].as_f64().ok_or("元素缺少 y 坐标")?,
        rect["width"].as_f64().ok_or("元素缺少 width")?,
        rect["height"].as_f64().ok_or("元素缺少 height")?,
    ))
}

pub async fn human_click_in_session(
    manager: &SessionManager,
    profile_id: &str,
    backend_node_id: Option<i64>,
    selector: Option<&str>,
    button: &str,
    click_count: i64,
) -> Result<Value, String> {
    let (cdp_port, spoof_focus, resolved_geo, cursor_pos) =
        session_cdp_context(manager, profile_id).await?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = apply_emulation_overrides_on_client(&mut client, spoof_focus, resolved_geo).await;

    let (rx, ry, rw, rh) = resolve_target_rect(&mut client, backend_node_id, selector).await?;
    let (tx, ty) = humanizer::gaussian_point_in_rect(rx, ry, rw, rh);
    let path = humanizer::wind_mouse_path(cursor_pos, (tx as f64, ty as f64));

    for step in &path {
        if step.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(step.delay_ms)).await;
        }
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseMoved",
                    "x": step.x,
                    "y": step.y,
                    "pointerType": "mouse"
                }),
            )
            .await?;
    }

    let btn = match button.trim().to_ascii_lowercase().as_str() {
        "right" => "right",
        "middle" => "middle",
        _ => "left",
    };
    let buttons_mask = match btn {
        "right" => 2,
        "middle" => 4,
        _ => 1,
    };
    let clicks = click_count.clamp(1, 3);

    let mut rng = humanizer::SplitMix64::from_os();
    let pre_delay_ms = 28 + (rng.next_u64() % 45);
    tokio::time::sleep(Duration::from_millis(pre_delay_ms)).await;
    for click_idx in 1..=clicks {
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mousePressed",
                    "x": tx,
                    "y": ty,
                    "button": btn,
                    "buttons": buttons_mask,
                    "clickCount": click_idx
                }),
            )
            .await?;
        let hold_ms = 42 + (rng.next_u64() % 55);
        tokio::time::sleep(Duration::from_millis(hold_ms)).await;
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseReleased",
                    "x": tx,
                    "y": ty,
                    "button": btn,
                    "buttons": 0,
                    "clickCount": click_idx
                }),
            )
            .await?;
        if click_idx < clicks {
            let between_ms = 48 + (rng.next_u64() % 47);
            tokio::time::sleep(Duration::from_millis(between_ms)).await;
        }
    }

    update_session_cursor(manager, profile_id, (tx as f64, ty as f64)).await;
    Ok(json!({
        "x": tx,
        "y": ty,
        "steps": path.len(),
        "button": btn,
        "clickCount": clicks
    }))
}

fn us_key_descriptor(ch: char) -> Option<(&'static str, i64, bool)> {
    Some(match ch {
        'a'..='z' => {
            let codes = [
                "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ",
                "KeyK", "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT",
                "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ",
            ];
            let idx = (ch as u8 - b'a') as usize;
            (codes[idx], 65 + idx as i64, false)
        }
        'A'..='Z' => {
            let codes = [
                "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ",
                "KeyK", "KeyL", "KeyM", "KeyN", "KeyO", "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT",
                "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ",
            ];
            let idx = (ch as u8 - b'A') as usize;
            (codes[idx], 65 + idx as i64, true)
        }
        '0'..='9' => {
            let codes = [
                "Digit0", "Digit1", "Digit2", "Digit3", "Digit4", "Digit5", "Digit6", "Digit7",
                "Digit8", "Digit9",
            ];
            let idx = (ch as u8 - b'0') as usize;
            (codes[idx], 48 + idx as i64, false)
        }
        ' ' => ("Space", 32, false),
        '-' => ("Minus", 189, false),
        '_' => ("Minus", 189, true),
        '=' => ("Equal", 187, false),
        '+' => ("Equal", 187, true),
        '[' => ("BracketLeft", 219, false),
        '{' => ("BracketLeft", 219, true),
        ']' => ("BracketRight", 221, false),
        '}' => ("BracketRight", 221, true),
        '\\' => ("Backslash", 220, false),
        '|' => ("Backslash", 220, true),
        ';' => ("Semicolon", 186, false),
        ':' => ("Semicolon", 186, true),
        '\'' => ("Quote", 222, false),
        '"' => ("Quote", 222, true),
        ',' => ("Comma", 188, false),
        '<' => ("Comma", 188, true),
        '.' => ("Period", 190, false),
        '>' => ("Period", 190, true),
        '/' => ("Slash", 191, false),
        '?' => ("Slash", 191, true),
        '`' => ("Backquote", 192, false),
        '~' => ("Backquote", 192, true),
        '!' => ("Digit1", 49, true),
        '@' => ("Digit2", 50, true),
        '#' => ("Digit3", 51, true),
        '$' => ("Digit4", 52, true),
        '%' => ("Digit5", 53, true),
        '^' => ("Digit6", 54, true),
        '&' => ("Digit7", 55, true),
        '*' => ("Digit8", 56, true),
        '(' => ("Digit9", 57, true),
        ')' => ("Digit0", 48, true),
        _ => return None,
    })
}

pub async fn human_type_in_session(
    manager: &SessionManager,
    profile_id: &str,
    text: &str,
    backend_node_id: Option<i64>,
    selector: Option<&str>,
    clear_first: bool,
) -> Result<Value, String> {
    if backend_node_id.is_some() || selector.is_some() {
        human_click_in_session(manager, profile_id, backend_node_id, selector, "left", 1).await?;
    }
    let (cdp_port, spoof_focus, resolved_geo, _) = session_cdp_context(manager, profile_id).await?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = apply_emulation_overrides_on_client(&mut client, spoof_focus, resolved_geo).await;

    if clear_first {
        // Native Ctrl+A + Backspace avoids main-world / isolated JS `select()` fingerprints.
        let _ = client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyDown",
                    "key": "Control",
                    "code": "ControlLeft",
                    "windowsVirtualKeyCode": 17,
                    "nativeVirtualKeyCode": 17,
                    "modifiers": 2
                }),
            )
            .await;
        let _ = client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyDown",
                    "key": "a",
                    "code": "KeyA",
                    "windowsVirtualKeyCode": 65,
                    "nativeVirtualKeyCode": 65,
                    "modifiers": 2
                }),
            )
            .await;
        let _ = client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "a",
                    "code": "KeyA",
                    "windowsVirtualKeyCode": 65,
                    "nativeVirtualKeyCode": 65,
                    "modifiers": 2
                }),
            )
            .await;
        let _ = client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "Control",
                    "code": "ControlLeft",
                    "windowsVirtualKeyCode": 17,
                    "nativeVirtualKeyCode": 17,
                    "modifiers": 0
                }),
            )
            .await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyDown",
                    "key": "Backspace",
                    "code": "Backspace",
                    "windowsVirtualKeyCode": 8,
                    "nativeVirtualKeyCode": 8
                }),
            )
            .await?;
        client
            .call(
                "Input.dispatchKeyEvent",
                json!({
                    "type": "keyUp",
                    "key": "Backspace",
                    "code": "Backspace",
                    "windowsVirtualKeyCode": 8,
                    "nativeVirtualKeyCode": 8
                }),
            )
            .await?;
    }

    let schedule = humanizer::lognormal_typing_schedule(text);
    for step in &schedule {
        let ch_str = step.ch.to_string();
        if step.ch == '\n' {
            client
                .call(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "keyDown",
                        "key": "Enter",
                        "code": "Enter",
                        "windowsVirtualKeyCode": 13,
                        "nativeVirtualKeyCode": 13,
                        "text": "\r",
                        "unmodifiedText": "\r"
                    }),
                )
                .await?;
            tokio::time::sleep(Duration::from_millis(step.hold_ms)).await;
            client
                .call(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "keyUp",
                        "key": "Enter",
                        "code": "Enter",
                        "windowsVirtualKeyCode": 13,
                        "nativeVirtualKeyCode": 13
                    }),
                )
                .await?;
        } else if let Some((code, vk, shifted)) = us_key_descriptor(step.ch) {
            let modifiers = if shifted { 8 } else { 0 };
            if shifted {
                let _ = client
                    .call(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyDown",
                            "key": "Shift",
                            "code": "ShiftLeft",
                            "windowsVirtualKeyCode": 16,
                            "nativeVirtualKeyCode": 16,
                            "modifiers": 8
                        }),
                    )
                    .await;
            }
            client
                .call(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "keyDown",
                        "key": ch_str,
                        "code": code,
                        "windowsVirtualKeyCode": vk,
                        "nativeVirtualKeyCode": vk,
                        "modifiers": modifiers,
                        "text": ch_str
                    }),
                )
                .await?;
            tokio::time::sleep(Duration::from_millis(step.hold_ms)).await;
            client
                .call(
                    "Input.dispatchKeyEvent",
                    json!({
                        "type": "keyUp",
                        "key": ch_str,
                        "code": code,
                        "windowsVirtualKeyCode": vk,
                        "nativeVirtualKeyCode": vk,
                        "modifiers": modifiers
                    }),
                )
                .await?;
            if shifted {
                let _ = client
                    .call(
                        "Input.dispatchKeyEvent",
                        json!({
                            "type": "keyUp",
                            "key": "Shift",
                            "code": "ShiftLeft",
                            "windowsVirtualKeyCode": 16,
                            "nativeVirtualKeyCode": 16,
                            "modifiers": 0
                        }),
                    )
                    .await;
            }
        } else {
            // Non-ASCII / CJK / Emoji characters match OS IME text commit semantics.
            client
                .call("Input.insertText", json!({ "text": ch_str }))
                .await?;
        }
        tokio::time::sleep(Duration::from_millis(step.after_ms)).await;
    }

    Ok(json!({ "typed": schedule.len() }))
}

pub async fn human_scroll_in_session(
    manager: &SessionManager,
    profile_id: &str,
    delta_y: f64,
    delta_x: f64,
) -> Result<Value, String> {
    let (cdp_port, spoof_focus, resolved_geo, cursor_pos) =
        session_cdp_context(manager, profile_id).await?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = apply_emulation_overrides_on_client(&mut client, spoof_focus, resolved_geo).await;

    let steps = humanizer::inertial_scroll_steps(delta_y, delta_x);
    let cx = cursor_pos.0.round() as i32;
    let cy = cursor_pos.1.round() as i32;
    for step in &steps {
        client
            .call(
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": cx,
                    "y": cy,
                    "deltaX": step.dx,
                    "deltaY": step.dy
                }),
            )
            .await?;
        tokio::time::sleep(Duration::from_millis(step.delay_ms)).await;
    }

    Ok(json!({
        "deltaX": delta_x,
        "deltaY": delta_y,
        "steps": steps.len()
    }))
}

fn validate_upload_files(files: &[String]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("files 不能为空，请至少提供一个本地文件路径".to_string());
    }
    let mut resolved = Vec::with_capacity(files.len());
    for raw in files {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("文件路径不能为空字符串".to_string());
        }
        let path = Path::new(trimmed);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("获取当前工作目录失败：{e}"))?
                .join(path)
        };
        let meta = std::fs::metadata(&abs)
            .map_err(|e| format!("待上传文件不存在或无法访问（{}）：{e}", abs.display()))?;
        if !meta.is_file() {
            return Err(format!("待上传路径不是常规文件：{}", abs.display()));
        }
        resolved.push(abs.to_string_lossy().into_owned());
    }
    Ok(resolved)
}

/// 无 `Runtime.enable` 通过 `DOM.getDocument` / `DOM.querySelector` + `DOM.setFileInputFiles` 注入本地文件。
pub async fn upload_files_to_input(
    cdp_port: u16,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let resolved_files = validate_upload_files(files)?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = client.call("DOM.enable", json!({})).await;

    if let Some(bn_id) = backend_node_id {
        client
            .call(
                "DOM.setFileInputFiles",
                json!({
                    "files": resolved_files,
                    "backendNodeId": bn_id
                }),
            )
            .await?;
    } else {
        let css = selector
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("input[type=\"file\"]");
        let doc = client
            .call("DOM.getDocument", json!({ "depth": 1 }))
            .await?;
        let root_node_id = doc
            .pointer("/root/nodeId")
            .and_then(Value::as_i64)
            .ok_or_else(|| "无法获取页面 DOM 根节点".to_string())?;
        let query_res = client
            .call(
                "DOM.querySelector",
                json!({
                    "nodeId": root_node_id,
                    "selector": css
                }),
            )
            .await?;
        let node_id = query_res
            .get("nodeId")
            .and_then(Value::as_i64)
            .filter(|&id| id > 0)
            .ok_or_else(|| format!("未找到匹配的文件输入框：{css}"))?;
        client
            .call(
                "DOM.setFileInputFiles",
                json!({
                    "files": resolved_files,
                    "nodeId": node_id
                }),
            )
            .await?;
    }

    Ok(json!({
        "uploaded": resolved_files.len(),
        "files": resolved_files
    }))
}

fn allowed_upload_roots(data_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    for folder in ["hub_media_cache", "agent_uploads"] {
        let dir = data_dir.join(folder);
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(canon) = std::fs::canonicalize(&dir) {
            roots.push(canon);
        }
    }
    roots
}

pub(crate) fn validate_upload_files_sandboxed(
    data_dir: &Path,
    files: &[String],
) -> Result<Vec<String>, String> {
    if std::env::var("XIYA_ALLOW_UNRESTRICTED_AGENT_UPLOAD").as_deref() == Ok("1") {
        return validate_upload_files(files);
    }
    let resolved = validate_upload_files(files)?;
    let roots = allowed_upload_roots(data_dir);
    let mut safe_paths = Vec::with_capacity(resolved.len());
    for raw in resolved {
        let canon = std::fs::canonicalize(&raw)
            .map_err(|e| format!("无法规范化上传文件路径（{raw}）：{e}"))?;
        if !roots.iter().any(|root| canon.starts_with(root)) {
            return Err(format!(
                "安全沙箱已拦截越界上传文件：{raw}。请仅上传位于 {} 或 {} 目录内的素材文件",
                data_dir.join("hub_media_cache").display(),
                data_dir.join("agent_uploads").display()
            ));
        }
        safe_paths.push(canon.to_string_lossy().into_owned());
    }
    Ok(safe_paths)
}

pub async fn upload_files_in_session(
    manager: &SessionManager,
    profile_id: &str,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let _ = validate_upload_files(files)?;
    let (cdp_port, spoof_focus, resolved_geo, _) =
        session_cdp_context(manager, profile_id).await?;
    let _ = (spoof_focus, resolved_geo);
    upload_files_to_input(cdp_port, files, backend_node_id, selector).await
}

pub async fn upload_files_in_session_sandboxed(
    data_dir: &Path,
    manager: &SessionManager,
    profile_id: &str,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let safe_files = validate_upload_files_sandboxed(data_dir, files)?;
    let (cdp_port, _, _, _) = session_cdp_context(manager, profile_id).await?;
    upload_files_to_input(cdp_port, &safe_files, backend_node_id, selector).await
}

async fn close_search_settings_tab(browser: &mut CdpClient, target_id: &str) -> Result<(), String> {
    tokio::time::timeout(SEARCH_SETTINGS_CLOSE_TIMEOUT, async {
        let close = browser
            .call("Target.closeTarget", json!({ "targetId": target_id }))
            .await;
        loop {
            let listing = browser.call("Target.getTargets", json!({})).await?;
            let targets = listing["targetInfos"]
                .as_array()
                .ok_or("浏览器未返回标签列表")?;
            if !targets
                .iter()
                .any(|target| target["targetId"].as_str() == Some(target_id))
            {
                return Ok(());
            }
            if let Err(error) = &close {
                return Err(error.clone());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "关闭搜索设置页超时".to_string())?
    .map_err(|error| format!("关闭搜索设置页失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_edit_this_cookie_json_array() {
        let raw = r#"[
            {
                "domain": ".example.com",
                "expirationDate": 1893456000.5,
                "hostOnly": false,
                "httpOnly": true,
                "name": "session",
                "path": "/",
                "sameSite": "no_restriction",
                "secure": true,
                "value": "abc123"
            },
            {
                "name": "csrf",
                "value": "xyz",
                "url": "https://www.example.com/login",
                "sameSite": "lax",
                "secure": false,
                "httpOnly": false,
                "session": true
            }
        ]"#;
        let cookies = parse_cookies_input(raw, "").expect("JSON Cookie 应解析成功");
        assert_eq!(cookies.len(), 2);
        let first = &cookies[0];
        assert_eq!(first.name, "session");
        assert_eq!(first.domain.as_deref(), Some(".example.com"));
        assert_eq!(first.path.as_deref(), Some("/"));
        assert_eq!(first.url, None);
        assert_eq!(first.http_only, Some(true));
        assert_eq!(
            first.same_site.as_deref(),
            Some("None"),
            "no_restriction 等价于 SameSite=None"
        );
        assert_eq!(first.secure, Some(true));
        assert_eq!(first.expires, Some(1893456000.5));
        let second = &cookies[1];
        assert_eq!(second.url.as_deref(), Some("https://www.example.com/login"));
        assert_eq!(second.domain, None);
        assert_eq!(second.same_site.as_deref(), Some("Lax"));
        assert_eq!(second.expires, None, "session Cookie 不写过期时间");
    }

    #[test]
    fn parses_header_cookie_string_with_default_url() {
        let cookies = parse_cookies_input(
            "SID=1a2b3c; HSID=zzz; $Path=/; theme=dark",
            "https://www.example.com/home",
        )
        .expect("Header Cookie 应解析成功");
        assert_eq!(cookies.len(), 3, "$Path 不应作为 Cookie 注入");
        assert_eq!(cookies[0].name, "SID");
        assert_eq!(cookies[0].value, "1a2b3c");
        assert_eq!(cookies[0].url.as_deref(), Some("https://www.example.com/home"));
        assert_eq!(cookies[0].secure, Some(true));
        assert_eq!(cookies[2].name, "theme");
        assert_eq!(cookies[2].value, "dark");
    }

    #[test]
    fn header_cookie_without_url_is_rejected() {
        let error = parse_cookies_input("a=1; b=2", "   ").expect_err("缺少目标 URL 应报错");
        assert!(error.contains("缺少可用的目标 URL"), "{error}");
        let error = parse_cookies_input("a=1", "example.com/login").expect_err("非 http URL 应报错");
        assert!(error.contains("https://"), "{error}");
    }

    #[test]
    fn cookie_without_domain_or_url_is_rejected() {
        let error = parse_cookies_input(r#"[{"name":"sid","value":"1"}]"#, "")
            .expect_err("缺少 domain/url 应报错");
        assert!(error.contains("domain 或 url"), "{error}");
    }

    #[test]
    fn normalizes_same_site_and_expiry_variants() {
        assert_eq!(normalize_same_site(Some("Strict")), Some("Strict"));
        assert_eq!(normalize_same_site(Some("LAX")), Some("Lax"));
        assert_eq!(normalize_same_site(Some("no_restriction")), Some("None"));
        assert_eq!(normalize_same_site(Some("unspecified")), None);
        assert_eq!(normalize_same_site(Some("garbage")), None);

        let cookies = parse_cookies_input(
            r#"[{"name":"a","value":"1","domain":"example.com","sameSite":"none","secure":false,"expires":-1},
                {"name":"b","value":"2","domain":"example.com","expires":1893456000000}]"#,
            "",
        )
        .expect("Cookie 应解析成功");
        assert_eq!(cookies[0].same_site.as_deref(), Some("None"));
        assert_eq!(cookies[0].secure, Some(true), "SameSite=None 必须强制 Secure");
        assert_eq!(cookies[0].expires, None);
        assert_eq!(cookies[1].expires, Some(1893456000.0), "毫秒时间戳应归一化为秒");
    }

    #[test]
    fn rejects_invalid_cookie_json_and_empty_input() {
        assert!(parse_cookies_input("", "").is_err());
        let error = parse_cookies_input("[{\"name\":]", "").expect_err("非法 JSON 应报错");
        assert!(error.contains("Cookie JSON 解析失败"), "{error}");
        let error = parse_cookies_input("[{\"value\":\"1\",\"domain\":\"example.com\"}]", "")
            .expect_err("缺少 name 应报错");
        assert!(error.contains("缺少 name"), "{error}");
        assert!(parse_cookies_input(r#"[{"name":"a","value":"1"}]"#, "not-a-url").is_err());
    }

    #[test]
    fn counts_exported_cookie_json() {
        assert_eq!(count_exported_cookies(r#"[{"name":"a"},{"name":"b"}]"#), 2);
        assert_eq!(count_exported_cookies("not json"), 0);
        assert_eq!(count_exported_cookies(r#"{"cookies":[]}"#), 0);
    }

    #[test]
    fn json_cookie_falls_back_to_default_url() {
        // 单条 JSON Cookie 缺 domain/url 时，用合法 http(s) 的 default_url 兜底。
        let cookies = parse_cookies_input(
            r#"[{"name":"sid","value":"1"}]"#,
            "https://www.example.com/app",
        )
        .expect("default_url 兜底应解析成功");
        assert_eq!(cookies.len(), 1);
        assert_eq!(
            cookies[0].url.as_deref(),
            Some("https://www.example.com/app")
        );
        assert_eq!(cookies[0].domain, None);

        // default_url 非法时仍必须报缺 domain/url。
        let error = parse_cookies_input(r#"[{"name":"sid","value":"1"}]"#, "example.com/app")
            .expect_err("非法 default_url 不应兜底");
        assert!(error.contains("domain 或 url"), "{error}");
    }

    #[test]
    fn picks_page_target_from_json_list() {
        let body = json!([
            {"type": "browser", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/browser/abc"},
            {"type": "page", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/1"},
            {"type": "page", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/2"}
        ]);
        assert_eq!(
            page_ws_from_list(&body).as_deref(),
            Some("ws://127.0.0.1:9333/devtools/page/1"),
            "应选中首个 type=page 的地址"
        );

        let no_ws = json!([{"type": "page", "url": "about:blank"}]);
        assert_eq!(page_ws_from_list(&no_ws), None);

        // 后台的 chrome:// 设置页必须跳过，避免脚本/远控附着到内部页。
        let with_settings = json!([
            {"type": "page", "url": "chrome://settings/searchEngines", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/9"},
            {"type": "page", "url": "https://example.com/", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/1"}
        ]);
        assert_eq!(
            page_ws_from_list(&with_settings).as_deref(),
            Some("ws://127.0.0.1:9333/devtools/page/1"),
            "应跳过 chrome:// 内部页"
        );
        assert_eq!(
            page_ws_from_list(&json!({"type": "page", "webSocketDebuggerUrl": "ws://x/devtools/page/1"})),
            None,
            "对象形态不是 /json/list，应由 target_ws 处理"
        );
        assert_eq!(
            target_ws(&json!({"webSocketDebuggerUrl": "ws://127.0.0.1:1/devtools/page/9"})).as_deref(),
            Some("ws://127.0.0.1:1/devtools/page/9")
        );
        assert_eq!(target_ws(&json!({"webSocketDebuggerUrl": "http://bad"})), None);
    }

    /// 真实 Chromium 的 CDP 目标层级验证（默认忽略，需要外部启动带调试端口的浏览器）：
    ///
    /// ```text
    /// $env:XIYA_CDP_E2E_PORT = "9333"
    /// cargo test --lib e2e_real_chromium -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore = "需要真实 Chromium 的 --remote-debugging-port"]
    async fn e2e_real_chromium_cdp_layers() {
        let Ok(raw_port) = std::env::var("XIYA_CDP_E2E_PORT") else {
            eprintln!("未设置 XIYA_CDP_E2E_PORT，跳过真实 CDP 验证");
            return;
        };
        let port: u16 = raw_port.parse().expect("XIYA_CDP_E2E_PORT 必须是 u16");
        let timeout = Duration::from_secs(10);

        let browser_ws = wait_cdp_ready(port, timeout)
            .await
            .expect("等待浏览器级 CDP 就绪");
        println!("browser ws = {browser_ws}");
        assert!(
            browser_ws.contains("/devtools/browser/"),
            "浏览器级地址异常: {browser_ws}"
        );

        // 浏览器级目标不支持 Network.setCookies —— 正是需要页面级回退的原因。
        let mut browser = CdpClient::connect(&browser_ws)
            .await
            .expect("连接浏览器级 CDP");
        let network_on_browser = browser
            .call("Network.setCookies", json!({ "cookies": [] }))
            .await;
        println!("browser-level Network.setCookies => {network_on_browser:?}");
        assert!(
            network_on_browser.is_err(),
            "浏览器级 Network.setCookies 不应成功"
        );

        // 浏览器级 Storage.setCookies / Storage.getCookies。
        let cookies = vec![CookieSpec {
            name: "xiya_e2e".to_string(),
            value: "ok".to_string(),
            url: Some("https://example.com/".to_string()),
            ..Default::default()
        }];
        let injected = inject_cookies_ws(&browser_ws, &cookies)
            .await
            .expect("Storage.setCookies 应成功");
        assert_eq!(injected, 1);
        let exported = export_cookies_ws(&browser_ws)
            .await
            .expect("Storage.getCookies 应成功");
        println!("exported cookies = {exported}");
        assert!(
            exported.contains("xiya_e2e"),
            "导出结果应包含刚写入的 Cookie"
        );

        // 页面级目标：Page.enable / Page.navigate / Runtime.evaluate。
        let page_ws = wait_page_ws(port, timeout).await.expect("等待页面级 CDP");
        println!("page ws = {page_ws}");
        assert!(
            page_ws.contains("/devtools/page/"),
            "页面级地址异常: {page_ws}"
        );
        let mut page = CdpClient::connect(&page_ws)
            .await
            .expect("连接页面级 CDP");
        page.call("Page.enable", json!({}))
            .await
            .expect("Page.enable 应成功");
        page.call("Page.navigate", json!({ "url": "about:blank" }))
            .await
            .expect("Page.navigate 应成功");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let info = evaluate_json(
            &mut page,
            "(() => { document.title = 'xiya-e2e'; return JSON.stringify({ url: location.href, title: document.title }); })()",
        )
        .await
        .expect("Runtime.evaluate 应成功");
        println!("page info = {info}");
        let parsed: Value =
            serde_json::from_str(info.as_str().expect("evaluate 应返回字符串"))
                .expect("页面信息应为 JSON");
        assert_eq!(parsed.get("title").and_then(Value::as_str), Some("xiya-e2e"));

        // 页面级 Network.setCookies（回退路径）也应成功。
        let page_injected = inject_cookies_via_page(&page_ws, &cookies)
            .await
            .expect("页面级 Network.setCookies 应成功");
        assert_eq!(page_injected, 1);

        println!(
            "E2E OK：Storage.setCookies / Storage.getCookies / Page.navigate / Runtime.evaluate / Network.setCookies 全部成功"
        );
    }

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("xiya-{label}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn detects_explicit_search_engine_choices_without_touching_invalid_preferences() {
        let dir = unique_temp_dir("dse-test");
        let prefs = dir.join("Default").join("Preferences");
        assert!(!default_search_engine_is_configured(&dir).unwrap());
        std::fs::create_dir_all(prefs.parent().unwrap()).unwrap();

        for content in [
            r#"{}"#,
            r#"{"default_search_provider":{},"default_search_provider_data":{}}"#,
        ] {
            std::fs::write(&prefs, content).unwrap();
            assert!(!default_search_engine_is_configured(&dir).unwrap());
        }
        for content in [
            r#"{"default_search_provider":{"guid":"485bf7d3-0215-45af-87dc-538868000003"}}"#,
            r#"{"default_search_provider_data":{"template_url_data":{"short_name":"Bing"}}}"#,
            r#"{"default_search_provider_data":{"mirrored_template_url_data":{"short_name":"No Search"}}}"#,
        ] {
            std::fs::write(&prefs, content).unwrap();
            assert!(default_search_engine_is_configured(&dir).unwrap());
        }
        for content in ["not-json", "[]", r#"{"default_search_provider_data":null}"#] {
            std::fs::write(&prefs, content).unwrap();
            assert!(default_search_engine_is_configured(&dir).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opt-in test of the fixed settings workflow against a disposable Chromium.
    #[tokio::test]
    #[ignore = "requires XIYA_E2E_KERNEL pointing to the bundled Chromium"]
    async fn e2e_configure_default_search_engine() {
        let Some(raw_kernel) = std::env::var_os("XIYA_E2E_KERNEL") else {
            eprintln!("未设置 XIYA_E2E_KERNEL，跳过默认搜索引擎验证");
            return;
        };
        let dir = unique_temp_dir("dse-e2e");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut child = tokio::process::Command::new(raw_kernel)
            .args([
                "--headless=new",
                "--disable-background-networking",
                "--disable-gpu",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost",
                "--lang=en-US",
                "--no-proxy-server",
                "--no-first-run",
                "--no-default-browser-check",
                &format!("--remote-debugging-port={port}"),
                &format!("--user-data-dir={}", dir.display()),
                "about:blank",
            ])
            .kill_on_drop(true)
            .spawn()
            .expect("启动用于搜索设置测试的浏览器");

        let result: Result<(), String> = async {
            let ws = wait_cdp_ready(port, DEFAULT_CDP_TIMEOUT).await?;
            let mut browser = CdpClient::connect(&ws).await?;
            let initial_tabs = browser.call("Target.getTargets", json!({})).await?;
            let first_result = configure_default_search_engine(port, &ws).await;
            // 运行期间的持久化时序：生产逻辑要等到 Preferences 落盘才判定初始化完成。
            let flushed = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if default_search_engine_is_configured(&dir).unwrap_or(false) {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            })
            .await
            .unwrap_or(false);
            assert!(flushed, "运行中的浏览器应把默认搜索引擎写入 Preferences");
            let after_seed_tabs = browser.call("Target.getTargets", json!({})).await;
            let second_result = configure_default_search_engine(port, &ws).await;
            let final_tabs = browser.call("Target.getTargets", json!({})).await;
            let _ = tokio::time::timeout(
                SEARCH_SETTINGS_CLOSE_TIMEOUT,
                browser.call("Browser.close", json!({})),
            )
            .await;
            assert_eq!(first_result?, SearchInitialization::Configured);
            assert_eq!(
                second_result?,
                SearchInitialization::Preserved("Google".to_string())
            );
            let after_seed_tabs = after_seed_tabs?;
            let final_tabs = final_tabs?;
            assert_eq!(
                page_tabs(&initial_tabs),
                page_tabs(&after_seed_tabs),
                "after seeding"
            );
            assert_eq!(
                page_tabs(&initial_tabs),
                page_tabs(&final_tabs),
                "after preserving"
            );
            Ok(())
        }
        .await;
        if tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let persisted = default_search_engine_is_configured(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        result.expect("搜索引擎应设置成功，且原始标签页应保留");
        assert!(persisted.unwrap(), "搜索引擎选择应保存到 Preferences");
    }

    fn page_tabs(result: &Value) -> std::collections::BTreeMap<&str, &str> {
        result["targetInfos"]
            .as_array()
            .expect("浏览器应返回目标列表")
            .iter()
            .filter(|item| item["type"] == "page")
            .filter_map(|item| Some((item["targetId"].as_str()?, item["url"].as_str()?)))
            .collect()
    }

    #[test]
    fn validate_upload_files_checks_existence_and_regular_files() {
        assert!(validate_upload_files(&[]).is_err());
        assert!(validate_upload_files(&["   ".into()]).is_err());

        let dir = unique_temp_dir("upload-files-test");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(validate_upload_files(&[dir.to_string_lossy().into_owned()]).is_err());

        let missing = dir.join("missing.mp4");
        assert!(validate_upload_files(&[missing.to_string_lossy().into_owned()]).is_err());

        let file_path = dir.join("clip.mp4");
        std::fs::write(&file_path, b"video-bytes").unwrap();
        let ok = validate_upload_files(&[file_path.to_string_lossy().into_owned()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert!(Path::new(&ok[0]).is_absolute());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_cdp_exception_unmasks_v8_description() {
        let ex = json!({
            "text": "Uncaught",
            "exception": {
                "type": "object",
                "subtype": "error",
                "description": "SyntaxError: Unexpected token '}'\n    at <anonymous>:1:1"
            }
        });
        assert_eq!(
            extract_cdp_exception_message(&ex),
            "SyntaxError: Unexpected token '}'"
        );

        let val_only = json!({
            "text": "Uncaught",
            "exception": { "value": "EvalError: Refused under CSP" }
        });
        assert_eq!(
            extract_cdp_exception_message(&val_only),
            "EvalError: Refused under CSP"
        );
    }

    #[tokio::test]
    async fn smooth_scroll_and_isolated_eval_succeed_under_strict_csp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let local_kernel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../kernel/148.0.7778.215/ungoogled-chromium_148.0.7778.215-1.1_windows_x64/chrome.exe",
        );
        let kernel = std::env::var_os("XIYA_E2E_KERNEL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| local_kernel.is_file().then_some(local_kernel));
        let Some(kernel_path) = kernel else {
            eprintln!("未找到本地 Chromium 内核，跳过严格 CSP 真实内核滚动验证");
            return;
        };

        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定测试 HTTP 端口失败");
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let mut read_len = 0usize;
                    while read_len < req_buf.len() {
                        match tokio::time::timeout(
                            Duration::from_millis(1000),
                            socket.read(&mut req_buf[read_len..]),
                        )
                        .await
                        {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                read_len += n;
                                if req_buf[..read_len].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let body = "<!doctype html><html><body style=\"margin:0;height:4000px\"><h1>CSP Strict Test</h1></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.shutdown().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(250),
                        socket.read(&mut req_buf),
                    )
                    .await;
                });
            }
        });

        let dir = unique_temp_dir("csp-scroll-e2e");
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut page = CdpClient::connect(&page_ws).await?;
            let _ = page.call("Page.enable", json!({})).await;
            let _ = page
                .call(
                    "Emulation.setDeviceMetricsOverride",
                    json!({ "width": 1280, "height": 800, "deviceScaleFactor": 1.0, "mobile": false }),
                )
                .await;
            page.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/") }),
            )
            .await?;

            let mut ready = false;
            for _ in 0..80 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut page,
                    "(() => ({ href: location.href, ready: document.readyState }))()",
                    false,
                )
                .await
                {
                    if val["href"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("127.0.0.1")
                        && val["ready"] == "complete"
                    {
                        ready = true;
                        break;
                    }
                }
            }
            if !ready {
                return Err("严格 CSP 测试页未能加载完成".to_string());
            }

            smooth_scroll(&mut page, 2).await?;
            let mut cursor = (460.0_f64, 320.0_f64);
            human_warmup_browse_step(&mut page, &mut cursor, 420.0).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;

            let y = eval_in_isolated_world_client(
                &mut page,
                "Math.round(window.scrollY || 0)",
                false,
            )
            .await?
            .as_i64()
            .unwrap_or(0);
            if y <= 0 {
                return Err(format!("物理滚轮未产生纵向滚动位移: scrollY={y}"));
            }

            drop(page);
            let mut browser = CdpClient::connect(&browser_ws).await?;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("严格 CSP 页面下的物理滚动与隔离世界求值应全部成功");
    }

    #[tokio::test]
    async fn e2e_isolated_tab_create_and_close_preserves_existing_tabs() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let Ok(kernel_path) = crate::kernel::resolve_kernel_executable("148.0.7778.215") else {
            eprintln!("未找到本地 Chromium 内核，跳过隔离标签页生命周期验证");
            return;
        };

        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定测试 HTTP 端口失败");
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let mut read_len = 0usize;
                    while read_len < req_buf.len() {
                        match tokio::time::timeout(
                            Duration::from_millis(1000),
                            socket.read(&mut req_buf[read_len..]),
                        )
                        .await
                        {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                read_len += n;
                                if req_buf[..read_len].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req_line = String::from_utf8_lossy(&req_buf[..read_len]);
                    let tag = if req_line.contains("GET /warmup") {
                        "warmup-tab"
                    } else {
                        "keep-tab"
                    };
                    let body = format!("<!doctype html><html><body>{tag}</body></html>");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.shutdown().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(250),
                        socket.read(&mut req_buf),
                    )
                    .await;
                });
            }
        });

        let dir = unique_temp_dir("isolated-tab-e2e");
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let orig_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut orig_page = CdpClient::connect(&orig_ws).await?;
            let _ = orig_page.call("Page.enable", json!({})).await;
            let keep_url = format!("http://127.0.0.1:{http_port}/keep");
            orig_page
                .call("Page.navigate", json!({ "url": keep_url }))
                .await?;
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut orig_page,
                    "(() => ({ href: location.href, ready: document.readyState }))()",
                    false,
                )
                .await
                {
                    if val["href"].as_str().unwrap_or_default().contains("/keep")
                        && val["ready"] == "complete"
                    {
                        break;
                    }
                }
            }

            // Create isolated tab and navigate it without disturbing /keep tab.
            let (isolated_id, isolated_ws) =
                create_isolated_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut isolated_page = CdpClient::connect(&isolated_ws).await?;
            let _ = isolated_page.call("Page.enable", json!({})).await;
            let warmup_url = format!("http://127.0.0.1:{http_port}/warmup");
            isolated_page
                .call("Page.navigate", json!({ "url": warmup_url }))
                .await?;
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut isolated_page,
                    "(() => ({ href: location.href, text: document.body ? document.body.innerText : '' }))()",
                    false,
                )
                .await
                {
                    if val["href"].as_str().unwrap_or_default().contains("/warmup")
                        && val["text"].as_str().unwrap_or_default().contains("warmup-tab")
                    {
                        break;
                    }
                }
            }
            drop(isolated_page);

            // Original /keep tab must still be intact.
            let orig_text = eval_in_isolated_world_client(
                &mut orig_page,
                "document.body ? document.body.innerText : ''",
                false,
            )
            .await?;
            assert!(
                orig_text.as_str().unwrap_or_default().contains("keep-tab"),
                "原有 /keep 标签页内容应保持不变: {orig_text}"
            );

            // Close only the isolated tab and confirm /keep survives.
            close_isolated_page_target(cdp_port, &isolated_id).await;
            let http = no_proxy_client()?;
            let list_url = format!("http://127.0.0.1:{cdp_port}/json/list");
            let mut closed_isolated = false;
            for _ in 0..20 {
                if let Ok(resp) = http.get(&list_url).send().await {
                    if let Ok(Value::Array(targets)) = resp.json::<Value>().await {
                        let has_isolated = targets
                            .iter()
                            .any(|t| t.get("id").and_then(Value::as_str) == Some(isolated_id.as_str()));
                        let has_keep = targets.iter().any(|t| {
                            t.get("url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .contains("/keep")
                        });
                        if !has_isolated && has_keep {
                            closed_isolated = true;
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(closed_isolated, "应仅关闭临时隔离标签页并保留原有 /keep 标签页");

            let orig_after = eval_in_isolated_world_client(
                &mut orig_page,
                "document.body ? document.body.innerText : ''",
                false,
            )
            .await?;
            assert!(
                orig_after.as_str().unwrap_or_default().contains("keep-tab"),
                "关闭隔离标签页后 /keep 标签页仍应可读: {orig_after}"
            );

            drop(orig_page);
            let mut browser = CdpClient::connect(&browser_ws).await?;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("隔离标签页创建与关闭不应影响原有标签页");
    }
}
