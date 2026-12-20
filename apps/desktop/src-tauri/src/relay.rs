//! M5：经 Team Server 的反向中继客户端。
//!
//! 桌面端始终只在本机 `127.0.0.1` 监听远程监工服务（见 `remote_console`）。当用户点开
//! 「经 Team Server 反向中继」后，本模块会使用团队登录 Token 主动外连 team-server 的
//! `/api/v1/relay/host` WebSocket，并把服务端转来的 HTTP / WebSocket 请求代理到本机
//! 远程监工端口。主机的口令、限流与 HttpOnly Cookie 校验仍然发生在主机侧，team-server
//! 只做双向隧道，不存储、不解析会话内容。
//!
//! 连接带心跳与指数退避重连（1s → 60s），所有状态通过 `get_relay_status` 暴露给前端。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use futures_util::{Sink, SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, watch, Notify};
use tokio::time::{sleep_until, timeout_at, Instant};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use crate::models::PersistedState;
use crate::k30::client::K30Client;
use crate::AppContext;

const HEARTBEAT_SECS: u64 = 20;
/// 超过该时长没有收到任何入站帧（文本 / Ping / Pong）就判定链路假死并重连。
const IDLE_TIMEOUT_SECS: u64 = 90;
const RECONNECT_MIN_MS: u64 = 1_000;
const RECONNECT_MAX_MS: u64 = 60_000;
const REQUEST_TIMEOUT_SECS: u64 = 30;
const MAX_RELAY_BODY: usize = 2 * 1024 * 1024;
const EVENT_NAME: &str = "relay-state-changed";
const BIN_CAP_V1: &str = "ws_bin_v1";
const BIN_CAP_V2: &str = "ws_bin_v2";
const BIN_KIND_SERVER_TO_HOST_BINARY: u8 = 0x01;
const BIN_KIND_HOST_TO_SERVER_BINARY: u8 = 0x02;
const BIN_KIND_SERVER_TO_HOST_TEXT: u8 = 0x03;
const BIN_KIND_HOST_TO_SERVER_TEXT: u8 = 0x04;
const BIN_KIND_SERVER_TO_HOST_ORDERED_BIN: u8 = 0x05;
const BIN_KIND_HOST_TO_SERVER_ORDERED_BIN: u8 = 0x06;
const BIN_HEADER_LEN: usize = 9;
const ORDERED_MAX_FRAMES: usize = 512;
const ORDERED_MAX_BYTES: usize = 16 * 1024 * 1024;
const ORDERED_SLOW_TIMEOUT: Duration = Duration::from_secs(5);

type WsStream = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

// ---------------------------------------------------------------------------
// 配置与视图
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RelayConfig {
    /// 是否启用经 Team Server 的反向中继（默认关闭）。
    #[serde(default)]
    pub enabled: bool,
    /// 主机在团队内的唯一标识，例如 `my-pc`。
    #[serde(default)]
    pub host_id: String,
}

impl RelayConfig {
    /// 归一化并校验；启用时 hostId 必填。
    pub fn sanitized(&self) -> Result<RelayConfig, String> {
        let host_id = self.host_id.trim().to_string();
        if self.enabled || !host_id.is_empty() {
            validate_host_id(&host_id)?;
        }
        Ok(RelayConfig {
            enabled: self.enabled,
            host_id,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    enabled: bool,
    host_id: String,
    running: bool,
    connected: bool,
    pub binary_mode: bool,
    reconnects: u64,
    last_error: Option<String>,
    relay_url: Option<String>,
}

#[derive(Clone, Default)]
pub struct Controller {
    inner: Arc<Mutex<Runtime>>,
}

#[derive(Default)]
struct Runtime {
    shutdown: Option<watch::Sender<bool>>,
    task: Option<JoinHandle<()>>,
    running: bool,
    connected: bool,
    binary_mode: bool,
    reconnects: u64,
    last_error: Option<String>,
}

impl Controller {
    pub fn stop(&self) {
        if let Ok(mut runtime) = self.inner.lock() {
            runtime.stop();
        }
    }
}

impl Runtime {
    fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.running = false;
        self.connected = false;
        self.binary_mode = false;
    }
}

// ---------------------------------------------------------------------------
// 纯函数（可单测）
// ---------------------------------------------------------------------------

/// hostId 只允许字母、数字、`-`、`_`，长度 1–64。
pub fn validate_host_id(raw: &str) -> Result<String, String> {
    let host_id = raw.trim();
    if host_id.is_empty() {
        return Err("主机标识不能为空".to_string());
    }
    if host_id.chars().count() > 64 {
        return Err("主机标识不能超过 64 个字符".to_string());
    }
    if !host_id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err("主机标识只能包含字母、数字、- 和 _".to_string());
    }
    Ok(host_id.to_string())
}

/// 指数退避：1s 起步，翻倍，封顶 60s。
pub fn next_backoff(current_ms: u64) -> u64 {
    current_ms.saturating_mul(2).min(RECONNECT_MAX_MS)
}

/// 由团队服务端地址与主机标识拼出中继访问地址（不带结尾 `/`）。
pub fn relay_base_url(server_url: &str, host_id: &str) -> Option<String> {
    let server = server_url.trim().trim_end_matches('/');
    if server.is_empty() {
        return None;
    }
    if !server.starts_with("https://") && !server.starts_with("http://") {
        return None;
    }
    let host_id = match validate_host_id(host_id) {
        Ok(valid) => valid,
        Err(err) => {
            eprintln!("[relay] 无效的 host_id，跳过生成中继地址: {err}");
            return None;
        }
    };
    Some(format!("{server}/relay/{host_id}/remote"))
}

/// 仅当中继启用且团队服务端地址可用时返回中继访问地址。
pub(crate) fn relay_remote_base(state: &PersistedState) -> Option<String> {
    if !state.relay.enabled {
        return None;
    }
    relay_base_url(&state.team.server_url, &state.relay.host_id)
}

/// 中继模式下的远程监工告警直达链接。
pub(crate) fn relay_alert_link(state: &PersistedState, profile_id: &str) -> Option<String> {
    if profile_id.trim().is_empty() {
        return None;
    }
    let base = relay_remote_base(state)?;
    Some(format!("{base}#/view/{profile_id}"))
}

fn ws_host_endpoint(server_url: &str, host_id: &str) -> Result<String, String> {
    let server = server_url.trim().trim_end_matches('/');
    let rest = if let Some(rest) = server.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = server.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err("团队服务端地址必须以 http:// 或 https:// 开头".to_string());
    };
    let host_id = validate_host_id(host_id)?;
    Ok(format!(
        "{rest}/api/v1/relay/host?hostId={host_id}"
    ))
}

/// 本机远程监工服务的实际可达地址（含实际绑定 IP 与端口）。
fn local_target(app: &AppHandle) -> Option<String> {
    let ctx = app.try_state::<AppContext>()?;
    ctx.remote_console.local_target()
}

// ---------------------------------------------------------------------------
// 状态维护
// ---------------------------------------------------------------------------

fn lock_runtime(rt: &Arc<Mutex<Runtime>>) -> std::sync::MutexGuard<'_, Runtime> {
    rt.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_connected(rt: &Arc<Mutex<Runtime>>, connected: bool) {
    let mut runtime = lock_runtime(rt);
    runtime.connected = connected;
    runtime.binary_mode = false;
    if connected {
        runtime.last_error = None;
    }
}

fn set_binary_mode(rt: &Arc<Mutex<Runtime>>, enabled: bool) {
    lock_runtime(rt).binary_mode = enabled;
}

fn set_error(rt: &Arc<Mutex<Runtime>>, error: impl Into<String>) {
    lock_runtime(rt).last_error = Some(error.into());
}

fn bump_reconnects(rt: &Arc<Mutex<Runtime>>) {
    let mut runtime = lock_runtime(rt);
    runtime.reconnects = runtime.reconnects.saturating_add(1);
}

pub fn build_status(app: &AppHandle) -> Result<Status, String> {
    let ctx = app.state::<AppContext>();
    let (config, server_url) = ctx.read(|state| {
        Ok((
            state.relay.clone(),
            state.team.server_url.clone(),
        ))
    })?;
    let (running, connected, binary_mode, reconnects, last_error) = {
        let runtime = lock_runtime(&ctx.relay.inner);
        (
            runtime.running,
            runtime.connected,
            runtime.binary_mode,
            runtime.reconnects,
            runtime.last_error.clone(),
        )
    };
    // 即使尚未启用，也先给出预览地址：只要团队服务端地址与 hostId 合法，
    // 用户就能在打开开关前确认手机将要打开的链接。
    let relay_url = relay_base_url(&server_url, &config.host_id);
    Ok(Status {
        enabled: config.enabled,
        host_id: config.host_id,
        running,
        connected,
        binary_mode,
        reconnects,
        last_error,
        relay_url,
    })
}

/// 按持久化配置启动/停止中继客户端。
pub fn restart(app: &AppHandle) {
    let ctx = match app.try_state::<AppContext>() {
        Some(ctx) => ctx,
        None => return,
    };
    let controller = ctx.relay.clone();
    {
        let mut runtime = lock_runtime(&controller.inner);
        runtime.stop();
    }
    let config = match ctx.read(|state| Ok(state.relay.clone())) {
        Ok(config) => config,
        Err(_) => return,
    };
    if !config.enabled || config.host_id.trim().is_empty() {
        // 关闭/未配置时也要通知前端，否则登出后状态不会刷新。
        let _ = app.emit(EVENT_NAME, ());
        return;
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let runtime = controller.inner.clone();
    let handle = tauri::async_runtime::spawn(run_loop(app.clone(), runtime.clone(), shutdown_rx));
    {
        let mut runtime = lock_runtime(&controller.inner);
        runtime.shutdown = Some(shutdown_tx);
        runtime.task = Some(handle);
        runtime.running = true;
        runtime.connected = false;
        runtime.binary_mode = false;
        runtime.last_error = None;
    }
    let _ = app.emit(EVENT_NAME, ());
}

pub async fn start_if_enabled(app: AppHandle) {
    let enabled = app
        .try_state::<AppContext>()
        .and_then(|ctx| ctx.read(|state| Ok(state.relay.enabled)).ok())
        .unwrap_or(false);
    if enabled {
        restart(&app);
    }
}

// ---------------------------------------------------------------------------
// 连接循环
// ---------------------------------------------------------------------------

async fn sleep_or_stop(ms: u64, shutdown: &mut watch::Receiver<bool>) -> bool {
    let sleep = tokio::time::sleep(std::time::Duration::from_millis(ms));
    tokio::pin!(sleep);
    tokio::select! {
        _ = sleep => false,
        changed = shutdown.changed() => changed.is_ok() && *shutdown.borrow(),
    }
}

async fn run_loop(
    app: AppHandle,
    runtime: Arc<Mutex<Runtime>>,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut delay = RECONNECT_MIN_MS;
    let mut has_attempted_connection = false;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let snapshot = match app.try_state::<AppContext>() {
            Some(ctx) => ctx.read(|state| {
                Ok((
                    state.relay.enabled,
                    state.relay.host_id.clone(),
                    state.team.server_url.clone(),
                    state.team.session_token.clone(),
                ))
            }),
            None => break,
        };
        let Ok((enabled, host_id, server_url, token)) = snapshot else {
            break;
        };
        if !enabled || host_id.trim().is_empty() {
            break;
        }
        if server_url.trim().is_empty() || token.trim().is_empty() {
            set_error(&runtime, "尚未连接团队服务端，或登录已失效");
            let _ = app.emit(EVENT_NAME, ());
            if sleep_or_stop(delay, &mut shutdown).await {
                break;
            }
            delay = next_backoff(delay);
            continue;
        }
        let endpoint = match ws_host_endpoint(&server_url, &host_id) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                set_error(&runtime, error);
                let _ = app.emit(EVENT_NAME, ());
                if sleep_or_stop(delay, &mut shutdown).await {
                    break;
                }
                delay = next_backoff(delay);
                continue;
            }
        };
        if has_attempted_connection {
            bump_reconnects(&runtime);
        }
        has_attempted_connection = true;
        match connect_host(&endpoint, &token).await {
            Ok(stream) => {
                delay = RECONNECT_MIN_MS;
                set_connected(&runtime, true);
                let _ = app.emit(EVENT_NAME, ());
                serve(app.clone(), runtime.clone(), stream, shutdown.clone(), host_id.clone())
                    .await;
                set_connected(&runtime, false);
                let _ = app.emit(EVENT_NAME, ());
            }
            Err(error) => {
                set_error(&runtime, format!("连接团队服务端失败：{error}"));
                let _ = app.emit(EVENT_NAME, ());
            }
        }
        if sleep_or_stop(delay, &mut shutdown).await {
            break;
        }
        delay = next_backoff(delay);
    }
    let mut runtime = lock_runtime(&runtime);
    runtime.running = false;
    runtime.connected = false;
    runtime.binary_mode = false;
    drop(runtime);
    let _ = app.emit(EVENT_NAME, ());
}

async fn connect_host(endpoint: &str, token: &str) -> Result<WsStream, String> {
    let mut request = endpoint
        .into_client_request()
        .map_err(|error| format!("构造中继握手失败：{error}"))?;
    let header = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| "团队登录令牌格式无效".to_string())?;
    request.headers_mut().insert("authorization", header);
    let (stream, _response) = tokio_tungstenite::connect_async_with_config(request, None, true)
        .await
        .map_err(|error| error.to_string())?;
    Ok(stream)
}

fn idle_deadline(last_seen: Instant) -> Instant {
    last_seen + Duration::from_secs(IDLE_TIMEOUT_SECS)
}

fn idle_error() -> String {
    format!("中继连接 {IDLE_TIMEOUT_SECS} 秒无入站数据，正在重连")
}

async fn send_before_idle<S>(
    sink: &mut S,
    message: WsMessage,
    deadline: Instant,
) -> Result<(), String>
where
    S: Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    timeout_at(deadline, sink.send(message))
        .await
        .map_err(|_| idle_error())?
        .map_err(|error| format!("写入中继连接失败：{error}"))
}

const XYF1_MAGIC: &[u8; 4] = b"XYF1";
const XYF1_HEADER_LEN: usize = 20;

#[derive(Default)]
struct HostOrderedQueue {
    state: Mutex<HostOrderedState>,
    drain: Notify,
    space: Notify,
}

#[derive(Default)]
struct HostOrderedState {
    frames: VecDeque<(u64, Vec<u8>)>,
    bytes: usize,
}

impl HostOrderedQueue {
    fn try_push(&self, id: u64, payload: &[u8]) -> bool {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if guard.frames.len() >= ORDERED_MAX_FRAMES
            || guard.bytes.saturating_add(payload.len()) > ORDERED_MAX_BYTES
        {
            return false;
        }
        guard.bytes = guard.bytes.saturating_add(payload.len());
        guard.frames.push_back((id, payload.to_vec()));
        drop(guard);
        self.drain.notify_one();
        true
    }

    async fn push(&self, id: u64, payload: &[u8], timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.try_push(id, payload) {
                return true;
            }
            let notified = self.space.notified();
            tokio::pin!(notified);
            if self.try_push(id, payload) {
                return true;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                return false;
            }
        }
    }

    fn try_pop(&self) -> Option<(u64, Vec<u8>)> {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let (id, payload) = guard.frames.pop_front()?;
        guard.bytes = guard.bytes.saturating_sub(payload.len());
        let has_space = guard.frames.len() < ORDERED_MAX_FRAMES
            && guard.bytes < ORDERED_MAX_BYTES;
        drop(guard);
        if has_space {
            self.space.notify_waiters();
        }
        Some((id, payload))
    }

    async fn next_frame(&self) -> (u64, Vec<u8>) {
        loop {
            let notified = self.drain.notified();
            tokio::pin!(notified);
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            notified.await;
        }
    }
}

#[derive(Clone)]
struct OutboundSender {
    ctrl: mpsc::UnboundedSender<WsMessage>,
    media: Arc<Mutex<MediaCoalescer>>,
    notify: Arc<Notify>,
    ordered: Arc<HostOrderedQueue>,
}

#[derive(Default)]
struct MediaCoalescer {
    order: VecDeque<u64>,
    frames: HashMap<u64, WsMessage>,
}

struct MediaReceiver {
    media: Arc<Mutex<MediaCoalescer>>,
    notify: Arc<Notify>,
}

struct OutboundReceiver {
    ctrl: mpsc::UnboundedReceiver<WsMessage>,
    media: MediaReceiver,
    ordered: Arc<HostOrderedQueue>,
}

fn outbound_channel() -> (OutboundSender, OutboundReceiver) {
    let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();
    let media = Arc::new(Mutex::new(MediaCoalescer::default()));
    let notify = Arc::new(Notify::new());
    let ordered = Arc::new(HostOrderedQueue::default());
    (
        OutboundSender {
            ctrl: ctrl_tx,
            media: media.clone(),
            notify: notify.clone(),
            ordered: ordered.clone(),
        },
        OutboundReceiver {
            ctrl: ctrl_rx,
            media: MediaReceiver { media, notify },
            ordered,
        },
    )
}

impl OutboundSender {
    fn send_ctrl(&self, msg: WsMessage) {
        let _ = self.ctrl.send(msg);
    }

    fn send_ctrl_json(&self, value: Value) {
        self.send_ctrl(WsMessage::Text(value.to_string()));
    }

    fn send_media(&self, id: u64, msg: WsMessage) {
        let mut coalescer = self.media.lock().unwrap_or_else(|p| p.into_inner());
        if !coalescer.frames.contains_key(&id) {
            coalescer.order.push_back(id);
        }
        coalescer.frames.insert(id, msg);
        drop(coalescer);
        self.notify.notify_one();
    }

    async fn send_ordered(&self, id: u64, payload: &[u8], timeout: Duration) -> bool {
        self.ordered.push(id, payload, timeout).await
    }
}

impl MediaReceiver {
    fn pop_media(&self) -> Option<WsMessage> {
        let mut coalescer = self.media.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(id) = coalescer.order.pop_front() {
            if let Some(msg) = coalescer.frames.remove(&id) {
                return Some(msg);
            }
        }
        None
    }

    async fn next_media(&self) -> WsMessage {
        loop {
            let notified = self.notify.notified();
            if let Some(msg) = self.pop_media() {
                return msg;
            }
            notified.await;
        }
    }
}

enum LocalWsCmd {
    Text(String),
    Binary(Vec<u8>),
    Close,
}

struct OrderedLocalSender {
    tx: mpsc::Sender<LocalWsCmd>,
    bytes: Arc<AtomicUsize>,
}

struct OrderedLocalReceiver {
    rx: mpsc::Receiver<LocalWsCmd>,
    bytes: Arc<AtomicUsize>,
}

enum LocalWsSender {
    Legacy(mpsc::UnboundedSender<LocalWsCmd>),
    Ordered(OrderedLocalSender),
}

enum LocalWsReceiver {
    Legacy(mpsc::UnboundedReceiver<LocalWsCmd>),
    Ordered(OrderedLocalReceiver),
}

impl LocalWsSender {
    fn is_closed(&self) -> bool {
        match self {
            Self::Legacy(sender) => sender.is_closed(),
            Self::Ordered(sender) => sender.tx.is_closed(),
        }
    }
}

async fn recv_local_ws(receiver: &mut LocalWsReceiver) -> Option<LocalWsCmd> {
    match receiver {
        LocalWsReceiver::Legacy(receiver) => receiver.recv().await,
        LocalWsReceiver::Ordered(receiver) => {
            let command = receiver.rx.recv().await?;
            let len = local_ws_cmd_len(&command);
            let _ = receiver.bytes.try_update(
                Ordering::AcqRel,
                Ordering::Acquire,
                |current| Some(current.saturating_sub(len)),
            );
            Some(command)
        }
    }
}

fn encode_binary_tunnel(kind: u8, id: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BIN_HEADER_LEN + payload.len());
    out.push(kind);
    out.extend_from_slice(&id.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn decode_binary_tunnel(bytes: &[u8]) -> Option<(u8, u64, &[u8])> {
    if bytes.len() < BIN_HEADER_LEN {
        return None;
    }
    let kind = bytes[0];
    let id_bytes: [u8; 8] = match bytes[1..BIN_HEADER_LEN].try_into() {
        Ok(buf) => buf,
        Err(_) => return None,
    };
    let id = u64::from_be_bytes(id_bytes);
    Some((kind, id, &bytes[BIN_HEADER_LEN..]))
}

fn transcode_xyf1_to_legacy_json(bytes: &[u8]) -> Option<Value> {
    if bytes.len() < XYF1_HEADER_LEN || &bytes[0..4] != XYF1_MAGIC {
        return None;
    }
    let flags = bytes[4];
    let width = u16::from_be_bytes([bytes[8], bytes[9]]);
    let height = u16::from_be_bytes([bytes[10], bytes[11]]);
    let ts_bytes: [u8; 8] = match bytes[12..20].try_into() {
        Ok(buf) => buf,
        Err(_) => return None,
    };
    let ts_ms = u64::from_be_bytes(ts_bytes);
    let jpeg = &bytes[XYF1_HEADER_LEN..];
    Some(json!({
        "type": "frame",
        "format": "jpeg",
        "width": width,
        "height": height,
        "ts": ts_ms,
        "still": (flags & 1) != 0,
        "data": base64::engine::general_purpose::STANDARD.encode(jpeg),
    }))
}

fn hello_ack_supports_binary(value: &Value) -> bool {
    value
        .get("caps")
        .and_then(Value::as_array)
        .is_some_and(|caps| caps.iter().any(|cap| cap.as_str() == Some("ws_bin_v1")))
}

fn hello_ack_supports_binary_v2(value: &Value) -> bool {
    value
        .get("caps")
        .and_then(Value::as_array)
        .is_some_and(|caps| caps.iter().any(|cap| cap.as_str() == Some(BIN_CAP_V2)))
}

fn send_local_ws(sender: &LocalWsSender, cmd: LocalWsCmd) -> bool {
    match sender {
        LocalWsSender::Legacy(sender) => sender.send(cmd).is_ok(),
        LocalWsSender::Ordered(sender) => {
            let len = local_ws_cmd_len(&cmd);
            if !reserve_ordered_local_bytes(&sender.bytes, len) {
                return false;
            }
            if sender.tx.try_send(cmd).is_ok() {
                true
            } else {
                let _ = sender.bytes.try_update(
                    Ordering::AcqRel,
                    Ordering::Acquire,
                    |current| Some(current.saturating_sub(len)),
                );
                false
            }
        }
    }
}

fn local_ws_cmd_len(cmd: &LocalWsCmd) -> usize {
    match cmd {
        LocalWsCmd::Text(text) => text.len(),
        LocalWsCmd::Binary(bytes) => bytes.len(),
        LocalWsCmd::Close => 0,
    }
}

fn reserve_ordered_local_bytes(bytes: &AtomicUsize, len: usize) -> bool {
    let mut current = bytes.load(Ordering::Acquire);
    loop {
        let Some(next) = current.checked_add(len) else {
            return false;
        };
        if next > ORDERED_MAX_BYTES {
            return false;
        }
        match bytes.compare_exchange_weak(
            current,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

async fn shared_edge_hosts_for_hello(app: &AppHandle) -> Vec<Value> {
    let hosts = app
        .try_state::<AppContext>()
        .and_then(|ctx| {
            ctx.read(|state| {
                Ok(state
                    .k30_hosts
                    .iter()
                    .filter(|host| host.share_via_relay)
                    .cloned()
                    .collect::<Vec<_>>())
            })
            .ok()
        })
        .unwrap_or_default();
    let mut summaries = Vec::new();
    for host in hosts {
        let count = match K30Client::new(&host.base_url) {
            Ok(client) => tokio::time::timeout(Duration::from_secs(2), client.list_instances())
                .await
                .ok()
                .and_then(|result| result.ok())
                .map(|instances| instances.len() as u32)
                .unwrap_or(0),
            Err(_) => 0,
        };
        summaries.push(json!({
            "id": host.id,
            "name": host.name,
            "instanceCount": count,
        }));
    }
    summaries
}

async fn serve(
    app: AppHandle,
    runtime: Arc<Mutex<Runtime>>,
    stream: WsStream,
    mut shutdown: watch::Receiver<bool>,
    host_id: String,
) {
    let (mut sink, mut incoming) = stream.split();
    let mut last_seen = Instant::now();
    let shared_edge_hosts = shared_edge_hosts_for_hello(&app).await;
    let hello = WsMessage::Text(
        json!({
            "type": "hello",
            "hostId": host_id,
            "caps": [BIN_CAP_V1, BIN_CAP_V2],
            "sharedEdgeHosts": shared_edge_hosts,
        })
        .to_string(),
    );
    if let Err(error) = send_before_idle(&mut sink, hello, idle_deadline(last_seen)).await {
        set_error(&runtime, error);
        return;
    }
    let (out_tx, mut out_rx) = outbound_channel();
    let binary_mode = Arc::new(AtomicBool::new(false));
    let binary_v2_mode = Arc::new(AtomicBool::new(false));
    let mut ws_channels: HashMap<u64, LocalWsSender> = HashMap::new();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(HEARTBEAT_SECS));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            _ = sleep_until(idle_deadline(last_seen)) => {
                set_error(&runtime, idle_error());
                break;
            }
            Some(msg) = out_rx.ctrl.recv() => {
                if let Err(error) = send_before_idle(&mut sink, msg, idle_deadline(last_seen)).await {
                    set_error(&runtime, error);
                    break;
                }
            }
            message = incoming.next() => {
                if matches!(&message, Some(Ok(_))) {
                    last_seen = Instant::now();
                }
                match message {
                    Some(Ok(WsMessage::Text(text))) => {
                        handle_host_frame(
                            &app,
                            &runtime,
                            &binary_mode,
                            &binary_v2_mode,
                            &out_tx,
                            &mut ws_channels,
                            &text,
                        )
                        .await;
                    }
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if let Some(closed_id) = handle_binary_tunnel_frame(&bytes, &mut ws_channels) {
                            out_tx.send_ctrl_json(json!({ "type": "ws_close", "id": closed_id }));
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if let Err(error) = send_before_idle(&mut sink, WsMessage::Pong(payload), idle_deadline(last_seen)).await {
                            set_error(&runtime, error);
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        set_error(&runtime, format!("中继连接断开：{error}"));
                        break;
                    }
                }
            }
            _ = heartbeat.tick() => {
                out_tx.send_ctrl_json(json!({ "type": "ping" }));
            }
            msg = out_rx.media.next_media() => {
                if let Err(error) = send_before_idle(&mut sink, msg, idle_deadline(last_seen)).await {
                    set_error(&runtime, error);
                    break;
                }
            }
            (id, payload) = out_rx.ordered.next_frame() => {
                let packet = encode_binary_tunnel(BIN_KIND_HOST_TO_SERVER_ORDERED_BIN, id, &payload);
                if let Err(error) = send_before_idle(&mut sink, WsMessage::Binary(packet), idle_deadline(last_seen)).await {
                    set_error(&runtime, error);
                    break;
                }
            }
        }
    }
    for (_, sender) in ws_channels.drain() {
        let _ = send_local_ws(&sender, LocalWsCmd::Close);
    }
}

fn handle_binary_tunnel_frame(
    bytes: &[u8],
    ws_channels: &mut HashMap<u64, LocalWsSender>,
) -> Option<u64> {
    let Some((kind, id, payload)) = decode_binary_tunnel(bytes) else {
        return None;
    };
    let Some(sender) = ws_channels.get(&id) else {
        return None;
    };
    match kind {
        BIN_KIND_SERVER_TO_HOST_BINARY => {
            if matches!(sender, LocalWsSender::Legacy(_))
                && !send_local_ws(sender, LocalWsCmd::Binary(payload.to_vec()))
            {
                ws_channels.remove(&id);
                return Some(id);
            }
        }
        BIN_KIND_SERVER_TO_HOST_ORDERED_BIN => {
            if matches!(sender, LocalWsSender::Ordered(_))
                && !send_local_ws(sender, LocalWsCmd::Binary(payload.to_vec()))
            {
                eprintln!("[relay] ordered downstream queue full id={id}; closing stream");
                ws_channels.remove(&id);
                return Some(id);
            }
        }
        BIN_KIND_SERVER_TO_HOST_TEXT => {
            if let Ok(text) = std::str::from_utf8(payload) {
                if !send_local_ws(sender, LocalWsCmd::Text(text.to_string())) {
                    ws_channels.remove(&id);
                    return Some(id);
                }
            }
        }
        _ => {}
    }
    None
}

async fn handle_host_frame(
    app: &AppHandle,
    runtime: &Arc<Mutex<Runtime>>,
    binary_mode: &Arc<AtomicBool>,
    binary_v2_mode: &Arc<AtomicBool>,
    out_tx: &OutboundSender,
    ws_channels: &mut HashMap<u64, LocalWsSender>,
    text: &str,
) {
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(error) => {
            set_error(runtime, format!("中继帧解析失败：{error}"));
            return;
        }
    };
    match value.get("type").and_then(Value::as_str) {
        Some("hello_ack") => {
            if hello_ack_supports_binary(&value) {
                binary_mode.store(true, Ordering::Release);
                binary_v2_mode.store(
                    hello_ack_supports_binary_v2(&value),
                    Ordering::Release,
                );
                set_binary_mode(runtime, true);
                let _ = app.emit(EVENT_NAME, ());
            }
        }
        Some("ping") => {
            out_tx.send_ctrl_json(json!({ "type": "pong" }));
        }
        Some("pong") => {}
        Some("req") => {
            let app = app.clone();
            let sender = out_tx.clone();
            tauri::async_runtime::spawn(async move {
                let response = proxy_http(&app, &value).await;
                sender.send_ctrl_json(response);
            });
        }
        Some("ws_open") => {
            let Some(id) = value.get("id").and_then(Value::as_u64) else {
                return;
            };
            // 回收已经断开的本机 WS 通道，避免长期运行后通道表无限增长。
            ws_channels.retain(|_, tx| !tx.is_closed());
            let ordered = value.get("ordered").and_then(Value::as_bool).unwrap_or(false);
            if ordered && !binary_v2_mode.load(Ordering::Acquire) {
                out_tx.send_ctrl_json(json!({
                    "type": "ws_open_result",
                    "id": id,
                    "ok": false,
                    "error": "ordered stream requires ws_bin_v2",
                }));
                return;
            }
            let (tx, rx) = if ordered {
                let (tx, rx) = mpsc::channel(ORDERED_MAX_FRAMES);
                let bytes = Arc::new(AtomicUsize::new(0));
                (
                    LocalWsSender::Ordered(OrderedLocalSender {
                        tx,
                        bytes: bytes.clone(),
                    }),
                    LocalWsReceiver::Ordered(OrderedLocalReceiver { rx, bytes }),
                )
            } else {
                let (tx, rx) = mpsc::unbounded_channel();
                (LocalWsSender::Legacy(tx), LocalWsReceiver::Legacy(rx))
            };
            ws_channels.insert(id, tx);
            let app = app.clone();
            let out = out_tx.clone();
            let bin = binary_mode.clone();
            let v2 = binary_v2_mode.clone();
            tauri::async_runtime::spawn(async move {
                open_local_ws(app, id, value, rx, out, bin, v2, ordered).await;
            });
        }
        Some("ws_frame") => {
            if let Some(id) = value.get("id").and_then(Value::as_u64) {
                if let Some(sender) = ws_channels.get(&id) {
                    let text = value
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if !send_local_ws(sender, LocalWsCmd::Text(text)) {
                        eprintln!("[relay] local websocket queue full id={id}; closing stream");
                        ws_channels.remove(&id);
                        out_tx.send_ctrl_json(json!({ "type": "ws_close", "id": id }));
                    }
                }
            }
        }
        Some("ws_close") => {
            if let Some(id) = value.get("id").and_then(Value::as_u64) {
                if let Some(sender) = ws_channels.remove(&id) {
                    let _ = send_local_ws(&sender, LocalWsCmd::Close);
                }
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// HTTP / WebSocket 代理
// ---------------------------------------------------------------------------

fn forwarded_request_header(name: &str) -> bool {
    if name.to_ascii_lowercase().starts_with("x-xiya-team-") {
        return true;
    }
    matches!(
        name,
        "cookie"
            | "authorization"
            | "content-type"
            | "accept"
            | "accept-language"
            | "origin"
            | "referer"
            | "user-agent"
            | "cache-control"
            | "x-requested-with"
    )
}

fn forwarded_response_header(name: &str) -> bool {
    matches!(
        name,
        "content-type"
            | "location"
            | "cache-control"
            | "pragma"
            | "expires"
            | "content-disposition"
    )
}

fn error_response(id: u64, status: u16, message: &str) -> Value {
    let body = json!({ "error": message }).to_string();
    json!({
        "type": "resp",
        "id": id,
        "status": status,
        "headers": { "content-type": "application/json" },
        "body": base64::engine::general_purpose::STANDARD.encode(body.as_bytes()),
    })
}

async fn proxy_http(app: &AppHandle, frame: &Value) -> Value {
    let id = frame.get("id").and_then(Value::as_u64).unwrap_or(0);
    let method = frame
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET");
    let path = frame.get("path").and_then(Value::as_str).unwrap_or("");
    if !path.starts_with("/remote") {
        return error_response(id, 400, "非法的中继路径");
    }
    let Some(target) = local_target(app) else {
        return error_response(id, 503, "远程监工服务未开启");
    };
    let body = frame
        .get("body")
        .and_then(Value::as_str)
        .map(|raw| base64::engine::general_purpose::STANDARD.decode(raw))
        .transpose()
        .ok()
        .flatten()
        .unwrap_or_default();
    if body.len() > MAX_RELAY_BODY {
        return error_response(id, 413, "中继请求体超过限制");
    }
    let client = match reqwest::Client::builder()
        .no_proxy()
        .tcp_nodelay(true)
        .timeout(std::time::Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
    {
        Ok(client) => client,
        Err(error) => return error_response(id, 502, &format!("本地中继客户端创建失败：{error}")),
    };
    let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap_or(reqwest::Method::GET);
    let mut request = client
        .request(method, format!("http://{target}{path}"))
        .header("x-xiya-relay-via", "1")
        .header(
            "x-xiya-relay-internal",
            crate::remote_console::relay_internal_token(),
        );
    if let Some(client_ip) = frame
        .get("clientIp")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|raw| raw.parse::<std::net::IpAddr>().is_ok())
    {
        if let Ok(value) = HeaderValue::from_str(client_ip) {
            request = request.header("x-xiya-relay-client-ip", value);
        }
    }
    if let Some(headers) = frame.get("headers").and_then(Value::as_object) {
        for (name, value) in headers {
            if let Some(value) = value.as_str() {
                if name.eq_ignore_ascii_case("host") {
                    if let Ok(hv) = HeaderValue::from_str(value) {
                        request = request.header("x-xiya-forwarded-host", hv);
                    }
                    continue;
                }
                if !forwarded_request_header(name) {
                    continue;
                }
                if let Ok(hv) = HeaderValue::from_str(value) {
                    request = request.header(name.as_str(), hv);
                }
            }
        }
    }
    if !body.is_empty() {
        request = request.body(body);
    }
    match request.send().await {
        Ok(response) => {
            let status = response.status().as_u16();
            let mut headers = serde_json::Map::new();
            for (name, value) in response.headers() {
                let name = name.as_str().to_ascii_lowercase();
                if forwarded_response_header(&name) {
                    if let Ok(value) = value.to_str() {
                        headers.insert(name, Value::String(value.to_string()));
                    }
                }
            }
            let mut set_cookie: Vec<String> = Vec::new();
            for value in response.headers().get_all(reqwest::header::SET_COOKIE) {
                if let Ok(value) = value.to_str() {
                    set_cookie.push(value.to_string());
                }
            }
            let body = response.bytes().await.unwrap_or_default();
            let mut frame = json!({
                "type": "resp",
                "id": id,
                "status": status,
                "headers": Value::Object(headers),
                "body": base64::engine::general_purpose::STANDARD.encode(&body),
            });
            if !set_cookie.is_empty() {
                frame["setCookie"] = json!(set_cookie);
            }
            frame
        }
        Err(error) => error_response(id, 502, &format!("访问本机远程监工失败：{error}")),
    }
}

async fn open_local_ws(
    app: AppHandle,
    id: u64,
    frame: Value,
    mut inbound: LocalWsReceiver,
    out: OutboundSender,
    binary_mode: Arc<AtomicBool>,
    binary_v2_mode: Arc<AtomicBool>,
    ordered: bool,
) {
    let path = frame
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !path.starts_with("/remote") {
        out.send_ctrl_json(json!({ "type": "ws_open_result", "id": id, "ok": false }));
        return;
    }
    let Some(target) = local_target(&app) else {
        out.send_ctrl_json(json!({ "type": "ws_open_result", "id": id, "ok": false }));
        return;
    };
    let endpoint = format!("ws://{target}{path}");
    let mut request = match endpoint.into_client_request() {
        Ok(request) => request,
        Err(_) => {
            out.send_ctrl_json(json!({ "type": "ws_open_result", "id": id, "ok": false }));
            return;
        }
    };
    request
        .headers_mut()
        .insert("x-xiya-relay-via", HeaderValue::from_static("1"));
    if let Ok(value) = HeaderValue::from_str(crate::remote_console::relay_internal_token()) {
        request
            .headers_mut()
            .insert("x-xiya-relay-internal", value);
    }
    let team_identity = frame.get("teamIdentity").and_then(Value::as_object);
    if team_identity.is_some() {
        for (field, header_name) in [
            ("userId", "x-xiya-team-user-id"),
            ("username", "x-xiya-team-username"),
            ("role", "x-xiya-team-role"),
        ] {
            if let Some(raw) = team_identity
                .and_then(|object| object.get(field))
                .and_then(Value::as_str)
            {
                if let (Ok(name), Ok(value)) = (
                    axum::http::HeaderName::from_bytes(header_name.as_bytes()),
                    HeaderValue::from_str(raw),
                ) {
                    request.headers_mut().insert(name, value);
                }
            }
        }
    } else if let Some(headers) = frame.get("headers").and_then(Value::as_object) {
        // Legacy remote-console browser uses cookie/Bearer auth. Team-relayed
        // edge requests never copy member tokens into the host console.
        for (src_name, dst_name) in [
            ("cookie", "cookie"),
            ("authorization", "authorization"),
            ("origin", "origin"),
            ("host", "x-xiya-forwarded-host"),
        ] {
            if let Some(raw) = headers.get(src_name).and_then(Value::as_str) {
                if let (Ok(name), Ok(value)) = (
                    axum::http::HeaderName::from_bytes(dst_name.as_bytes()),
                    HeaderValue::from_str(raw),
                ) {
                    request.headers_mut().insert(name, value);
                }
            }
        }
    }
    match tokio_tungstenite::connect_async_with_config(request, None, true).await {
        Ok((stream, _response)) => {
            out.send_ctrl_json(json!({ "type": "ws_open_result", "id": id, "ok": true }));
            let (mut sink, mut incoming) = stream.split();
            loop {
                tokio::select! {
                    command = recv_local_ws(&mut inbound) => {
                        match command {
                            Some(LocalWsCmd::Text(text)) => {
                                if sink.send(WsMessage::Text(text)).await.is_err() {
                                    break;
                                }
                            }
                            Some(LocalWsCmd::Binary(bytes)) => {
                                if sink.send(WsMessage::Binary(bytes)).await.is_err() {
                                    break;
                                }
                            }
                            Some(LocalWsCmd::Close) => {
                                let _ = sink.send(WsMessage::Close(None)).await;
                                break;
                            }
                            None => break,
                        }
                    }
                    message = incoming.next() => {
                        match message {
                            Some(Ok(WsMessage::Text(text))) => {
                                if binary_mode.load(Ordering::Acquire) {
                                    let packet = encode_binary_tunnel(
                                        BIN_KIND_HOST_TO_SERVER_TEXT,
                                        id,
                                        text.as_bytes(),
                                    );
                                    out.send_ctrl(WsMessage::Binary(packet));
                                } else {
                                    out.send_ctrl_json(json!({ "type": "ws_frame", "id": id, "text": text }));
                                }
                            }
                            Some(Ok(WsMessage::Binary(bytes))) => {
                                if binary_mode.load(Ordering::Acquire) {
                                    if ordered && binary_v2_mode.load(Ordering::Acquire) {
                                        if !out
                                            .send_ordered(id, &bytes, ORDERED_SLOW_TIMEOUT)
                                            .await
                                        {
                                            eprintln!(
                                                "[relay] ordered upstream queue full id={id}; closing stream"
                                            );
                                            out.send_ctrl_json(json!({
                                                "type": "ws_close",
                                                "id": id,
                                                "reason": "ordered_stream_slow",
                                            }));
                                            break;
                                        }
                                    } else {
                                        let packet = encode_binary_tunnel(
                                            BIN_KIND_HOST_TO_SERVER_BINARY,
                                            id,
                                            &bytes,
                                        );
                                        out.send_media(id, WsMessage::Binary(packet));
                                    }
                                } else if let Some(frame_json) = transcode_xyf1_to_legacy_json(&bytes) {
                                    let wrapped = json!({
                                        "type": "ws_frame",
                                        "id": id,
                                        "text": frame_json.to_string(),
                                    });
                                    out.send_media(id, WsMessage::Text(wrapped.to_string()));
                                }
                            }
                            Some(Ok(WsMessage::Close(_))) | None => {
                                out.send_ctrl_json(json!({ "type": "ws_close", "id": id }));
                                break;
                            }
                            Some(Err(_)) => {
                                out.send_ctrl_json(json!({ "type": "ws_close", "id": id }));
                                break;
                            }
                            Some(Ok(_)) => {}
                        }
                    }
                }
            }
        }
        Err(error) => {
            out.send_ctrl_json(json!({
                "type": "ws_open_result",
                "id": id,
                "ok": false,
                "error": error.to_string(),
            }));
        }
    }
}

// ---------------------------------------------------------------------------
// Tauri 命令
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_relay_status(app: AppHandle) -> Result<Status, String> {
    build_status(&app)
}

#[tauri::command]
pub async fn save_relay_config(app: AppHandle, config: RelayConfig) -> Result<Status, String> {
    let config = config.sanitized()?;
    let ctx = app.state::<AppContext>();
    if config.enabled {
        let (server_url, token, remote_enabled) = ctx.read(|state| {
            Ok((
                state.team.server_url.clone(),
                state.team.session_token.clone(),
                state.remote_console.enabled,
            ))
        })?;
        if server_url.trim().is_empty() || token.trim().is_empty() {
            return Err("请先在「团队管理」连接团队服务端，再启用反向中继".to_string());
        }
        if !remote_enabled {
            return Err("请先启用「远程监工服务」，反向中继才能转发访问".to_string());
        }
    }
    ctx.change(|state| {
        state.relay = config.clone();
        Ok(())
    })?;
    restart(&app);
    build_status(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_id_accepts_common_names() {
        assert_eq!(validate_host_id("my-pc").unwrap(), "my-pc");
        assert_eq!(validate_host_id(" office_01 ").unwrap(), "office_01");
        assert!(validate_host_id("a").is_ok());
    }

    #[test]
    fn host_id_rejects_invalid_values() {
        assert!(validate_host_id("").is_err());
        assert!(validate_host_id("   ").is_err());
        assert!(validate_host_id("my pc").is_err());
        assert!(validate_host_id("my/pc").is_err());
        assert!(validate_host_id(&"a".repeat(65)).is_err());
        assert!(validate_host_id("电脑").is_err());
    }

    #[test]
    fn relay_base_url_keeps_scheme_and_trims_slash() {
        assert_eq!(
            relay_base_url("https://team.example.com/", "my-pc").unwrap(),
            "https://team.example.com/relay/my-pc/remote"
        );
        assert_eq!(
            relay_base_url("http://192.168.1.10:8099", "office-01").unwrap(),
            "http://192.168.1.10:8099/relay/office-01/remote"
        );
        assert!(relay_base_url("ftp://team.example.com", "my-pc").is_none());
        assert!(relay_base_url("", "my-pc").is_none());
        assert!(relay_base_url("https://team.example.com", "bad id").is_none());
    }

    #[test]
    fn ws_endpoint_switches_scheme() {
        assert_eq!(
            ws_host_endpoint("https://team.example.com/", "my-pc").unwrap(),
            "wss://team.example.com/api/v1/relay/host?hostId=my-pc"
        );
        assert_eq!(
            ws_host_endpoint("http://127.0.0.1:8099", "my-pc").unwrap(),
            "ws://127.0.0.1:8099/api/v1/relay/host?hostId=my-pc"
        );
        assert!(ws_host_endpoint("team.example.com", "my-pc").is_err());
    }

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(next_backoff(1_000), 2_000);
        assert_eq!(next_backoff(32_000), 60_000);
        assert_eq!(next_backoff(60_000), 60_000);
    }

    #[test]
    fn relay_alert_link_only_when_enabled() {
        let mut state = PersistedState::default();
        state.team.server_url = "https://team.example.com".to_string();
        state.relay = RelayConfig {
            enabled: true,
            host_id: "my-pc".to_string(),
        };
        assert_eq!(
            relay_alert_link(&state, "p1").unwrap(),
            "https://team.example.com/relay/my-pc/remote#/view/p1"
        );
        state.relay.enabled = false;
        assert!(relay_alert_link(&state, "p1").is_none());
    }

    #[test]
    fn idle_deadline_is_ninety_seconds_after_latest_inbound_frame() {
        let connected_at = Instant::now();
        assert_eq!(
            idle_deadline(connected_at),
            connected_at + Duration::from_secs(90)
        );
        let last_frame = connected_at + Duration::from_secs(25);
        assert_eq!(
            idle_deadline(last_frame),
            connected_at + Duration::from_secs(115)
        );
    }

    #[tokio::test]
    async fn stalled_write_cannot_outlive_idle_deadline() {
        let blocked = futures_util::sink::unfold((), |(), _: WsMessage| {
            std::future::pending::<Result<(), tokio_tungstenite::tungstenite::Error>>()
        });
        let mut blocked = std::pin::pin!(blocked);
        let error = send_before_idle(&mut blocked, WsMessage::Ping(Vec::new()), Instant::now())
            .await
            .unwrap_err();
        assert_eq!(error, idle_error());
    }

    #[test]
    fn binary_tunnel_encodes_and_decodes_all_kinds() {
        for (kind, id, payload) in [
            (BIN_KIND_SERVER_TO_HOST_BINARY, 42u64, b"\x01\x02\x03".as_slice()),
            (BIN_KIND_HOST_TO_SERVER_BINARY, 99u64, b"XYF1...".as_slice()),
            (BIN_KIND_SERVER_TO_HOST_TEXT, 7u64, br#"{"type":"ping"}"#.as_slice()),
            (BIN_KIND_HOST_TO_SERVER_TEXT, 123456789u64, br#"{"type":"ready"}"#.as_slice()),
        ] {
            let encoded = encode_binary_tunnel(kind, id, payload);
            assert_eq!(encoded.len(), BIN_HEADER_LEN + payload.len());
            assert_eq!(encoded[0], kind);
            assert_eq!(&encoded[1..9], &id.to_be_bytes());
            let (dkind, did, dpayload) = decode_binary_tunnel(&encoded).expect("valid tunnel frame");
            assert_eq!(dkind, kind);
            assert_eq!(did, id);
            assert_eq!(dpayload, payload);
        }
        assert!(decode_binary_tunnel(&[0x01; 8]).is_none());
    }

    #[test]
    fn xyf1_transcodes_to_legacy_json_for_v050_fallback() {
        let jpeg = [0xffu8, 0xd8, 0xff, 0xe0, 0x12, 0x34];
        let mut xyf1 = Vec::with_capacity(XYF1_HEADER_LEN + jpeg.len());
        xyf1.extend_from_slice(XYF1_MAGIC);
        xyf1.push(0x01); // still_hq
        xyf1.extend_from_slice(&[0u8; 3]);
        xyf1.extend_from_slice(&1440u16.to_be_bytes());
        xyf1.extend_from_slice(&900u16.to_be_bytes());
        xyf1.extend_from_slice(&1_733_980_000_123u64.to_be_bytes());
        xyf1.extend_from_slice(&jpeg);

        let legacy = transcode_xyf1_to_legacy_json(&xyf1).expect("valid XYF1");
        assert_eq!(legacy["type"], "frame");
        assert_eq!(legacy["format"], "jpeg");
        assert_eq!(legacy["width"], 1440);
        assert_eq!(legacy["height"], 900);
        assert_eq!(legacy["ts"], 1_733_980_000_123u64);
        assert_eq!(legacy["still"], true);
        assert_eq!(
            legacy["data"],
            base64::engine::general_purpose::STANDARD.encode(jpeg)
        );

        let mut motion = xyf1.clone();
        motion[4] = 0x00;
        let legacy_motion = transcode_xyf1_to_legacy_json(&motion).expect("valid XYF1 motion");
        assert_eq!(legacy_motion["still"], false);

        assert!(transcode_xyf1_to_legacy_json(b"BAD1").is_none());
        assert!(transcode_xyf1_to_legacy_json(b"XYF1short").is_none());
    }

    #[test]
    fn hello_ack_detects_ws_bin_v1_capability() {
        assert!(hello_ack_supports_binary(&json!({
            "type": "hello_ack",
            "caps": ["ws_bin_v1"]
        })));
        assert!(!hello_ack_supports_binary(&json!({
            "type": "hello_ack",
            "caps": []
        })));
        assert!(!hello_ack_supports_binary(&json!({ "type": "hello_ack" })));
    }

    #[tokio::test]
    async fn outbound_queue_coalesces_media_and_prioritizes_ctrl() {
        let (tx, mut rx) = outbound_channel();
        tx.send_media(1, WsMessage::Binary(vec![1]));
        tx.send_media(1, WsMessage::Binary(vec![2]));
        tx.send_media(2, WsMessage::Binary(vec![3]));
        tx.send_ctrl_json(json!({ "type": "pong" }));

        let first = rx.ctrl.recv().await.unwrap();
        assert!(matches!(first, WsMessage::Text(t) if t.contains("pong")));

        let m1 = rx.media.next_media().await;
        let m2 = rx.media.next_media().await;
        assert_eq!(m1, WsMessage::Binary(vec![2]));
        assert_eq!(m2, WsMessage::Binary(vec![3]));
        assert!(rx.media.pop_media().is_none());
    }
}
