use std::path::Path;
use std::time::{Duration, Instant};
use futures_util::stream::{SplitSink, SplitStream};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use crate::humanizer;
use crate::launcher::SessionManager;

use super::client::{
    evaluate_json, extract_cdp_exception_message, no_proxy_client, session_cdp_context, target_ws,
    wait_cdp_ready, wait_page_ws, CdpClient, DEFAULT_CDP_TIMEOUT,
};
use super::cookies::{inject_browser_then_page, is_http_url, normalize_same_site, parse_cookies_input};

mod search;
pub(crate) use search::{
    configure_default_search_engine, default_search_engine_is_configured, SearchInitialization,
};
pub(crate) use search::{
    close_search_settings_tab, seed_search_engine_in_settings, JS_INITIALIZE_SEARCH_ENGINE,
    SEARCH_SETTINGS_CLOSE_TIMEOUT, SEARCH_SETTINGS_TIMEOUT, SEARCH_SETTINGS_URL,
};
mod storage;
pub(crate) use storage::{export_storage_state, import_storage_state};
pub(crate) use storage::{
    playwright_cookie_from_cdp, JS_EXPORT_ORIGIN_STORAGE, JS_IMPORT_ORIGIN_STORAGE,
};
mod capture;
pub(crate) use capture::{capture_ax_snapshot, capture_screenshot};
pub(crate) use capture::{box_from_content_quad, is_interactive_ax_node};
mod uploads;
pub(crate) use uploads::{
    upload_files_in_session, upload_files_in_session_sandboxed, upload_files_to_input,
    validate_upload_files_sandboxed,
};
pub(crate) use uploads::{allowed_upload_roots, validate_upload_files};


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

pub(super) async fn list_page_targets(cdp_port: u16) -> Result<Vec<(String, String)>, String> {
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

