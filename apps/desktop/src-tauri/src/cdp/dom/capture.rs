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

use super::super::client::{
    evaluate_json, extract_cdp_exception_message, no_proxy_client, session_cdp_context, target_ws,
    wait_cdp_ready, wait_page_ws, CdpClient, DEFAULT_CDP_TIMEOUT,
};
use super::super::cookies::{inject_browser_then_page, is_http_url, normalize_same_site, parse_cookies_input};
use super::{eval_in_isolated_world_client, list_page_targets};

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
