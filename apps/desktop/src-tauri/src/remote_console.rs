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

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SESSION_COOKIE: &str = "xiya_remote";
const SESSION_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// 登录失败限流：窗口 60 秒内最多 8 次失败，超限锁定 60 秒。
const LOGIN_MAX_FAILS: u32 = 8;
const LOGIN_FAIL_WINDOW: Duration = Duration::from_secs(60);
const LOGIN_LOCK: Duration = Duration::from_secs(60);
/// 内嵌到二进制里的移动端单页应用，不依赖 Node/Nginx 或任何 CDN。
const REMOTE_UI: &str = include_str!("remote_ui.html");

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

/// 本机可绑定的 IPv4 地址（供桌面端下拉选择）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkAddress {
    pub address: String,
    pub label: String,
    /// `loopback` | `lan` | `tailscale` | `other`
    pub kind: String,
}

fn new_token() -> String {
    // 两个 UUID v4（各 128 位随机）拼接，约 256 位熵，足够抵抗离线爆破。
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

// ---------------------------------------------------------------------------
// 运行状态与桌面端视图
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct CachedThumbnail {
    jpeg: Bytes,
    captured_at: Instant,
}

#[derive(Clone)]
pub struct Controller {
    inner: Arc<Mutex<Runtime>>,
    /// 全部远程登录会话；重启服务时保留，重置口令时整体清空。
    session_store: Arc<SessionStore>,
    thumbnail_cache: Arc<Mutex<HashMap<String, CachedThumbnail>>>,
    pub(crate) online: Arc<AtomicUsize>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Runtime::default())),
            session_store: Arc::new(SessionStore::new()),
            thumbnail_cache: Arc::new(Mutex::new(HashMap::new())),
            online: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[derive(Default)]
struct Runtime {
    port: Option<u16>,
    /// 实际绑定的套接字地址（含监听 IP），供反向中继选择正确目标。
    address: Option<SocketAddr>,
    accept: Option<JoinHandle<()>>,
    error: Option<String>,
    shutdown: Option<watch::Sender<bool>>,
}

impl Controller {
    pub fn stop(&self) {
        if let Ok(mut runtime) = self.inner.lock() {
            runtime.stop();
        }
    }

    /// 本机访问远程监工服务的实际目标地址：`ip:port`。
    ///
    /// 监听 `0.0.0.0`（所有网卡）时，本机回环访问使用 `127.0.0.1:{port}`；
    /// 监听具体网卡地址时直接使用该地址，避免反向中继误连回环导致 502。
    pub(crate) fn local_target(&self) -> Option<String> {
        let runtime = self.inner.lock().ok()?;
        runtime.address.map(target_from_addr)
    }

    /// 清空全部远程登录会话（重置口令 / 主动登出全部设备）。
    pub fn clear_sessions(&self) {
        self.session_store.clear();
    }
}

impl Runtime {
    fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = self.accept.take() {
            task.abort();
        }
        self.port = None;
        self.address = None;
    }
}

/// 把监听套接字地址转换为本机访问目标：未指定 IP（0.0.0.0 / ::）时退回回环。
fn target_from_addr(addr: SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        format!("127.0.0.1:{}", addr.port())
    } else {
        addr.to_string()
    }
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

// ---------------------------------------------------------------------------
// 会话与登录限流（纯逻辑，便于单测）
// ---------------------------------------------------------------------------

pub(crate) struct SessionStore {
    inner: Mutex<HashMap<String, Instant>>,
}

impl SessionStore {
    fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn create(&self, now: Instant) -> String {
        let sid = new_token();
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.retain(|_, expires| *expires > now);
            sessions.insert(sid.clone(), now + SESSION_TTL);
        }
        sid
    }

    fn validate(&self, sid: &str, now: Instant) -> bool {
        let Ok(mut sessions) = self.inner.lock() else {
            return false;
        };
        sessions.retain(|_, expires| *expires > now);
        sessions.get(sid).is_some_and(|expires| *expires > now)
    }

    fn remove(&self, sid: &str) {
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.remove(sid);
        }
    }

    fn clear(&self) {
        if let Ok(mut sessions) = self.inner.lock() {
            sessions.clear();
        }
    }
}

#[derive(Default)]
struct Attempts {
    fails: u32,
    window_start: Option<Instant>,
    locked_until: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LimiterKey {
    Direct(IpAddr),
    Relay(IpAddr),
}

impl From<IpAddr> for LimiterKey {
    fn from(ip: IpAddr) -> Self {
        Self::Direct(ip)
    }
}

pub(crate) fn extract_client_limiter_key(peer: IpAddr, headers: &HeaderMap) -> LimiterKey {
    if peer.is_loopback()
        && headers
            .get("x-xiya-relay-via")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "1")
    {
        let client_ip = headers
            .get("x-xiya-relay-client-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
            .unwrap_or(peer);
        return LimiterKey::Relay(client_ip);
    }
    LimiterKey::Direct(peer)
}

pub(crate) struct LoginLimiter {
    inner: Mutex<HashMap<LimiterKey, Attempts>>,
}

impl LoginLimiter {
    fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn prune_stale(attempts: &mut HashMap<LimiterKey, Attempts>, now: Instant) {
        if attempts.len() <= 512 {
            return;
        }
        attempts.retain(|_, entry| {
            entry.locked_until.is_some_and(|until| until > now)
                || entry
                    .window_start
                    .is_some_and(|started| now.duration_since(started) < LOGIN_FAIL_WINDOW)
        });
    }

    /// 返回剩余锁定秒数；`None` 表示当前可以尝试。
    fn locked_seconds(&self, key: impl Into<LimiterKey>, now: Instant) -> Option<u64> {
        let key = key.into();
        let Ok(mut attempts) = self.inner.lock() else {
            return None;
        };
        Self::prune_stale(&mut attempts, now);
        let entry = attempts.entry(key).or_default();
        match entry.locked_until {
            Some(until) if until > now => Some((until - now).as_secs().max(1)),
            Some(_) => {
                entry.locked_until = None;
                entry.fails = 0;
                entry.window_start = None;
                None
            }
            None => None,
        }
    }

    /// 记录一次失败；首次触发锁定时返回锁定秒数。
    fn record_failure(&self, key: impl Into<LimiterKey>, now: Instant) -> Option<u64> {
        let key = key.into();
        let Ok(mut attempts) = self.inner.lock() else {
            return None;
        };
        Self::prune_stale(&mut attempts, now);
        let entry = attempts.entry(key).or_default();
        if entry.locked_until.is_some_and(|until| until > now) {
            return entry
                .locked_until
                .map(|until| (until - now).as_secs().max(1));
        }
        match entry.window_start {
            Some(started) if now.duration_since(started) < LOGIN_FAIL_WINDOW => {
                entry.fails += 1;
            }
            _ => {
                entry.fails = 1;
                entry.window_start = Some(now);
            }
        }
        if entry.fails >= LOGIN_MAX_FAILS {
            entry.locked_until = Some(now + LOGIN_LOCK);
            entry.fails = 0;
            entry.window_start = None;
            return Some(LOGIN_LOCK.as_secs());
        }
        None
    }

    fn record_success(&self, key: impl Into<LimiterKey>) {
        let key = key.into();
        if let Ok(mut attempts) = self.inner.lock() {
            attempts.remove(&key);
        }
    }
}

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let mut pair = part.trim().splitn(2, '=');
        let name = pair.next()?.trim();
        if name == SESSION_COOKIE {
            return pair.next().map(|value| value.trim().to_string());
        }
    }
    None
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let token = value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("bearer "))?;
    Some(token.trim().to_string())
}

fn tokens_match(provided: &str, expected: &str) -> bool {
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthError {
    Missing,
    Invalid,
}

pub(crate) fn verify_post_csrf(headers: &HeaderMap) -> Result<(), String> {
    if bearer_token(headers).is_some() {
        return Ok(());
    }
    let has_xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("XiyaRemote"));
    if has_xhr {
        Ok(())
    } else {
        Err("缺少安全请求头，已拦截跨站请求".to_string())
    }
}

pub(crate) fn verify_ws_origin(peer: IpAddr, headers: &HeaderMap) -> Result<(), String> {
    if bearer_token(headers).is_some() && headers.get(axum::http::header::ORIGIN).is_none() {
        return Ok(());
    }
    let raw_origin = headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少 Origin 请求头，已拒绝 WebSocket 连接".to_string())?;
    let origin_url =
        reqwest::Url::parse(raw_origin).map_err(|_| "Origin 格式无效".to_string())?;
    let origin_host = origin_url
        .host_str()
        .ok_or_else(|| "Origin 缺少主机名".to_string())?;
    let via_relay = peer.is_loopback()
        && headers
            .get("x-xiya-relay-via")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "1");
    let raw_host = if via_relay {
        headers
            .get("x-xiya-forwarded-host")
            .or_else(|| headers.get(axum::http::header::HOST))
    } else {
        headers.get(axum::http::header::HOST)
    }
    .and_then(|v| v.to_str().ok())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .ok_or_else(|| "缺少 Host 请求头，已拒绝 WebSocket 连接".to_string())?;
    let target_url = reqwest::Url::parse(&format!("http://{raw_host}"))
        .map_err(|_| "Host 格式无效".to_string())?;
    let target_host = target_url
        .host_str()
        .ok_or_else(|| "Host 缺少主机名".to_string())?;
    if !origin_host.eq_ignore_ascii_case(target_host) {
        return Err("WebSocket Origin 与访问域名不一致，已拦截跨站连接".to_string());
    }
    if let Some(target_port) = target_url.port() {
        if origin_url.port_or_known_default() != Some(target_port) {
            return Err("WebSocket Origin 端口与访问端口不一致，已拦截跨站连接".to_string());
        }
    } else if origin_url.port().is_some() {
        return Err("WebSocket Origin 包含额外端口，已拦截跨站连接".to_string());
    }
    Ok(())
}

/// 校验 `Authorization: Bearer <accessToken>` 或 `xiya_remote` 会话 Cookie。
pub(crate) fn authorize_headers(
    headers: &HeaderMap,
    token: &str,
    sessions: &SessionStore,
    now: Instant,
) -> Result<(), AuthError> {
    if let Some(bearer) = bearer_token(headers) {
        return if tokens_match(&bearer, token) {
            Ok(())
        } else {
            Err(AuthError::Invalid)
        };
    }
    match session_cookie(headers) {
        Some(sid) if sessions.validate(&sid, now) => Ok(()),
        Some(_) => Err(AuthError::Invalid),
        None => Err(AuthError::Missing),
    }
}

// ---------------------------------------------------------------------------
// Screencast 帧处理 / 坐标与 URL 校验（纯逻辑）
// ---------------------------------------------------------------------------

/// 记录投屏帧与 ack，确保每帧都回发 `Page.screencastFrameAck`（否则 Chrome 会停推）。
#[derive(Default)]
pub(crate) struct ScreencastState {
    pub frames: u64,
    pub acks: u64,
    pub last_session_id: Option<i64>,
    pub last_frame: Option<(u32, u32)>,
}

const XYF1_MAGIC: &[u8; 4] = b"XYF1";
const XYF1_FLAG_STILL_HQ: u8 = 0x01;

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn encode_xyf1_frame(
    still_hq: bool,
    width: u32,
    height: u32,
    ts_ms: u64,
    jpeg: &[u8],
) -> Bytes {
    let flags = if still_hq { XYF1_FLAG_STILL_HQ } else { 0 };
    let w = width.clamp(1, u16::MAX as u32) as u16;
    let h = height.clamp(1, u16::MAX as u32) as u16;
    let mut buf = Vec::with_capacity(20 + jpeg.len());
    buf.extend_from_slice(XYF1_MAGIC);
    buf.push(flags);
    buf.extend_from_slice(&[0u8; 3]);
    buf.extend_from_slice(&w.to_be_bytes());
    buf.extend_from_slice(&h.to_be_bytes());
    buf.extend_from_slice(&ts_ms.to_be_bytes());
    buf.extend_from_slice(jpeg);
    Bytes::from(buf)
}

impl ScreencastState {
    /// 处理一条 `Page.screencastFrame` 事件：返回 `(ack params, 要转发给远程端的 frame 消息)`。
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn handle_frame(&mut self, params: &Value) -> Result<(Value, Value), String> {
        let data = params
            .get("data")
            .and_then(Value::as_str)
            .filter(|data| !data.is_empty())
            .ok_or_else(|| "CDP 帧缺少 data 字段".to_string())?;
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_i64)
            .ok_or_else(|| "CDP 帧缺少 sessionId".to_string())?;
        let metadata = params
            .get("metadata")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let device_width = metadata
            .get("deviceWidth")
            .and_then(Value::as_u64)
            .unwrap_or(1280)
            .clamp(1, 100_000) as u32;
        let device_height = metadata
            .get("deviceHeight")
            .and_then(Value::as_u64)
            .unwrap_or(800)
            .clamp(1, 100_000) as u32;
        self.frames += 1;
        self.acks += 1;
        let seq = self.frames;
        self.last_session_id = Some(session_id);
        self.last_frame = Some((device_width, device_height));
        Ok((
            json!({ "sessionId": session_id }),
            json!({
                "type": "frame",
                "seq": seq,
                "data": data,
                "deviceWidth": device_width,
                "deviceHeight": device_height,
                "pageScaleFactor": metadata.get("pageScaleFactor").cloned().unwrap_or(json!(1.0)),
                "offsetTop": metadata.get("offsetTop").cloned().unwrap_or(json!(0.0)),
            }),
        ))
    }

    /// 处理一条 `Page.screencastFrame` 事件并直接编码为 `XYF1` 二进制帧。
    pub fn handle_frame_binary(
        &mut self,
        params: &Value,
    ) -> Result<(Value, Bytes, (u32, u32)), String> {
        let data = params
            .get("data")
            .and_then(Value::as_str)
            .filter(|data| !data.is_empty())
            .ok_or_else(|| "CDP 帧缺少 data 字段".to_string())?;
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_i64)
            .ok_or_else(|| "CDP 帧缺少 sessionId".to_string())?;
        let jpeg = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "CDP 帧 JPEG base64 解码失败".to_string())?;
        let metadata = params.get("metadata");
        let device_width = metadata
            .and_then(|m| m.get("deviceWidth"))
            .and_then(Value::as_u64)
            .unwrap_or(1280)
            .clamp(1, u16::MAX as u64) as u32;
        let device_height = metadata
            .and_then(|m| m.get("deviceHeight"))
            .and_then(Value::as_u64)
            .unwrap_or(800)
            .clamp(1, u16::MAX as u64) as u32;
        self.frames += 1;
        self.acks += 1;
        self.last_session_id = Some(session_id);
        self.last_frame = Some((device_width, device_height));
        let xyf1 = encode_xyf1_frame(false, device_width, device_height, current_unix_ms(), &jpeg);
        Ok((json!({ "sessionId": session_id }), xyf1, (device_width, device_height)))
    }
}

const DEFAULT_SCREENCAST_QUALITY: u8 = 65;
const DEFAULT_SCREENCAST_MAX_WIDTH: u32 = 1280;
const DEFAULT_SCREENCAST_MAX_FPS: u8 = 12;
const SCREENCAST_MAX_HEIGHT_MIN: u32 = 800;
const SCREENCAST_MAX_HEIGHT_MAX: u32 = 2200;
#[cfg_attr(not(test), allow(dead_code))]
const SCREENCAST_MAX_IN_FLIGHT: u64 = 2;
#[cfg_attr(not(test), allow(dead_code))]
const SCREENCAST_STALL_TIMEOUT: Duration = Duration::from_millis(1500);
#[allow(dead_code)]
const SCREENCAST_FLUSH_TICK: Duration = Duration::from_millis(30);
const WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);
const STILL_IDLE_DEBOUNCE_MS: u64 = 480;
const STILL_REFILL_MAX_QUALITY: u8 = 88;
const STILL_CAPTURE_QUALITY: u8 = 90;
const MAX_PASTE_BYTES: usize = 64 * 1024;
const THUMBNAIL_TTL: Duration = Duration::from_secs(3);
const OVERVIEW_CDP_TIMEOUT: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreencastConfig {
    pub quality: u8,
    pub max_width: u32,
    pub max_height: Option<u32>,
    pub max_fps: u8,
    pub every_nth_frame: u8,
}

impl ScreencastConfig {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_query(quality: Option<u8>, max_width: Option<u32>, max_fps: Option<u8>) -> Self {
        Self::from_query_full(quality, max_width, None, max_fps, None)
    }

    pub fn from_query_full(
        quality: Option<u8>,
        max_width: Option<u32>,
        max_height: Option<u32>,
        max_fps: Option<u8>,
        every_nth_frame: Option<u8>,
    ) -> Self {
        Self {
            quality: quality.unwrap_or(DEFAULT_SCREENCAST_QUALITY).clamp(20, 95),
            max_width: max_width.unwrap_or(DEFAULT_SCREENCAST_MAX_WIDTH).clamp(320, 3840),
            max_height: max_height.map(|h| h.clamp(SCREENCAST_MAX_HEIGHT_MIN, SCREENCAST_MAX_HEIGHT_MAX)),
            max_fps: max_fps.unwrap_or(DEFAULT_SCREENCAST_MAX_FPS).clamp(2, 30),
            every_nth_frame: every_nth_frame.unwrap_or(1).clamp(1, 5),
        }
    }

    pub fn apply_configure(&mut self, command: &Value) {
        if let Some(quality) = command.get("quality").and_then(Value::as_u64) {
            self.quality = quality.clamp(20, 95) as u8;
        }
        if let Some(max_width) = command.get("maxWidth").and_then(Value::as_u64) {
            self.max_width = max_width.clamp(320, 3840) as u32;
        }
        if let Some(max_height) = command.get("maxHeight").and_then(Value::as_u64) {
            self.max_height = Some(
                (max_height as u32).clamp(SCREENCAST_MAX_HEIGHT_MIN, SCREENCAST_MAX_HEIGHT_MAX),
            );
        }
        if let Some(max_fps) = command.get("maxFps").and_then(Value::as_u64) {
            self.max_fps = max_fps.clamp(2, 30) as u8;
        }
        if let Some(every_nth) = command.get("everyNthFrame").and_then(Value::as_u64) {
            self.every_nth_frame = every_nth.clamp(1, 5) as u8;
        }
    }

    pub fn effective_max_height(self, viewport_height: u32) -> u32 {
        self.max_height
            .unwrap_or(viewport_height)
            .clamp(SCREENCAST_MAX_HEIGHT_MIN, SCREENCAST_MAX_HEIGHT_MAX)
    }

    #[allow(dead_code)]
    pub fn min_frame_interval(self) -> Duration {
        Duration::from_millis(1000 / self.max_fps.clamp(2, 30) as u64)
    }
}

/// 弱网零膨胀帧调度器：始终只保留最新一帧，按帧率上限与客户端 ACK 窗口放行。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct ScreencastPacer {
    pub client_acked_seq: u64,
    pub last_sent_seq: u64,
    pub pending_frame: Option<Value>,
    pub min_frame_interval: Duration,
    pub last_sent_at: Option<Instant>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl ScreencastPacer {
    pub fn new(min_frame_interval: Duration) -> Self {
        Self {
            client_acked_seq: 0,
            last_sent_seq: 0,
            pending_frame: None,
            min_frame_interval,
            last_sent_at: None,
        }
    }

    #[allow(dead_code)]
    pub fn set_min_frame_interval(&mut self, interval: Duration) {
        self.min_frame_interval = interval;
    }

    pub fn push_frame(&mut self, frame: Value) {
        self.pending_frame = Some(frame);
    }

    pub fn ack(&mut self, seq: u64) {
        self.client_acked_seq = self.client_acked_seq.max(seq.min(self.last_sent_seq));
    }

    pub fn can_send(&self, now: Instant) -> bool {
        let interval_ok = match self.last_sent_at {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= self.min_frame_interval,
        };
        if !interval_ok {
            return false;
        }
        let in_flight = self.last_sent_seq.saturating_sub(self.client_acked_seq);
        if in_flight < SCREENCAST_MAX_IN_FLIGHT {
            return true;
        }
        self.last_sent_at
            .is_some_and(|last| now.saturating_duration_since(last) >= SCREENCAST_STALL_TIMEOUT)
    }

    pub fn try_flush(&mut self, now: Instant) -> Option<Value> {
        if self.pending_frame.is_none() || !self.can_send(now) {
            return None;
        }
        let mut frame = self.pending_frame.take()?;
        self.last_sent_seq += 1;
        frame["seq"] = json!(self.last_sent_seq);
        self.last_sent_at = Some(now);
        Some(frame)
    }
}

pub(crate) fn pong_for_ping(command: &Value) -> Value {
    let ts = command.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
    json!({ "type": "pong", "ts": ts })
}

/// 把远程端归一化/视口坐标 clamp 到页面可视区域内（NaN 视为 0）。
pub(crate) fn clamp_point(x: f64, y: f64, width: u32, height: u32) -> (f64, f64) {
    let max_x = (width.max(1) as f64 - 1.0).max(0.0);
    let max_y = (height.max(1) as f64 - 1.0).max(0.0);
    (x.max(0.0).min(max_x), y.max(0.0).min(max_y))
}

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
// 本机 IPv4 探测
// ---------------------------------------------------------------------------

/// 根据 IPv4 地址段判断用途（供 UI 标注与安全提示）。
pub(crate) fn classify_ip(ip: &str) -> &'static str {
    let Ok(address) = ip.parse::<Ipv4Addr>() else {
        return "other";
    };
    if address.is_loopback() {
        return "loopback";
    }
    let octets = address.octets();
    // Tailscale 使用 100.64.0.0/10（CGNAT 段）。
    if octets[0] == 100 && (64..=127).contains(&octets[1]) {
        return "tailscale";
    }
    let lan = octets[0] == 10
        || (octets[0] == 172 && (16..=31).contains(&octets[1]))
        || (octets[0] == 192 && octets[1] == 168);
    if lan {
        "lan"
    } else {
        "other"
    }
}

#[cfg(windows)]
unsafe fn utf16_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf16_lossy(slice).trim().to_string()
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn is_virtual_adapter(alias: &str) -> bool {
    let lower = alias.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("tailscale") || lower.contains("zerotier") {
        return false;
    }
    const VIRTUAL_PATTERNS: &[&str] = &[
        "karing",
        "clash",
        "mihomo",
        "sing-box",
        "v2ray",
        "nekobox",
        "wintun",
        "tap-windows",
        "tun",
        "wsl",
        "hyper-v",
        "vethernet",
        "vmware",
        "virtualbox",
        "docker",
        "bluetooth",
        "蓝牙",
        "npcap",
    ];
    VIRTUAL_PATTERNS.iter().any(|pattern| lower.contains(pattern))
}

fn kind_priority(kind: &str) -> u8 {
    match kind {
        "loopback" => 0,
        "tailscale" => 1,
        "lan" => 2,
        "other" => 3,
        "virtual" => 4,
        _ => 5,
    }
}

#[cfg(any(windows, test))]
fn push_detected_address(found: &mut Vec<NetworkAddress>, address: &str, alias: &str) {
    let mut kind = classify_ip(address);
    if kind != "loopback"
        && is_virtual_adapter(alias)
        && !alias.to_ascii_lowercase().contains("tailscale")
    {
        kind = "virtual";
    }
    let prefix = match kind {
        "loopback" => "本机",
        "lan" => "局域网",
        "tailscale" => "Tailscale",
        "virtual" => "虚拟网卡",
        _ => "其他网卡",
    };
    let label = if alias.is_empty() {
        format!("{prefix} {address}")
    } else {
        format!("{prefix} {address}（{alias}）")
    };
    if !found.iter().any(|item| item.address == address) {
        found.push(NetworkAddress {
            address: address.to_string(),
            label,
            kind: kind.to_string(),
        });
    }
}

#[cfg(windows)]
fn detect_windows_ipv4_adapters(found: &mut Vec<NetworkAddress>) {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    // 8 字节对齐缓冲区以满足 IP_ADAPTER_ADDRESSES_LH 对齐要求。
    let mut buf: Vec<u64> = Vec::new();
    let mut status = ERROR_BUFFER_OVERFLOW;

    for _ in 0..4 {
        let words = (size as usize).div_ceil(8);
        buf.resize(words.max(1), 0);
        let mut actual_size = (buf.len() * 8) as u32;
        status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut actual_size,
            )
        };
        if status != ERROR_BUFFER_OVERFLOW {
            break;
        }
        size = actual_size.max(size.saturating_mul(2));
    }

    if status != NO_ERROR || buf.is_empty() {
        return;
    }

    let mut adapter = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !adapter.is_null() {
        let node = unsafe { &*adapter };
        if node.OperStatus == IfOperStatusUp {
            let alias = unsafe { utf16_ptr_to_string(node.FriendlyName) };
            let mut unicast = node.FirstUnicastAddress;
            while !unicast.is_null() {
                let uaddr = unsafe { &*unicast };
                let lp_sockaddr = uaddr.Address.lpSockaddr;
                if !lp_sockaddr.is_null()
                    && (uaddr.Address.iSockaddrLength as usize)
                        >= std::mem::size_of::<SOCKADDR_IN>()
                    && unsafe { (*lp_sockaddr).sa_family } == AF_INET
                {
                    let sa = lp_sockaddr as *const SOCKADDR_IN;
                    let octets = unsafe { (*sa).sin_addr.S_un.S_addr.to_ne_bytes() };
                    let ip = Ipv4Addr::from(octets);
                    if !ip.is_link_local() {
                        let address = ip.to_string();
                        push_detected_address(found, &address, &alias);
                    }
                }
                unicast = uaddr.Next;
            }
        }
        adapter = node.Next;
    }
}

fn detect_addresses_uncached() -> Vec<NetworkAddress> {
    let mut found: Vec<NetworkAddress> = Vec::new();
    #[cfg(windows)]
    detect_windows_ipv4_adapters(&mut found);
    let has_real_interface = found
        .iter()
        .any(|item| item.kind == "tailscale" || item.kind == "lan");
    if !has_real_interface {
        if let Ok(socket) = std::net::UdpSocket::bind(("0.0.0.0", 0)) {
            if socket.connect(("8.8.8.8", 80)).is_ok() {
                if let Ok(local) = socket.local_addr() {
                    let address = local.ip().to_string();
                    if !found.iter().any(|item| item.address == address) {
                        let kind = classify_ip(&address);
                        let prefix = match kind {
                            "loopback" => "本机",
                            "tailscale" => "Tailscale",
                            "lan" => "局域网",
                            _ => "其他网卡",
                        };
                        found.push(NetworkAddress {
                            label: format!("{prefix} {address}"),
                            kind: kind.to_string(),
                            address,
                        });
                    }
                }
            }
        }
    }
    if !found.iter().any(|item| item.kind == "loopback") {
        found.insert(
            0,
            NetworkAddress {
                address: "127.0.0.1".to_string(),
                label: "本机 127.0.0.1".to_string(),
                kind: "loopback".to_string(),
            },
        );
    }
    found.sort_by_key(|item| kind_priority(&item.kind));
    found
}

/// 本机 IPv4 列表缓存 15 秒，避免高频刷新时重复枚举网卡。
pub fn detect_network_addresses() -> Vec<NetworkAddress> {
    type Cache = Mutex<Option<(Instant, Vec<NetworkAddress>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(cache) = cache.lock() {
        if let Some((stamp, addresses)) = cache.as_ref() {
            if stamp.elapsed() < Duration::from_secs(15) && !addresses.is_empty() {
                return addresses.clone();
            }
        }
    }
    let addresses = detect_addresses_uncached();
    if let Ok(mut cache) = cache.lock() {
        *cache = Some((Instant::now(), addresses.clone()));
    }
    addresses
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

async fn post_csrf_middleware(
    request: axum::http::Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    if let Err(reason) = verify_post_csrf(request.headers()) {
        return error_response(StatusCode::FORBIDDEN, reason);
    }
    next.run(request).await
}

async fn serve(state: Arc<ServerState>, listener: TcpListener) {
    use axum::serve::ListenerExt as _;
    let csrf_posts = Router::new()
        .route("/remote/api/logout", post(api_logout))
        .route("/remote/api/profiles/{id}/launch", post(api_launch))
        .route("/remote/api/profiles/{id}/close", post(api_close))
        .route("/remote/api/profiles/{id}/takeover", post(api_takeover))
        .route("/remote/api/profiles/{id}/navigate", post(api_navigate))
        .route("/remote/api/profiles/{id}/reload", post(api_reload))
        .route("/remote/api/profiles/{id}/back", post(api_back))
        .route("/remote/api/profiles/{id}/forward", post(api_forward))
        .route("/remote/api/profiles/{id}/tabs/new", post(api_tab_new))
        .route("/remote/api/profiles/{id}/tabs/close", post(api_tab_close))
        .route("/remote/api/cookie-bot/stop", post(api_cookie_bot_stop))
        .route_layer(axum::middleware::from_fn(post_csrf_middleware));
    let router = Router::new()
        .route("/remote", get(index_page))
        .route("/remote/", get(index_page))
        .route("/remote/api/login", post(api_login))
        .route("/remote/api/overview", get(api_overview))
        .route("/remote/api/profiles", get(api_profiles))
        .route("/remote/api/profiles/{id}/targets", get(api_targets))
        .route("/remote/api/profiles/{id}/thumbnail", get(api_thumbnail))
        .route("/remote/api/profiles/{id}/credentials", get(api_credentials))
        .route("/remote/ws/screencast/{id}", get(ws_screencast))
        .merge(csrf_posts)
        .fallback(|| async { error_response(StatusCode::NOT_FOUND, "接口不存在") })
        .with_state(state);
    let listener = listener.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    if let Err(error) = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    {
        eprintln!("远程监工服务已退出：{error}");
    }
}

async fn index_page() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/html; charset=utf-8")
        .header("cache-control", "no-store")
        .body(Body::from(REMOTE_UI))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "页面加载失败"))
}

async fn api_login(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = Instant::now();
    let limiter_key = extract_client_limiter_key(addr.ip(), &headers);
    if let Some(retry) = state.limiter.locked_seconds(limiter_key, now) {
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "尝试过于频繁，请稍后再试", "retryAfterSeconds": retry }),
        );
    }
    #[derive(Deserialize)]
    struct LoginBody {
        token: String,
    }
    let body: LoginBody = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    if tokens_match(body.token.trim(), &state.config.access_token) {
        state.limiter.record_success(limiter_key);
        let sid = state.sessions.create(now);
        let cookie = format!(
            "{SESSION_COOKIE}={sid}; HttpOnly; SameSite=Strict; Path=/remote; Max-Age={}",
            SESSION_TTL.as_secs()
        );
        let mut response = json_response(StatusCode::OK, json!({ "ok": true }));
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().insert(SET_COOKIE, value);
        }
        return response;
    }
    if let Some(retry) = state.limiter.record_failure(limiter_key, now) {
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "尝试过于频繁，请稍后再试", "retryAfterSeconds": retry }),
        );
    }
    error_response(StatusCode::UNAUTHORIZED, "口令错误")
}

async fn api_logout(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(sid) = session_cookie(&headers) {
        state.sessions.remove(&sid);
    }
    let mut response = json_response(StatusCode::OK, json!({ "ok": true }));
    let clear = format!(
        "{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/remote; Max-Age=0"
    );
    if let Ok(value) = HeaderValue::from_str(&clear) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    response
}

async fn fetch_active_tab_info(client: &reqwest::Client, cdp_port: u16) -> Option<(String, String)> {
    let response = client
        .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    let targets = targets_from_list(&bytes).ok()?;
    let first = targets.first()?;
    let title = first.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let url = first.get("url").and_then(Value::as_str).unwrap_or("").to_string();
    Some((title, url))
}

async fn build_profiles_payload(state: &ServerState) -> Vec<Value> {
    let sessions = list_running_sessions(&state.ctx.sessions).await;
    let tab_client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(OVERVIEW_CDP_TIMEOUT)
        .build()
        .ok();
    let tab_futures = sessions.iter().filter_map(|view| {
        if view.mode != "agent" {
            return None;
        }
        let port = view.cdp_port?;
        let client = tab_client.as_ref()?.clone();
        let profile_id = view.profile_id.clone();
        Some(async move {
            let info = fetch_active_tab_info(&client, port).await;
            (profile_id, info)
        })
    });
    let tab_results: HashMap<String, (String, String)> = futures_util::future::join_all(tab_futures)
        .await
        .into_iter()
        .filter_map(|(id, info)| info.map(|v| (id, v)))
        .collect();

    state
        .ctx
        .read(|persisted| {
            let profiles: Vec<Value> = persisted
                .profiles
                .iter()
                .map(|profile| {
                    let running = sessions.iter().find(|view| view.profile_id == profile.id);
                    let proxy_label = profile
                        .proxy_id
                        .as_ref()
                        .and_then(|proxy_id| persisted.proxies.iter().find(|proxy| &proxy.id == proxy_id))
                        .map(|proxy| format!("{}:{}", proxy.host, proxy.port))
                        .unwrap_or_default();
                    let is_agent = running.is_some_and(|view| view.mode == "agent" && view.cdp_port.is_some());
                    let tab = tab_results.get(&profile.id);
                    json!({
                        "id": profile.id,
                        "name": profile.name,
                        "group": profile.group,
                        "platform": profile.platform,
                        "startUrl": profile.start_url,
                        "running": running.is_some(),
                        "mode": running.map(|view| view.mode.clone()),
                        "cdpPort": running.and_then(|view| view.cdp_port),
                        "needsHuman": running.map(|view| view.needs_human).unwrap_or(false),
                        "proxyLabel": proxy_label,
                        "supported": true,
                        "activeTitle": tab.map(|(title, _)| title.as_str()),
                        "activeUrl": tab.map(|(_, url)| url.as_str()),
                        "hasThumbnail": is_agent,
                    })
                })
                .collect();
            Ok(profiles)
        })
        .unwrap_or_default()
}

async fn api_overview(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let payload = build_profiles_payload(&state).await;
    let cookie_bot = crate::cookie_bot::snapshot_shared(&state.app.state::<crate::cookie_bot::CookieBotManager>());
    json_response(
        StatusCode::OK,
        json!({
            "host": {
                "title": "Xiya Browser",
                "version": VERSION,
                "bindHost": state.config.bind_host,
                "port": state.config.port,
                "online": state.online.load(Ordering::SeqCst),
                "allowCredentialCopy": state.config.allow_credential_copy,
                "accessUrl": access_url(&state.config, state.config.port),
            },
            "profiles": payload,
            "cookieBot": {
                "running": cookie_bot.running,
                "mode": cookie_bot.mode,
                "current": cookie_bot.current,
                "logs": cookie_bot.logs.iter().rev().take(5).cloned().collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>(),
            },
        }),
    )
}

async fn api_profiles(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let payload = build_profiles_payload(&state).await;
    json_response(StatusCode::OK, json!({ "profiles": payload }))
}

fn profile_not_found(id: &str) -> Response {
    error_response(StatusCode::BAD_REQUEST, format!("找不到环境: {id}"))
}

async fn api_launch(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    _body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    match crate::launch_profile_with_options(&state.ctx, profile_id.clone(), Some("agent".to_string()), true)
        .await
        .map_err(String::from)
    {
        Ok(view) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(
                StatusCode::OK,
                json!({
                    "profileId": view.profile_id,
                    "mode": view.mode,
                    "pid": view.pid,
                    "cdpPort": view.cdp_port,
                    "wsEndpoint": view.ws_endpoint,
                    "status": "running",
                }),
            )
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn api_close(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    match crate::close_profile_in(&state.ctx, profile_id.clone()).await {
        Ok(closed) => {
            if let Ok(mut cache) = state.thumbnail_cache.lock() {
                cache.remove(&profile_id);
            }
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(StatusCode::OK, json!({ "closed": closed }))
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn api_takeover(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Deserialize)]
    struct TakeoverBody {
        #[serde(rename = "needsHuman")]
        needs_human: bool,
    }
    let body: TakeoverBody = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let sessions = list_running_sessions(&state.ctx.sessions).await;
    let Some(view) = sessions.iter().find(|view| view.profile_id == profile_id) else {
        return profile_not_found(&profile_id);
    };
    let pid = view.pid;
    match crate::set_session_takeover_in(&state.app, &state.ctx, &profile_id, pid, body.needs_human)
        .await
    {
        Ok(()) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "needsHuman": body.needs_human }),
            )
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn fetch_targets_json(cdp_port: u16) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
        .send()
        .await
        .map_err(|_| "浏览器暂未提供标签页列表".to_string())?;
    if !response.status().is_success() {
        return Err("浏览器未返回标签页列表".to_string());
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| "读取标签页列表超时".to_string())?;
    Ok(bytes.to_vec())
}

async fn page_ws_for(
    ctx: &AppContext,
    profile_id: &str,
    target_id: Option<&str>,
) -> Result<String, String> {
    let port = active_agent_port(&ctx.sessions, profile_id).await?;
    if let Some(target_id) = target_id.filter(|id| !id.is_empty()) {
        let listing = fetch_targets_json(port).await?;
        page_ws_from_targets(&listing, target_id)
    } else {
        cdp::wait_page_ws(port, cdp::DEFAULT_CDP_TIMEOUT).await
    }
}

fn jpeg_response(jpeg: Bytes) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "image/jpeg")
        .header(CACHE_CONTROL, "private, max-age=2")
        .body(Body::from(jpeg))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "缩略图响应构建失败"))
}

async fn api_thumbnail(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Ok(mut cache) = state.thumbnail_cache.lock() {
        cache.retain(|_, entry| entry.captured_at.elapsed() < THUMBNAIL_TTL);
        if let Some(cached) = cache.get(&profile_id) {
            return jpeg_response(cached.jpeg.clone());
        }
    }
    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::NOT_FOUND, error),
    };
    let ws_url = match cdp::wait_page_ws(port, Duration::from_millis(800)).await {
        Ok(ws_url) => ws_url,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let capture = async {
        let mut client = cdp::CdpClient::connect(&ws_url).await?;
        let result = client
            .call(
                "Page.captureScreenshot",
                json!({
                    "format": "jpeg",
                    "quality": 55,
                    "optimizeForSpeed": true,
                }),
            )
            .await?;
        let data = result
            .get("data")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "浏览器未返回缩略图数据".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "缩略图解码失败".to_string())?;
        Ok::<Bytes, String>(Bytes::from(bytes))
    };
    let jpeg = match tokio::time::timeout(Duration::from_millis(2500), capture).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(error)) => return error_response(StatusCode::BAD_GATEWAY, error),
        Err(_) => return error_response(StatusCode::GATEWAY_TIMEOUT, "获取缩略图超时"),
    };
    if let Ok(mut cache) = state.thumbnail_cache.lock() {
        cache.insert(
            profile_id,
            CachedThumbnail {
                jpeg: jpeg.clone(),
                captured_at: Instant::now(),
            },
        );
    }
    jpeg_response(jpeg)
}

async fn api_targets(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    match fetch_targets_json(port).await.and_then(|listing| targets_from_list(&listing)) {
        Ok(targets) => json_response(StatusCode::OK, json!({ "targets": targets })),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

#[derive(Default, Deserialize)]
struct PageCommandBody {
    #[serde(default)]
    url: String,
    #[serde(default, rename = "targetId")]
    target_id: Option<String>,
}

async fn read_page_command(body: &Bytes, require_url: bool) -> Result<PageCommandBody, Response> {
    if body.is_empty() {
        return Ok(PageCommandBody::default());
    }
    let parsed: PageCommandBody = parse_body(body)?;
    if require_url {
        validate_navigate_url(&parsed.url).map_err(|error| error_response(StatusCode::BAD_REQUEST, error))?;
    }
    Ok(parsed)
}

async fn run_page_command(
    state: &Arc<ServerState>,
    profile_id: &str,
    page: &PageCommandBody,
    command: &'static str,
) -> Response {
    let ws_url = match page_ws_for(&state.ctx, profile_id, page.target_id.as_deref()).await {
        Ok(ws_url) => ws_url,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let mut client = match cdp::CdpClient::connect(&ws_url).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("连接浏览器调试接口失败：{error}"))
        }
    };
    let result = match command {
        "navigate" => {
            let _ = client.call("Page.enable", json!({})).await;
            client
                .call("Page.navigate", json!({ "url": page.url.trim() }))
                .await
                .map(|_| ())
        }
        "reload" => {
            let _ = client.call("Page.enable", json!({})).await;
            client.call("Page.reload", json!({ "ignoreCache": true })).await.map(|_| ())
        }
        "back" | "forward" => {
            let _ = client.call("Page.enable", json!({})).await;
            match client.call("Page.getNavigationHistory", json!({})).await {
                Ok(history) => {
                    let current_idx = history
                        .get("currentIndex")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let entries = history
                        .get("entries")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let target_idx = if command == "back" {
                        current_idx.checked_sub(1)
                    } else {
                        current_idx.checked_add(1)
                    };
                    if let Some(entry_id) = target_idx
                        .and_then(|idx| usize::try_from(idx).ok())
                        .and_then(|idx| entries.get(idx))
                        .and_then(|entry| entry.get("id"))
                        .and_then(Value::as_i64)
                    {
                        client
                            .call("Page.navigateToHistoryEntry", json!({ "entryId": entry_id }))
                            .await
                            .map(|_| ())
                    } else {
                        Ok(())
                    }
                }
                Err(error) => Err(error),
            }
        }
        _ => Err("未知页面指令".to_string()),
    };
    drop(client);
    match result {
        Ok(()) => json_response(StatusCode::OK, json!({ "ok": true })),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn api_navigate(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, true).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "navigate").await
}

async fn api_reload(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "reload").await
}

async fn api_back(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "back").await
}

async fn api_forward(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "forward").await
}

async fn api_tab_new(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Default, Deserialize)]
    struct NewTabBody {
        #[serde(default)]
        url: Option<String>,
    }
    let parsed: NewTabBody = if body.is_empty() {
        NewTabBody::default()
    } else {
        match parse_body(&body) {
            Ok(parsed) => parsed,
            Err(response) => return response,
        }
    };
    let raw_url = parsed.url.unwrap_or_default();
    let trimmed = raw_url.trim();
    let target_url = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        "about:blank".to_string()
    } else {
        match validate_navigate_url(trimmed) {
            Ok(valid) => valid,
            Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
        }
    };

    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let browser_ws = match cdp::wait_cdp_ready(port, Duration::from_secs(4)).await {
        Ok(ws) => ws,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let mut browser = match cdp::CdpClient::connect(&browser_ws).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_GATEWAY, format!("连接浏览器主通道失败：{error}"))
        }
    };
    let created = match browser
        .call("Target.createTarget", json!({ "url": target_url }))
        .await
    {
        Ok(value) => value,
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("新建标签页失败：{error}"))
        }
    };
    let Some(target_id) = created
        .get("targetId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
    else {
        return error_response(StatusCode::BAD_GATEWAY, "浏览器未返回新标签页 ID");
    };
    let _ = browser
        .call("Target.activateTarget", json!({ "targetId": target_id }))
        .await;
    drop(browser);

    let mut targets = Vec::new();
    for _ in 0..10 {
        if let Ok(listing) = fetch_targets_json(port).await {
            if page_ws_from_targets(&listing, &target_id).is_ok() {
                targets = targets_from_list(&listing).unwrap_or_default();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }

    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "targetId": target_id,
            "url": target_url,
            "targets": targets,
        }),
    )
}

async fn api_tab_close(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Deserialize)]
    struct CloseTabBody {
        #[serde(rename = "targetId")]
        target_id: String,
    }
    let parsed: CloseTabBody = match parse_body(&body) {
        Ok(parsed) => parsed,
        Err(response) => return response,
    };
    let target_id = parsed.target_id.trim().to_string();
    if target_id.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "缺少要关闭的标签页 ID");
    }

    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let before_targets = match fetch_targets_json(port)
        .await
        .and_then(|listing| targets_from_list(&listing))
    {
        Ok(targets) => targets,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let Some(idx) = before_targets
        .iter()
        .position(|t| t.get("id").and_then(Value::as_str) == Some(target_id.as_str()))
    else {
        return error_response(StatusCode::NOT_FOUND, "找不到该标签页，可能已关闭");
    };
    if before_targets.len() <= 1 {
        return error_response(
            StatusCode::BAD_REQUEST,
            "至少需保留一个标签页，如需关闭浏览器请返回总览点击停止",
        );
    }
    let next_target_id = if idx > 0 {
        before_targets[idx - 1]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    } else {
        before_targets[1]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };

    let browser_ws = match cdp::wait_cdp_ready(port, Duration::from_secs(4)).await {
        Ok(ws) => ws,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let mut browser = match cdp::CdpClient::connect(&browser_ws).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_GATEWAY, format!("连接浏览器主通道失败：{error}"))
        }
    };
    match browser
        .call("Target.closeTarget", json!({ "targetId": target_id }))
        .await
    {
        Ok(res) => {
            if res.get("success").and_then(Value::as_bool) == Some(false) {
                return error_response(StatusCode::BAD_REQUEST, "浏览器拒绝关闭该标签页");
            }
        }
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("关闭标签页失败：{error}"))
        }
    }
    if !next_target_id.is_empty() {
        let _ = browser
            .call("Target.activateTarget", json!({ "targetId": next_target_id }))
            .await;
    }
    drop(browser);

    tokio::time::sleep(Duration::from_millis(25)).await;
    let after_targets = fetch_targets_json(port)
        .await
        .and_then(|listing| targets_from_list(&listing))
        .unwrap_or_else(|_| {
            before_targets
                .into_iter()
                .filter(|t| t.get("id").and_then(Value::as_str) != Some(target_id.as_str()))
                .collect()
        });

    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "closedTargetId": target_id,
            "nextTargetId": next_target_id,
            "targets": after_targets,
        }),
    )
}

async fn api_credentials(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if !state.config.allow_credential_copy {
        return error_response(StatusCode::FORBIDDEN, "主机未开启远程复制凭据");
    }
    if let Err(error) = crate::team_sync::ensure_cookie_export_allowed(&state.ctx) {
        return error_response(StatusCode::FORBIDDEN, error);
    }
    match state.ctx.read(|persisted| {
        persisted
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| {
                json!({
                    "profileId": profile.id,
                    "username": profile.account_username,
                    "password": profile.account_password,
                })
            })
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    }) {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

async fn api_cookie_bot_stop(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let manager = state.app.state::<crate::cookie_bot::CookieBotManager>();
    match crate::cookie_bot::request_stop_shared(&manager) {
        Ok(_) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(StatusCode::OK, json!({ "ok": true }))
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScreencastQuery {
    #[serde(default)]
    target_id: Option<String>,
    #[serde(default)]
    quality: Option<u8>,
    #[serde(default)]
    max_width: Option<u32>,
    #[serde(default)]
    max_height: Option<u32>,
    #[serde(default)]
    max_fps: Option<u8>,
    #[serde(default)]
    every_nth_frame: Option<u8>,
    #[serde(default)]
    vw: Option<u32>,
    #[serde(default)]
    vh: Option<u32>,
    #[serde(default)]
    dpr: Option<f64>,
}

pub(crate) fn clamp_viewport_spec(width: u64, height: u64, dpr: f64) -> (u32, u32, f64) {
    let clamped_w = width.clamp(360, 2560) as u32;
    let clamped_h = height.clamp(360, 2400) as u32;
    let clamped_dpr = if dpr.is_finite() {
        dpr.clamp(1.0, 2.0)
    } else {
        1.0
    };
    (clamped_w, clamped_h, clamped_dpr)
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

async fn ws_screencast(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    Path(profile_id): Path<String>,
    Query(query): Query<ScreencastQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Err(reason) = verify_ws_origin(addr.ip(), &headers) {
        return error_response(StatusCode::FORBIDDEN, reason);
    }
    let ws_url = match page_ws_for(&state.ctx, &profile_id, query.target_id.as_deref()).await {
        Ok(ws_url) => ws_url,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let config = ScreencastConfig::from_query_full(
        query.quality,
        query.max_width,
        query.max_height,
        query.max_fps,
        query.every_nth_frame,
    );
    let initial_viewport = match (query.vw, query.vh) {
        (Some(vw), Some(vh)) => Some(clamp_viewport_spec(
            vw as u64,
            vh as u64,
            query.dpr.unwrap_or(1.0),
        )),
        _ => None,
    };
    let shutdown = state.shutdown.clone();
    let app = state.app.clone();
    let online = state.online.clone();
    ws.on_upgrade(move |socket| async move {
        run_screencast(
            app,
            socket,
            ws_url,
            config,
            initial_viewport,
            online,
            shutdown,
        )
        .await;
    })
}

struct OnlineGuard {
    online: Arc<AtomicUsize>,
    app: AppHandle,
}

impl Drop for OnlineGuard {
    fn drop(&mut self) {
        self.online.fetch_sub(1, Ordering::SeqCst);
        let _ = self.app.emit("local-api-state-changed", ());
    }
}

fn key_descriptor(key: &str) -> Option<(i64, &'static str)> {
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

pub(crate) fn start_screencast_params(config: ScreencastConfig, viewport_height: u32) -> Value {
    json!({
        "format": "jpeg",
        "quality": config.quality,
        "maxWidth": config.max_width,
        "maxHeight": config.effective_max_height(viewport_height),
        "everyNthFrame": config.every_nth_frame,
    })
}

fn target_id_from_ws_url(ws_url: &str) -> Option<String> {
    ws_url
        .rsplit('/')
        .next()
        .filter(|seg| !seg.is_empty())
        .map(|seg| seg.to_string())
}

#[derive(Clone, Copy)]
enum ProbeTask {
    InputSync { seq: u64 },
    Clipboard { cut: bool },
}

enum PendingCdpCmd {
    CaptureScreenshot {
        expected_seq: u64,
        force: bool,
        width: u32,
        height: u32,
    },
    GetLayoutMetrics,
    GetFrameTreeForProbe {
        task: ProbeTask,
        tried_reset: bool,
    },
    CreateIsolatedWorldForProbe {
        task: ProbeTask,
        tried_reset: bool,
    },
    EvalIsolatedProbe {
        task: ProbeTask,
        tried_reset: bool,
    },
    SetDiscoverTargets,
}

fn probe_expression(task: ProbeTask) -> String {
    match task {
        ProbeTask::InputSync { .. } => JS_PROBE_INPUTS.to_string(),
        ProbeTask::Clipboard { cut } => {
            format!("({JS_CLIPBOARD_READ})({})", if cut { "true" } else { "false" })
        }
    }
}

fn schedule_still_capture(
    still_deadline: &mut Option<tokio::time::Instant>,
    quality: u8,
    delay_ms: u64,
) {
    if quality < STILL_REFILL_MAX_QUALITY {
        *still_deadline =
            Some(tokio::time::Instant::now() + Duration::from_millis(delay_ms));
    } else {
        *still_deadline = None;
    }
}

async fn run_screencast(
    app: AppHandle,
    socket: WebSocket,
    ws_url: String,
    mut config: ScreencastConfig,
    initial_viewport: Option<(u32, u32, f64)>,
    online: Arc<AtomicUsize>,
    mut shutdown: watch::Receiver<bool>,
) {
    online.fetch_add(1, Ordering::SeqCst);
    let _guard = OnlineGuard {
        online,
        app: app.clone(),
    };
    let (mut remote_tx, mut remote_rx) = socket.split();
    let (cdp_ws, _) = match tokio_tungstenite::connect_async_with_config(&ws_url, None, true).await {
        Ok(connection) => connection,
        Err(error) => {
            let _ = remote_tx
                .send(text_message(&json!({ "type": "error", "message": format!("连接浏览器调试接口失败：{error}") })))
                .await;
            return;
        }
    };
    let (mut cdp_tx, mut cdp_rx) = cdp_ws.split();
    let mut next_id: u64 = 1;
    let mut tracker = ScreencastState::default();
    // 跟踪按键状态：部分滑块/拖拽控件在 mousemove 期间会校验 e.buttons === 1。
    let mut mouse_buttons: u32 = 0;

    async fn cdp_command(
        tx: &mut futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            tokio_tungstenite::tungstenite::Message,
        >,
        next_id: &mut u64,
        method: &str,
        params: Value,
    ) -> Result<u64, String> {
        let id = *next_id;
        *next_id += 1;
        tx.send(tokio_tungstenite::tungstenite::Message::Text(
            json!({ "id": id, "method": method, "params": params }).to_string(),
        ))
        .await
        .map(|()| id)
        .map_err(|error| error.to_string())
    }

    async fn start_probe(
        cdp_tx: &mut futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            tokio_tungstenite::tungstenite::Message,
        >,
        next_id: &mut u64,
        isolated_ctx_id: Option<i64>,
        pending_cmds: &mut HashMap<u64, PendingCdpCmd>,
        task: ProbeTask,
        tried_reset: bool,
    ) {
        if let Some(ctx_id) = isolated_ctx_id {
            if let Ok(cmd_id) = cdp_command(
                cdp_tx,
                next_id,
                "Runtime.evaluate",
                json!({
                    "expression": probe_expression(task),
                    "contextId": ctx_id,
                    "returnByValue": true,
                    "awaitPromise": false,
                }),
            )
            .await
            {
                pending_cmds.insert(cmd_id, PendingCdpCmd::EvalIsolatedProbe { task, tried_reset });
            }
        } else if let Ok(cmd_id) = cdp_command(cdp_tx, next_id, "Page.getFrameTree", json!({})).await {
            pending_cmds.insert(cmd_id, PendingCdpCmd::GetFrameTreeForProbe { task, tried_reset });
        }
    }

    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<RemoteMessage>();
    let (frame_tx, mut frame_rx) = watch::channel::<Option<Bytes>>(None);
    let mut writer_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                maybe_ctrl = ctrl_rx.recv() => {
                    let Some(msg) = maybe_ctrl else {
                        break;
                    };
                    if remote_tx.send(msg).await.is_err() {
                        break;
                    }
                }
                changed = frame_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let frame = frame_rx.borrow_and_update().clone();
                    if let Some(bytes) = frame {
                        if remote_tx.send(RemoteMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
        let _ = remote_tx.close().await;
    });

    let current_target_id = target_id_from_ws_url(&ws_url).unwrap_or_default();
    let mut pending_cmds: HashMap<u64, PendingCdpCmd> = HashMap::new();
    let mut viewport = (config.max_width, 800u32);
    let mut metrics_overridden = false;
    let mut isolated_ctx_id: Option<i64> = None;
    let mut target_discovery_ready = false;
    let mut known_page_targets: HashSet<String> = HashSet::new();
    if !current_target_id.is_empty() {
        known_page_targets.insert(current_target_id);
    }

    let _ = cdp_command(
        &mut cdp_tx,
        &mut next_id,
        "Emulation.setFocusEmulationEnabled",
        json!({ "enabled": true }),
    )
    .await;
    let _ = cdp_command(&mut cdp_tx, &mut next_id, "Page.enable", json!({})).await;
    let _ = cdp_command(&mut cdp_tx, &mut next_id, "Page.bringToFront", json!({})).await;
    if let Ok(cmd_id) = cdp_command(
        &mut cdp_tx,
        &mut next_id,
        "Target.setDiscoverTargets",
        json!({ "discover": true }),
    )
    .await
    {
        pending_cmds.insert(cmd_id, PendingCdpCmd::SetDiscoverTargets);
    }

    if let Some((vw, vh, dpr)) = initial_viewport {
        viewport = (vw, vh);
        metrics_overridden = true;
        let _ = cdp_command(
            &mut cdp_tx,
            &mut next_id,
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": vw,
                "height": vh,
                "deviceScaleFactor": dpr,
                "mobile": false,
            }),
        )
        .await;
    } else if let Ok(cmd_id) =
        cdp_command(&mut cdp_tx, &mut next_id, "Page.getLayoutMetrics", json!({})).await
    {
        pending_cmds.insert(cmd_id, PendingCdpCmd::GetLayoutMetrics);
    }

    let _ = cdp_command(
        &mut cdp_tx,
        &mut next_id,
        "Page.startScreencast",
        start_screencast_params(config, viewport.1),
    )
    .await;
    let _ = ctrl_tx.send(text_message(&json!({ "type": "ready", "targetId": ws_url })));

    let mut motion_seq: u64 = 0;
    let mut click_seq: u64 = 0;
    let mut force_still_capture = false;
    let mut still_deadline: Option<tokio::time::Instant> = None;
    let mut input_probe_deadline: Option<tokio::time::Instant> =
        Some(tokio::time::Instant::now() + Duration::from_millis(120));

    // 首帧 0ms 立即抓拍，静态页无需等待 Screencast 节流或 320ms 延迟。
    if let Ok(cmd_id) = cdp_command(
        &mut cdp_tx,
        &mut next_id,
        "Page.captureScreenshot",
        json!({
            "format": "jpeg",
            "quality": config.quality.max(75),
            "optimizeForSpeed": true,
        }),
    )
    .await
    {
        pending_cmds.insert(
            cmd_id,
            PendingCdpCmd::CaptureScreenshot {
                expected_seq: motion_seq,
                force: true,
                width: viewport.0,
                height: viewport.1,
            },
        );
    }

    let mut ws_ping_tick = tokio::time::interval_at(
        tokio::time::Instant::now() + WS_KEEPALIVE_INTERVAL,
        WS_KEEPALIVE_INTERVAL,
    );
    ws_ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    'outer: loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() || shutdown.has_changed().is_err() {
                    break 'outer;
                }
            }
            _ = &mut writer_handle => {
                break 'outer;
            }
            _ = async {
                match still_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                still_deadline = None;
                let force = force_still_capture;
                force_still_capture = false;
                if force || config.quality < STILL_REFILL_MAX_QUALITY {
                    if let Ok(cmd_id) = cdp_command(
                        &mut cdp_tx,
                        &mut next_id,
                        "Page.captureScreenshot",
                        json!({
                            "format": "jpeg",
                            "quality": STILL_CAPTURE_QUALITY,
                            "optimizeForSpeed": true,
                        }),
                    )
                    .await
                    {
                        pending_cmds.insert(
                            cmd_id,
                            PendingCdpCmd::CaptureScreenshot {
                                expected_seq: motion_seq,
                                force,
                                width: viewport.0,
                                height: viewport.1,
                            },
                        );
                    }
                }
                start_probe(
                    &mut cdp_tx,
                    &mut next_id,
                    isolated_ctx_id,
                    &mut pending_cmds,
                    ProbeTask::InputSync { seq: click_seq },
                    false,
                )
                .await;
            }
            _ = async {
                match input_probe_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                input_probe_deadline = None;
                start_probe(
                    &mut cdp_tx,
                    &mut next_id,
                    isolated_ctx_id,
                    &mut pending_cmds,
                    ProbeTask::InputSync { seq: click_seq },
                    false,
                )
                .await;
            }
            _ = ws_ping_tick.tick() => {
                if ctrl_tx.send(RemoteMessage::Ping(Vec::new().into())).is_err() {
                    break 'outer;
                }
            }
            incoming = cdp_rx.next() => {
                let text = match incoming {
                    Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text))) => text,
                    None => break 'outer,
                    _ => continue,
                };
                let Ok(message) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if let Some(cmd_id) = message.get("id").and_then(Value::as_u64) {
                    if let Some(pending) = pending_cmds.remove(&cmd_id) {
                        match pending {
                            PendingCdpCmd::CaptureScreenshot {
                                expected_seq,
                                force,
                                width,
                                height,
                            } => {
                                if message.get("error").is_none() && (force || motion_seq == expected_seq) {
                                    if let Some(data) = message
                                        .get("result")
                                        .and_then(|r| r.get("data"))
                                        .and_then(Value::as_str)
                                        .filter(|s| !s.is_empty())
                                    {
                                        if let Ok(jpeg) = base64::engine::general_purpose::STANDARD.decode(data) {
                                            let xyf1 = encode_xyf1_frame(
                                                true,
                                                width,
                                                height,
                                                current_unix_ms(),
                                                &jpeg,
                                            );
                                            let _ = frame_tx.send_replace(Some(xyf1));
                                        }
                                    }
                                }
                            }
                            PendingCdpCmd::GetLayoutMetrics => {
                                if message.get("error").is_none() {
                                    let w = message
                                        .pointer("/result/cssLayoutViewport/clientWidth")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(viewport.0 as u64)
                                        .clamp(360, 2560) as u32;
                                    let h = message
                                        .pointer("/result/cssLayoutViewport/clientHeight")
                                        .and_then(Value::as_u64)
                                        .unwrap_or(viewport.1 as u64)
                                        .clamp(360, 2400) as u32;
                                    viewport = (w, h);
                                }
                            }
                            PendingCdpCmd::GetFrameTreeForProbe { task, tried_reset } => {
                                if let Some(frame_id) = message
                                    .pointer("/result/frameTree/frame/id")
                                    .and_then(Value::as_str)
                                    .filter(|id| !id.is_empty())
                                {
                                    if let Ok(next_cmd) = cdp_command(
                                        &mut cdp_tx,
                                        &mut next_id,
                                        "Page.createIsolatedWorld",
                                        json!({
                                            "frameId": frame_id,
                                            "worldName": "xiya_remote_hud",
                                            "grantUniveralAccess": true,
                                        }),
                                    )
                                    .await
                                    {
                                        pending_cmds.insert(
                                            next_cmd,
                                            PendingCdpCmd::CreateIsolatedWorldForProbe { task, tried_reset },
                                        );
                                    }
                                }
                            }
                            PendingCdpCmd::CreateIsolatedWorldForProbe { task, tried_reset } => {
                                if let Some(ctx_id) = message
                                    .pointer("/result/executionContextId")
                                    .and_then(Value::as_i64)
                                {
                                    isolated_ctx_id = Some(ctx_id);
                                    if let Ok(next_cmd) = cdp_command(
                                        &mut cdp_tx,
                                        &mut next_id,
                                        "Runtime.evaluate",
                                        json!({
                                            "expression": probe_expression(task),
                                            "contextId": ctx_id,
                                            "returnByValue": true,
                                            "awaitPromise": false,
                                        }),
                                    )
                                    .await
                                    {
                                        pending_cmds.insert(
                                            next_cmd,
                                            PendingCdpCmd::EvalIsolatedProbe { task, tried_reset },
                                        );
                                    }
                                }
                            }
                            PendingCdpCmd::EvalIsolatedProbe { task, tried_reset } => {
                                let has_err = message.get("error").is_some()
                                    || message.pointer("/result/exceptionDetails").is_some();
                                if has_err {
                                    isolated_ctx_id = None;
                                    if !tried_reset {
                                        start_probe(
                                            &mut cdp_tx,
                                            &mut next_id,
                                            None,
                                            &mut pending_cmds,
                                            task,
                                            true,
                                        )
                                        .await;
                                    }
                                } else {
                                    let val = message
                                        .pointer("/result/result/value")
                                        .cloned()
                                        .unwrap_or(Value::Null);
                                    match task {
                                        ProbeTask::InputSync { seq } => {
                                            let _ = ctrl_tx.send(text_message(&json!({
                                                "type": "inputSync",
                                                "seq": seq,
                                                "active": val.get("active").cloned().unwrap_or(Value::Null),
                                                "rects": val.get("rects").cloned().unwrap_or_else(|| json!([])),
                                            })));
                                        }
                                        ProbeTask::Clipboard { .. } => {
                                            let clip_text = val
                                                .get("text")
                                                .and_then(Value::as_str)
                                                .unwrap_or_default();
                                            let _ = ctrl_tx.send(text_message(&json!({
                                                "type": "clipboard",
                                                "text": clip_text,
                                            })));
                                        }
                                    }
                                }
                            }
                            PendingCdpCmd::SetDiscoverTargets => {
                                target_discovery_ready = true;
                            }
                        }
                    }
                    continue;
                }
                let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
                if method == "Target.targetCreated" || method == "Target.targetInfoChanged" {
                    if let Some(info) = message.pointer("/params/targetInfo") {
                        let kind = info.get("type").and_then(Value::as_str).unwrap_or_default();
                        let id = info.get("targetId").and_then(Value::as_str).unwrap_or_default();
                        let raw_url = info.get("url").and_then(Value::as_str).unwrap_or_default();
                        let raw_title = info.get("title").and_then(Value::as_str).unwrap_or_default();
                        if kind == "page" && !id.is_empty() && is_controllable_page_url(raw_url) {
                            let is_new = known_page_targets.insert(id.to_string());
                            if target_discovery_ready {
                                let (url, title) = normalize_target_meta(raw_url, raw_title);
                                if method == "Target.targetCreated" && is_new {
                                    let opener_id = info
                                        .get("openerId")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default();
                                    let _ = ctrl_tx.send(text_message(&json!({
                                        "type": "targetsChanged",
                                        "event": "created",
                                        "targetId": id,
                                        "openerId": opener_id,
                                        "url": url,
                                        "title": title,
                                    })));
                                } else {
                                    let _ = ctrl_tx.send(text_message(&json!({
                                        "type": "targetsChanged",
                                        "event": "updated",
                                        "targetId": id,
                                        "url": url,
                                        "title": title,
                                    })));
                                }
                            }
                        }
                    }
                    continue;
                }
                if method == "Target.targetDestroyed" {
                    let id = message
                        .pointer("/params/targetId")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !id.is_empty() && known_page_targets.remove(id) && target_discovery_ready {
                        let _ = ctrl_tx.send(text_message(&json!({
                            "type": "targetsChanged",
                            "event": "destroyed",
                            "targetId": id,
                        })));
                    }
                    continue;
                }
                if method == "Page.frameNavigated" {
                    if message.pointer("/params/frame/parentId").is_none() {
                        isolated_ctx_id = None;
                        force_still_capture = true;
                        still_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(220),
                        );
                        input_probe_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(260),
                        );
                    }
                    continue;
                }
                if method != "Page.screencastFrame" {
                    continue;
                }
                let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
                match tracker.handle_frame_binary(&params) {
                    Ok((ack, xyf1_bytes, (width, height))) => {
                        // 立即 ack Chrome 并写入单槽 watch，慢客户端绝不拖垮 CDP 推送。
                        let _ = cdp_command(&mut cdp_tx, &mut next_id, "Page.screencastFrameAck", ack).await;
                        viewport = (width, height);
                        let _ = frame_tx.send_replace(Some(xyf1_bytes));
                        motion_seq = motion_seq.wrapping_add(1);
                        schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                    }
                    Err(_) => continue,
                }
            }
            incoming = remote_rx.next() => {
                let Some(Ok(message)) = incoming else {
                    break 'outer;
                };
                let text = match message {
                    RemoteMessage::Text(text) => text.as_str().to_string(),
                    RemoteMessage::Close(_) => break 'outer,
                    _ => continue,
                };
                let Ok(command) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                let kind = command.get("type").and_then(Value::as_str).unwrap_or_default();
                match kind {
                    "frameAck" => {}
                    "ping" => {
                        let pong = pong_for_ping(&command);
                        if ctrl_tx.send(text_message(&pong)).is_err() {
                            break 'outer;
                        }
                    }
                    "mouse" => {
                        let action = command.get("action").and_then(Value::as_str).unwrap_or("move");
                        let (x, y) = clamp_point(
                            command.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                            command.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                            viewport.0,
                            viewport.1,
                        );
                        let button = command
                            .get("button")
                            .and_then(Value::as_str)
                            .unwrap_or(if action == "move" { "none" } else { "left" });
                        let event_type = match action {
                            "down" => "mousePressed",
                            "up" => "mouseReleased",
                            _ => "mouseMoved",
                        };
                        // down/move/up 统一维护按下的位掩码：move 期间保留 buttons=1，
                        // 让校验 e.buttons === 1 的滑块/拖拽控件正常工作；悬停时为 0。
                        mouse_buttons = apply_mouse_mask(mouse_buttons, action, button);
                        let buttons = mouse_buttons;
                        let click_count = if action == "move" && buttons == 0 {
                            0
                        } else {
                            command.get("clickCount").and_then(Value::as_u64).unwrap_or(1)
                        };
                        let modifiers = parse_modifiers(&command);
                        let params = json!({
                            "type": event_type,
                            "x": x,
                            "y": y,
                            "button": button,
                            "buttons": buttons,
                            "clickCount": click_count,
                            "modifiers": modifiers,
                        });
                        let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.dispatchMouseEvent", params).await;
                        motion_seq = motion_seq.wrapping_add(1);
                        schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                        if action == "up" {
                            click_seq = click_seq.wrapping_add(1);
                            input_probe_deadline = Some(
                                tokio::time::Instant::now() + Duration::from_millis(55),
                            );
                        }
                    }
                    "wheel" => {
                        let (x, y) = clamp_point(
                            command.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                            command.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                            viewport.0,
                            viewport.1,
                        );
                        let modifiers = parse_modifiers(&command);
                        let params = json!({
                            "type": "mouseWheel",
                            "x": x,
                            "y": y,
                            "deltaX": command.get("deltaX").and_then(Value::as_f64).unwrap_or(0.0),
                            "deltaY": command.get("deltaY").and_then(Value::as_f64).unwrap_or(0.0),
                            "modifiers": modifiers,
                        });
                        let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.dispatchMouseEvent", params).await;
                        motion_seq = motion_seq.wrapping_add(1);
                        schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                    }
                    "text" | "paste" => {
                        let raw = command.get("text").and_then(Value::as_str).unwrap_or_default();
                        let text = truncate_utf8_bytes(raw, MAX_PASTE_BYTES);
                        if !text.is_empty() {
                            let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.insertText", json!({ "text": text })).await;
                            motion_seq = motion_seq.wrapping_add(1);
                            schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                        }
                    }
                    "copy" | "cut" => {
                        start_probe(
                            &mut cdp_tx,
                            &mut next_id,
                            isolated_ctx_id,
                            &mut pending_cmds,
                            ProbeTask::Clipboard { cut: kind == "cut" },
                            false,
                        )
                        .await;
                        if kind == "cut" {
                            motion_seq = motion_seq.wrapping_add(1);
                            schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                        }
                    }
                    "key" => {
                        let key = command.get("key").and_then(Value::as_str).unwrap_or_default();
                        let modifiers = parse_modifiers(&command);
                        if let Some((code, name)) = key_descriptor(key) {
                            let down = json!({
                                "type": "keyDown",
                                "key": key,
                                "code": name,
                                "windowsVirtualKeyCode": code,
                                "nativeVirtualKeyCode": code,
                                "modifiers": modifiers,
                                "text": if key == "Enter" && (modifiers & 0x06) == 0 { "\r" } else { "" },
                            });
                            let up = json!({
                                "type": "keyUp",
                                "key": key,
                                "code": name,
                                "windowsVirtualKeyCode": code,
                                "nativeVirtualKeyCode": code,
                                "modifiers": modifiers,
                            });
                            let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.dispatchKeyEvent", down).await;
                            let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.dispatchKeyEvent", up).await;
                            motion_seq = motion_seq.wrapping_add(1);
                            schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                        }
                    }
                    "keydown" | "keyup" => {
                        let cdp_type = if kind == "keydown" { "keyDown" } else { "keyUp" };
                        if let Some(params) = build_cdp_key_event(cdp_type, &command) {
                            let _ = cdp_command(&mut cdp_tx, &mut next_id, "Input.dispatchKeyEvent", params).await;
                            motion_seq = motion_seq.wrapping_add(1);
                            schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                        }
                    }
                    "setViewport" => {
                        let (width, height, dpr) = clamp_viewport_spec(
                            command.get("width").and_then(Value::as_u64).unwrap_or(1280),
                            command.get("height").and_then(Value::as_u64).unwrap_or(800),
                            command.get("dpr").and_then(Value::as_f64).unwrap_or(1.0),
                        );
                        viewport = (width, height);
                        metrics_overridden = true;
                        let _ = cdp_command(
                            &mut cdp_tx,
                            &mut next_id,
                            "Emulation.setDeviceMetricsOverride",
                            json!({
                                "width": width,
                                "height": height,
                                "deviceScaleFactor": dpr,
                                "mobile": false,
                            }),
                        )
                        .await;
                        let _ = cdp_command(
                            &mut cdp_tx,
                            &mut next_id,
                            "Page.startScreencast",
                            start_screencast_params(config, viewport.1),
                        )
                        .await;
                        motion_seq = motion_seq.wrapping_add(1);
                        force_still_capture = true;
                        still_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(80),
                        );
                        input_probe_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(110),
                        );
                    }
                    "clearViewport" => {
                        if metrics_overridden {
                            let _ = cdp_command(
                                &mut cdp_tx,
                                &mut next_id,
                                "Emulation.clearDeviceMetricsOverride",
                                json!({}),
                            )
                            .await;
                            metrics_overridden = false;
                        }
                        if let Ok(cmd_id) =
                            cdp_command(&mut cdp_tx, &mut next_id, "Page.getLayoutMetrics", json!({}))
                                .await
                        {
                            pending_cmds.insert(cmd_id, PendingCdpCmd::GetLayoutMetrics);
                        }
                        let _ = cdp_command(
                            &mut cdp_tx,
                            &mut next_id,
                            "Page.startScreencast",
                            start_screencast_params(config, viewport.1),
                        )
                        .await;
                        motion_seq = motion_seq.wrapping_add(1);
                        force_still_capture = true;
                        still_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(80),
                        );
                        input_probe_deadline = Some(
                            tokio::time::Instant::now() + Duration::from_millis(110),
                        );
                    }
                    "configure" | "quality" => {
                        config.apply_configure(&command);
                        let _ = cdp_command(
                            &mut cdp_tx,
                            &mut next_id,
                            "Page.startScreencast",
                            start_screencast_params(config, viewport.1),
                        )
                        .await;
                        schedule_still_capture(&mut still_deadline, config.quality, STILL_IDLE_DEBOUNCE_MS);
                    }
                    _ => {}
                }
            }
        }
    }

    // 断连回收：还原宿主机浏览器视口并立即停止编码，避免后台持续耗 CPU。
    if metrics_overridden {
        let _ = cdp_command(
            &mut cdp_tx,
            &mut next_id,
            "Emulation.clearDeviceMetricsOverride",
            json!({}),
        )
        .await;
    }
    let _ = cdp_command(&mut cdp_tx, &mut next_id, "Page.stopScreencast", json!({})).await;
    let _ = cdp_tx.close().await;
    let _ = ctrl_tx.send(text_message(&json!({ "type": "closed" })));
    drop(ctrl_tx);
    drop(frame_tx);
    let _ = tokio::time::timeout(Duration::from_millis(500), writer_handle).await;
}

// ---------------------------------------------------------------------------
// 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn sessions() -> SessionStore {
        SessionStore::new()
    }

    #[test]
    fn auth_requires_bearer_or_valid_session_cookie() {
        let now = Instant::now();
        let sessions = sessions();
        let mut headers = HeaderMap::new();
        assert_eq!(
            authorize_headers(&headers, "token", &sessions, now),
            Err(AuthError::Missing)
        );

        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer wrong"));
        assert_eq!(
            authorize_headers(&headers, "token", &sessions, now),
            Err(AuthError::Invalid)
        );

        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer token"));
        assert_eq!(authorize_headers(&headers, "token", &sessions, now), Ok(()));

        let sid = sessions.create(now);
        let mut cookie_headers = HeaderMap::new();
        cookie_headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!("theme=dark; {SESSION_COOKIE}={sid}")).unwrap(),
        );
        assert_eq!(
            authorize_headers(&cookie_headers, "token", &sessions, now),
            Ok(())
        );
        assert_eq!(
            authorize_headers(
                &cookie_headers,
                "token",
                &sessions,
                now + Duration::from_secs(24 * 60 * 60 + 1)
            ),
            Err(AuthError::Invalid)
        );

        // 重置口令/登出时清空全部会话，旧 Cookie 立即失效。
        let sid = sessions.create(now);
        sessions.clear();
        let cleared = HeaderMap::from_iter([(
            COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE}={sid}")).unwrap(),
        )]);
        assert_eq!(
            authorize_headers(&cleared, "token", &sessions, now),
            Err(AuthError::Invalid)
        );
    }

    #[test]
    fn login_failure_lockout_triggers_after_eight_attempts_per_ip() {
        let limiter = LoginLimiter::new();
        let now = Instant::now();
        let ip: IpAddr = "100.64.0.9".parse().unwrap();
        for _ in 0..(LOGIN_MAX_FAILS - 1) {
            assert_eq!(limiter.record_failure(ip, now), None);
        }
        assert_eq!(limiter.locked_seconds(ip, now), None);
        assert_eq!(limiter.record_failure(ip, now), Some(60));
        assert_eq!(limiter.locked_seconds(ip, now), Some(60));
        assert!(limiter.record_failure(ip, now + Duration::from_secs(5)).is_some());
        // 其他 IP 不受影响；锁定到期后恢复。
        let other: IpAddr = "192.168.1.5".parse().unwrap();
        assert_eq!(limiter.locked_seconds(other, now), None);
        let later = now + Duration::from_secs(61);
        assert_eq!(limiter.locked_seconds(ip, later), None);
        // 成功登录清理失败计数。
        limiter.record_success(ip);
        for _ in 0..(LOGIN_MAX_FAILS - 1) {
            assert_eq!(limiter.record_failure(ip, later), None);
        }
    }

    #[test]
    fn clamp_point_keeps_coordinates_inside_viewport() {
        assert_eq!(clamp_point(12.5, 30.0, 1280, 800), (12.5, 30.0));
        assert_eq!(clamp_point(-5.0, -1.0, 1280, 800), (0.0, 0.0));
        assert_eq!(clamp_point(5000.0, 5000.0, 1280, 800), (1279.0, 799.0));
        assert_eq!(clamp_point(f64::NAN, f64::NAN, 0, 0), (0.0, 0.0));
    }

    #[test]
    fn mouse_mask_tracks_drag_and_release() {
        // 按下 -> 拖拽（move 必须保持 buttons=1）-> 抬起。
        let mut mask = 0;
        mask = apply_mouse_mask(mask, "down", "left");
        assert_eq!(mask, 1);
        mask = apply_mouse_mask(mask, "move", "left");
        assert_eq!(mask, 1, "拖拽期间 buttons 必须保持 1");
        mask = apply_mouse_mask(mask, "up", "left");
        assert_eq!(mask, 0);
        assert_eq!(mouse_button_mask("right"), 2);
        assert_eq!(mouse_button_mask("middle"), 4);
        assert_eq!(mouse_button_mask("none"), 0);
        // 右键按下 + 左键移动不会互相干扰。
        let mut mask = apply_mouse_mask(0, "down", "right");
        mask = apply_mouse_mask(mask, "down", "left");
        assert_eq!(mask, 3);
        assert_eq!(apply_mouse_mask(mask, "up", "left"), 2);
    }

    #[test]
    fn navigate_url_check_rejects_dangerous_schemes() {
        assert_eq!(
            validate_navigate_url("  https://example.com/path?q=1  ").unwrap(),
            "https://example.com/path?q=1"
        );
        assert!(validate_navigate_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_navigate_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_navigate_url("javascript:alert(1)").is_err());
        assert!(validate_navigate_url("   ").is_err());
        assert!(validate_navigate_url("https://").is_err());
    }

    #[test]
    fn screencast_frame_requires_ack_and_extracts_metadata() {
        let mut state = ScreencastState::default();
        let (ack, frame) = state
            .handle_frame(&json!({
                "data": "AAAA",
                "sessionId": 7,
                "metadata": {
                    "deviceWidth": 1280,
                    "deviceHeight": 800,
                    "pageScaleFactor": 1.5,
                    "offsetTop": 12,
                }
            }))
            .unwrap();
        assert_eq!(ack, json!({ "sessionId": 7 }));
        assert_eq!(frame["type"], "frame");
        assert_eq!(frame["seq"], 1);
        assert_eq!(frame["data"], "AAAA");
        assert_eq!(frame["deviceWidth"], 1280);
        assert_eq!(frame["deviceHeight"], 800);
        assert_eq!(frame["pageScaleFactor"], 1.5);
        assert_eq!(state.frames, 1);
        assert_eq!(state.acks, 1);
        assert_eq!(state.last_session_id, Some(7));
        assert_eq!(state.last_frame, Some((1280, 800)));

        assert!(state.handle_frame(&json!({ "sessionId": 8 })).is_err());
        let (_ack2, frame2) = state.handle_frame(&json!({ "data": "AA", "sessionId": 9 })).unwrap();
        assert_eq!(frame2["seq"], 2);
        assert_eq!(state.frames, 2);
        assert_eq!(state.acks, 2);
    }

    #[test]
    fn screencast_pacer_coalesces_stale_frames_and_enforces_interval() {
        let mut pacer = ScreencastPacer::new(Duration::from_millis(100));
        let t0 = Instant::now();

        pacer.push_frame(json!({ "type": "frame", "data": "f1" }));
        let out1 = pacer.try_flush(t0).expect("first frame flushes immediately");
        assert_eq!(out1["seq"], 1);
        assert_eq!(out1["data"], "f1");

        // Within min_frame_interval, newer frame overwrites older unsent frame.
        pacer.push_frame(json!({ "type": "frame", "data": "f2" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(40)).is_none());
        pacer.push_frame(json!({ "type": "frame", "data": "f3" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(80)).is_none());

        // Once min_frame_interval passes, only latest frame (f3) is flushed with seq 2.
        let out2 = pacer
            .try_flush(t0 + Duration::from_millis(100))
            .expect("coalesced latest frame flushes after interval");
        assert_eq!(out2["seq"], 2);
        assert_eq!(out2["data"], "f3");
        assert!(pacer.pending_frame.is_none());
    }

    #[test]
    fn screencast_pacer_enforces_inflight_backpressure_and_stall_recovery() {
        let mut pacer = ScreencastPacer::new(Duration::from_millis(50));
        let t0 = Instant::now();

        pacer.push_frame(json!({ "type": "frame", "data": "f1" }));
        assert_eq!(pacer.try_flush(t0).unwrap()["seq"], 1);

        pacer.push_frame(json!({ "type": "frame", "data": "f2" }));
        assert_eq!(
            pacer.try_flush(t0 + Duration::from_millis(60)).unwrap()["seq"],
            2
        );

        // 2 frames in flight (seq 1 and 2 unacked): third frame must be held back.
        pacer.push_frame(json!({ "type": "frame", "data": "f3" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(200)).is_none());

        // Client acks seq 1 -> backpressure lifts immediately.
        pacer.ack(1);
        let out3 = pacer
            .try_flush(t0 + Duration::from_millis(200))
            .expect("frameAck lifts backpressure");
        assert_eq!(out3["seq"], 3);
        assert_eq!(out3["data"], "f3");

        // Now seq 2 and 3 are unacked: f4 is blocked until 1.5s stall timeout elapses.
        pacer.push_frame(json!({ "type": "frame", "data": "f4" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(1000)).is_none());
        let out4 = pacer
            .try_flush(t0 + Duration::from_millis(1700))
            .expect("stall timeout recovers unacked stream");
        assert_eq!(out4["seq"], 4);
        assert_eq!(out4["data"], "f4");
    }

    #[test]
    fn screencast_config_clamps_query_and_configure_updates() {
        let mut cfg = ScreencastConfig::from_query(Some(10), Some(100), Some(60));
        assert_eq!(cfg.quality, 20);
        assert_eq!(cfg.max_width, 320);
        assert_eq!(cfg.max_fps, 30);

        let defaults = ScreencastConfig::from_query(None, None, None);
        assert_eq!(defaults.quality, 65);
        assert_eq!(defaults.max_width, 1280);
        assert_eq!(defaults.max_fps, 12);
        assert_eq!(defaults.min_frame_interval(), Duration::from_millis(83));

        cfg.apply_configure(&json!({
            "type": "configure",
            "quality": 99,
            "maxWidth": 9000,
            "maxFps": 1
        }));
        assert_eq!(cfg.quality, 95);
        assert_eq!(cfg.max_width, 3840);
        assert_eq!(cfg.max_fps, 2);
        assert_eq!(cfg.min_frame_interval(), Duration::from_millis(500));

        // Partial update preserves untouched fields.
        cfg.apply_configure(&json!({ "type": "configure", "maxFps": 15 }));
        assert_eq!(cfg.quality, 95);
        assert_eq!(cfg.max_width, 3840);
        assert_eq!(cfg.max_fps, 15);
    }

    #[test]
    fn screencast_ping_produces_pong_with_matching_timestamp() {
        let pong = pong_for_ping(&json!({ "type": "ping", "ts": 1733980000123.5 }));
        assert_eq!(pong["type"], "pong");
        assert_eq!(pong["ts"], 1733980000123.5);
    }

    #[test]
    fn targets_list_keeps_only_page_targets() {
        let targets = targets_from_list(
            r#"[
              {"id":"A","type":"page","title":"示例","url":"https://example.com/","webSocketDebuggerUrl":"ws://x/a"},
              {"id":"B","type":"service_worker","title":"worker","url":"https://example.com/sw.js","webSocketDebuggerUrl":"ws://x/b"},
              {"id":"C","type":"page","title":"设置","url":"chrome://settings/","webSocketDebuggerUrl":"ws://x/c"},
              {"id":"D","type":"page","title":"小说","url":"https://example.com/novel","webSocketDebuggerUrl":"ws://x/d"}
            ]"#
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0]["id"], "A");
        assert_eq!(targets[1]["id"], "D");
        assert_eq!(targets[0]["title"], "示例");
    }

    #[test]
    fn page_ws_lookup_matches_target_id() {
        let listing = r#"[
          {"id":"page-1","type":"page","title":"T","url":"https://example.com/","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/page-1"},
          {"id":"page-2","type":"page","title":"","url":"about:blank","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/page-2"},
          {"id":"chrome-1","type":"page","title":"Settings","url":"chrome://settings/","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/chrome-1"}
        ]"#
        .as_bytes();
        assert_eq!(
            page_ws_from_targets(listing, "page-1").unwrap(),
            "ws://127.0.0.1/devtools/page/page-1"
        );
        assert_eq!(
            page_ws_from_targets(listing, "page-2").unwrap(),
            "ws://127.0.0.1/devtools/page/page-2"
        );
        assert!(page_ws_from_targets(listing, "chrome-1").is_err());
        assert!(page_ws_from_targets(listing, "missing").is_err());
    }

    #[test]
    fn targets_list_allows_about_blank_and_blocks_internal_schemes() {
        assert!(is_controllable_page_url("about:blank"));
        assert!(is_controllable_page_url(""));
        assert!(is_controllable_page_url("https://pingip.co/"));
        assert!(is_controllable_page_url("http://127.0.0.1:8080/"));
        assert!(!is_controllable_page_url("chrome://settings/"));
        assert!(!is_controllable_page_url("devtools://devtools/bundled/inspector.html"));
        assert!(!is_controllable_page_url("chrome-extension://abc/popup.html"));
        assert!(!is_controllable_page_url("file:///C:/test.html"));

        let targets = targets_from_list(
            r#"[
              {"id":"tab-1","type":"page","title":"IP Check","url":"https://pingip.co/","webSocketDebuggerUrl":"ws://x/1"},
              {"id":"tab-2","type":"page","title":"about:blank","url":"about:blank","webSocketDebuggerUrl":"ws://x/2"},
              {"id":"tab-3","type":"page","title":"","url":"","webSocketDebuggerUrl":"ws://x/3"},
              {"id":"tab-4","type":"page","title":"Settings","url":"chrome://settings/","webSocketDebuggerUrl":"ws://x/4"},
              {"id":"tab-5","type":"page","title":"Local","url":"file:///C:/a.html","webSocketDebuggerUrl":"ws://x/5"}
            ]"#
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0]["id"], "tab-1");
        assert_eq!(targets[1]["id"], "tab-2");
        assert_eq!(targets[1]["url"], "about:blank");
        assert_eq!(targets[1]["title"], "新标签页");
        assert_eq!(targets[2]["id"], "tab-3");
        assert_eq!(targets[2]["url"], "about:blank");
        assert_eq!(targets[2]["title"], "新标签页");
    }

    #[test]
    fn ip_kind_classification_marks_tailscale_and_lan() {
        assert_eq!(classify_ip("127.0.0.1"), "loopback");
        assert_eq!(classify_ip("100.64.0.12"), "tailscale");
        assert_eq!(classify_ip("100.127.255.1"), "tailscale");
        assert_eq!(classify_ip("100.10.0.1"), "other");
        assert_eq!(classify_ip("192.168.1.104"), "lan");
        assert_eq!(classify_ip("10.64.4.10"), "lan");
        assert_eq!(classify_ip("172.20.3.4"), "lan");
        assert_eq!(classify_ip("8.8.8.8"), "other");
        assert_eq!(classify_ip("not-an-ip"), "other");
    }

    #[test]
    fn access_url_prefers_public_base_or_bind_host() {
        let mut config = RemoteConsoleConfig::default();
        assert_eq!(
            access_url(&config, 18950).unwrap(),
            "http://127.0.0.1:18950/remote"
        );
        config.public_base_url = "http://100.64.0.12:18950/".to_string();
        assert_eq!(
            access_url(&config, 18950).unwrap(),
            "http://100.64.0.12:18950/remote"
        );
        assert_eq!(access_url(&config, 0), None);
    }

    #[test]
    fn alert_link_only_built_when_public_base_url_configured() {
        let mut state = PersistedState::default();
        assert!(alert_link(&state, "p1").is_empty());
        state.remote_console.public_base_url = "http://100.64.0.12:18950".to_string();
        assert_eq!(
            alert_link(&state, "p1"),
            "http://100.64.0.12:18950/remote#/view/p1"
        );
    }

    #[test]
    fn local_target_uses_configured_bind_ip_and_loopback_for_unspecified() {
        assert_eq!(
            target_from_addr("0.0.0.0:18950".parse().unwrap()),
            "127.0.0.1:18950"
        );
        assert_eq!(
            target_from_addr("192.168.1.10:18950".parse().unwrap()),
            "192.168.1.10:18950"
        );
        assert_eq!(
            target_from_addr("127.0.0.1:18950".parse().unwrap()),
            "127.0.0.1:18950"
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_adapter_detection_returns_loopback_quickly_without_powershell() {
        let started = Instant::now();
        let addresses = detect_addresses_uncached();
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(200),
            "detect_addresses_uncached took too long: {elapsed:?}"
        );
        assert!(
            addresses.iter().any(|item| item.address == "127.0.0.1" && item.kind == "loopback"),
            "expected loopback 127.0.0.1 in {addresses:?}"
        );
        for item in &addresses {
            let parsed = item
                .address
                .parse::<Ipv4Addr>()
                .expect("valid IPv4 address");
            assert!(!parsed.is_link_local(), "unexpected link-local IP: {parsed}");
            assert!(!item.label.trim().is_empty());
        }
    }

    #[test]
    fn virtual_adapter_classification_and_access_urls() {
        assert!(is_virtual_adapter("Karing TUN Network Adapter"));
        assert!(is_virtual_adapter("WSL"));
        assert!(is_virtual_adapter("vEthernet (WSL (Hyper-V firewall))"));
        assert!(is_virtual_adapter("Clash Tunnel"));
        assert!(is_virtual_adapter("Mihomo"));
        assert!(is_virtual_adapter("sing-box tun"));
        assert!(is_virtual_adapter("蓝牙网络连接"));
        assert!(!is_virtual_adapter("Tailscale"));
        assert!(!is_virtual_adapter("ZeroTier One [abcd]"));
        assert!(!is_virtual_adapter("WLAN"));
        assert!(!is_virtual_adapter("以太网"));

        let mut found = Vec::new();
        push_detected_address(&mut found, "10.20.0.1", "Karing TUN Network Adapter");
        push_detected_address(&mut found, "172.25.80.1", "vEthernet (WSL)");
        push_detected_address(&mut found, "192.168.1.50", "WLAN");
        push_detected_address(&mut found, "100.64.0.12", "Tailscale");
        found.sort_by_key(|item| kind_priority(&item.kind));

        assert_eq!(found[0].kind, "tailscale");
        assert_eq!(found[1].kind, "lan");
        assert_eq!(found[2].kind, "virtual");
        assert_eq!(
            found[2].label,
            "虚拟网卡 10.20.0.1（Karing TUN Network Adapter）"
        );

        let cfg = RemoteConsoleConfig {
            bind_host: "0.0.0.0".to_string(),
            ..Default::default()
        };
        let urls = build_access_urls(&cfg, 18950, &found);
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].kind, "tailscale");
        assert_eq!(urls[0].url, "http://100.64.0.12:18950/remote");
        assert_eq!(urls[1].kind, "lan");
        assert_eq!(urls[1].url, "http://192.168.1.50:18950/remote");
        assert_eq!(
            access_url_from(&cfg, 18950, &found).as_deref(),
            Some("http://100.64.0.12:18950/remote")
        );

        // Even if only virtual exists, access_url_from does not pick virtual.
        let only_virtual = vec![NetworkAddress {
            address: "10.20.0.1".to_string(),
            label: "虚拟网卡 10.20.0.1（Karing TUN Network Adapter）".to_string(),
            kind: "virtual".to_string(),
        }];
        assert_eq!(
            access_url_from(&cfg, 18950, &only_virtual).as_deref(),
            Some("http://127.0.0.1:18950/remote")
        );
    }

    #[test]
    fn xyf1_encoding_and_binary_screencast_frame_work() {
        let jpeg = [0xffu8, 0xd8, 0xff, 0xd9];
        let encoded = encode_xyf1_frame(true, 1920, 1080, 1_733_980_000_001, &jpeg);
        assert_eq!(encoded.len(), 20 + jpeg.len());
        assert_eq!(&encoded[0..4], b"XYF1");
        assert_eq!(encoded[4], XYF1_FLAG_STILL_HQ);
        assert_eq!(&encoded[5..8], &[0, 0, 0]);
        assert_eq!(u16::from_be_bytes([encoded[8], encoded[9]]), 1920);
        assert_eq!(u16::from_be_bytes([encoded[10], encoded[11]]), 1080);
        assert_eq!(
            u64::from_be_bytes(encoded[12..20].try_into().unwrap()),
            1_733_980_000_001
        );
        assert_eq!(&encoded[20..], &jpeg);

        let mut tracker = ScreencastState::default();
        let raw_b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let (ack, bin, dims) = tracker
            .handle_frame_binary(&json!({
                "data": raw_b64,
                "sessionId": 42,
                "metadata": { "deviceWidth": 1440, "deviceHeight": 1050 }
            }))
            .unwrap();
        assert_eq!(ack, json!({ "sessionId": 42 }));
        assert_eq!(dims, (1440, 1050));
        assert_eq!(&bin[0..4], b"XYF1");
        assert_eq!(bin[4], 0x00);
        assert_eq!(u16::from_be_bytes([bin[8], bin[9]]), 1440);
        assert_eq!(u16::from_be_bytes([bin[10], bin[11]]), 1050);
        assert_eq!(&bin[20..], &jpeg);
    }

    #[test]
    fn dynamic_max_height_and_key_modifiers_work() {
        let mut cfg = ScreencastConfig::from_query_full(None, None, None, None, None);
        assert_eq!(cfg.effective_max_height(500), 800);
        assert_eq!(cfg.effective_max_height(1440), 1440);
        assert_eq!(cfg.effective_max_height(3000), 2200);

        cfg.apply_configure(&json!({
            "maxHeight": 1600,
            "everyNthFrame": 2,
        }));
        assert_eq!(cfg.effective_max_height(900), 1600);
        assert_eq!(cfg.every_nth_frame, 2);

        let start = start_screencast_params(cfg, 900);
        assert_eq!(start["maxHeight"], 1600);
        assert_eq!(start["everyNthFrame"], 2);

        let ctrl_v = build_cdp_key_event(
            "keyDown",
            &json!({
                "key": "v",
                "code": "KeyV",
                "windowsVirtualKeyCode": 86,
                "modifiers": 2,
            }),
        )
        .unwrap();
        assert_eq!(ctrl_v["modifiers"], 2);
        assert_eq!(ctrl_v["text"], "");
        assert_eq!(ctrl_v["windowsVirtualKeyCode"], 86);

        let plain_a = build_cdp_key_event(
            "keyDown",
            &json!({
                "key": "a",
                "code": "KeyA",
                "windowsVirtualKeyCode": 65,
                "modifiers": 0,
            }),
        )
        .unwrap();
        assert_eq!(plain_a["text"], "a");

        assert_eq!(truncate_utf8_bytes("hello你好", 7), "hello");
        assert_eq!(truncate_utf8_bytes("hello你好", 8), "hello你");
    }

    #[test]
    fn viewport_spec_clamping_and_remote_ui_v3_invariants() {
        assert_eq!(clamp_viewport_spec(100, 100, 0.2), (360, 360, 1.0));
        assert_eq!(clamp_viewport_spec(393, 852, 2.0), (393, 852, 2.0));
        assert_eq!(clamp_viewport_spec(9999, 9999, 5.0), (2560, 2400, 2.0));
        assert_eq!(clamp_viewport_spec(1920, 1080, f64::NAN), (1920, 1080, 1.0));

        assert!(REMOTE_UI.contains("id=\"ime-proxy\""));
        assert!(REMOTE_UI.contains("id=\"desktop-edge-pill\""));
        assert!(REMOTE_UI.contains("id=\"desktop-hud\""));
        assert!(REMOTE_UI.contains("id=\"d-tab-new\""));
        assert!(REMOTE_UI.contains("id=\"d-tab-close\""));
        assert!(REMOTE_UI.contains("id=\"d-go-new\""));
        assert!(REMOTE_UI.contains("id=\"mobile-edge-tab\""));
        assert!(REMOTE_UI.contains("id=\"mobile-hud-sheet\""));
        assert!(REMOTE_UI.contains("id=\"m-tab-new\""));
        assert!(REMOTE_UI.contains("id=\"m-tab-close\""));
        assert!(REMOTE_UI.contains("id=\"m-go-new\""));
        assert!(REMOTE_UI.contains("/tabs/new"));
        assert!(REMOTE_UI.contains("/tabs/close"));
        assert!(REMOTE_UI.contains("targetsChanged"));
        assert!(REMOTE_UI.contains("createImageBitmap"));
        assert!(REMOTE_UI.contains("canvasLogicalW"));
        assert!(REMOTE_UI.contains("inputSync"));
        assert!(REMOTE_UI.contains("visualViewport"));
        assert!(!REMOTE_UI.contains("class=\"composer\""));
        assert!(!REMOTE_UI.contains(">滚动模式<"));
    }

    #[tokio::test]
    async fn e2e_remote_viewport_override_and_isolated_input_probe() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let local_kernel = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../../kernel/148.0.7778.215/ungoogled-chromium_148.0.7778.215-1.1_windows_x64/chrome.exe",
        );
        let kernel = std::env::var_os("XIYA_E2E_KERNEL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| local_kernel.is_file().then_some(local_kernel));
        let Some(kernel_path) = kernel else {
            eprintln!("未找到本地 Chromium 内核，跳过 Remote Console 3.0 真实视口与输入探测验证");
            return;
        };

        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定测试 HTTP 端口失败");
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let mut read_len = 0usize;
                    while read_len < req_buf.len() {
                        match tokio::time::timeout(
                            Duration::from_millis(1000),
                            socket.read(&mut req_buf[read_len..]),
                        )
                        .await
                        {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                read_len += n;
                                if req_buf[..read_len].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let body = "<!doctype html><html><body style=\"margin:0;padding:16px\"><input id=\"q\" type=\"search\" style=\"width:240px;height:44px;display:block;margin-bottom:12px\"><button id=\"btn\" style=\"width:120px;height:40px;display:block\">Go</button></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.shutdown().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(250),
                        socket.read(&mut req_buf),
                    )
                    .await;
                });
            }
        });

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "xiya-remote3-e2e-{}-{nanos}",
            std::process::id()
        ));
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = cdp::wait_cdp_ready(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await?;
            let page_ws = cdp::wait_page_ws(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await?;
            let mut page = cdp::CdpClient::connect(&page_ws).await?;
            let _ = page.call("Page.enable", json!({})).await;
            let _ = page
                .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
                .await;
            page.call(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": 393, "height": 852, "deviceScaleFactor": 2.0, "mobile": false }),
            )
            .await?;
            page.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/") }),
            )
            .await?;

            let mut ready = false;
            let mut last_state = String::new();
            for _ in 0..80 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                match cdp::eval_in_isolated_world_client(
                    &mut page,
                    "(() => ({ href: location.href, ready: document.readyState, w: innerWidth, h: innerHeight }))()",
                    false,
                )
                .await
                {
                    Ok(val) => {
                        last_state = val.to_string();
                        if val["href"].as_str().unwrap_or_default().contains("127.0.0.1")
                            && val["ready"] == "complete"
                        {
                            assert_eq!(val["w"], 393);
                            assert_eq!(val["h"], 852);
                            ready = true;
                            break;
                        }
                    }
                    Err(err) => {
                        last_state = format!("err:{err}");
                    }
                }
            }
            if !ready {
                return Err(format!("Remote Console 3.0 测试页未能加载完成: {last_state}"));
            }

            let shot = page
                .call(
                    "Page.captureScreenshot",
                    json!({ "format": "jpeg", "quality": 75, "optimizeForSpeed": true }),
                )
                .await?;
            assert!(shot["data"].as_str().is_some_and(|s| !s.is_empty()));

            let initial = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            let rects = initial["rects"].as_array().ok_or("缺少 rects 数组")?;
            assert!(!rects.is_empty(), "应识别到可见 search 输入框: {initial}");
            let r = rects[0].as_array().unwrap();
            assert_eq!(r[4].as_str(), Some("search"));
            let click_x = r[0].as_f64().unwrap() + r[2].as_f64().unwrap() * 0.5;
            let click_y = r[1].as_f64().unwrap() + r[3].as_f64().unwrap() * 0.5;

            for evt in ["mousePressed", "mouseReleased"] {
                page.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": evt,
                        "x": click_x,
                        "y": click_y,
                        "button": "left",
                        "buttons": if evt == "mousePressed" { 1 } else { 0 },
                        "clickCount": 1
                    }),
                )
                .await?;
            }
            let focused = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            assert_eq!(focused["active"]["editable"], json!(true));
            assert_eq!(focused["active"]["mode"], json!("search"));

            // 点击下方非输入按钮 -> 应失焦为 editable=false
            for evt in ["mousePressed", "mouseReleased"] {
                page.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": evt,
                        "x": 60.0,
                        "y": 90.0,
                        "button": "left",
                        "buttons": if evt == "mousePressed" { 1 } else { 0 },
                        "clickCount": 1
                    }),
                )
                .await?;
            }
            let blurred = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            assert_eq!(blurred["active"]["editable"], json!(false));

            // 验证 Page 级 Target.setDiscoverTargets 与多标签页新建/保留/独立导航/关闭闭环
            page.call("Target.setDiscoverTargets", json!({ "discover": true }))
                .await?;
            let mut browser = cdp::CdpClient::connect(&browser_ws).await?;
            let created = browser
                .call("Target.createTarget", json!({ "url": "about:blank" }))
                .await?;
            let tab2_id = created["targetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Target.createTarget 未返回 targetId")?
                .to_string();

            let mut tab2_ws = String::new();
            for _ in 0..20 {
                let listing = fetch_targets_json(cdp_port).await?;
                let parsed = targets_from_list(&listing)?;
                if parsed.len() >= 2 && page_ws_from_targets(&listing, &tab2_id).is_ok() {
                    tab2_ws = page_ws_from_targets(&listing, &tab2_id)?;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(!tab2_ws.is_empty(), "新建的 about:blank 标签页必须出现在 targets_from_list 中");

            let mut tab2 = cdp::CdpClient::connect(&tab2_ws).await?;
            tab2.call("Page.enable", json!({})).await?;
            tab2.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/?tab=2") }),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(300)).await;

            // 确认第 1 个标签页仍在原 URL，不会被新标签页导航覆盖
            let tab1_href = cdp::eval_in_isolated_world_client(&mut page, "location.href", false).await?;
            assert_eq!(tab1_href, json!(format!("http://127.0.0.1:{http_port}/")));

            drop(tab2);
            browser
                .call("Target.closeTarget", json!({ "targetId": tab2_id }))
                .await?;
            tokio::time::sleep(Duration::from_millis(120)).await;
            let after_close = targets_from_list(&fetch_targets_json(cdp_port).await?)?;
            assert_eq!(after_close.len(), 1, "关闭第 2 个标签页后应保留第 1 个页面");

            drop(page);
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("Remote Console 3.0 手机视口覆盖、首帧截图与隔离世界输入聚焦检测应全部通过");
    }

    #[test]
    fn relay_limiter_key_separates_relayed_clients_and_blocks_forged_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-xiya-relay-via", HeaderValue::from_static("1"));
        headers.insert("x-xiya-relay-client-ip", HeaderValue::from_static("203.0.113.9"));
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let lan: IpAddr = "192.168.1.50".parse().unwrap();
        assert_eq!(
            extract_client_limiter_key(loopback, &headers),
            LimiterKey::Relay("203.0.113.9".parse().unwrap())
        );
        assert_eq!(
            extract_client_limiter_key(lan, &headers),
            LimiterKey::Direct(lan)
        );
    }

    #[test]
    fn post_csrf_requires_custom_header_for_cookie_requests() {
        let mut headers = HeaderMap::new();
        assert!(verify_post_csrf(&headers).is_err());
        headers.insert("x-requested-with", HeaderValue::from_static("XiyaRemote"));
        assert!(verify_post_csrf(&headers).is_ok());

        let mut bearer_headers = HeaderMap::new();
        bearer_headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer tok"));
        assert!(verify_post_csrf(&bearer_headers).is_ok());
    }

    #[test]
    fn ws_origin_checks_same_host_and_relayed_forwarded_host() {
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let lan: IpAddr = "192.168.1.25".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::ORIGIN, HeaderValue::from_static("http://192.168.1.10:18950"));
        h.insert(axum::http::header::HOST, HeaderValue::from_static("192.168.1.10:18950"));
        assert!(verify_ws_origin(lan, &h).is_ok());

        h.insert(axum::http::header::ORIGIN, HeaderValue::from_static("http://evil.example"));
        assert!(verify_ws_origin(lan, &h).is_err());

        let mut relayed = HeaderMap::new();
        relayed.insert("x-xiya-relay-via", HeaderValue::from_static("1"));
        relayed.insert("x-xiya-forwarded-host", HeaderValue::from_static("team.example.com"));
        relayed.insert(axum::http::header::HOST, HeaderValue::from_static("127.0.0.1:18950"));
        relayed.insert(axum::http::header::ORIGIN, HeaderValue::from_static("https://team.example.com"));
        assert!(verify_ws_origin(loopback, &relayed).is_ok());
        // Untrusted non-loopback peer cannot spoof x-xiya-forwarded-host.
        assert!(verify_ws_origin(lan, &relayed).is_err());
    }
}
