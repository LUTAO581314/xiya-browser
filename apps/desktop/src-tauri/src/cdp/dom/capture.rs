use std::time::Duration;

use serde_json::{json, Value};

use super::super::client::{
    wait_page_ws, CdpClient, DEFAULT_CDP_TIMEOUT,
};
use super::eval_in_isolated_world_client;

/// 首次截图等待上限：窗口被遮挡/最小化或标签页在后台时，
/// `Page.captureScreenshot` 可能一直等待新帧；先短超时快速失败，交给激活与重试。
pub(crate) const SCREENSHOT_FIRST_TIMEOUT: Duration = Duration::from_secs(4);
/// 激活命令（Page.bringToFront / Emulation.setFocusEmulationEnabled）各自的等待上限。
pub(crate) const SCREENSHOT_ACTIVATE_TIMEOUT: Duration = Duration::from_millis(1500);
/// 激活标签页后重试截图的等待上限。
pub(crate) const SCREENSHOT_RETRY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreenshotTimeouts {
    pub first: Duration,
    pub activate: Duration,
    pub retry: Duration,
}

impl Default for ScreenshotTimeouts {
    fn default() -> Self {
        Self {
            first: SCREENSHOT_FIRST_TIMEOUT,
            activate: SCREENSHOT_ACTIVATE_TIMEOUT,
            retry: SCREENSHOT_RETRY_TIMEOUT,
        }
    }
}

/// 统一截图格式：`jpg` / `jpeg`（大小写不敏感）归一化为 `jpeg`，其余按 `png` 处理。
pub(crate) fn normalized_screenshot_format(format: &str) -> &'static str {
    if format.eq_ignore_ascii_case("jpeg") || format.eq_ignore_ascii_case("jpg") {
        "jpeg"
    } else {
        "png"
    }
}

/// 构造 CDP `Page.captureScreenshot` 参数。
///
/// 显式要求 `fromSurface: true`（抓取页面表面而非合成视图）与 `optimizeForSpeed: true`
/// （编码优先速度，避免大图编码拖慢超时预算）。
pub(crate) fn screenshot_capture_params(format: &str, quality: u8) -> Value {
    if normalized_screenshot_format(format) == "jpeg" {
        json!({
            "format": "jpeg",
            "quality": quality.clamp(10, 100),
            "fromSurface": true,
            "optimizeForSpeed": true,
        })
    } else {
        json!({
            "format": "png",
            "fromSurface": true,
            "optimizeForSpeed": true,
        })
    }
}

fn screenshot_data(result: &Value) -> Result<String, String> {
    result
        .get("data")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "截图未返回 base64 数据".to_string())
}

async fn capture_once(
    client: &mut CdpClient,
    params: &Value,
    timeout: Duration,
) -> Result<String, String> {
    let result = client
        .call_with_timeout("Page.captureScreenshot", params.clone(), timeout)
        .await?;
    screenshot_data(&result)
}

/// best-effort 激活当前页面：`Page.bringToFront` 唤醒标签页/窗口并恢复帧生产，
/// `Emulation.setFocusEmulationEnabled` 让页面认为自身拥有焦点。
///
/// 每条命令独立限时并允许失败：即使浏览器拒绝或其中一条超时，也必须继续尝试下一条与截图重试。
/// 之前超时截图命令的迟到响应会由 `CdpClient` 按 id 过滤，不会污染后续命令。
async fn activate_page_for_capture(client: &mut CdpClient, timeout: Duration) {
    let _ = client
        .call_with_timeout("Page.bringToFront", json!({}), timeout)
        .await;
    let _ = client
        .call_with_timeout(
            "Emulation.setFocusEmulationEnabled",
            json!({ "enabled": true }),
            timeout,
        )
        .await;
}

/// 在已连接的页面目标上执行截图：短超时首次尝试 → 激活并重试一次。
///
/// 复用同一条 CDP 连接而不是断开重连：实测在后台标签页/最小化窗口下，断开连接会丢弃
/// 首次截图触发的帧请求，导致下一次全新连接仍然挂起；在同一连接上发送 `Page.bringToFront`
/// 可立即解除等待并让重试命中已激活页面。
pub(crate) async fn capture_screenshot_with_client_and_timeouts(
    client: &mut CdpClient,
    format: &str,
    quality: u8,
    timeouts: ScreenshotTimeouts,
) -> Result<String, String> {
    let params = screenshot_capture_params(format, quality);
    match capture_once(client, &params, timeouts.first).await {
        Ok(data) => Ok(data),
        Err(first_error) => {
            activate_page_for_capture(client, timeouts.activate).await;
            capture_once(client, &params, timeouts.retry)
                .await
                .map_err(|retry_error| {
                    format!(
                        "页面截图失败：{first_error}；已激活标签页并重试一次，仍失败：{retry_error}"
                    )
                })
        }
    }
}

pub(crate) async fn capture_screenshot_with_client(
    client: &mut CdpClient,
    format: &str,
    quality: u8,
) -> Result<String, String> {
    capture_screenshot_with_client_and_timeouts(
        client,
        format,
        quality,
        ScreenshotTimeouts::default(),
    )
    .await
}

pub(crate) fn box_from_content_quad(quad: &[Value]) -> Option<Value> {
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

pub(crate) fn is_interactive_ax_node(node: &Value) -> bool {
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
    // `/json/list` 将最近激活的页面目标排在首位；`page_ws_from_list` 跳过 chrome:// 等内部页后
    // 返回的就是当前可操作页面（与 page_navigate / page_snapshot 的选择保持一致）。
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    capture_screenshot_with_client(&mut client, format, quality).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use futures_util::stream::SplitStream;
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::WebSocketStream;

    type TestStream = SplitStream<WebSocketStream<TcpStream>>;

    fn fast_timeouts() -> ScreenshotTimeouts {
        ScreenshotTimeouts {
            first: Duration::from_millis(150),
            activate: Duration::from_millis(200),
            retry: Duration::from_millis(500),
        }
    }

    async fn spawn_fake_cdp<F, Fut>(handler: F) -> String
    where
        F: FnOnce(WebSocketStream<TcpStream>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定伪 CDP 端口");
        let port = listener.local_addr().expect("读取伪 CDP 端口").port();
        tokio::spawn(async move {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let Ok(ws) = tokio_tungstenite::accept_async(tcp).await else {
                return;
            };
            handler(ws).await;
        });
        format!("ws://127.0.0.1:{port}/devtools/page/fake")
    }

    async fn next_command(stream: &mut TestStream) -> (u64, String, Value) {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(3), stream.next())
                .await
                .expect("等待伪 CDP 命令超时")
                .expect("伪 CDP 连接提前关闭")
                .expect("读取伪 CDP 命令失败");
            match message {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(&text).expect("伪 CDP 命令 JSON");
                    let id = value.get("id").and_then(Value::as_u64).expect("命令 id");
                    let method = value
                        .get("method")
                        .and_then(Value::as_str)
                        .expect("命令 method")
                        .to_string();
                    return (id, method, value.get("params").cloned().unwrap_or(Value::Null));
                }
                Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_) => {
                    continue
                }
                Message::Close(_) => panic!("伪 CDP 连接被客户端关闭"),
            }
        }
    }

    #[test]
    fn normalizes_format_and_requests_surface_fast_capture() {
        assert_eq!(normalized_screenshot_format("jpg"), "jpeg");
        assert_eq!(normalized_screenshot_format("JPEG"), "jpeg");
        assert_eq!(normalized_screenshot_format("png"), "png");
        assert_eq!(normalized_screenshot_format("webp"), "png");

        let jpeg = screenshot_capture_params("jpeg", 200);
        assert_eq!(jpeg["format"], "jpeg");
        assert_eq!(jpeg["quality"], 100, "quality 必须钳制到 100");
        assert_eq!(jpeg["fromSurface"], true);
        assert_eq!(jpeg["optimizeForSpeed"], true);

        let png = screenshot_capture_params("png", 85);
        assert_eq!(png["format"], "png");
        assert!(png.get("quality").is_none());
        assert_eq!(png["fromSurface"], true);
        assert_eq!(png["optimizeForSpeed"], true);
    }

    #[tokio::test]
    async fn capture_succeeds_on_first_attempt_without_activation() {
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server_recorded = recorded.clone();
        let ws = spawn_fake_cdp(move |ws| async move {
            let (mut sink, mut stream) = ws.split();
            let (id, method, params) = next_command(&mut stream).await;
            server_recorded.lock().unwrap().push(method.clone());
            assert_eq!(method, "Page.captureScreenshot");
            assert_eq!(params["format"], "jpeg");
            assert_eq!(params["quality"], 85);
            assert_eq!(params["fromSurface"], true);
            assert_eq!(params["optimizeForSpeed"], true);
            sink.send(Message::Text(
                json!({ "id": id, "result": { "data": "QUJD" } }).to_string(),
            ))
            .await
            .unwrap();
            // 首次成功时不应再发送激活命令。
            if let Ok(Some(Ok(Message::Text(text)))) =
                tokio::time::timeout(Duration::from_millis(250), stream.next()).await
            {
                let value: Value = serde_json::from_str(&text).unwrap();
                server_recorded
                    .lock()
                    .unwrap()
                    .push(value["method"].as_str().unwrap_or_default().to_string());
            }
        })
        .await;

        let mut client = CdpClient::connect(&ws).await.expect("连接伪 CDP");
        let data =
            capture_screenshot_with_client_and_timeouts(&mut client, "jpeg", 85, fast_timeouts())
                .await
                .expect("首次截图应成功");
        assert_eq!(data, "QUJD");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            *recorded.lock().unwrap(),
            vec!["Page.captureScreenshot".to_string()],
            "首次成功不应触发激活"
        );
    }

    #[tokio::test]
    async fn capture_activates_page_and_retries_after_timeout_ignoring_late_reply() {
        let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
        let server_recorded = recorded.clone();
        let ws = spawn_fake_cdp(move |ws| async move {
            let (mut sink, mut stream) = ws.split();
            let (first_id, method, params) = next_command(&mut stream).await;
            server_recorded.lock().unwrap().push(method.clone());
            assert_eq!(method, "Page.captureScreenshot");
            assert_eq!(params["fromSurface"], true);
            assert_eq!(params["optimizeForSpeed"], true);
            // 暂不响应首帧请求：模拟窗口遮挡/最小化时 captureScreenshot 等待新帧。

            let (bring_id, method, _) = next_command(&mut stream).await;
            server_recorded.lock().unwrap().push(method.clone());
            assert_eq!(method, "Page.bringToFront");
            sink.send(Message::Text(
                json!({ "id": bring_id, "result": {} }).to_string(),
            ))
            .await
            .unwrap();

            let (focus_id, method, params) = next_command(&mut stream).await;
            server_recorded.lock().unwrap().push(method.clone());
            assert_eq!(method, "Emulation.setFocusEmulationEnabled");
            assert_eq!(params["enabled"], true);
            sink.send(Message::Text(
                json!({ "id": focus_id, "result": {} }).to_string(),
            ))
            .await
            .unwrap();

            let (retry_id, method, params) = next_command(&mut stream).await;
            server_recorded.lock().unwrap().push(method.clone());
            assert_eq!(method, "Page.captureScreenshot");
            assert_eq!(params["fromSurface"], true);
            assert_eq!(params["optimizeForSpeed"], true);
            // 先回迟到/陈旧的首次响应，再回重试响应：客户端必须按 id 过滤，不能被陈旧数据污染。
            sink.send(Message::Text(
                json!({ "id": first_id, "result": { "data": "U1RBTEU=" } }).to_string(),
            ))
            .await
            .unwrap();
            sink.send(Message::Text(
                json!({ "id": retry_id, "result": { "data": "RlJPTQ==" } }).to_string(),
            ))
            .await
            .unwrap();
        })
        .await;

        let mut client = CdpClient::connect(&ws).await.expect("连接伪 CDP");
        let data =
            capture_screenshot_with_client_and_timeouts(&mut client, "png", 85, fast_timeouts())
                .await
                .expect("激活后重试应成功");
        assert_eq!(data, "RlJPTQ==", "必须使用重试请求的结果而非迟到响应");
        assert_eq!(
            *recorded.lock().unwrap(),
            vec![
                "Page.captureScreenshot".to_string(),
                "Page.bringToFront".to_string(),
                "Emulation.setFocusEmulationEnabled".to_string(),
                "Page.captureScreenshot".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn capture_retries_after_cdp_error_and_ignores_activation_errors() {
        let ws = spawn_fake_cdp(|ws| async move {
            let (mut sink, mut stream) = ws.split();
            let (first_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.captureScreenshot");
            sink.send(Message::Text(
                json!({ "id": first_id, "error": { "code": -32000, "message": "Unable to capture screenshot" } })
                    .to_string(),
            ))
            .await
            .unwrap();
            let (bring_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.bringToFront");
            sink.send(Message::Text(
                json!({ "id": bring_id, "error": { "message": "bringToFront rejected" } }).to_string(),
            ))
            .await
            .unwrap();
            let (focus_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Emulation.setFocusEmulationEnabled");
            sink.send(Message::Text(
                json!({ "id": focus_id, "error": { "message": "focus emulation rejected" } }).to_string(),
            ))
            .await
            .unwrap();
            let (retry_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.captureScreenshot");
            sink.send(Message::Text(
                json!({ "id": retry_id, "result": { "data": "TU9NRU5U" } }).to_string(),
            ))
            .await
            .unwrap();
        })
        .await;

        let mut client = CdpClient::connect(&ws).await.expect("连接伪 CDP");
        let data =
            capture_screenshot_with_client_and_timeouts(&mut client, "jpeg", 85, fast_timeouts())
                .await
                .expect("激活命令失败也不应阻止重试成功");
        assert_eq!(data, "TU9NRU5U");
    }

    #[tokio::test]
    async fn capture_reports_combined_error_when_retry_also_times_out() {
        let ws = spawn_fake_cdp(|ws| async move {
            let (mut sink, mut stream) = ws.split();
            let (_first_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.captureScreenshot");
            let (bring_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.bringToFront");
            sink.send(Message::Text(
                json!({ "id": bring_id, "result": {} }).to_string(),
            ))
            .await
            .unwrap();
            let (focus_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Emulation.setFocusEmulationEnabled");
            sink.send(Message::Text(
                json!({ "id": focus_id, "result": {} }).to_string(),
            ))
            .await
            .unwrap();
            let (retry_id, method, _) = next_command(&mut stream).await;
            assert_eq!(method, "Page.captureScreenshot");
            // 重试也不响应，触发有界失败并返回可诊断错误。
            let _ = retry_id;
            tokio::time::sleep(Duration::from_millis(700)).await;
        })
        .await;

        let mut client = CdpClient::connect(&ws).await.expect("连接伪 CDP");
        let error =
            capture_screenshot_with_client_and_timeouts(&mut client, "png", 85, fast_timeouts())
                .await
                .expect_err("两次超时应返回错误");
        assert!(error.contains("页面截图失败"), "{error}");
        assert!(error.contains("Page.captureScreenshot 等待响应超时"), "{error}");
        assert!(error.contains("激活标签页并重试一次"), "{error}");
    }
}
