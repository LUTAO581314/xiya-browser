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

use super::{
    ServerState,
    check_auth,
    verify_ws_origin,
    error_response,
    text_message,
    Runtime,
    is_controllable_page_url,
    normalize_target_meta,
};
use super::http_api::{ScreencastQuery, page_ws_for};
use super::input::{JS_CLIPBOARD_READ, JS_PROBE_INPUTS, apply_mouse_mask, build_cdp_key_event, key_descriptor, parse_modifiers, truncate_utf8_bytes};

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

pub(super) const XYF1_MAGIC: &[u8; 4] = b"XYF1";

pub(super) const XYF1_FLAG_STILL_HQ: u8 = 0x01;

pub(super) fn current_unix_ms() -> u64 {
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

pub(super) const DEFAULT_SCREENCAST_QUALITY: u8 = 65;

pub(super) const DEFAULT_SCREENCAST_MAX_WIDTH: u32 = 1280;

pub(super) const DEFAULT_SCREENCAST_MAX_FPS: u8 = 12;

pub(super) const SCREENCAST_MAX_HEIGHT_MIN: u32 = 800;

pub(super) const SCREENCAST_MAX_HEIGHT_MAX: u32 = 2200;

#[cfg_attr(not(test), allow(dead_code))]
pub(super) const SCREENCAST_MAX_IN_FLIGHT: u64 = 2;

#[cfg_attr(not(test), allow(dead_code))]
pub(super) const SCREENCAST_STALL_TIMEOUT: Duration = Duration::from_millis(1500);

#[allow(dead_code)]
pub(super) const SCREENCAST_FLUSH_TICK: Duration = Duration::from_millis(30);

pub(super) const WS_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);

pub(super) const STILL_IDLE_DEBOUNCE_MS: u64 = 480;

pub(super) const STILL_REFILL_MAX_QUALITY: u8 = 88;

pub(super) const STILL_CAPTURE_QUALITY: u8 = 90;

pub(super) const MAX_PASTE_BYTES: usize = 64 * 1024;

pub(super) const THUMBNAIL_TTL: Duration = Duration::from_secs(3);

pub(super) const OVERVIEW_CDP_TIMEOUT: Duration = Duration::from_millis(350);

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

pub(super) async fn ws_screencast(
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

pub(super) struct OnlineGuard {
    online: Arc<AtomicUsize>,
    app: AppHandle,
}

impl Drop for OnlineGuard {
    fn drop(&mut self) {
        self.online.fetch_sub(1, Ordering::SeqCst);
        let _ = self.app.emit("local-api-state-changed", ());
    }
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

pub(super) fn target_id_from_ws_url(ws_url: &str) -> Option<String> {
    ws_url
        .rsplit('/')
        .next()
        .filter(|seg| !seg.is_empty())
        .map(|seg| seg.to_string())
}

#[derive(Clone, Copy)]
pub(super) enum ProbeTask {
    InputSync { seq: u64 },
    Clipboard { cut: bool },
}

pub(super) enum PendingCdpCmd {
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

pub(super) fn probe_expression(task: ProbeTask) -> String {
    match task {
        ProbeTask::InputSync { .. } => JS_PROBE_INPUTS.to_string(),
        ProbeTask::Clipboard { cut } => {
            format!("({JS_CLIPBOARD_READ})({})", if cut { "true" } else { "false" })
        }
    }
}

pub(super) fn schedule_still_capture(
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

pub(super) async fn cdp_command(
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

pub(super) async fn start_probe(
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

pub(super) async fn run_screencast(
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
