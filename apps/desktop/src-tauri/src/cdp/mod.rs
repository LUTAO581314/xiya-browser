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

#[cfg(test)]
use std::path::Path;
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
use serde_json::{json, Value};


mod client;
pub(crate) use client::{DEFAULT_CDP_TIMEOUT, CdpClient, wait_cdp_ready, wait_page_ws, page_ws_for_target, create_isolated_page_ws, close_isolated_page_target};
#[cfg(test)]
pub(crate) use client::{extract_cdp_exception_message, evaluate_json};
#[cfg(test)]
use client::{no_proxy_client, page_ws_from_list, target_ws};
mod cookies;
pub(crate) use cookies::{is_http_url, parse_cookies_input, inject_browser_then_page, inject_cookies_text, export_cookies, export_cookies_with_readiness, count_exported_cookies, count_browser_cookies};
#[cfg(test)]
pub(crate) use cookies::{CookieSpec, normalize_same_site, inject_cookies_ws, inject_cookies_via_page, export_cookies_ws};
mod human;
pub(crate) use human::{human_warmup_browse_step, human_click_in_session, human_type_in_session, human_scroll_in_session};
#[cfg(test)]
pub(crate) use human::smooth_scroll;
mod dom;
pub(crate) use dom::{default_search_engine_is_configured, SearchInitialization, configure_default_search_engine, apply_emulation_overrides_full, spawn_emulation_guardian, eval_in_isolated_world_client, export_storage_state, import_storage_state, capture_ax_snapshot, capture_screenshot, navigate_stealth, upload_files_in_session_sandboxed};
#[cfg(test)]
use dom::{SEARCH_SETTINGS_CLOSE_TIMEOUT, validate_upload_files};


#[cfg(test)]
mod tests;
