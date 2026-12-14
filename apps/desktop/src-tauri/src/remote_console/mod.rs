//! M4 远程监工服务：把主机上运行中的单个浏览器窗口通过 CDP Screencast 实时投屏到手机/笔记本浏览器，
//! 并透传鼠标/滚轮/文本/键盘事件，另提供远程启停环境、标签页切换、导航等监工能力。
//!
//! 安全模型（默认关闭，安全优先）：
//! - 仅 `enabled == true` 时监听；绑定地址默认 `127.0.0.1`，可切换为局域网 / Tailscale / `0.0.0.0`。
//! - 所有 `/remote/api/*`（除 `/login`）与 `/remote/ws/*` 必须携带有效 Session Cookie 或 Bearer Token。
//! - 口令使用常量时间比较；同一客户端 IP 1 分钟内连续失败 8 次锁定 60 秒。
//! - 远程标记人工接管会刷新桌面端状态，并可经 Webhook 推送到手机。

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

mod http_api;
use http_api::{post_csrf_middleware, serve, index_page, api_login, api_logout, fetch_active_tab_info, build_profiles_payload, api_overview, api_profiles, profile_not_found, api_launch, api_close, api_takeover, fetch_targets_json, page_ws_for, jpeg_response, api_thumbnail, api_targets, PageCommandBody, read_page_command, run_page_command, api_navigate, api_reload, api_back, api_forward, api_tab_new, api_tab_close, api_credentials, api_cookie_bot_stop, ScreencastQuery};
mod screencast;
pub(crate) use screencast::{ScreencastState, encode_xyf1_frame, ScreencastConfig, ScreencastPacer, pong_for_ping, clamp_point, clamp_viewport_spec, start_screencast_params};
use screencast::{XYF1_MAGIC, XYF1_FLAG_STILL_HQ, current_unix_ms, DEFAULT_SCREENCAST_QUALITY, DEFAULT_SCREENCAST_MAX_WIDTH, DEFAULT_SCREENCAST_MAX_FPS, SCREENCAST_MAX_HEIGHT_MIN, SCREENCAST_MAX_HEIGHT_MAX, SCREENCAST_MAX_IN_FLIGHT, SCREENCAST_STALL_TIMEOUT, SCREENCAST_FLUSH_TICK, WS_KEEPALIVE_INTERVAL, STILL_IDLE_DEBOUNCE_MS, STILL_REFILL_MAX_QUALITY, STILL_CAPTURE_QUALITY, MAX_PASTE_BYTES, THUMBNAIL_TTL, OVERVIEW_CDP_TIMEOUT, ws_screencast, OnlineGuard, target_id_from_ws_url, ProbeTask, PendingCdpCmd, probe_expression, schedule_still_capture, run_screencast};
mod input;
mod network;
pub use network::{detect_network_addresses, NetworkAddress};
pub(crate) use network::{classify_ip, is_virtual_adapter};
use network::{detect_addresses_uncached, kind_priority, push_detected_address};
mod auth;
pub(crate) use auth::{
    authorize_headers, extract_client_limiter_key, verify_post_csrf, verify_ws_origin, AuthError,
    LimiterKey, LoginLimiter, SessionStore,
};
use auth::{bearer_token, session_cookie, tokens_match};
mod controller;
pub use controller::Controller;
use controller::{target_from_addr, CachedThumbnail, Runtime};

pub(crate) use input::{mouse_button_mask, apply_mouse_mask, validate_navigate_url, JS_PROBE_INPUTS, JS_CLIPBOARD_READ, parse_modifiers, truncate_utf8_bytes, build_cdp_key_event};
use input::{key_descriptor};


const VERSION: &str = env!("CARGO_PKG_VERSION");
const SESSION_COOKIE: &str = "xiya_remote";
const SESSION_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// 登录失败限流：窗口 60 秒内最多 8 次失败，超限锁定 60 秒。
const LOGIN_MAX_FAILS: u32 = 8;
const LOGIN_FAIL_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_LOCK: Duration = Duration::from_secs(60);
/// 内嵌到二进制里的移动端单页应用，不依赖 Node/Nginx 或任何 CDN。
const REMOTE_UI: &str = include_str!("../remote_ui.html");

// ---------------------------------------------------------------------------
// 配置持久化
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteConsoleConfig {
    /// 默认关闭；必须由用户在桌面端主动开启。
    pub enabled: bool,
    /// 默认仅本机；可填本机局域网 / Tailscale IPv4 或 `0.0.0.0`。
    pub bind_host: String,
    pub port: u16,
    /// 首次自动生成的高熵访问口令；服务端常量时间比对。
    pub access_token: String,
    /// 选填，用于告警推送里拼远程监工直达链接，如 `http://100.64.0.12:18950`。
    pub public_base_url: String,
    /// 是否允许远程端复制环境的账号/密码（默认关闭）。
    pub allow_credential_copy: bool,
}

impl Default for RemoteConsoleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_host: "127.0.0.1".to_string(),
            port: 18950,
            access_token: String::new(),
            public_base_url: String::new(),
            allow_credential_copy: false,
        }
    }
}


fn new_token() -> String {
    // 两个 UUID v4（各 128 位随机）拼接，约 256 位熵，足够抵抗离线爆破。
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}


#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessUrlItem {
    pub label: String,
    pub kind: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    enabled: bool,
    bind_host: String,
    port: u16,
    access_token: String,
    public_base_url: String,
    allow_credential_copy: bool,
    running: bool,
    online: usize,
    access_url: Option<String>,
    access_urls: Vec<AccessUrlItem>,
    error: Option<String>,
    network_addresses: Vec<NetworkAddress>,
}

















#[derive(Deserialize)]
struct TargetEntry {
    #[serde(default)]
    id: String,
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default, rename = "webSocketDebuggerUrl")]
    ws_url: String,
}

/// 判断标签页 URL 是否允许在远程监工台中切换或操控（放行空白页与 http/https，屏蔽 chrome:// / devtools:// / file://）。
pub(crate) fn is_controllable_page_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    reqwest::Url::parse(trimmed)
        .map(|url| matches!(url.scheme(), "http" | "https"))
        .unwrap_or(false)
}

fn normalize_target_meta(raw_url: &str, raw_title: &str) -> (String, String) {
    let trimmed_url = raw_url.trim();
    let url = if trimmed_url.is_empty() || trimmed_url.eq_ignore_ascii_case("about:blank") {
        "about:blank".to_string()
    } else {
        trimmed_url.to_string()
    };
    let trimmed_title = raw_title.trim();
    let title = if url == "about:blank"
        && (trimmed_title.is_empty() || trimmed_title.eq_ignore_ascii_case("about:blank"))
    {
        "新标签页".to_string()
    } else {
        raw_title.chars().take(160).collect::<String>()
    };
    (url, title)
}

/// 解析 `/json/list`：保留空白页与 http(s) 的 page 级标签页，屏蔽内部页，title 截断到 160 字符。
pub(crate) fn targets_from_list(bytes: &[u8]) -> Result<Vec<Value>, String> {
    let entries: Vec<TargetEntry> =
        serde_json::from_slice(bytes).map_err(|_| "浏览器返回的标签页列表无效".to_string())?;
    Ok(entries
        .into_iter()
        .filter(|entry| entry.kind == "page" && !entry.id.is_empty())
        .filter(|entry| is_controllable_page_url(&entry.url))
        .take(50)
        .map(|entry| {
            let (url, title) = normalize_target_meta(&entry.url, &entry.title);
            json!({
                "id": entry.id,
                "title": title,
                "url": url,
                "wsUrl": entry.ws_url,
            })
        })
        .collect())
}

fn page_ws_from_targets(bytes: &[u8], target_id: &str) -> Result<String, String> {
    let entries: Vec<TargetEntry> = serde_json::from_slice(bytes)
        .map_err(|_| "浏览器返回的标签页列表无效".to_string())?;
    entries
        .into_iter()
        .find(|entry| {
            entry.kind == "page"
                && entry.id == target_id
                && !entry.ws_url.is_empty()
                && is_controllable_page_url(&entry.url)
        })
        .map(|entry| entry.ws_url)
        .ok_or_else(|| format!("找不到标签页: {target_id}"))
}


// ---------------------------------------------------------------------------
// 服务端状态与路由
// ---------------------------------------------------------------------------

struct ServerState {
    app: AppHandle,
    ctx: AppContext,
    config: RemoteConsoleConfig,
    sessions: Arc<SessionStore>,
    thumbnail_cache: Arc<Mutex<HashMap<String, CachedThumbnail>>>,
    limiter: LoginLimiter,
    online: Arc<AtomicUsize>,
    shutdown: watch::Receiver<bool>,
}

fn config_of(ctx: &AppContext) -> Result<RemoteConsoleConfig, String> {
    ctx.read(|state| Ok(state.remote_console.clone()))
}

fn ensure_token(app: &AppHandle) -> Result<RemoteConsoleConfig, String> {
    let ctx = app.state::<AppContext>();
    let mut config = config_of(&ctx)?;
    if config.access_token.trim().is_empty() {
        config.access_token = new_token();
        ctx.change(|state| {
            state.remote_console = config.clone();
            Ok(())
        })?;
    }
    Ok(config)
}

fn push_unique_access_url(items: &mut Vec<AccessUrlItem>, item: AccessUrlItem) {
    if !items.iter().any(|existing| existing.url == item.url) {
        items.push(item);
    }
}

pub(crate) fn build_access_urls(
    config: &RemoteConsoleConfig,
    port: u16,
    addresses: &[NetworkAddress],
) -> Vec<AccessUrlItem> {
    if port == 0 {
        return Vec::new();
    }
    let mut items = Vec::new();
    let base = config.public_base_url.trim().trim_end_matches('/');
    if !base.is_empty() {
        push_unique_access_url(
            &mut items,
            AccessUrlItem {
                label: "自定义公网地址".to_string(),
                kind: "public".to_string(),
                url: format!("{base}/remote"),
            },
        );
    }
    let bind_host = config.bind_host.trim();
    if bind_host == "0.0.0.0" {
        let mut sorted: Vec<&NetworkAddress> = addresses
            .iter()
            .filter(|item| item.kind == "tailscale" || item.kind == "lan")
            .collect();
        sorted.sort_by_key(|item| kind_priority(&item.kind));
        for item in sorted {
            push_unique_access_url(
                &mut items,
                AccessUrlItem {
                    label: item.label.clone(),
                    kind: item.kind.clone(),
                    url: format!("http://{}:{port}/remote", item.address),
                },
            );
        }
    } else if !bind_host.is_empty() {
        let (label, kind) = if let Some(found) = addresses.iter().find(|item| item.address == bind_host) {
            (found.label.clone(), found.kind.clone())
        } else {
            let kind = classify_ip(bind_host).to_string();
            let prefix = match kind.as_str() {
                "loopback" => "本机",
                "tailscale" => "Tailscale",
                "lan" => "局域网",
                _ => "监听地址",
            };
            (format!("{prefix} {bind_host}"), kind)
        };
        push_unique_access_url(
            &mut items,
            AccessUrlItem {
                label,
                kind,
                url: format!("http://{bind_host}:{port}/remote"),
            },
        );
    }
    items
}

fn access_url_from(
    config: &RemoteConsoleConfig,
    port: u16,
    addresses: &[NetworkAddress],
) -> Option<String> {
    if port == 0 {
        return None;
    }
    let base = config.public_base_url.trim().trim_end_matches('/');
    if !base.is_empty() {
        return Some(format!("{base}/remote"));
    }
    let bind_host = config.bind_host.trim();
    let host = if bind_host == "0.0.0.0" {
        addresses
            .iter()
            .find(|item| item.kind == "tailscale")
            .or_else(|| addresses.iter().find(|item| item.kind == "lan"))
            .or_else(|| {
                addresses
                    .iter()
                    .find(|item| item.kind != "loopback" && item.kind != "virtual")
            })
            .map(|item| item.address.clone())
            .unwrap_or_else(|| "127.0.0.1".to_string())
    } else {
        bind_host.to_string()
    };
    Some(format!("http://{host}:{port}/remote"))
}

fn access_url(config: &RemoteConsoleConfig, port: u16) -> Option<String> {
    if port == 0 {
        return None;
    }
    let base = config.public_base_url.trim().trim_end_matches('/');
    if !base.is_empty() {
        return Some(format!("{base}/remote"));
    }
    if config.bind_host.trim() != "0.0.0.0" {
        return Some(format!("http://{}:{port}/remote", config.bind_host.trim()));
    }
    let addresses = detect_network_addresses();
    access_url_from(config, port, &addresses)
}

fn build_status(app: &AppHandle) -> Result<Status, String> {
    let ctx = app.state::<AppContext>();
    let config = ensure_token(app)?;
    let controller = &ctx.remote_console;
    let (running_port, error) = {
        let runtime = controller
            .inner
            .lock()
            .map_err(|_| "远程监工状态锁异常".to_string())?;
        (runtime.port, runtime.error.clone())
    };
    let network_addresses = detect_network_addresses();
    let access_urls = running_port
        .map(|port| build_access_urls(&config, port, &network_addresses))
        .unwrap_or_default();
    Ok(Status {
        enabled: config.enabled,
        bind_host: config.bind_host.clone(),
        port: config.port,
        access_token: config.access_token.clone(),
        public_base_url: config.public_base_url.clone(),
        allow_credential_copy: config.allow_credential_copy,
        running: running_port.is_some(),
        online: controller.online.load(Ordering::SeqCst),
        access_url: running_port
            .and_then(|port| access_url_from(&config, port, &network_addresses)),
        access_urls,
        error,
        network_addresses,
    })
}

/// 按当前持久化配置重启远程监听（停止旧实例后按需重新绑定）。
fn restart(app: &AppHandle) {
    let ctx = app.state::<AppContext>();
    let mut runtime = match ctx.remote_console.inner.lock() {
        Ok(runtime) => runtime,
        Err(_) => return,
    };
    runtime.stop();
    runtime.error = None;
    let config = match ensure_token(app) {
        Ok(config) => config,
        Err(error) => {
            runtime.error = Some(error);
            return;
        }
    };
    if !config.enabled {
        return;
    }
    let ip: IpAddr = match config.bind_host.parse() {
        Ok(ip) => ip,
        Err(_) => {
            runtime.error = Some("监听地址无效：请填写本机 IPv4 或 0.0.0.0".to_string());
            return;
        }
    };
    let socket = match std::net::TcpListener::bind(SocketAddr::new(ip, config.port)) {
        Ok(socket) => socket,
        Err(error) => {
            runtime.error = Some(format!("远程监工监听失败：{error}"));
            return;
        }
    };
    let bound = socket.local_addr().ok();
    let port = bound.map(|addr| addr.port()).unwrap_or(config.port);
    if socket.set_nonblocking(true).is_err() {
        runtime.error = Some("远程监工监听失败：无法设置非阻塞模式".to_string());
        return;
    }
    let listener = match TcpListener::from_std(socket) {
        Ok(listener) => listener,
        Err(error) => {
            runtime.error = Some(format!("远程监工监听失败：{error}"));
            return;
        }
    };
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let state = Arc::new(ServerState {
        app: app.clone(),
        ctx: (*ctx).clone(),
        config,
        sessions: ctx.remote_console.session_store.clone(),
        thumbnail_cache: ctx.remote_console.thumbnail_cache.clone(),
        limiter: LoginLimiter::new(),
        online: ctx.remote_console.online.clone(),
        shutdown: shutdown_rx,
    });
    runtime.port = Some(port);
    runtime.address = bound;
    runtime.shutdown = Some(shutdown_tx);
    runtime.accept = Some(tokio::spawn(serve(state, listener)));
}

/// 应用启动时按持久化配置决定是否监听。
pub async fn start_if_enabled(app: AppHandle) {
    let enabled = app
        .try_state::<AppContext>()
        .and_then(|ctx| ctx.read(|state| Ok(state.remote_console.enabled)).ok())
        .unwrap_or(false);
    if enabled {
        restart(&app);
    }
}

/// 远程监工的访问基地址：优先使用 Team Server 反向中继地址，其次 `publicBaseUrl`。
pub(crate) fn remote_base(state: &PersistedState) -> String {
    if let Some(base) = crate::relay::relay_remote_base(state) {
        return base;
    }
    let base = state
        .remote_console
        .public_base_url
        .trim()
        .trim_end_matches('/');
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}/remote")
    }
}

/// 告警推送里的远程监工直达链接（中继优先，其次 `publicBaseUrl`）。
pub(crate) fn alert_link(state: &PersistedState, profile_id: &str) -> String {
    if let Some(link) = crate::relay::relay_alert_link(state, profile_id) {
        return link;
    }
    let base = remote_base(state);
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}#/view/{profile_id}")
    }
}

// ---------------------------------------------------------------------------
// Tauri 命令
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_remote_console(app: AppHandle) -> Result<Status, String> {
    build_status(&app)
}

#[tauri::command]
pub async fn save_remote_console(
    app: AppHandle,
    config: RemoteConsoleConfig,
) -> Result<Status, String> {
    let mut config = config;
    config.bind_host = config.bind_host.trim().to_string();
    if config.bind_host.is_empty() {
        config.bind_host = "127.0.0.1".to_string();
    }
    if config.bind_host.parse::<IpAddr>().is_err() {
        return Err("监听地址无效：请填写本机 IPv4 或 0.0.0.0".to_string());
    }
    if config.port == 0 {
        return Err("端口必须在 1-65535 之间".to_string());
    }
    config.public_base_url = config.public_base_url.trim().trim_end_matches('/').to_string();
    if !config.public_base_url.is_empty() {
        let parsed = reqwest::Url::parse(&config.public_base_url)
            .map_err(|_| "公网访问地址格式无效".to_string())?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err("公网访问地址仅支持 http:// 或 https://".to_string());
        }
    }
    if config.access_token.trim().is_empty() {
        config.access_token = new_token();
    }
    config.access_token = config.access_token.trim().to_string();
    let ctx = app.state::<AppContext>();
    ctx.change(|state| {
        state.remote_console = config.clone();
        Ok(())
    })?;
    restart(&app);
    build_status(&app)
}

#[tauri::command]
pub async fn rotate_remote_console_token(app: AppHandle) -> Result<Status, String> {
    let ctx = app.state::<AppContext>();
    ctx.change(|state| {
        state.remote_console.access_token = new_token();
        Ok(())
    })?;
    // 重启服务并清空全部在线会话（旧 Cookie 立刻失效）。
    ctx.remote_console.clear_sessions();
    restart(&app);
    build_status(&app)
}

#[tauri::command]
pub async fn list_network_addresses() -> Result<Vec<NetworkAddress>, String> {
    Ok(detect_network_addresses())
}

#[tauri::command]
pub async fn get_webhook_config(ctx: TauriState<'_, AppContext>) -> Result<WebhookConfig, String> {
    ctx.read(|state| Ok(state.webhook.clone()))
}

#[tauri::command]
pub async fn save_webhook_config(
    ctx: TauriState<'_, AppContext>,
    config: WebhookConfig,
) -> Result<WebhookConfig, String> {
    let mut config = config;
    config.provider = config.provider.trim().to_lowercase();
    if !webhook::PROVIDERS.contains(&config.provider.as_str()) {
        return Err(format!("不支持的推送渠道: {}", config.provider));
    }
    config.url = config.url.trim().to_string();
    config.chat_id = config.chat_id.trim().to_string();
    config.secret = config.secret.trim().to_string();
    if !config.url.is_empty() && !cdp::is_http_url(&config.url) {
        return Err("Webhook 地址必须以 http:// 或 https:// 开头".to_string());
    }
    if config.enabled {
        webhook::validate_config(&config)?;
    }
    ctx.change(|state| {
        state.webhook = config.clone();
        Ok(())
    })?;
    Ok(config)
}

#[tauri::command]
pub async fn test_webhook(app: AppHandle) -> Result<String, String> {
    webhook::send_test(&app).await
}

// ---------------------------------------------------------------------------
// HTTP 服务
// ---------------------------------------------------------------------------

fn json_response(status: StatusCode, value: Value) -> Response {
    let mut response = (status, Json(value)).into_response();
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("no-store"),
    );
    response
}

fn error_response(status: StatusCode, message: impl Into<String>) -> Response {
    json_response(status, json!({ "error": message.into() }))
}

fn auth_error_response(error: AuthError) -> Response {
    match error {
        AuthError::Missing => error_response(StatusCode::UNAUTHORIZED, "未登录或会话已过期，请先登录"),
        AuthError::Invalid => error_response(StatusCode::UNAUTHORIZED, "登录已失效，请重新登录"),
    }
}

/// 统一构造文本帧（兼容 axum/tungstenite 对 Text 负载类型的不同版本）。
fn text_message(value: &Value) -> RemoteMessage {
    RemoteMessage::Text(value.to_string().into())
}

fn check_auth(state: &ServerState, headers: &HeaderMap) -> Result<(), Response> {
    authorize_headers(
        headers,
        &state.config.access_token,
        &state.sessions,
        Instant::now(),
    )
    .map_err(auth_error_response)
}

fn parse_body<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, Response> {
    if body.is_empty() {
        return Err(error_response(StatusCode::BAD_REQUEST, "请求体不能为空"));
    }
    serde_json::from_slice(body).map_err(|_| error_response(StatusCode::BAD_REQUEST, "请求体不是合法 JSON"))
}
















































// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;

