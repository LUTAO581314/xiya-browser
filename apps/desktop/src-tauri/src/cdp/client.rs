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

use super::cookies::{export_cookies_ws};

/// 等待 CDP 端口就绪的默认超时时间。
pub const DEFAULT_CDP_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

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

pub(super) fn no_proxy_client() -> Result<reqwest::Client, String> {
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
pub(super) fn page_ws_from_list(body: &Value) -> Option<String> {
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
pub(super) fn target_ws(target: &Value) -> Option<String> {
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
pub(super) async fn create_page_target(client: &reqwest::Client, cdp_port: u16) -> Result<String, String> {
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

pub(super) async fn session_cdp_context(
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

pub(super) async fn update_session_cursor(
    manager: &SessionManager,
    profile_id: &str,
    pos: (f64, f64),
) {
    let mut sessions = manager.sessions.lock().await;
    if let Some(session) = sessions.get_mut(profile_id) {
        session.cursor_pos = pos;
    }
}

/// 统计当前浏览器实例中的 Cookie 总数（非致命，失败时返回 `None`）。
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
