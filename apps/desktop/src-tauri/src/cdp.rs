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

use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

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
        .last()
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
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        let payload = json!({ "id": id, "method": method, "params": params });
        self.sink
            .send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|e| format!("发送 CDP 命令 {method} 失败: {e}"))?;

        let deadline = Instant::now() + COMMAND_TIMEOUT;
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

/// 从 `/json/list` 的响应中挑选首个 `type == "page"` 的页面级 WebSocket 地址。
fn page_ws_from_list(body: &Value) -> Option<String> {
    body.as_array()?.iter().find_map(|target| {
        if target.get("type").and_then(Value::as_str) != Some("page") {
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

/// 执行一段页面脚本并返回 JSON 字符串结果（字符串结果会二次解析）。
pub async fn evaluate_json(client: &mut CdpClient, expression: &str) -> Result<Value, String> {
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
        let text = exception
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("页面脚本执行异常");
        return Err(format!("页面脚本执行失败: {text}"));
    }
    let value = result
        .get("result")
        .and_then(|remote| remote.get("value"))
        .cloned()
        .ok_or_else(|| "页面脚本未返回可序列化结果".to_string())?;
    Ok(value)
}

/// 有头窗口内按分段平滑滚动，模拟人工浏览。
pub async fn smooth_scroll(client: &mut CdpClient, steps: usize) -> Result<(), String> {
    let steps = steps.clamp(1, 12);
    let expression = "(() => { \
         const doc = document.documentElement; \
         const total = Math.max((document.body && document.body.scrollHeight) || 0, doc ? doc.scrollHeight : 0); \
         const view = Math.max(window.innerHeight || 0, 1); \
         const step = Math.max(240, Math.floor(Math.max(total - view, 0) / __STEPS__)); \
         window.scrollBy({ top: step, left: 0, behavior: 'smooth' }); \
         return JSON.stringify({ y: Math.round(window.scrollY || 0), height: total }); }})()"
        .replace("__STEPS__", &steps.to_string());
    evaluate_json(client, &expression).await?;
    Ok(())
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
}
