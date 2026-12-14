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

mod client;
pub(crate) use client::{DEFAULT_CDP_TIMEOUT, CdpClient, wait_cdp_ready, wait_page_ws, page_ws_for_target, create_isolated_page_ws, close_isolated_page_target, extract_cdp_exception_message, evaluate_json};
use client::{COMMAND_TIMEOUT, WsStream, no_proxy_client, page_ws_from_list, target_ws, create_page_target};
mod cookies;
pub(crate) use cookies::{CookieSpec, is_http_url, normalize_same_site, parse_cookies_input, inject_cookies_ws, inject_cookies_via_page, inject_browser_then_page, inject_cookies, inject_cookies_text, prepare_and_inject, export_cookies_ws, export_cookies, count_exported_cookies, count_browser_cookies};
use cookies::{MAX_COOKIES, MAX_COOKIE_VALUE, MAX_RAW_INPUT, RawCookie, scalar_to_string, clean_url, clean_domain, normalize_expires, normalize_cookie, parse_cookie_json, parse_cookie_header, export_cookie};
mod human;
pub(crate) use human::{human_warmup_browse_step, smooth_scroll, human_click_in_session, human_type_in_session, human_scroll_in_session};
use human::{resolve_target_rect, us_key_descriptor};
use client::{session_cdp_context, update_session_cursor};
mod dom;
pub(crate) use dom::{default_search_engine_is_configured, SearchInitialization, configure_default_search_engine, apply_emulation_overrides_on_client_full, apply_emulation_overrides_on_client, apply_emulation_overrides_full, apply_emulation_overrides, spawn_emulation_guardian, eval_in_isolated_world_client, eval_in_isolated_world, export_storage_state, import_storage_state, capture_ax_snapshot, capture_screenshot, navigate_stealth, upload_files_to_input, validate_upload_files_sandboxed, upload_files_in_session, upload_files_in_session_sandboxed};
use dom::{SEARCH_SETTINGS_URL, SEARCH_SETTINGS_TIMEOUT, SEARCH_SETTINGS_CLOSE_TIMEOUT, JS_INITIALIZE_SEARCH_ENGINE, seed_search_engine_in_settings, list_page_targets, playwright_cookie_from_cdp, JS_EXPORT_ORIGIN_STORAGE, JS_IMPORT_ORIGIN_STORAGE, box_from_content_quad, is_interactive_ax_node, validate_upload_files, allowed_upload_roots, close_search_settings_tab};


#[cfg(test)]
mod tests;
