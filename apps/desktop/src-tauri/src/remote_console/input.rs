use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as RemoteMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use futures_util::{SinkExt, StreamExt};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter, Manager, State as TauriState};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use crate::cdp;
use crate::launcher::{active_agent_port, list_running_sessions};
use crate::models::PersistedState;
use crate::webhook::{self, WebhookConfig};
use crate::AppContext;


/// CDP `buttons` 位掩码：左键 1、右键 2、中键 4（移动/释放时为 0）。
pub(crate) fn mouse_button_mask(button: &str) -> u32 {
    match button {
        "left" => 1,
        "right" => 2,
        "middle" => 4,
        _ => 0,
    }
}

/// 根据当前按下位掩码与本次鼠标动作，算出应回传给 CDP 的 `buttons`。
///
/// `move` 期间保持当前按下的位，滑块/拖拽控件才能看到 `e.buttons === 1`。
pub(crate) fn apply_mouse_mask(current: u32, action: &str, button: &str) -> u32 {
    match action {
        "down" => current | mouse_button_mask(button),
        "up" => current & !mouse_button_mask(button),
        _ => current,
    }
}

/// 远程导航只允许 http/https（拒绝 `file://`、`javascript:` 等危险协议）。
pub(crate) fn validate_navigate_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("导航地址不能为空".to_string());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "导航地址格式无效".to_string())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("导航地址仅支持 http:// 或 https://".to_string());
    }
    if parsed.host_str().is_none() {
        return Err("导航地址缺少主机名".to_string());
    }
    Ok(url.to_string())
}

pub(crate) const JS_PROBE_INPUTS: &str = r#"(() => {
  const modeOf = (el) => {
    if (!el) return 'text';
    const im = (el.getAttribute && (el.getAttribute('inputmode') || '') || '').toLowerCase();
    if (im === 'numeric' || im === 'decimal' || im === 'tel' || im === 'email' || im === 'url' || im === 'search') {
      return im === 'decimal' ? 'numeric' : im;
    }
    const t = (el.type || '').toLowerCase();
    if (t === 'number') return 'numeric';
    if (t === 'tel' || t === 'email' || t === 'url' || t === 'search') return t;
    return 'text';
  };
  const isEditable = (el) => {
    if (!el || el.disabled || el.readOnly) return false;
    if (el.isContentEditable) return true;
    const tag = (el.tagName || '').toUpperCase();
    if (tag === 'TEXTAREA') return true;
    if (tag === 'INPUT') {
      const t = (el.type || 'text').toLowerCase();
      return !['button', 'checkbox', 'color', 'file', 'hidden', 'image', 'radio', 'range', 'reset', 'submit'].includes(t);
    }
    const role = (el.getAttribute && (el.getAttribute('role') || '') || '').toLowerCase();
    return role === 'textbox' || role === 'searchbox' || role === 'combobox';
  };
  const rectOf = (el) => {
    if (!el || !el.getBoundingClientRect) return null;
    const st = getComputedStyle(el);
    if (st.display === 'none' || st.visibility === 'hidden' || parseFloat(st.opacity || '1') === 0) return null;
    const r = el.getBoundingClientRect();
    if (r.width < 12 || r.height < 10) return null;
    if (r.bottom <= 0 || r.right <= 0 || r.top >= innerHeight || r.left >= innerWidth) return null;
    return [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)];
  };
  let active = document.activeElement;
  while (active && active.shadowRoot && active.shadowRoot.activeElement) {
    active = active.shadowRoot.activeElement;
  }
  const activeOk = isEditable(active);
  const activeRect = activeOk ? rectOf(active) : null;
  const isPassword = !!(activeOk && active && active.tagName && active.tagName.toUpperCase() === 'INPUT' && (active.type || '').toLowerCase() === 'password');
  const rects = [];
  const seen = new Set();
  const pushEl = (el) => {
    if (rects.length >= 40 || !el || seen.has(el)) return;
    seen.add(el);
    if (!isEditable(el)) return;
    const b = rectOf(el);
    if (b) rects.push([b[0], b[1], b[2], b[3], modeOf(el)]);
  };
  if (activeOk) pushEl(active);
  const nodes = document.querySelectorAll('input,textarea,[contenteditable],[role="textbox"],[role="searchbox"],[role="combobox"]');
  for (let i = 0; i < nodes.length && rects.length < 40; i++) pushEl(nodes[i]);
  return {
    active: {
      editable: activeOk,
      mode: activeOk ? modeOf(active) : 'text',
      isPassword,
      rect: activeRect
    },
    rects
  };
})()"#;

pub(crate) const JS_CLIPBOARD_READ: &str = r#"((cut) => {
  let el = document.activeElement;
  while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement;
  if (el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA')) {
    if (el.tagName === 'INPUT' && (el.type || '').toLowerCase() === 'password') return { text: '' };
    const start = el.selectionStart;
    const end = el.selectionEnd;
    if (typeof start === 'number' && typeof end === 'number' && end > start) {
      const selected = String(el.value || '').slice(start, end);
      if (cut && !el.readOnly && !el.disabled) {
        try {
          el.setRangeText('', start, end, 'start');
          el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
        } catch {}
      }
      return { text: selected };
    }
  }
  const sel = window.getSelection ? window.getSelection() : null;
  const text = sel ? sel.toString() : '';
  if (cut && text && sel && sel.rangeCount > 0) {
    try { document.execCommand('delete'); } catch {}
  }
  return { text };
})"#;

pub(super) fn key_descriptor(key: &str) -> Option<(i64, &'static str)> {
    Some(match key {
        "Enter" => (13, "Enter"),
        "Backspace" => (8, "Backspace"),
        "Tab" => (9, "Tab"),
        "Escape" => (27, "Escape"),
        "ArrowLeft" => (37, "ArrowLeft"),
        "ArrowUp" => (38, "ArrowUp"),
        "ArrowRight" => (39, "ArrowRight"),
        "ArrowDown" => (40, "ArrowDown"),
        "Delete" => (46, "Delete"),
        "Home" => (36, "Home"),
        "End" => (35, "End"),
        "PageUp" => (33, "PageUp"),
        "PageDown" => (34, "PageDown"),
        " " => (32, "Space"),
        _ => return None,
    })
}

pub(crate) fn parse_modifiers(command: &Value) -> u32 {
    (command.get("modifiers").and_then(Value::as_u64).unwrap_or(0) as u32) & 0x0f
}

pub(crate) fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(crate) fn build_cdp_key_event(event_type: &str, command: &Value) -> Option<Value> {
    let key = command
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())?;
    let modifiers = parse_modifiers(command);
    let fallback = key_descriptor(key);
    let code = command
        .get("code")
        .and_then(Value::as_str)
        .filter(|c| !c.is_empty())
        .or_else(|| fallback.map(|(_, name)| name))
        .unwrap_or("");
    let vk = command
        .get("windowsVirtualKeyCode")
        .and_then(Value::as_i64)
        .or_else(|| fallback.map(|(vk, _)| vk))
        .unwrap_or(0);
    let mut params = json!({
        "type": event_type,
        "key": key,
        "code": code,
        "windowsVirtualKeyCode": vk,
        "nativeVirtualKeyCode": vk,
        "modifiers": modifiers,
    });
    if event_type == "keyDown" {
        let suppress_text = (modifiers & 0x06) != 0; // Ctrl or Meta held
        let text = if suppress_text {
            ""
        } else if let Some(explicit) = command.get("text").and_then(Value::as_str) {
            explicit
        } else if key == "Enter" {
            "\r"
        } else if key.chars().count() == 1 {
            key
        } else {
            ""
        };
        params["text"] = json!(text);
        if key == "Enter" && !suppress_text {
            params["unmodifiedText"] = json!("\r");
        }
    }
    Some(params)
}
