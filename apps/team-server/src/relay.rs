//! Reverse relay (tunnel) support.
//!
//! A desktop host running Xiya connects out to team-server over a WebSocket
//! (`GET /api/v1/relay/host?hostId=<id>`), authenticated with a regular team
//! session token. team-server then exposes public HTTP and WebSocket entry
//! points under `/relay/<hostId>/remote...` and multiplexes those requests
//! over the host tunnel.
//!
//! Hosts advertising `"ws_bin_v1"` in their `"hello"` caps upgrade WebSocket
//! relay traffic to zero-copy 9-byte binary frames (`[kind: u8][stream_id: u64 BE][payload...]`)
//! with biased dual-priority outbound queues; legacy hosts continue using JSON
//! `ws_frame` text frames. Every failure path is logged with an `[relay]`
//! prefix and never panics.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, OriginalUri, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot, watch, Notify};

use crate::auth::{self, AuthedUser};
use crate::rbac;
use crate::relay_guard;
use crate::state::AppState;

/// Largest single tunnel frame (text) accepted from either side.
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Largest HTTP request body relayed to a host.
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
/// How long a public HTTP request waits for the host response.
const RELAY_TIMEOUT: Duration = Duration::from_secs(30);
/// Heartbeat interval towards connected hosts.
const HOST_PING_INTERVAL: Duration = Duration::from_secs(20);
/// A host with no inbound frame for this long is considered dead.
const HOST_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// Maximum accepted `hostId` length.
const MAX_HOST_ID_LEN: usize = 64;
/// Binary tunnel capability negotiated during `hello` / `hello_ack`.
const BIN_CAP_V1: &str = "ws_bin_v1";
const BIN_CAP_V2: &str = "ws_bin_v2";
/// Fixed 9-byte binary tunnel header: `[kind: u8][stream_id: u64 BE]`.
const BIN_HEADER_LEN: usize = 9;
const BIN_KIND_VIEWER_TO_HOST_BIN: u8 = 0x01;
const BIN_KIND_HOST_TO_VIEWER_BIN: u8 = 0x02;
const BIN_KIND_VIEWER_TO_HOST_TEXT: u8 = 0x03;
const BIN_KIND_HOST_TO_VIEWER_TEXT: u8 = 0x04;
const BIN_KIND_VIEWER_TO_HOST_ORDERED_BIN: u8 = 0x05;
const BIN_KIND_HOST_TO_VIEWER_ORDERED_BIN: u8 = 0x06;
/// Bounded ordered link budgets (shared by both directions).
pub(crate) const ORDERED_MAX_FRAMES: usize = 256;
pub(crate) const ORDERED_MAX_BYTES: usize = 8 * 1024 * 1024;
/// A continuously full ordered queue is closed instead of growing without bound.
pub(crate) const ORDERED_SLOW_TIMEOUT: Duration = Duration::from_secs(5);
/// WebSocket close code used when an ordered stream is dropped for backpressure.
pub(crate) const ORDERED_SLOW_CLOSE_CODE: u16 = 1013;
pub(crate) const ORDERED_SLOW_CLOSE_REASON: &str = "ordered_stream_slow";

const HOP_BY_HOP_HEADERS: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// Registry of connected desktop hosts, keyed by `hostId`.
#[derive(Default)]
pub struct RelayHub {
    hosts: Mutex<HashMap<String, HostHandle>>,
    next_generation: AtomicU64,
}

/// Coalescing outbound queue for host-bound binary media frames (`0x01`),
/// keyed by `stream_id` so un-flushed stale frames are overwritten instead of piling up.
#[derive(Default)]
pub(crate) struct MediaCoalesceQueue {
    state: Mutex<MediaQueueState>,
    notify: Notify,
}

#[derive(Default)]
struct MediaQueueState {
    frames: HashMap<u64, Bytes>,
    order: VecDeque<u64>,
}

impl MediaCoalesceQueue {
    pub(crate) fn push(&self, stream_id: u64, frame: Bytes) {
        {
            let mut guard = lock_unpoisoned(&self.state);
            if !guard.frames.contains_key(&stream_id) {
                guard.order.push_back(stream_id);
            }
            guard.frames.insert(stream_id, frame);
        }
        self.notify.notify_one();
    }

    fn try_pop(&self) -> Option<Bytes> {
        let mut guard = lock_unpoisoned(&self.state);
        while let Some(stream_id) = guard.order.pop_front() {
            if let Some(frame) = guard.frames.remove(&stream_id) {
                return Some(frame);
            }
        }
        None
    }

    async fn next_frame(&self) -> Bytes {
        loop {
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            let notified = self.notify.notified();
            tokio::pin!(notified);
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            notified.await;
        }
    }
}

/// Single-slot coalescing outbound buffer for viewer-bound binary media frames (`0x02`).
#[derive(Default)]
pub(crate) struct LatestFrameSlot {
    frame: Mutex<Option<Bytes>>,
    notify: Notify,
}

impl LatestFrameSlot {
    pub(crate) fn push(&self, frame: Bytes) {
        *lock_unpoisoned(&self.frame) = Some(frame);
        self.notify.notify_one();
    }

    fn try_take(&self) -> Option<Bytes> {
        lock_unpoisoned(&self.frame).take()
    }

    async fn next_frame(&self) -> Bytes {
        loop {
            if let Some(frame) = self.try_take() {
                return frame;
            }
            let notified = self.notify.notified();
            tokio::pin!(notified);
            if let Some(frame) = self.try_take() {
                return frame;
            }
            notified.await;
        }
    }
}

/// One ordered, bounded FIFO for a host→viewer stream (`0x06`).
///
/// Frames are never overwritten. If the queue stays full for
/// [`ORDERED_SLOW_TIMEOUT`], the owning stream is closed with an explicit
/// `1013 ordered_stream_slow` close frame instead of growing memory or
/// silently dropping frames from a healthy stream.
#[derive(Default)]
pub(crate) struct OrderedDownQueue {
    state: Mutex<OrderedDownState>,
    notify: Notify,
}

#[derive(Default)]
struct OrderedDownState {
    frames: VecDeque<Bytes>,
    bytes: usize,
    full_since: Option<Instant>,
    /// Set once a frame cannot be queued. The stream is already known to have
    /// lost data, so it must close after the grace period and never resume as
    /// if nothing happened.
    poisoned: bool,
}

impl OrderedDownQueue {
    /// Push one ordered frame. Returns `false` only when the bounded queue is
    /// full; the stream writer will close the stream after the grace timeout.
    pub(crate) fn try_push(&self, frame: Bytes) -> bool {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.poisoned {
            drop(guard);
            self.notify.notify_one();
            return false;
        }
        if guard.frames.len() >= ORDERED_MAX_FRAMES
            || guard.bytes.saturating_add(frame.len()) > ORDERED_MAX_BYTES
        {
            if guard.full_since.is_none() {
                guard.full_since = Some(Instant::now());
            }
            guard.poisoned = true;
            drop(guard);
            self.notify.notify_one();
            return false;
        }
        guard.bytes = guard.bytes.saturating_add(frame.len());
        guard.frames.push_back(frame);
        drop(guard);
        self.notify.notify_one();
        true
    }

    #[cfg(test)]
    fn try_pop(&self) -> Option<Bytes> {
        let mut guard = lock_unpoisoned(&self.state);
        let frame = guard.frames.pop_front()?;
        guard.bytes = guard.bytes.saturating_sub(frame.len());
        Some(frame)
    }

    async fn next_frame_or_poisoned(&self) -> Option<Bytes> {
        loop {
            {
                let mut guard = lock_unpoisoned(&self.state);
                if guard.poisoned {
                    return None;
                }
                if let Some(frame) = guard.frames.pop_front() {
                    guard.bytes = guard.bytes.saturating_sub(frame.len());
                    return Some(frame);
                }
            }
            let notified = self.notify.notified();
            tokio::pin!(notified);
            {
                let mut guard = lock_unpoisoned(&self.state);
                if guard.poisoned {
                    return None;
                }
                if let Some(frame) = guard.frames.pop_front() {
                    guard.bytes = guard.bytes.saturating_sub(frame.len());
                    return Some(frame);
                }
            }
            notified.await;
        }
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        lock_unpoisoned(&self.state).poisoned
    }

    pub(crate) fn is_overloaded(&self, now: Instant) -> bool {
        lock_unpoisoned(&self.state)
            .full_since
            .is_some_and(|since| now.duration_since(since) >= ORDERED_SLOW_TIMEOUT)
    }

    pub(crate) fn is_full_now(&self) -> bool {
        let guard = lock_unpoisoned(&self.state);
        guard.poisoned
            || guard.frames.len() >= ORDERED_MAX_FRAMES
            || guard.bytes >= ORDERED_MAX_BYTES
    }
}

/// Bounded ordered viewer→host FIFO (`0x05`) shared by all ordered streams of
/// one host tunnel. Producers await space (backpressured per stream task), so
/// no frame is silently dropped; a stalled producer times out and closes only
/// that stream.
#[derive(Default)]
pub(crate) struct OrderedUpQueue {
    state: Mutex<OrderedUpState>,
    drain_notify: Notify,
    space_notify: Notify,
}

#[derive(Default)]
struct OrderedUpState {
    frames: VecDeque<(u64, Bytes)>,
    bytes: usize,
}

impl OrderedUpQueue {
    fn try_push(&self, stream_id: u64, frame: Bytes) -> bool {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.frames.len() >= ORDERED_MAX_FRAMES
            || guard.bytes.saturating_add(frame.len()) > ORDERED_MAX_BYTES
        {
            return false;
        }
        guard.bytes = guard.bytes.saturating_add(frame.len());
        guard.frames.push_back((stream_id, frame));
        drop(guard);
        self.drain_notify.notify_one();
        true
    }

    /// Enqueue a frame, waiting up to `timeout` for capacity. Returns `false`
    /// when the stream producer cannot make progress before the deadline.
    pub(crate) async fn push(
        &self,
        stream_id: u64,
        frame: Bytes,
        timeout: Duration,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.try_push(stream_id, frame.clone()) {
                return true;
            }
            let notified = self.space_notify.notified();
            tokio::pin!(notified);
            if self.try_push(stream_id, frame.clone()) {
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

    fn try_pop(&self) -> Option<(u64, Bytes)> {
        let mut guard = lock_unpoisoned(&self.state);
        let (stream_id, frame) = guard.frames.pop_front()?;
        guard.bytes = guard.bytes.saturating_sub(frame.len());
        let has_space = guard.frames.len() < ORDERED_MAX_FRAMES
            && guard.bytes < ORDERED_MAX_BYTES;
        drop(guard);
        if has_space {
            self.space_notify.notify_waiters();
        }
        Some((stream_id, frame))
    }

    async fn next_frame(&self) -> (u64, Bytes) {
        loop {
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            let notified = self.drain_notify.notified();
            tokio::pin!(notified);
            if let Some(frame) = self.try_pop() {
                return frame;
            }
            notified.await;
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        lock_unpoisoned(&self.state).frames.len()
    }
}

/// Hosted K30 summary advertised by a desktop host in `hello`. It intentionally
/// carries no LAN address, proxy credential, or transport URL.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedEdgeHost {
    pub id: String,
    pub name: String,
    pub instance_count: u32,
}

/// Trusted Team Server member identity injected into relayed edge requests.
#[derive(Debug, Clone)]
pub(crate) struct TeamRelayIdentity {
    pub user_id: String,
    pub username: String,
    pub role: String,
}

/// Capability + shared-edge state negotiated during the host `hello` frame.
#[derive(Clone, Default)]
pub(crate) struct HostHelloState {
    pub supports_bin: Arc<AtomicBool>,
    pub supports_bin_v2: Arc<AtomicBool>,
    pub shared_edge_hosts: Arc<Mutex<Vec<SharedEdgeHost>>>,
}

/// Everything team-server needs to talk to one connected host.
#[derive(Clone)]
pub struct HostHandle {
    ctrl_tx: mpsc::UnboundedSender<Message>,
    media_queue: Arc<MediaCoalesceQueue>,
    supports_bin: Arc<AtomicBool>,
    supports_bin_v2: Arc<AtomicBool>,
    ordered_up: Arc<OrderedUpQueue>,
    shared_edge_hosts: Arc<Mutex<Vec<SharedEdgeHost>>>,
    owner_username: String,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    next_id: Arc<AtomicU64>,
    /// Monotonic id of this connection, used to avoid unregistering a newer one.
    generation: u64,
    /// 注册该主机连接的团队账号 id；用于防止他人用同一 hostId 抢占。
    owner_user_id: String,
}

impl HostHandle {
    fn send_ctrl_json(&self, frame: &Value) -> Result<(), ()> {
        self.ctrl_tx
            .send(Message::Text(frame.to_string()))
            .map_err(|_| ())
    }

    fn supports_bin(&self) -> bool {
        self.supports_bin.load(Ordering::Acquire)
    }

    pub(crate) fn supports_ordered(&self) -> bool {
        self.supports_bin_v2.load(Ordering::Acquire)
    }

    pub(crate) fn owner_username(&self) -> &str {
        &self.owner_username
    }

    pub(crate) fn shared_edge_hosts(&self) -> Vec<SharedEdgeHost> {
        lock_unpoisoned(&self.shared_edge_hosts).clone()
    }

    pub(crate) fn shared_edge_host(&self, edge_host_id: &str) -> Option<SharedEdgeHost> {
        lock_unpoisoned(&self.shared_edge_hosts)
            .iter()
            .find(|host| host.id == edge_host_id)
            .cloned()
    }
}

/// High-priority control/text outbound events delivered to a public WebSocket viewer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ViewerCtrl {
    Text(String),
    Close,
    CloseSlow,
}

#[derive(Clone)]
pub(crate) struct ViewerOutbound {
    ctrl_tx: mpsc::UnboundedSender<ViewerCtrl>,
    media: Arc<LatestFrameSlot>,
    ordered: Option<Arc<OrderedDownQueue>>,
}

/// In-flight relayed call, waiting for the host's answer.
pub(crate) enum Pending {
    Http(oneshot::Sender<HostResponse>),
    Ws(ViewerOutbound),
}

/// A response payload received from the host.
pub(crate) struct HostResponse {
    status: u16,
    headers: Vec<(String, String)>,
    set_cookie: Vec<String>,
    body: Vec<u8>,
}

impl RelayHub {
    /// Pre-flight check used before upgrading the WebSocket, so conflicts can be
    /// reported as a real 409 response instead of a silently closed socket.
    pub(crate) fn check_register(
        &self,
        host_id: &str,
        owner_user_id: &str,
        role: &str,
    ) -> Result<(), &'static str> {
        let hosts = lock_unpoisoned(&self.hosts);
        match hosts.get(host_id) {
            Some(existing)
                if existing.owner_user_id != owner_user_id
                    && !matches!(role, rbac::ROLE_OWNER | rbac::ROLE_ADMIN) =>
            {
                Err("host_id_in_use")
            }
            _ => Ok(()),
        }
    }

    /// Register a host connection. The returned generation identifies this
    /// connection; an older connection with the same `hostId` is evicted.
    ///
    /// A `hostId` already owned by another online host is rejected unless the
    /// caller is `owner` / `admin`; a member can never hijack someone else's
    /// live tunnel.
    #[cfg(test)]
    pub(crate) fn register(
        &self,
        host_id: &str,
        owner_user_id: &str,
        role: &str,
        ctrl_tx: mpsc::UnboundedSender<Message>,
        media_queue: Arc<MediaCoalesceQueue>,
        supports_bin: Arc<AtomicBool>,
        pending: Arc<Mutex<HashMap<u64, Pending>>>,
        next_id: Arc<AtomicU64>,
    ) -> Result<u64, &'static str> {
        let hello_state = HostHelloState {
            supports_bin,
            supports_bin_v2: Arc::new(AtomicBool::new(false)),
            shared_edge_hosts: Arc::new(Mutex::new(Vec::new())),
        };
        self.register_with_state(
            host_id,
            owner_user_id,
            owner_user_id,
            role,
            ctrl_tx,
            media_queue,
            hello_state,
            Arc::new(OrderedUpQueue::default()),
            pending,
            next_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_with_state(
        &self,
        host_id: &str,
        owner_user_id: &str,
        owner_username: &str,
        role: &str,
        ctrl_tx: mpsc::UnboundedSender<Message>,
        media_queue: Arc<MediaCoalesceQueue>,
        hello_state: HostHelloState,
        ordered_up: Arc<OrderedUpQueue>,
        pending: Arc<Mutex<HashMap<u64, Pending>>>,
        next_id: Arc<AtomicU64>,
    ) -> Result<u64, &'static str> {
        let mut hosts = lock_unpoisoned(&self.hosts);
        if let Some(existing) = hosts.get(host_id) {
            if existing.owner_user_id != owner_user_id
                && !matches!(role, rbac::ROLE_OWNER | rbac::ROLE_ADMIN)
            {
                return Err("host_id_in_use");
            }
        }
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed) + 1;
        let handle = HostHandle {
            ctrl_tx,
            media_queue,
            supports_bin: hello_state.supports_bin,
            supports_bin_v2: hello_state.supports_bin_v2,
            ordered_up,
            shared_edge_hosts: hello_state.shared_edge_hosts,
            owner_username: owner_username.to_string(),
            pending,
            next_id,
            generation,
            owner_user_id: owner_user_id.to_string(),
        };
        if hosts.insert(host_id.to_string(), handle).is_some() {
            eprintln!("[relay] host reconnected, replacing previous connection hostId={host_id}");
        }
        Ok(generation)
    }

    /// Snapshot of online hosts that explicitly advertise shared K30 devices.
    pub(crate) fn edge_hosts(&self) -> Vec<EdgeHostDescriptor> {
        let hosts = lock_unpoisoned(&self.hosts);
        let mut result = Vec::new();
        for (host_id, handle) in hosts.iter() {
            let shared_edge_hosts = handle.shared_edge_hosts();
            if shared_edge_hosts.is_empty() {
                continue;
            }
            result.push(EdgeHostDescriptor {
                relay_host_id: host_id.clone(),
                owner_username: handle.owner_username().to_string(),
                supports_ordered_stream: handle.supports_ordered(),
                shared_edge_hosts,
            });
        }
        result.sort_by(|a, b| a.relay_host_id.cmp(&b.relay_host_id));
        result
    }

    /// Remove the host registration, but only if it still belongs to this
    /// connection generation (a reconnect may have replaced it already).
    fn unregister(&self, host_id: &str, generation: u64) {
        let mut hosts = lock_unpoisoned(&self.hosts);
        let is_current = hosts
            .get(host_id)
            .map(|handle| handle.generation == generation)
            .unwrap_or(false);
        if is_current {
            hosts.remove(host_id);
        }
    }

    /// Clone the handle of a connected host, if any.
    pub(crate) fn resolve(&self, host_id: &str) -> Option<HostHandle> {
        lock_unpoisoned(&self.hosts).get(host_id).cloned()
    }
}

/// Discovery response for `/api/v1/relay/edge/hosts`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeHostDescriptor {
    pub relay_host_id: String,
    pub owner_username: String,
    pub supports_ordered_stream: bool,
    pub shared_edge_hosts: Vec<SharedEdgeHost>,
}

/// Lock a mutex, recovering the data if a previous holder panicked.
fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// Host-side WebSocket: /api/v1/relay/host
// ---------------------------------------------------------------------------

/// `GET /api/v1/relay/host?hostId=<id>` - upgrade a desktop host into a tunnel.
pub(crate) async fn host_ws(
    authed: AuthedUser,
    State(state): State<AppState>,
    ws: WebSocketUpgrade,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if rbac::is_viewer(&authed.user) {
        eprintln!("[relay] rejected relay host registration from viewer");
        return relay_error(StatusCode::FORBIDDEN, "forbidden");
    }
    let host_id = query.get("hostId").cloned().unwrap_or_default();
    if !is_valid_host_id(&host_id) {
        eprintln!("[relay] rejected host connection with invalid hostId={host_id:?}");
        return relay_error(StatusCode::BAD_REQUEST, "invalid_host_id");
    }
    let relay = state.relay.clone();
    let owner_user_id = authed.user.id.clone();
    let owner_username = authed.user.username.clone();
    let role = authed.user.role.clone();
    if let Err(code) = relay.check_register(&host_id, &owner_user_id, &role) {
        eprintln!("[relay] hostId already in use hostId={host_id}");
        return relay_error(StatusCode::CONFLICT, code);
    }
    ws.on_upgrade(move |socket| {
        host_connection(
            socket,
            relay,
            host_id,
            owner_user_id,
            owner_username,
            role,
        )
    })
}

/// Drive one host tunnel until it closes, is replaced, or times out.
async fn host_connection(
    socket: WebSocket,
    relay: Arc<RelayHub>,
    host_id: String,
    owner_user_id: String,
    owner_username: String,
    role: String,
) {
    let (mut sink, mut stream) = socket.split();
    let pending: Arc<Mutex<HashMap<u64, Pending>>> = Arc::new(Mutex::new(HashMap::new()));
    let next_id = Arc::new(AtomicU64::new(1));
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Message>();
    // Keep only a weak sender on the connection task so replacing this HostHandle
    // in RelayHub immediately closes `ctrl_rx` and tears down the old connection.
    let ctrl_weak = ctrl_tx.downgrade();
    let media_queue = Arc::new(MediaCoalesceQueue::default());
    let hello_state = HostHelloState::default();
    let ordered_up = Arc::new(OrderedUpQueue::default());
    let generation = match relay.register_with_state(
        &host_id,
        &owner_user_id,
        &owner_username,
        &role,
        ctrl_tx,
        media_queue.clone(),
        hello_state.clone(),
        ordered_up.clone(),
        pending.clone(),
        next_id.clone(),
    ) {
        Ok(generation) => generation,
        Err(code) => {
            // Lost a race with another connection for this hostId; close cleanly.
            eprintln!("[relay] host registration conflict hostId={host_id} code={code}");
            let _ = sink.send(Message::Close(None)).await;
            return;
        }
    };
    eprintln!("[relay] host connected hostId={host_id} generation={generation}");

    let started_at = tokio::time::Instant::now();
    let last_seen_ms = Arc::new(AtomicU64::new(0));
    let (stop_tx, stop_rx) = watch::channel(false);

    let reader_fut = {
        let host_id = host_id.clone();
        let pending = pending.clone();
        let hello_state = hello_state.clone();
        let last_seen_ms = last_seen_ms.clone();
        let stop_tx = stop_tx.clone();
        let mut stop_rx = stop_rx.clone();
        async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    incoming = stream.next() => {
                        let Some(message) = incoming else {
                            eprintln!("[relay] host websocket stream ended hostId={host_id}");
                            break;
                        };
                        match message {
                            Ok(message) => {
                                last_seen_ms.store(
                                    started_at.elapsed().as_millis() as u64,
                                    Ordering::Relaxed,
                                );
                                match message {
                                    Message::Text(text) => {
                                        if text.len() > MAX_FRAME_BYTES {
                                            eprintln!(
                                                "[relay] oversized host frame hostId={host_id} len={}",
                                                text.len()
                                            );
                                            break;
                                        }
                                        match serde_json::from_str::<Value>(&text) {
                                            Ok(frame) => {
                                                if let Some(reply) = handle_host_frame_v2(
                                                    &pending,
                                                    &hello_state,
                                                    &frame,
                                                ) {
                                                    if let Some(tx) = ctrl_weak.upgrade() {
                                                        if tx.send(Message::Text(reply.to_string())).is_err() {
                                                            eprintln!(
                                                                "[relay] failed to queue host control reply hostId={host_id}"
                                                            );
                                                            break;
                                                        }
                                                    } else {
                                                        break;
                                                    }
                                                }
                                            }
                                            Err(error) => {
                                                eprintln!("[relay] invalid host frame json: {error}")
                                            }
                                        }
                                    }
                                    Message::Binary(data) => {
                                        if data.len() > MAX_FRAME_BYTES + BIN_HEADER_LEN {
                                            eprintln!(
                                                "[relay] oversized host binary frame hostId={host_id} len={}",
                                                data.len()
                                            );
                                            break;
                                        }
                                        if hello_state.supports_bin.load(Ordering::Acquire) {
                                            handle_host_binary(&pending, data);
                                        }
                                    }
                                    Message::Ping(_) | Message::Pong(_) => {
                                        // Liveness only; tungstenite answers pings itself.
                                    }
                                    Message::Close(_) => break,
                                }
                            }
                            Err(error) => {
                                eprintln!("[relay] host websocket error: {error}");
                                break;
                            }
                        }
                    }
                }
            }
            let _ = stop_tx.send(true);
        }
    };

    let writer_fut = {
        let host_id = host_id.clone();
        let ordered_up = ordered_up.clone();
        let mut stop_rx = stop_rx;
        async move {
            let mut ping_interval = tokio::time::interval(HOST_PING_INTERVAL);
            ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // The first interval tick completes immediately; skip it so the first
            // heartbeat is sent after one full interval.
            ping_interval.tick().await;

            loop {
                tokio::select! {
                    biased;
                    outbound = ctrl_rx.recv() => {
                        let Some(msg) = outbound else {
                            // The registry dropped our sender: a newer connection (or
                            // hub teardown) closed this tunnel.
                            eprintln!("[relay] host connection replaced hostId={host_id}");
                            break;
                        };
                        if sink.send(msg).await.is_err() {
                            eprintln!("[relay] failed to write to host socket hostId={host_id}");
                            break;
                        }
                    }
                    _ = stop_rx.changed() => {
                        break;
                    }
                    media_frame = media_queue.next_frame() => {
                        if sink.send(Message::Binary(media_frame.to_vec())).await.is_err() {
                            eprintln!("[relay] failed to write binary frame to host socket hostId={host_id}");
                            break;
                        }
                    }
                    ordered = ordered_up.next_frame() => {
                        let (stream_id, payload) = ordered;
                        let frame = encode_bin_frame(
                            BIN_KIND_VIEWER_TO_HOST_ORDERED_BIN,
                            stream_id,
                            &payload,
                        );
                        if sink.send(Message::Binary(frame)).await.is_err() {
                            eprintln!("[relay] failed to write ordered binary frame to host socket hostId={host_id}");
                            break;
                        }
                    }
                    _ = ping_interval.tick() => {
                        let idle_ms = (started_at.elapsed().as_millis() as u64)
                            .saturating_sub(last_seen_ms.load(Ordering::Relaxed));
                        if idle_ms >= HOST_IDLE_TIMEOUT.as_millis() as u64 {
                            eprintln!(
                                "[relay] host idle timeout after {}s hostId={host_id}",
                                HOST_IDLE_TIMEOUT.as_secs()
                            );
                            break;
                        }
                        let ping = json!({"type": "ping"}).to_string();
                        if sink.send(Message::Text(ping)).await.is_err() {
                            eprintln!("[relay] failed to send heartbeat hostId={host_id}");
                            break;
                        }
                    }
                }
            }
            let _ = stop_tx.send(true);
            let _ = sink.close().await;
        }
    };

    tokio::join!(reader_fut, writer_fut);

    relay.unregister(&host_id, generation);
    close_pending(&pending);
    eprintln!("[relay] host disconnected hostId={host_id}");
}

/// Drop every in-flight call belonging to a closed host connection. HTTP
/// callers observe a closed channel (mapped to 502) and websocket pumps see
/// `None`, then close their public socket.
fn close_pending(pending: &Mutex<HashMap<u64, Pending>>) {
    let mut guard = lock_unpoisoned(pending);
    let dropped = guard.len();
    guard.clear();
    drop(guard);
    if dropped > 0 {
        eprintln!("[relay] dropped {dropped} in-flight relay call(s)");
    }
}

/// Legacy unit-test helper for the v1 hello handshake.
#[cfg(test)]
fn handle_host_frame(
    pending: &Mutex<HashMap<u64, Pending>>,
    supports_bin: &AtomicBool,
    frame: &Value,
) -> Option<Value> {
    if frame.get("type").and_then(Value::as_str) == Some("hello") {
        let wants_bin = frame
            .get("caps")
            .and_then(Value::as_array)
            .is_some_and(|caps| caps.iter().any(|cap| cap.as_str() == Some(BIN_CAP_V1)));
        if wants_bin {
            supports_bin.store(true, Ordering::Release);
            return Some(json!({
                "type": "hello_ack",
                "version": env!("CARGO_PKG_VERSION"),
                "caps": [BIN_CAP_V1],
            }));
        }
        return None;
    }
    let state = HostHelloState::default();
    handle_host_frame_v2(pending, &state, frame)
}

/// Dispatch one JSON frame received from the host to the waiting caller.
/// Returns a high-priority control frame to send back to the host (`hello_ack` or `pong`).
fn handle_host_frame_v2(
    pending: &Mutex<HashMap<u64, Pending>>,
    hello_state: &HostHelloState,
    frame: &Value,
) -> Option<Value> {
    let kind = frame.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "hello" => {
            let host = frame
                .get("hostId")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            let caps: Vec<&str> = frame
                .get("caps")
                .and_then(Value::as_array)
                .map(|items| items.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let wants_bin = caps.iter().any(|cap| *cap == BIN_CAP_V1);
            let wants_v2 = caps.iter().any(|cap| *cap == BIN_CAP_V2);
            hello_state.supports_bin.store(wants_bin, Ordering::Release);
            hello_state
                .supports_bin_v2
                .store(wants_v2 && wants_bin, Ordering::Release);
            let shared = parse_shared_edge_hosts(frame);
            let shared_count = shared.len();
            *lock_unpoisoned(&hello_state.shared_edge_hosts) = shared;
            if wants_bin {
                let mut ack_caps = vec![BIN_CAP_V1];
                if wants_v2 {
                    ack_caps.push(BIN_CAP_V2);
                }
                let cap_list = if wants_v2 {
                    "ws_bin_v1,ws_bin_v2"
                } else {
                    "ws_bin_v1"
                };
                eprintln!(
                    "[relay] hello from host hostId={host} caps=[{cap_list}] sharedEdgeHosts={shared_count}"
                );
                return Some(json!({
                    "type": "hello_ack",
                    "version": env!("CARGO_PKG_VERSION"),
                    "caps": ack_caps,
                }));
            }
            eprintln!("[relay] hello from host hostId={host} sharedEdgeHosts={shared_count}");
            return None;
        }
        "ping" => {
            // Host heartbeat: answer immediately so the tunnel liveness
            // contract is symmetric and no "unknown frame" log is emitted.
            return Some(json!({ "type": "pong" }));
        }
        "pong" => {
            // Liveness is tracked by the caller on every inbound frame.
            return None;
        }
        _ => {}
    }

    let Some(id) = frame.get("id").and_then(Value::as_u64) else {
        eprintln!("[relay] host frame without id type={kind}");
        return None;
    };

    match kind {
        "resp" => {
            let entry = lock_unpoisoned(pending).remove(&id);
            match entry {
                Some(Pending::Http(tx)) => {
                    let response = HostResponse::from_frame(frame);
                    if tx.send(response).is_err() {
                        eprintln!("[relay] relayed http request already timed out id={id}");
                    }
                }
                Some(Pending::Ws(_)) => {
                    eprintln!("[relay] host resp for a websocket id={id}");
                }
                None => eprintln!("[relay] host resp for unknown id={id}"),
            }
        }
        "ws_frame" => {
            let Some(text) = frame.get("text").and_then(Value::as_str) else {
                eprintln!("[relay] host ws_frame without text id={id}");
                return None;
            };
            if text.len() > MAX_FRAME_BYTES {
                eprintln!(
                    "[relay] oversized host websocket frame id={id} len={}",
                    text.len()
                );
                return None;
            }
            let guard = lock_unpoisoned(pending);
            match guard.get(&id) {
                Some(Pending::Ws(outbound)) => {
                    if outbound
                        .ctrl_tx
                        .send(ViewerCtrl::Text(text.to_string()))
                        .is_err()
                    {
                        eprintln!("[relay] public websocket already closed id={id}");
                    }
                }
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] host ws_frame for unknown id={id}");
                }
            }
        }
        "ws_close" => {
            let reason = frame.get("reason").and_then(Value::as_str);
            let entry = lock_unpoisoned(pending).remove(&id);
            match entry {
                Some(Pending::Ws(outbound)) => {
                    let close = if reason == Some(ORDERED_SLOW_CLOSE_REASON) {
                        ViewerCtrl::CloseSlow
                    } else {
                        ViewerCtrl::Close
                    };
                    if outbound.ctrl_tx.send(close).is_err() {
                        eprintln!("[relay] public websocket already closed id={id}");
                    }
                }
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] host ws_close for unknown id={id}");
                }
            }
        }
        "ws_open_result" => {
            let ok = frame.get("ok").and_then(Value::as_bool).unwrap_or(false);
            if !ok {
                let entry = lock_unpoisoned(pending).remove(&id);
                if let Some(Pending::Ws(outbound)) = entry {
                    let _ = outbound.ctrl_tx.send(ViewerCtrl::Close);
                }
                eprintln!("[relay] host refused websocket upgrade id={id}");
            }
        }
        other => eprintln!("[relay] unknown host frame type={other}"),
    }
    None
}

/// Parse and sanitize the optional `sharedEdgeHosts` hello summary. Only
/// `id`, `name`, and `instanceCount` survive; any URL/IP/credential field a
/// buggy host might include is dropped here.
fn parse_shared_edge_hosts(frame: &Value) -> Vec<SharedEdgeHost> {
    let Some(items) = frame.get("sharedEdgeHosts").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for item in items.iter().take(64) {
        let Some(object) = item.as_object() else {
            continue;
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if id.is_empty() || id.len() > 64 {
            continue;
        }
        if !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            continue;
        }
        let name = object
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(id)
            .chars()
            .take(80)
            .collect::<String>();
        let instance_count = object
            .get("instanceCount")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .min(10_000) as u32;
        if result
            .iter()
            .any(|existing: &SharedEdgeHost| existing.id == id)
        {
            continue;
        }
        result.push(SharedEdgeHost {
            id: id.to_string(),
            name,
            instance_count,
        });
    }
    result
}

/// Dispatch one 9-byte binary tunnel frame (`[kind: u8][stream_id: u64 BE][payload...]`)
/// received from a `ws_bin_v1` host directly to the matching viewer WebSocket.
fn handle_host_binary(pending: &Mutex<HashMap<u64, Pending>>, data: Vec<u8>) {
    if data.len() < BIN_HEADER_LEN {
        eprintln!(
            "[relay] ignoring truncated binary host frame len={}",
            data.len()
        );
        return;
    }
    let kind = data[0];
    let id = u64::from_be_bytes([
        data[1], data[2], data[3], data[4], data[5], data[6], data[7], data[8],
    ]);
    match kind {
        BIN_KIND_HOST_TO_VIEWER_ORDERED_BIN => {
            let mut buf = Bytes::from(data);
            let payload = buf.split_off(BIN_HEADER_LEN);
            let guard = lock_unpoisoned(pending);
            match guard.get(&id) {
                Some(Pending::Ws(outbound)) => match &outbound.ordered {
                    Some(queue) => {
                        let was_full = queue.is_full_now();
                        if !queue.try_push(payload) {
                            if !was_full {
                                eprintln!(
                                    "[relay] ordered stream queue full id={id}; will close after slow-consumer timeout"
                                );
                            }
                        }
                    }
                    None => {
                        eprintln!("[relay] ordered binary frame for non-ordered stream id={id}");
                    }
                },
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] ordered host binary frame for unknown id={id}");
                }
            }
        }
        BIN_KIND_HOST_TO_VIEWER_BIN => {
            let mut buf = Bytes::from(data);
            let payload = buf.split_off(BIN_HEADER_LEN);
            let guard = lock_unpoisoned(pending);
            match guard.get(&id) {
                Some(Pending::Ws(outbound)) => {
                    if outbound.ordered.is_some() {
                        eprintln!("[relay] coalesced frame for ordered stream id={id}");
                    } else {
                        outbound.media.push(payload);
                    }
                }
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] host binary media frame for unknown id={id}");
                }
            }
        }
        BIN_KIND_HOST_TO_VIEWER_TEXT => {
            let Ok(text) = std::str::from_utf8(&data[BIN_HEADER_LEN..]) else {
                eprintln!("[relay] invalid utf-8 in host binary text frame id={id}");
                return;
            };
            let guard = lock_unpoisoned(pending);
            match guard.get(&id) {
                Some(Pending::Ws(outbound)) => {
                    if outbound
                        .ctrl_tx
                        .send(ViewerCtrl::Text(text.to_owned()))
                        .is_err()
                    {
                        eprintln!("[relay] public websocket already closed id={id}");
                    }
                }
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] host binary text frame for unknown id={id}");
                }
            }
        }
        other => {
            eprintln!("[relay] unknown host binary frame kind={other:#x} id={id}");
        }
    }
}

fn encode_bin_frame(kind: u8, stream_id: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(BIN_HEADER_LEN + payload.len());
    out.push(kind);
    out.extend_from_slice(&stream_id.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

impl HostResponse {
    fn from_frame(frame: &Value) -> Self {
        let status = frame.get("status").and_then(Value::as_u64).unwrap_or(502);
        let status = if (100..=599).contains(&status) {
            status as u16
        } else {
            eprintln!("[relay] host returned invalid status={status}, using 502");
            502
        };

        let mut headers = Vec::new();
        if let Some(object) = frame.get("headers").and_then(Value::as_object) {
            for (name, value) in object {
                match value.as_str() {
                    Some(text) => headers.push((name.clone(), text.to_string())),
                    None => eprintln!("[relay] dropping non-string response header={name}"),
                }
            }
        }

        let mut set_cookie = Vec::new();
        if let Some(array) = frame.get("setCookie").and_then(Value::as_array) {
            for value in array {
                match value.as_str() {
                    Some(cookie) => set_cookie.push(cookie.to_string()),
                    None => eprintln!("[relay] dropping non-string setCookie entry"),
                }
            }
        }

        let encoded = frame.get("body").and_then(Value::as_str).unwrap_or_default();
        match decode_body(encoded) {
            Ok(body) => Self {
                status,
                headers,
                set_cookie,
                body,
            },
            Err(error) => {
                eprintln!("[relay] invalid base64 response body: {error}");
                Self::bad_response()
            }
        }
    }

    fn bad_response() -> Self {
        Self {
            status: 502,
            headers: vec![(
                "content-type".to_string(),
                "application/json".to_string(),
            )],
            set_cookie: Vec::new(),
            body: br#"{"error":"relay_bad_response"}"#.to_vec(),
        }
    }
}

// ---------------------------------------------------------------------------
// Public HTTP entry: /relay/:host_id/remote...
// ---------------------------------------------------------------------------

/// Relay a public HTTP request to the connected host and mirror its response.
pub(crate) async fn relay_http(
    State(state): State<AppState>,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    method: Method,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
    Path(params): Path<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    let host_id = params.get("host_id").cloned().unwrap_or_default();
    if !is_valid_host_id(&host_id) {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_host_id");
    }
    if body.len() > MAX_BODY_BYTES {
        eprintln!(
            "[relay] request body too large hostId={host_id} len={}",
            body.len()
        );
        return relay_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    }
    let path = forward_path(&uri, &host_id);
    let (path_no_query, raw_query) = relay_guard::split_path_and_query(&path);
    let mut headers_json = forwarded_headers(&headers);
    let is_public_login = relay_guard::is_public_static_login_page(&method, path_no_query);
    if !is_public_login || headers.contains_key(header::AUTHORIZATION) {
        let authed = match auth::authenticate_headers(&state, &headers) {
            Ok(authed) => authed,
            Err(error) => return error.into_response(),
        };
        if let Err((status, code)) = relay_guard::authorize_relay_request(
            &state,
            &host_id,
            &authed.user,
            &method,
            path_no_query,
            raw_query,
            false,
        ) {
            return relay_error(status, code);
        }
        inject_trusted_team_headers(&mut headers_json, &authed.user);
    }
    let client_ip = crate::api::extract_actor_ip_from_headers(
        &headers,
        connect_info.map(|ConnectInfo(addr)| addr.ip()),
    );
    forward_http_request(
        &state,
        &host_id,
        &method,
        path,
        headers_json,
        client_ip,
        &body,
        forwarded_proto_is_https(&headers),
    )
    .await
}

/// Shared HTTP tunnel forwarder used by both the legacy public relay and the
/// new authenticated team-edge relay. The caller supplies already-sanitized
/// headers (with any trusted `x-xiya-team-*` metadata).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn forward_http_request(
    state: &AppState,
    host_id: &str,
    method: &Method,
    path: String,
    headers_json: Value,
    client_ip: Option<String>,
    body: &[u8],
    secure_cookie: bool,
) -> Response {
    if !is_valid_host_id(host_id) {
        return relay_error(StatusCode::BAD_REQUEST, "invalid_host_id");
    }
    if body.len() > MAX_BODY_BYTES {
        eprintln!(
            "[relay] request body too large hostId={host_id} len={}",
            body.len()
        );
        return relay_error(StatusCode::PAYLOAD_TOO_LARGE, "body_too_large");
    }
    let Ok(Ok(_permit)) =
        tokio::time::timeout(Duration::from_secs(5), state.relay_http_semaphore.acquire()).await
    else {
        return relay_error(StatusCode::SERVICE_UNAVAILABLE, "relay_busy");
    };
    let Some(handle) = state.relay.resolve(host_id) else {
        eprintln!("[relay] http request for offline host hostId={host_id}");
        return relay_error(StatusCode::NOT_FOUND, "host_offline");
    };
    let id = handle.next_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    lock_unpoisoned(&handle.pending).insert(id, Pending::Http(tx));

    let frame = json!({
        "type": "req",
        "id": id,
        "method": method.as_str(),
        "path": path,
        "clientIp": client_ip,
        "headers": headers_json,
        "body": encode_body(body),
    });
    if handle.send_ctrl_json(&frame).is_err() {
        lock_unpoisoned(&handle.pending).remove(&id);
        state.relay.unregister(host_id, handle.generation);
        eprintln!("[relay] host vanished before request hostId={host_id}");
        return relay_error(StatusCode::NOT_FOUND, "host_offline");
    }

    match tokio::time::timeout(RELAY_TIMEOUT, rx).await {
        Ok(Ok(response)) => http_response(response, host_id, secure_cookie),
        Ok(Err(_)) => {
            eprintln!("[relay] host connection closed during request hostId={host_id}");
            relay_error(StatusCode::BAD_GATEWAY, "relay_host_disconnected")
        }
        Err(_) => {
            lock_unpoisoned(&handle.pending).remove(&id);
            eprintln!(
                "[relay] http relay timeout after {}s hostId={host_id}",
                RELAY_TIMEOUT.as_secs()
            );
            relay_error(StatusCode::GATEWAY_TIMEOUT, "relay_timeout")
        }
    }
}

/// Turn a host response into an axum response, rewriting `Set-Cookie` paths.
fn http_response(response: HostResponse, host_id: &str, secure: bool) -> Response {
    let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut builder = Response::builder().status(status);

    for (name, value) in &response.headers {
        if is_forbidden_response_header(name) {
            continue;
        }
        let Ok(header_name) = HeaderName::from_bytes(name.as_bytes()) else {
            eprintln!("[relay] dropping invalid response header name={name}");
            continue;
        };
        match value.parse::<HeaderValue>() {
            Ok(header_value) => builder = builder.header(header_name, header_value),
            Err(error) => eprintln!("[relay] dropping invalid response header {name}: {error}"),
        }
    }

    for cookie in &response.set_cookie {
        let rewritten = rewrite_set_cookie_path(cookie, host_id, secure);
        match rewritten.parse::<HeaderValue>() {
            Ok(header_value) => builder = builder.header(header::SET_COOKIE, header_value),
            Err(error) => eprintln!("[relay] dropping invalid Set-Cookie: {error}"),
        }
    }

    builder.body(Body::from(response.body)).unwrap_or_else(|error| {
        eprintln!("[relay] failed to build relayed response: {error}");
        relay_error(StatusCode::BAD_GATEWAY, "relay_bad_response")
    })
}

fn is_forbidden_response_header(name: &str) -> bool {
    // `set-cookie` is excluded here and handled through the dedicated
    // `setCookie` array so the Path rewrite below always applies.
    ["content-length", "transfer-encoding", "connection", "set-cookie"]
        .iter()
        .any(|item| name.eq_ignore_ascii_case(item))
}

// ---------------------------------------------------------------------------
// Public WebSocket entry: /relay/:host_id/remote/ws/*path
// ---------------------------------------------------------------------------

/// `GET /relay/:host_id/remote/ws/*path` - upgrade a browser and bridge it to
/// the host's WebSocket connection.
pub(crate) async fn relay_ws(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    Path(params): Path<HashMap<String, String>>,
    headers: HeaderMap,
    OriginalUri(uri): OriginalUri,
) -> Response {
    let host_id = params.get("host_id").cloned().unwrap_or_default();
    if !is_valid_host_id(&host_id) {
        eprintln!("[relay] rejected websocket with invalid hostId={host_id:?}");
        return relay_error(StatusCode::BAD_REQUEST, "invalid_host_id");
    }
    let path = forward_path(&uri, &host_id);
    let (path_no_query, raw_query) = relay_guard::split_path_and_query(&path);
    let authed = match auth::authenticate_headers(&state, &headers) {
        Ok(authed) => authed,
        Err(error) => return error.into_response(),
    };
    if let Err((status, code)) = relay_guard::authorize_relay_request(
        &state,
        &host_id,
        &authed.user,
        &Method::GET,
        path_no_query,
        raw_query,
        true,
    ) {
        return relay_error(status, code);
    }
    let mut headers_json = forwarded_headers(&headers);
    if let Some(object) = headers_json.as_object_mut() {
        object.retain(|k, _| !k.eq_ignore_ascii_case("authorization"));
    }
    let identity = TeamRelayIdentity {
        user_id: authed.user.id.clone(),
        username: authed.user.username.clone(),
        role: authed.user.role.clone(),
    };
    let ordered = state
        .relay
        .resolve(&host_id)
        .is_some_and(|handle| handle.supports_ordered())
        && !relay_guard::is_coalesced_media_ws_path(path_no_query);
    let relay = state.relay.clone();
    ws.on_upgrade(move |socket| {
        public_ws(
            socket,
            relay,
            host_id,
            path,
            headers_json,
            ordered,
            Some(identity),
        )
    })
}

/// Bridging entry shared by the legacy PC relay and the new team edge stream
/// route. `ordered = true` negotiates lossless `0x05`/`0x06` frames and bounded
/// FIFO queues; `team` is forwarded to the host as trusted identity metadata.
pub(crate) async fn public_ws(
    mut socket: WebSocket,
    relay: Arc<RelayHub>,
    host_id: String,
    path: String,
    headers: Value,
    ordered: bool,
    team: Option<TeamRelayIdentity>,
) {
    let Some(handle) = relay.resolve(&host_id) else {
        // The protocol allows the upgrade first: close immediately so the
        // remote UI shows a disconnected state.
        eprintln!("[relay] websocket for offline host hostId={host_id}");
        let _ = socket.send(Message::Close(None)).await;
        return;
    };
    if ordered && !handle.supports_ordered() {
        eprintln!(
            "[relay] ordered stream requested but host lacks ws_bin_v2 hostId={host_id}"
        );
        let _ = socket
            .send(Message::Close(Some(axum::extract::ws::CloseFrame {
                code: 1013,
                reason: "ordered_stream_unsupported".into(),
            })))
            .await;
        return;
    }

    let id = handle.next_id.fetch_add(1, Ordering::Relaxed);
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ViewerCtrl>();
    let media_slot = Arc::new(LatestFrameSlot::default());
    let ordered_queue = ordered.then(|| Arc::new(OrderedDownQueue::default()));
    lock_unpoisoned(&handle.pending).insert(
        id,
        Pending::Ws(ViewerOutbound {
            ctrl_tx,
            media: media_slot.clone(),
            ordered: ordered_queue.clone(),
        }),
    );

    let mut open = json!({
        "type": "ws_open",
        "id": id,
        "path": path,
        "headers": headers,
    });
    if ordered {
        open["ordered"] = json!(true);
    }
    if let Some(identity) = &team {
        open["teamIdentity"] = json!({
            "userId": identity.user_id,
            "username": identity.username,
            "role": identity.role,
        });
    }
    if handle.send_ctrl_json(&open).is_err() {
        lock_unpoisoned(&handle.pending).remove(&id);
        eprintln!("[relay] host vanished before websocket open hostId={host_id}");
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    let (mut sender, mut receiver) = socket.split();
    let (stop_tx, stop_rx) = watch::channel(false);
    let host_closed = AtomicBool::new(false);
    let close_reason: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let reader_fut = {
        let handle = handle.clone();
        let host_closed = &host_closed;
        let close_reason = close_reason.clone();
        let stop_tx = stop_tx.clone();
        let mut stop_rx = stop_rx.clone();
        async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    incoming = receiver.next() => {
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                if text.len() > MAX_FRAME_BYTES {
                                    eprintln!(
                                        "[relay] oversized browser frame id={id} len={}",
                                        text.len()
                                    );
                                    break;
                                }
                                let msg = if handle.supports_bin() {
                                    Message::Binary(encode_bin_frame(
                                        BIN_KIND_VIEWER_TO_HOST_TEXT,
                                        id,
                                        text.as_bytes(),
                                    ))
                                } else {
                                    Message::Text(
                                        json!({"type": "ws_frame", "id": id, "text": text}).to_string(),
                                    )
                                };
                                if handle.ctrl_tx.send(msg).is_err() {
                                    host_closed.store(true, Ordering::Release);
                                    break;
                                }
                            }
                            Some(Ok(Message::Binary(data))) => {
                                if data.len() > MAX_FRAME_BYTES {
                                    eprintln!(
                                        "[relay] oversized browser binary frame id={id} len={}",
                                        data.len()
                                    );
                                    break;
                                }
                                if ordered && handle.supports_ordered() {
                                    let frame = Bytes::from(data);
                                    if !handle
                                        .ordered_up
                                        .push(id, frame, ORDERED_SLOW_TIMEOUT)
                                        .await
                                    {
                                        eprintln!(
                                            "[relay] ordered stream upload backpressure timeout id={id}; closing stream"
                                        );
                                        *lock_unpoisoned(&close_reason) = Some(
                                            ORDERED_SLOW_CLOSE_REASON.to_string(),
                                        );
                                        break;
                                    }
                                } else if handle.supports_bin() {
                                    let frame = Bytes::from(encode_bin_frame(
                                        BIN_KIND_VIEWER_TO_HOST_BIN,
                                        id,
                                        &data,
                                    ));
                                    handle.media_queue.push(id, frame);
                                }
                            }
                            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                            Some(Ok(Message::Close(_))) | None => break,
                            Some(Err(error)) => {
                                eprintln!("[relay] browser websocket error id={id}: {error}");
                                break;
                            }
                        }
                    }
                }
            }
            let _ = stop_tx.send(true);
        }
    };

    let writer_fut = {
        let handle = handle.clone();
        let host_closed = &host_closed;
        let close_reason = close_reason.clone();
        let ordered_queue = ordered_queue.clone();
        let mut stop_rx = stop_rx;
        async move {
            let mut slow_notified_host = false;
            if let Some(queue) = ordered_queue {
                let mut slow_tick = tokio::time::interval(Duration::from_millis(250));
                slow_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        biased;
                        outbound = ctrl_rx.recv() => {
                            match outbound {
                                Some(ViewerCtrl::Text(text)) => {
                                    if sender.send(Message::Text(text)).await.is_err() {
                                        eprintln!("[relay] browser socket closed while writing id={id}");
                                        break;
                                    }
                                }
                                Some(ViewerCtrl::Close) | None => {
                                    host_closed.store(true, Ordering::Release);
                                    break;
                                }
                                Some(ViewerCtrl::CloseSlow) => {
                                    host_closed.store(true, Ordering::Release);
                                    *lock_unpoisoned(&close_reason) =
                                        Some(ORDERED_SLOW_CLOSE_REASON.to_string());
                                    break;
                                }
                            }
                        }
                        _ = stop_rx.changed() => {
                            break;
                        }
                        _ = slow_tick.tick() => {
                            if queue.is_poisoned() || queue.is_overloaded(Instant::now()) {
                                eprintln!(
                                    "[relay] ordered stream slow consumer queue full id={id}; closing stream"
                                );
                                *lock_unpoisoned(&close_reason) =
                                    Some(ORDERED_SLOW_CLOSE_REASON.to_string());
                                break;
                            }
                        }
                        ordered_payload = queue.next_frame_or_poisoned() => {
                            let Some(ordered_payload) = ordered_payload else {
                                eprintln!(
                                    "[relay] ordered stream queue poisoned id={id}; closing stream with 1013"
                                );
                                *lock_unpoisoned(&close_reason) =
                                    Some(ORDERED_SLOW_CLOSE_REASON.to_string());
                                break;
                            };
                            let send_result = tokio::time::timeout(
                                ORDERED_SLOW_TIMEOUT,
                                sender.send(Message::Binary(ordered_payload.to_vec())),
                            )
                            .await;
                            match send_result {
                                Ok(Ok(())) => {}
                                Ok(Err(_)) => {
                                    eprintln!("[relay] browser socket closed while writing ordered binary id={id}");
                                    break;
                                }
                                Err(_) => {
                                    eprintln!(
                                        "[relay] ordered stream slow consumer while writing id={id}; closing stream"
                                    );
                                    *lock_unpoisoned(&close_reason) = Some(
                                        ORDERED_SLOW_CLOSE_REASON.to_string(),
                                    );
                                    break;
                                }
                            }
                        }
                    }
                }
            } else {
                loop {
                    tokio::select! {
                        biased;
                        outbound = ctrl_rx.recv() => {
                            match outbound {
                                Some(ViewerCtrl::Text(text)) => {
                                    if sender.send(Message::Text(text)).await.is_err() {
                                        eprintln!("[relay] browser socket closed while writing id={id}");
                                        break;
                                    }
                                }
                                Some(ViewerCtrl::Close) | None => {
                                    // Host connection went away or explicitly closed the stream.
                                    host_closed.store(true, Ordering::Release);
                                    break;
                                }
                                Some(ViewerCtrl::CloseSlow) => {
                                    host_closed.store(true, Ordering::Release);
                                    *lock_unpoisoned(&close_reason) =
                                        Some(ORDERED_SLOW_CLOSE_REASON.to_string());
                                    break;
                                }
                            }
                        }
                        _ = stop_rx.changed() => {
                            break;
                        }
                        media_payload = media_slot.next_frame() => {
                            if sender.send(Message::Binary(media_payload.to_vec())).await.is_err() {
                                eprintln!("[relay] browser socket closed while writing binary id={id}");
                                break;
                            }
                        }
                    }
                }
            }
            let _ = stop_tx.send(true);
            let reason = lock_unpoisoned(&close_reason).clone();
            let close = match reason {
                Some(reason) => {
                    if !host_closed.load(Ordering::Acquire) {
                        let _ = handle.send_ctrl_json(&json!({
                            "type": "ws_close",
                            "id": id,
                            "reason": reason,
                        }));
                        slow_notified_host = true;
                    }
                    eprintln!("[relay] closing ordered stream id={id} reason={reason}");
                    Message::Close(Some(axum::extract::ws::CloseFrame {
                        code: ORDERED_SLOW_CLOSE_CODE,
                        reason: reason.into(),
                    }))
                }
                None => Message::Close(None),
            };
            if slow_notified_host {
                host_closed.store(true, Ordering::Release);
            }
            // A slow consumer may also stop reading at close time; bound the
            // final close write and flush so cleanup still runs.
            let _ = tokio::time::timeout(Duration::from_secs(10), sender.send(close)).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), sender.flush()).await;
        }
    };

    tokio::join!(reader_fut, writer_fut);

    lock_unpoisoned(&handle.pending).remove(&id);
    if !host_closed.load(Ordering::Acquire) {
        let mut frame = json!({"type": "ws_close", "id": id});
        if lock_unpoisoned(&close_reason).as_deref() == Some(ORDERED_SLOW_CLOSE_REASON) {
            frame["reason"] = json!(ORDERED_SLOW_CLOSE_REASON);
        }
        let _ = handle.send_ctrl_json(&frame);
    }
    eprintln!("[relay] public websocket closed id={id} hostId={host_id}");
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `hostId` must match `[A-Za-z0-9_-]{1,64}`.
pub(crate) fn is_valid_host_id(host_id: &str) -> bool {
    !host_id.is_empty()
        && host_id.len() <= MAX_HOST_ID_LEN
        && host_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `/relay/<host>/remote...` -> `/remote...` (including the raw query string).
fn forward_path(uri: &Uri, host_id: &str) -> String {
    let prefix = format!("/relay/{host_id}");
    let mut path = match uri.path().strip_prefix(&prefix) {
        Some("") => "/remote".to_string(),
        Some(rest) => rest.to_string(),
        None => {
            eprintln!("[relay] unexpected relay uri path={}", uri.path());
            "/remote".to_string()
        }
    };
    if let Some(query) = uri.query() {
        path.push('?');
        path.push_str(query);
    }
    path
}

/// Headers forwarded to the host: everything except `host`, hop-by-hop
/// headers, and the browser's WebSocket handshake headers (the host opens its
/// own WebSocket and must generate its own handshake).
pub(crate) fn forwarded_headers(headers: &HeaderMap) -> Value {
    let mut map = Map::new();
    for (name, value) in headers.iter() {
        let key = name.as_str();
        let lower = key.to_ascii_lowercase();
        if key.eq_ignore_ascii_case("host")
            || HOP_BY_HOP_HEADERS
                .iter()
                .any(|hop| key.eq_ignore_ascii_case(hop))
            || is_handshake_header(key)
            || lower.starts_with("x-xiya-team-")
            || lower.starts_with("x-xiya-relay-")
        {
            continue;
        }
        let Ok(text) = value.to_str() else {
            eprintln!("[relay] dropping non-utf8 request header name={key}");
            continue;
        };
        let joined = match map.get(key).and_then(Value::as_str) {
            Some(previous) => {
                let separator = if key.eq_ignore_ascii_case("cookie") {
                    "; "
                } else {
                    ", "
                };
                format!("{previous}{separator}{text}")
            }
            None => text.to_string(),
        };
        map.insert(key.to_string(), Value::String(joined));
    }
    Value::Object(map)
}

fn inject_trusted_team_headers(headers_json: &mut Value, user: &crate::auth::User) {
    let Some(object) = headers_json.as_object_mut() else {
        return;
    };
    object.retain(|k, _| !k.eq_ignore_ascii_case("authorization"));
    object.insert(
        "x-xiya-team-user-id".to_string(),
        Value::String(user.id.clone()),
    );
    object.insert(
        "x-xiya-team-username".to_string(),
        Value::String(user.username.clone()),
    );
    object.insert(
        "x-xiya-team-role".to_string(),
        Value::String(user.role.clone()),
    );
}

fn is_handshake_header(name: &str) -> bool {
    [
        "sec-websocket-key",
        "sec-websocket-version",
        "sec-websocket-extensions",
        "sec-websocket-protocol",
    ]
    .iter()
    .any(|item| name.eq_ignore_ascii_case(item))
}

fn encode_body(body: &[u8]) -> String {
    STANDARD.encode(body)
}

fn decode_body(encoded: &str) -> Result<Vec<u8>, String> {
    STANDARD.decode(encoded).map_err(|error| error.to_string())
}

/// Rewrite the cookie `Path=/remote` (the host-side mount point) so it also
/// applies to the public `/relay/<host_id>/remote` mount point. All other
/// Path attributes are left untouched.
///
/// When the public request arrived over HTTPS (`X-Forwarded-Proto: https`) the
/// cookie is marked `Secure` unless it already carries that attribute.
fn rewrite_set_cookie_path(cookie: &str, host_id: &str, secure: bool) -> String {
    let mut parts = cookie.split(';').map(str::trim);
    let Some(cookie_pair) = parts.next().filter(|part| !part.is_empty()) else {
        return cookie.to_string();
    };
    let replacement = format!("Path=/relay/{host_id}/remote");
    let mut attributes = vec![cookie_pair.to_string()];
    for attribute in parts.filter(|attribute| !attribute.is_empty()) {
        match path_attribute_value(attribute) {
            Some(value) if value.eq_ignore_ascii_case("/remote") => {
                attributes.push(replacement.clone());
            }
            _ => attributes.push(attribute.to_string()),
        }
    }
    if secure
        && !attributes
            .iter()
            .skip(1)
            .any(|attribute| {
                let name = attribute.split_once('=').map_or(attribute.as_str(), |(name, _)| name);
                name.trim().eq_ignore_ascii_case("secure")
            })
    {
        attributes.push("Secure".to_string());
    }
    attributes.join("; ")
}

/// `X-Forwarded-Proto` may hold a comma separated list; the first entry wins.
pub(crate) fn forwarded_proto_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(|value| value.trim().eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

/// Extract the value of a `Path=` cookie attribute, tolerating quotes.
fn path_attribute_value(attribute: &str) -> Option<&str> {
    let (name, value) = attribute.split_once('=')?;
    if !name.trim().eq_ignore_ascii_case("path") {
        return None;
    }
    let value = value.trim();
    let unquoted = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            value
                .strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(value);
    Some(unquoted)
}

/// Flat error body used by the relay endpoints (`{"error":"host_offline"}`).
fn relay_error(status: StatusCode, code: &str) -> Response {
    let mut response = Json(json!({"error": code})).into_response();
    *response.status_mut() = status;
    response
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_id_validation() {
        assert!(is_valid_host_id("my-pc"));
        assert!(is_valid_host_id("A_b-9"));
        assert!(is_valid_host_id(&"a".repeat(MAX_HOST_ID_LEN)));

        assert!(!is_valid_host_id(""));
        assert!(!is_valid_host_id("my pc"));
        assert!(!is_valid_host_id("a/b"));
        assert!(!is_valid_host_id("my.pc"));
        assert!(!is_valid_host_id("my?pc"));
        assert!(!is_valid_host_id(&"a".repeat(MAX_HOST_ID_LEN + 1)));
        assert!(!is_valid_host_id("主机"));
    }

    #[test]
    fn set_cookie_path_is_rewritten_for_relay() {
        let rewritten = rewrite_set_cookie_path(
            "xiya=abc; Path=/remote; HttpOnly; SameSite=Strict",
            "my-pc",
            false,
        );
        assert!(
            rewritten.contains("Path=/relay/my-pc/remote"),
            "unexpected cookie: {rewritten}"
        );
        assert!(
            !rewritten.contains("Path=/remote;"),
            "old path must be gone: {rewritten}"
        );
        assert!(rewritten.contains("xiya=abc"));
        assert!(rewritten.contains("HttpOnly"));
        assert!(rewritten.contains("SameSite=Strict"));

        // Case-insensitive attribute name and optional quotes.
        let quoted = rewrite_set_cookie_path("s=1; path=\"/remote\"; Secure", "pc_1", false);
        assert!(
            quoted.contains("Path=/relay/pc_1/remote"),
            "unexpected cookie: {quoted}"
        );
        assert!(quoted.contains("Secure"));

        // Other paths stay untouched.
        assert_eq!(
            rewrite_set_cookie_path("Path=/remote; HttpOnly", "my-pc", false),
            "Path=/remote; HttpOnly"
        );
        assert_eq!(
            rewrite_set_cookie_path("a=b; Path=/other; HttpOnly", "my-pc", false),
            "a=b; Path=/other; HttpOnly"
        );
        assert_eq!(
            rewrite_set_cookie_path("a=b; Path=/remote/; HttpOnly", "my-pc", false),
            "a=b; Path=/remote/; HttpOnly"
        );

        // Multiple cookies are rewritten one by one.
        let cookies = [
            "a=1; Path=/remote; HttpOnly",
            "b=2; Path=/remote; SameSite=Lax",
        ];
        for cookie in cookies {
            let rewritten = rewrite_set_cookie_path(cookie, "host-1", false);
            assert!(rewritten.contains("Path=/relay/host-1/remote"));
        }

        assert_eq!(rewrite_set_cookie_path("", "my-pc", false), "");
    }

    #[test]
    fn https_relay_marks_cookies_secure() {
        // HTTPS 下 session cookie 缺少 Secure 时追加，Path 仍然改写。
        let cookie = rewrite_set_cookie_path("s=1; Path=/remote; HttpOnly", "pc", true);
        assert!(cookie.contains("Path=/relay/pc/remote"), "cookie: {cookie}");
        assert!(cookie.ends_with("Secure"), "cookie: {cookie}");

        // 已带 Secure（任意大小写）时不重复追加。
        assert_eq!(
            rewrite_set_cookie_path("s=1; Path=/remote; sEcUrE", "pc", true),
            "s=1; Path=/relay/pc/remote; sEcUrE"
        );
        assert_eq!(
            rewrite_set_cookie_path("s=1; Secure=", "pc", true),
            "s=1; Secure="
        );
        assert_eq!(
            rewrite_set_cookie_path("Secure=1; HttpOnly", "pc", true),
            "Secure=1; HttpOnly; Secure"
        );

        // HTTP（secure=false）不追加。
        let plain = rewrite_set_cookie_path("s=1; Path=/remote; HttpOnly", "pc", false);
        assert!(!plain.to_ascii_lowercase().contains("secure"), "cookie: {plain}");

        // X-Forwarded-Proto 解析：取逗号分隔首段、大小写不敏感。
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-proto", HeaderValue::from_static("HTTPS"));
        assert!(forwarded_proto_is_https(&headers));
        headers.insert(
            "x-forwarded-proto",
            HeaderValue::from_static("HtTpS , http"),
        );
        assert!(forwarded_proto_is_https(&headers));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("http, https"));
        assert!(!forwarded_proto_is_https(&headers));
        assert!(!forwarded_proto_is_https(&HeaderMap::new()));
    }

    #[test]
    fn host_registry_replaces_duplicate_host() {
        let hub = RelayHub::default();
        let (old_tx, mut old_rx) = mpsc::unbounded_channel::<Message>();
        hub.register(
            "my-pc",
            "user-a",
            "member",
            old_tx,
            Arc::new(MediaCoalesceQueue::default()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(AtomicU64::new(1)),
        )
        .expect("old registration");

        let (new_tx, mut new_rx) = mpsc::unbounded_channel::<Message>();
        hub.register(
            "my-pc",
            "user-a",
            "member",
            new_tx.clone(),
            Arc::new(MediaCoalesceQueue::default()),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(AtomicU64::new(1)),
        )
        .expect("reconnect registration");

        // The old connection's channel has no senders left in the registry.
        assert!(matches!(
            old_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));

        // Only the new handle is kept.
        let handle = hub.resolve("my-pc").expect("host is registered");
        assert!(handle.ctrl_tx.same_channel(&new_tx));
        assert_eq!(lock_unpoisoned(&hub.hosts).len(), 1);

        handle
            .send_ctrl_json(&json!({"type": "ping"}))
            .expect("new host channel is open");
        let Message::Text(text) = new_rx.try_recv().expect("frame") else {
            panic!("expected text frame");
        };
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["type"], "ping");

        // Removing with a stale generation must not evict the new connection.
        let stale_generation = handle.generation.saturating_sub(1);
        hub.unregister("my-pc", stale_generation);
        assert!(hub.resolve("my-pc").is_some());
        hub.unregister("my-pc", handle.generation);
        assert!(hub.resolve("my-pc").is_none());
    }

    #[test]
    fn request_body_base64_roundtrip() {
        let payload = [0u8, 1, 2, 0x7f, 0x80, 0xff, b'{', b'}'];
        let encoded = encode_body(&payload);
        assert_eq!(decode_body(&encoded).expect("decode"), payload);
        assert_eq!(encode_body(&[]), "");
        assert_eq!(decode_body("").expect("empty body"), Vec::<u8>::new());
        assert!(decode_body("not base64 !!").is_err());

        // A `resp` frame must remove the pending entry and fill the receiver.
        let pending = Mutex::new(HashMap::new());
        let supports_bin = AtomicBool::new(false);
        let (tx, mut rx) = oneshot::channel();
        pending.lock().expect("lock").insert(7, Pending::Http(tx));

        let frame = json!({
            "type": "resp",
            "id": 7,
            "status": 201,
            "headers": {"content-type": "application/json"},
            "setCookie": ["s=1; Path=/remote"],
            "body": encode_body(br#"{"ok":true}"#),
        });
        let _ = handle_host_frame(&pending, &supports_bin, &frame);

        assert!(pending.lock().expect("lock").is_empty());
        let response = rx.try_recv().expect("pending request was filled");
        assert_eq!(response.status, 201);
        assert_eq!(response.body, br#"{"ok":true}"#);
        assert_eq!(response.set_cookie, vec!["s=1; Path=/remote"]);
        assert_eq!(
            response.headers,
            vec![("content-type".to_string(), "application/json".to_string())]
        );

        // Unknown ids are ignored without panicking.
        let _ = handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "resp", "id": 999, "status": 200}),
        );
        let _ = handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "ws_close", "id": 999}),
        );
    }

    #[test]
    fn host_ping_gets_pong_reply() {
        let pending = Mutex::new(HashMap::new());
        let supports_bin = AtomicBool::new(false);
        let reply = handle_host_frame(&pending, &supports_bin, &json!({"type": "ping"}));
        assert_eq!(reply.expect("ping must be answered")["type"], "pong");

        // A pong from the host is liveness-only and produces no reply.
        assert!(handle_host_frame(&pending, &supports_bin, &json!({"type": "pong"})).is_none());
    }

    #[test]
    fn pending_websocket_frames_are_routed() {
        let pending = Mutex::new(HashMap::new());
        let supports_bin = AtomicBool::new(false);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        let media = Arc::new(LatestFrameSlot::default());
        pending.lock().expect("lock").insert(
            3,
            Pending::Ws(ViewerOutbound {
                ctrl_tx,
                media: media.clone(),
                ordered: None,
            }),
        );

        let _ = handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "ws_frame", "id": 3, "text": "hello"}),
        );
        assert_eq!(
            ctrl_rx.try_recv().expect("frame"),
            ViewerCtrl::Text("hello".to_string())
        );

        let _ = handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "ws_close", "id": 3}),
        );
        assert!(pending.lock().expect("lock").get(&3).is_none());
        assert_eq!(ctrl_rx.try_recv().expect("close frame"), ViewerCtrl::Close);
        assert!(ctrl_rx.try_recv().is_err());
    }

    #[test]
    fn hello_negotiates_ws_bin_v1_and_routes_binary_frames() {
        let pending = Mutex::new(HashMap::new());
        let supports_bin = AtomicBool::new(false);

        // Legacy hello without ws_bin_v1 keeps supports_bin false.
        assert!(handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "hello", "hostId": "pc-1"})
        )
        .is_none());
        assert!(!supports_bin.load(Ordering::Acquire));

        // hello with ws_bin_v1 sets supports_bin and returns hello_ack.
        let ack = handle_host_frame(
            &pending,
            &supports_bin,
            &json!({"type": "hello", "hostId": "pc-1", "caps": ["ws_bin_v1"]}),
        )
        .expect("hello_ack expected");
        assert!(supports_bin.load(Ordering::Acquire));
        assert_eq!(ack["type"], "hello_ack");
        assert_eq!(ack["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(ack["caps"], json!(["ws_bin_v1"]));

        // Register a pending WS stream 42 and route 0x02 (binary) + 0x04 (text).
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel();
        let media = Arc::new(LatestFrameSlot::default());
        pending.lock().expect("lock").insert(
            42,
            Pending::Ws(ViewerOutbound {
                ctrl_tx,
                media: media.clone(),
                ordered: None,
            }),
        );

        handle_host_binary(&pending, encode_bin_frame(BIN_KIND_HOST_TO_VIEWER_BIN, 42, b"XYF1old"));
        handle_host_binary(&pending, encode_bin_frame(BIN_KIND_HOST_TO_VIEWER_BIN, 42, b"XYF1new"));
        // LatestFrameSlot coalesces stale binary frame for stream 42.
        assert_eq!(media.try_take().as_deref(), Some(b"XYF1new".as_slice()));
        assert!(media.try_take().is_none());

        handle_host_binary(
            &pending,
            encode_bin_frame(BIN_KIND_HOST_TO_VIEWER_TEXT, 42, br#"{"type":"pong"}"#),
        );
        assert_eq!(
            ctrl_rx.try_recv().expect("text frame"),
            ViewerCtrl::Text(r#"{"type":"pong"}"#.to_string())
        );
    }

    #[test]
    fn media_coalesce_queue_overwrites_stale_frames_per_stream() {
        let queue = MediaCoalesceQueue::default();
        queue.push(10, Bytes::from_static(b"s10-old"));
        queue.push(20, Bytes::from_static(b"s20-only"));
        queue.push(10, Bytes::from_static(b"s10-new"));

        assert_eq!(queue.try_pop().as_deref(), Some(b"s10-new".as_slice()));
        assert_eq!(queue.try_pop().as_deref(), Some(b"s20-only".as_slice()));
        assert!(queue.try_pop().is_none());
    }

    #[tokio::test]
    async fn biased_select_preempts_media_with_ctrl() {
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ViewerCtrl>();
        let media = LatestFrameSlot::default();

        // Queue a media frame first, then a high-priority control frame.
        media.push(Bytes::from_static(b"media-frame"));
        ctrl_tx
            .send(ViewerCtrl::Text("urgent-ctrl".to_string()))
            .expect("send ctrl");

        let mut order = Vec::new();
        for _ in 0..2 {
            tokio::select! {
                biased;
                ctrl = ctrl_rx.recv() => {
                    order.push(format!("ctrl:{:?}", ctrl.unwrap()));
                }
                frame = media.next_frame() => {
                    order.push(format!("media:{}", String::from_utf8_lossy(&frame)));
                }
            }
        }
        assert_eq!(
            order,
            vec![
                "ctrl:Text(\"urgent-ctrl\")".to_string(),
                "media:media-frame".to_string()
            ]
        );
    }

    /// End-to-end test: a fake desktop host answers one relayed HTTP request.
    /// Run with `cargo test -- --ignored relay_http_roundtrip_e2e`.
    #[tokio::test]
    #[ignore = "spawns a real HTTP server; run explicitly with --ignored"]
    async fn relay_http_roundtrip_e2e() {
        use crate::rbac;
        use crate::{auth, build_router, AppState, Config};
        use futures_util::{SinkExt, StreamExt};
        use tokio::net::TcpListener;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        use tokio_tungstenite::tungstenite::http::HeaderValue;
        use tokio_tungstenite::tungstenite::Message as HostMessage;

        let dir = tempfile::TempDir::new().expect("tempdir");
        let config = Config::for_test(dir.path().to_path_buf(), 60, 1024 * 1024);
        let state = AppState::new(config).expect("state");

        let token = {
            let conn = state.conn().expect("db connection");
            let password_hash = auth::hash_password("secret").expect("hash password");
            let user = auth::create_user(
                &conn,
                "owner",
                &password_hash,
                rbac::ROLE_OWNER,
                &[],
                false,
            )
            .expect("create user");
            auth::create_session(&conn, &user.id).expect("create session")
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");
        let router = build_router(state);
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.expect("serve");
        });

        let mut request = format!("ws://{addr}/api/v1/relay/host?hostId=my-pc")
            .into_client_request()
            .expect("client request");
        request.headers_mut().insert(
            "Authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).expect("auth header"),
        );
        let (mut host_socket, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("connect host tunnel");

        host_socket
            .send(HostMessage::Text(json!({"type": "ping"}).to_string()))
            .await
            .expect("send application heartbeat");
        let heartbeat = tokio::time::timeout(Duration::from_secs(3), host_socket.next())
            .await
            .expect("reply before the heartbeat deadline")
            .expect("reply frame")
            .expect("receive heartbeat reply");
        assert_eq!(
            serde_json::from_str::<Value>(heartbeat.to_text().expect("text reply")).unwrap(),
            json!({"type": "pong"})
        );

        // Answer the relayed request from the host side.
        let responder = tokio::spawn(async move {
            loop {
                let Some(message) = host_socket.next().await else {
                    panic!("host tunnel closed before a request arrived");
                };
                let Ok(HostMessage::Text(text)) = message else {
                    continue;
                };
                let frame: Value = serde_json::from_str(&text).expect("host frame json");
                match frame.get("type").and_then(Value::as_str) {
                    Some("req") => {
                        assert_eq!(frame["method"], "GET");
                        assert_eq!(frame["path"], "/remote/api/overview");
                        let id = frame["id"].as_u64().expect("request id");
                        let response = json!({
                            "type": "resp",
                            "id": id,
                            "status": 200,
                            "headers": {"content-type": "application/json"},
                            "setCookie": [
                                "xiya=abc; Path=/remote; HttpOnly; SameSite=Strict"
                            ],
                            "body": super::encode_body(br#"{"ok":true}"#),
                        });
                        host_socket
                            .send(HostMessage::Text(response.to_string()))
                            .await
                            .expect("send host response");
                        break;
                    }
                    Some("ping") | Some("hello") => {}
                    _ => {}
                }
            }
        });

        let client = reqwest::Client::builder().no_proxy().build().expect("http client");
        let response = client
            .get(format!("http://{addr}/relay/my-pc/remote/api/overview"))
            .bearer_auth(&token)
            .header("x-forwarded-proto", "HTTPS, http")
            .send()
            .await
            .expect("relay request");
        assert_eq!(response.status().as_u16(), 200);

        let cookies = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            cookies.contains("Path=/relay/my-pc/remote"),
            "Set-Cookie path was not rewritten: {cookies}"
        );
        assert!(cookies.ends_with("; Secure"), "Set-Cookie is not secure: {cookies}");

        let body = response.text().await.expect("response body");
        assert_eq!(body, r#"{"ok":true}"#);

        responder.await.expect("host responder task");
        server.abort();
    }

    #[test]
    fn host_id_cannot_be_hijacked_by_another_member() {
        let hub = RelayHub::default();
        let pending: Arc<Mutex<HashMap<u64, Pending>>> = Arc::new(Mutex::new(HashMap::new()));
        let next_id = Arc::new(AtomicU64::new(1));
        let (tx, _rx) = mpsc::unbounded_channel();
        hub.register(
            "my-pc",
            "user-a",
            "member",
            tx,
            Arc::new(MediaCoalesceQueue::default()),
            Arc::new(AtomicBool::new(false)),
            pending.clone(),
            next_id.clone(),
        )
        .expect("first registration");

        assert_eq!(
            hub.check_register("my-pc", "user-b", "member"),
            Err("host_id_in_use")
        );
        let (tx2, _rx2) = mpsc::unbounded_channel();
        assert!(
            hub.register(
                "my-pc",
                "user-b",
                "member",
                tx2,
                Arc::new(MediaCoalesceQueue::default()),
                Arc::new(AtomicBool::new(false)),
                pending.clone(),
                next_id.clone()
            )
            .is_err(),
            "another member must not take over a live host"
        );

        // owner / admin may replace someone else's stale host.
        assert!(hub.check_register("my-pc", "user-c", "owner").is_ok());
        let (tx3, _rx3) = mpsc::unbounded_channel();
        assert!(hub
            .register(
                "my-pc",
                "user-c",
                "owner",
                tx3,
                Arc::new(MediaCoalesceQueue::default()),
                Arc::new(AtomicBool::new(false)),
                pending.clone(),
                next_id.clone()
            )
            .is_ok());

        // the same user may reconnect with its own hostId.
        let (tx4, _rx4) = mpsc::unbounded_channel();
        assert!(hub
            .register(
                "my-pc",
                "user-c",
                "operator",
                tx4,
                Arc::new(MediaCoalesceQueue::default()),
                Arc::new(AtomicBool::new(false)),
                pending,
                next_id
            )
            .is_ok());
    }

    #[tokio::test]
    async fn ordered_queues_preserve_fifo_and_enforce_bounds() {
        let down = OrderedDownQueue::default();
        for sequence in 0..50u32 {
            assert!(down.try_push(Bytes::from(sequence.to_be_bytes().to_vec())));
        }
        let mut received = Vec::new();
        for _ in 0..50 {
            received.push(down.next_frame_or_poisoned().await.expect("ordered frame"));
        }
        for (sequence, frame) in received.iter().enumerate() {
            assert_eq!(frame.as_ref(), &(sequence as u32).to_be_bytes());
        }

        let down = OrderedDownQueue::default();
        for sequence in 0..ORDERED_MAX_FRAMES {
            assert!(down.try_push(Bytes::from(vec![sequence as u8; 1])));
        }
        assert!(!down.try_push(Bytes::from_static(b"overflow")));
        assert!(down.is_overloaded(Instant::now() + ORDERED_SLOW_TIMEOUT + Duration::from_millis(1)));
        assert_eq!(down.try_pop().expect("first frame").as_ref(), &[0u8]);
        // Once poisoned, draining some frames must not let the stream resume
        // and silently keep going without the dropped frame.
        assert!(!down.try_push(Bytes::from_static(b"after-drain")));
        assert!(down.is_overloaded(Instant::now() + ORDERED_SLOW_TIMEOUT + Duration::from_millis(1)));

        let up = OrderedUpQueue::default();
        for sequence in 0..ORDERED_MAX_FRAMES as u64 {
            assert!(up
                .push(7, Bytes::from(vec![sequence as u8; 1]), Duration::from_millis(50))
                .await);
        }
        assert!(!up
            .push(8, Bytes::from_static(b"blocked"), Duration::from_millis(20))
            .await);
        let (stream_id, first) = up.next_frame().await;
        assert_eq!(stream_id, 7);
        assert_eq!(first.as_ref(), &[0u8]);
        assert_eq!(up.len(), ORDERED_MAX_FRAMES - 1);
    }

    #[test]
    fn hello_v2_negotiates_ordered_capability_and_sanitizes_shared_hosts() {
        let pending = Mutex::new(HashMap::new());
        let state = HostHelloState::default();
        let ack = handle_host_frame_v2(
            &pending,
            &state,
            &json!({
                "type": "hello",
                "hostId": "pc-v2",
                "caps": ["ws_bin_v1", "ws_bin_v2"],
                "sharedEdgeHosts": [{
                    "id": "k30-demo",
                    "name": "K30 演示",
                    "instanceCount": 4,
                    "baseUrl": "http://192.168.1.106:18182",
                    "password": "must-not-leak"
                }]
            }),
        )
        .expect("hello_ack");
        assert_eq!(ack["caps"], json!(["ws_bin_v1", "ws_bin_v2"]));
        assert!(state.supports_bin.load(Ordering::Acquire));
        assert!(state.supports_bin_v2.load(Ordering::Acquire));
        let shared = lock_unpoisoned(&state.shared_edge_hosts).clone();
        assert_eq!(
            shared,
            vec![SharedEdgeHost {
                id: "k30-demo".to_string(),
                name: "K30 演示".to_string(),
                instance_count: 4
            }]
        );
        let serialized = serde_json::to_string(&shared).expect("serialize");
        assert!(!serialized.contains("192.168."));
        assert!(!serialized.contains("must-not-leak"));

        let state = HostHelloState::default();
        let ack = handle_host_frame_v2(
            &pending,
            &state,
            &json!({"type": "hello", "hostId": "pc-v2-only", "caps": ["ws_bin_v2"]}),
        );
        assert!(ack.is_none());
        assert!(!state.supports_bin_v2.load(Ordering::Acquire));
    }
}
