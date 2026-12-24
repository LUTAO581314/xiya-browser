use std::time::Duration;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{CdpClient, DEFAULT_CDP_TIMEOUT, wait_cdp_ready, wait_page_ws};

pub(super) const MAX_COOKIES: usize = 3000;
pub(super) const MAX_COOKIE_VALUE: usize = 16 * 1024;
pub(super) const MAX_RAW_INPUT: usize = 512 * 1024;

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
pub(super) struct RawCookie {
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

pub(super) fn scalar_to_string(value: &Value) -> String {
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

pub(super) fn clean_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_http_url(trimmed) {
        Some(trimmed.to_string())
    } else {
        None
    }
}

pub(super) fn clean_domain(input: &str) -> Option<String> {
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

pub(super) fn normalize_expires(seconds: Option<f64>) -> Option<f64> {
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

pub(super) fn normalize_cookie(raw: RawCookie, default_url: &str) -> Result<CookieSpec, String> {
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

pub(super) fn parse_cookie_json(raw: &str, default_url: &str) -> Result<Vec<CookieSpec>, String> {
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

pub(super) fn parse_cookie_header(raw: &str, default_url: &str) -> Result<Vec<CookieSpec>, String> {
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

pub(super) fn export_cookie(cookie: &Value) -> Option<Value> {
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

/// 等待本机 CDP 就绪并导出 Cookie（标准 JSON 数组字符串）。
/// 当 `expect_persisted == true`（本地 Cookies 库非空）且浏览器刚启动尚未完成
/// 网络进程装载时，会回退页面级 `Network.getAllCookies` 并短暂重试最多 5 次，
/// 避免返回瞬时空数组或 null。
pub async fn export_cookies_with_readiness(
    cdp_port: u16,
    expect_persisted: bool,
) -> Result<String, String> {
    let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let max_attempts = if expect_persisted { 6 } else { 1 };
    let mut last_json = "[]".to_string();
    let mut last_err: Option<String> = None;

    for attempt in 0..max_attempts {
        match export_cookies_ws(&browser_ws).await {
            Ok(json_text) => {
                let count = count_exported_cookies(&json_text);
                if count > 0 || !expect_persisted {
                    return Ok(json_text);
                }
                last_json = json_text;
                last_err = None;
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
        // Try page-level Network.getAllCookies fallback if browser returned 0 or errored.
        if let Ok(page_ws) = wait_page_ws(cdp_port, Duration::from_secs(2)).await {
            if let Ok(page_json) = export_cookies_ws(&page_ws).await {
                if count_exported_cookies(&page_json) > 0 || (!expect_persisted && last_err.is_some()) {
                    return Ok(page_json);
                }
            }
        }
        if attempt + 1 < max_attempts {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    match last_err {
        Some(err) if count_exported_cookies(&last_json) == 0 => Err(err),
        _ => Ok(last_json),
    }
}

/// 等待本机 CDP 就绪后导出 Cookie（标准 JSON 数组字符串）。
pub async fn export_cookies(cdp_port: u16) -> Result<String, String> {
    export_cookies_with_readiness(cdp_port, false).await
}

/// 统计导出 JSON 中的 Cookie 条数（解析失败时返回 0）。
pub fn count_exported_cookies(json_text: &str) -> usize {
    serde_json::from_str::<Value>(json_text)
        .ok()
        .and_then(|value| value.as_array().map(Vec::len))
        .unwrap_or(0)
}

/// 从 CDP `exceptionDetails` 中提取真实异常描述，避免仅显示 `"Uncaught"`。
/// 统计当前浏览器实例中的 Cookie 总数（非致命，失败时记录日志并返回 `None`）。
pub async fn count_browser_cookies(cdp_port: u16) -> Option<usize> {
    let browser_ws = match wait_cdp_ready(cdp_port, Duration::from_secs(3)).await {
        Ok(ws) => ws,
        Err(err) => {
            eprintln!("[cdp::cookies] 等待 CDP 就绪失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    let mut browser = match CdpClient::connect(&browser_ws).await {
        Ok(client) => client,
        Err(err) => {
            eprintln!("[cdp::cookies] 连接 CDP 失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    let res = match browser.call("Storage.getCookies", json!({})).await {
        Ok(value) => value,
        Err(err) => {
            eprintln!("[cdp::cookies] 读取 Cookie 数量失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    res.get("cookies").and_then(Value::as_array).map(Vec::len)
}
