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

use super::client::{
    session_cdp_context, update_session_cursor, CdpClient, DEFAULT_CDP_TIMEOUT, wait_page_ws,
};
use super::dom::{apply_emulation_overrides_on_client, box_from_content_quad, eval_in_isolated_world_client};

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

pub(super) async fn resolve_target_rect(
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

pub(super) fn us_key_descriptor(ch: char) -> Option<(&'static str, i64, bool)> {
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

