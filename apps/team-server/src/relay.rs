//! Reverse relay (tunnel) support.
//!
//! A desktop host running Xiya connects out to team-server over a WebSocket
//! (`GET /api/v1/relay/host?hostId=<id>`), authenticated with a regular team
//! session token. team-server then exposes public HTTP and WebSocket entry
//! points under `/relay/<hostId>/remote...` and multiplexes those requests
//! over the host tunnel as JSON text frames (binary frames are ignored).
//!
//! The protocol is intentionally tiny so the desktop side can be implemented
//! independently. Every failure path is logged with an `[relay]` prefix and
//! never panics.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{OriginalUri, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Map, Value};
use tokio::sync::{mpsc, oneshot};

use crate::auth::AuthedUser;
use crate::rbac;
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

/// Everything team-server needs to talk to one connected host.
#[derive(Clone)]
pub struct HostHandle {
    tx: mpsc::UnboundedSender<Value>,
    pending: Arc<Mutex<HashMap<u64, Pending>>>,
    next_id: Arc<AtomicU64>,
    /// Monotonic id of this connection, used to avoid unregistering a newer one.
    generation: u64,
    /// 注册该主机连接的团队账号 id；用于防止他人用同一 hostId 抢占。
    owner_user_id: String,
}

/// In-flight relayed call, waiting for the host's answer.
pub(crate) enum Pending {
    Http(oneshot::Sender<HostResponse>),
    Ws(mpsc::UnboundedSender<Value>),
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
    pub(crate) fn register(
        &self,
        host_id: &str,
        owner_user_id: &str,
        role: &str,
        tx: mpsc::UnboundedSender<Value>,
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
            tx,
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
    fn resolve(&self, host_id: &str) -> Option<HostHandle> {
        lock_unpoisoned(&self.hosts).get(host_id).cloned()
    }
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
    let role = authed.user.role.clone();
    if let Err(code) = relay.check_register(&host_id, &owner_user_id, &role) {
        eprintln!("[relay] hostId already in use hostId={host_id}");
        return relay_error(StatusCode::CONFLICT, code);
    }
    ws.on_upgrade(move |socket| host_connection(socket, relay, host_id, owner_user_id, role))
}

/// Drive one host tunnel until it closes, is replaced, or times out.
async fn host_connection(
    socket: WebSocket,
    relay: Arc<RelayHub>,
    host_id: String,
    owner_user_id: String,
    role: String,
) {
    let (mut sink, mut stream) = socket.split();
    let pending: Arc<Mutex<HashMap<u64, Pending>>> = Arc::new(Mutex::new(HashMap::new()));
    let next_id = Arc::new(AtomicU64::new(1));
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let generation = match relay.register(
        &host_id,
        &owner_user_id,
        &role,
        tx,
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

    let mut last_seen = tokio::time::Instant::now();
    let mut ping_interval = tokio::time::interval(HOST_PING_INTERVAL);
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first interval tick completes immediately; skip it so the first
    // heartbeat is sent after one full interval.
    ping_interval.tick().await;

    loop {
        tokio::select! {
            outbound = rx.recv() => {
                let Some(frame) = outbound else {
                    // The registry dropped our sender: a newer connection (or
                    // hub teardown) closed this tunnel.
                    eprintln!("[relay] host connection replaced hostId={host_id}");
                    break;
                };
                if sink.send(Message::Text(frame.to_string())).await.is_err() {
                    eprintln!("[relay] failed to write to host socket hostId={host_id}");
                    break;
                }
            }
            incoming = stream.next() => {
                let Some(message) = incoming else {
                    eprintln!("[relay] host websocket stream ended hostId={host_id}");
                    break;
                };
                match message {
                    Ok(message) => {
                        last_seen = tokio::time::Instant::now();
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
                                        if let Some(reply) = handle_host_frame(&pending, &frame) {
                                            if sink
                                                .send(Message::Text(reply.to_string()))
                                                .await
                                                .is_err()
                                            {
                                                eprintln!(
                                                    "[relay] failed to reply pong hostId={host_id}"
                                                );
                                                break;
                                            }
                                        }
                                    }
                                    Err(error) => {
                                        eprintln!("[relay] invalid host frame json: {error}")
                                    }
                                }
                            }
                            Message::Binary(_) => {
                                // Binary frames are not part of the protocol.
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
            _ = ping_interval.tick() => {
                if last_seen.elapsed() >= HOST_IDLE_TIMEOUT {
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

    relay.unregister(&host_id, generation);
    close_pending(&pending);
    let _ = sink.close().await;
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

/// Dispatch one JSON frame received from the host to the waiting caller.
/// Returns a frame to send back to the host (currently only `pong`).
fn handle_host_frame(pending: &Mutex<HashMap<u64, Pending>>, frame: &Value) -> Option<Value> {
    let kind = frame.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "hello" => {
            let host = frame
                .get("hostId")
                .and_then(Value::as_str)
                .unwrap_or("<unknown>");
            eprintln!("[relay] hello from host hostId={host}");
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
            let guard = lock_unpoisoned(pending);
            match guard.get(&id) {
                Some(Pending::Ws(tx)) => {
                    // Forward the wire frame unchanged; the public pump reads
                    // `type`/`id`/`text`.
                    if tx.send(frame.clone()).is_err() {
                        eprintln!("[relay] public websocket already closed id={id}");
                    }
                }
                Some(Pending::Http(_)) | None => {
                    eprintln!("[relay] host ws_frame for unknown id={id}");
                }
            }
        }
        "ws_close" => {
            let entry = lock_unpoisoned(pending).remove(&id);
            match entry {
                Some(Pending::Ws(tx)) => {
                    if tx.send(frame.clone()).is_err() {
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
                if let Some(Pending::Ws(tx)) = entry {
                    let _ = tx.send(json!({"type": "ws_close", "id": id}));
                }
                eprintln!("[relay] host refused websocket upgrade id={id}");
            }
        }
        other => eprintln!("[relay] unknown host frame type={other}"),
    }
    None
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
    let Some(handle) = state.relay.resolve(&host_id) else {
        eprintln!("[relay] http request for offline host hostId={host_id}");
        return relay_error(StatusCode::NOT_FOUND, "host_offline");
    };

    let path = forward_path(&uri, &host_id);
    let id = handle.next_id.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    lock_unpoisoned(&handle.pending).insert(id, Pending::Http(tx));

    let frame = json!({
        "type": "req",
        "id": id,
        "method": method.as_str(),
        "path": path,
        "headers": forwarded_headers(&headers),
        "body": encode_body(&body),
    });
    if handle.tx.send(frame).is_err() {
        lock_unpoisoned(&handle.pending).remove(&id);
        state.relay.unregister(&host_id, handle.generation);
        eprintln!("[relay] host vanished before request hostId={host_id}");
        return relay_error(StatusCode::NOT_FOUND, "host_offline");
    }

    match tokio::time::timeout(RELAY_TIMEOUT, rx).await {
        Ok(Ok(response)) => http_response(response, &host_id, forwarded_proto_is_https(&headers)),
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
    let headers = forwarded_headers(&headers);
    let relay = state.relay.clone();
    ws.on_upgrade(move |socket| public_ws(socket, relay, host_id, path, headers))
}

/// Pump frames between the browser socket and the host tunnel.
async fn public_ws(
    mut socket: WebSocket,
    relay: Arc<RelayHub>,
    host_id: String,
    path: String,
    headers: Value,
) {
    let Some(handle) = relay.resolve(&host_id) else {
        // The protocol allows the upgrade first: close immediately so the
        // remote UI shows a disconnected state.
        eprintln!("[relay] websocket for offline host hostId={host_id}");
        let _ = socket.send(Message::Close(None)).await;
        return;
    };

    let id = handle.next_id.fetch_add(1, Ordering::Relaxed);
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    lock_unpoisoned(&handle.pending).insert(id, Pending::Ws(tx));

    let open = json!({
        "type": "ws_open",
        "id": id,
        "path": path,
        "headers": headers,
    });
    if handle.tx.send(open).is_err() {
        lock_unpoisoned(&handle.pending).remove(&id);
        eprintln!("[relay] host vanished before websocket open hostId={host_id}");
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    let (mut sender, mut receiver) = socket.split();
    let mut host_closed = false;
    loop {
        tokio::select! {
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
                        if handle
                            .tx
                            .send(json!({"type": "ws_frame", "id": id, "text": text}))
                            .is_err()
                        {
                            host_closed = true;
                            break;
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {}
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(error)) => {
                        eprintln!("[relay] browser websocket error id={id}: {error}");
                        break;
                    }
                }
            }
            outbound = rx.recv() => {
                match outbound {
                    Some(frame) => {
                        match frame.get("type").and_then(Value::as_str) {
                            Some("ws_frame") => {
                                let Some(text) = frame.get("text").and_then(Value::as_str) else {
                                    eprintln!("[relay] host ws_frame without text id={id}");
                                    continue;
                                };
                                if text.len() > MAX_FRAME_BYTES {
                                    eprintln!(
                                        "[relay] oversized host websocket frame id={id} len={}",
                                        text.len()
                                    );
                                    continue;
                                }
                                if sender.send(Message::Text(text.to_string())).await.is_err() {
                                    eprintln!("[relay] browser socket closed while writing id={id}");
                                    break;
                                }
                            }
                            Some("ws_close") => {
                                host_closed = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                    None => {
                        // Host connection went away; close the browser side.
                        host_closed = true;
                        break;
                    }
                }
            }
        }
    }

    lock_unpoisoned(&handle.pending).remove(&id);
    if !host_closed {
        let _ = handle.tx.send(json!({"type": "ws_close", "id": id}));
    }
    let _ = sender.send(Message::Close(None)).await;
    eprintln!("[relay] public websocket closed id={id} hostId={host_id}");
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `hostId` must match `[A-Za-z0-9_-]{1,64}`.
fn is_valid_host_id(host_id: &str) -> bool {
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
fn forwarded_headers(headers: &HeaderMap) -> Value {
    let mut map = Map::new();
    for (name, value) in headers.iter() {
        let key = name.as_str();
        if key.eq_ignore_ascii_case("host")
            || HOP_BY_HOP_HEADERS
                .iter()
                .any(|hop| key.eq_ignore_ascii_case(hop))
            || is_handshake_header(key)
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
fn forwarded_proto_is_https(headers: &HeaderMap) -> bool {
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
        let (old_tx, mut old_rx) = mpsc::unbounded_channel::<Value>();
        hub.register(
            "my-pc",
            "user-a",
            "member",
            old_tx,
            Arc::new(Mutex::new(HashMap::new())),
            Arc::new(AtomicU64::new(1)),
        )
        .expect("old registration");

        let (new_tx, mut new_rx) = mpsc::unbounded_channel::<Value>();
        hub.register(
            "my-pc",
            "user-a",
            "member",
            new_tx.clone(),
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
        assert!(handle.tx.same_channel(&new_tx));
        assert_eq!(lock_unpoisoned(&hub.hosts).len(), 1);

        handle
            .tx
            .send(json!({"type": "ping"}))
            .expect("new host channel is open");
        assert_eq!(new_rx.try_recv().expect("frame")["type"], "ping");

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
        let _ = handle_host_frame(&pending, &frame);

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
        let _ = handle_host_frame(&pending, &json!({"type": "resp", "id": 999, "status": 200}));
        let _ = handle_host_frame(&pending, &json!({"type": "ws_close", "id": 999}));
    }

    #[test]
    fn host_ping_gets_pong_reply() {
        let pending = Mutex::new(HashMap::new());
        let reply = handle_host_frame(&pending, &json!({"type": "ping"}));
        assert_eq!(reply.expect("ping must be answered")["type"], "pong");

        // A pong from the host is liveness-only and produces no reply.
        assert!(handle_host_frame(&pending, &json!({"type": "pong"})).is_none());
    }

    #[test]
    fn pending_websocket_frames_are_routed() {
        let pending = Mutex::new(HashMap::new());
        let (tx, mut rx) = mpsc::unbounded_channel();
        pending.lock().expect("lock").insert(3, Pending::Ws(tx));

        let _ = handle_host_frame(
            &pending,
            &json!({"type": "ws_frame", "id": 3, "text": "hello"}),
        );
        assert_eq!(rx.try_recv().expect("frame")["text"], "hello");

        let _ = handle_host_frame(&pending, &json!({"type": "ws_close", "id": 3}));
        assert!(pending.lock().expect("lock").get(&3).is_none());
        assert_eq!(rx.try_recv().expect("close frame")["type"], "ws_close");
        assert!(rx.try_recv().is_err());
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
        hub.register("my-pc", "user-a", "member", tx, pending.clone(), next_id.clone())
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
                pending.clone(),
                next_id.clone()
            )
            .is_ok());

        // the same user may reconnect with its own hostId.
        let (tx4, _rx4) = mpsc::unbounded_channel();
        assert!(hub
            .register("my-pc", "user-c", "operator", tx4, pending, next_id)
            .is_ok());
    }
}
