//! Team-relayed K30 H.264 video / touch WebSocket bridge.
//!
//! The local Team Server tunnel connects here through `relay.rs` (loopback) or
//! an existing remote-console session connects directly. Each request:
//! - checks the host's explicit `shareViaRelay` opt-in;
//! - resolves the live K30 `tcp_port` / `tcp_control_port` via `get_db`;
//! - enforces the real team role (`viewer` may watch video but never touch);
//! - enforces a per-instance exclusive touch lease (TTL 90s, renew every 30s,
//!   automatic release when the stream ends; owner/admin may force takeover).
//!
//! Video/touch frames are forwarded verbatim as WebSocket messages; Team
//! Server's `ws_bin_v2` ordered stream preserves their order end-to-end.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message as ClientMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::{Sink, SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as UpstreamMessage;

use crate::k30::client::K30Client;
use crate::k30::commands::resolve_host_in;
use crate::k30::models::{K30Error, K30ErrorCode};
use crate::k30::stream_bridge::resolve_stream_endpoints;

use super::auth::{resolve_team_identity, verify_ws_origin, TeamIdentity};
use super::{check_auth, ServerState};

const LEASE_TTL_SECS: u64 = 90;
const LEASE_RENEW_SECS: u64 = 30;
const LEASE_WATCH_SECS: u64 = 2;
const MAX_EDGE_DB_ID_LEN: usize = 64;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

type UpstreamSocket = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

#[derive(Debug)]
enum UpstreamConnectError {
    Timeout,
    Failed(String),
}

impl std::fmt::Display for UpstreamConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => write!(f, "连接云机流通道超时"),
            Self::Failed(message) => write!(f, "{message}"),
        }
    }
}

async fn connect_k30_upstream(
    upstream_host: &str,
    upstream_port: u16,
) -> Result<UpstreamSocket, UpstreamConnectError> {
    let url = format!("ws://{upstream_host}:{upstream_port}");
    match tokio::time::timeout(
        UPSTREAM_CONNECT_TIMEOUT,
        // Disable Nagle on the loopback/LAN K30 hop so small touch frames and
        // keyframes are not delayed by coalescing.
        tokio_tungstenite::connect_async_with_config(url, None, true),
    )
    .await
    {
        Ok(Ok((stream, _response))) => Ok(stream),
        Ok(Err(error)) => Err(UpstreamConnectError::Failed(format!(
            "连接云机流通道失败: {error}"
        ))),
        Err(_) => Err(UpstreamConnectError::Timeout),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamQuery {
    host_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamChannel {
    Video,
    Touch,
}

impl StreamChannel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Touch => "touch",
        }
    }
}

fn is_valid_db_id(db_id: &str) -> bool {
    !db_id.is_empty()
        && db_id.len() <= MAX_EDGE_DB_ID_LEN
        && db_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn stream_error(status: StatusCode, code: &str, message: &str) -> Response {
    let mut response = (
        status,
        Json(json!({
            "ok": false,
            "error": { "code": code, "message": message }
        })),
    )
        .into_response();
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap_or_else(|_| "no-store".parse().unwrap()));
    response
}

fn k30_stream_error(err: K30Error) -> Response {
    let status = match err.code {
        K30ErrorCode::InvalidInput => StatusCode::BAD_REQUEST,
        K30ErrorCode::HostNotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::BAD_GATEWAY,
    };
    stream_error(
        status,
        "EDGE_STREAM_UNAVAILABLE",
        &super::k30_remote::redact_private_ipv4_text(&err.message),
    )
}

fn local_team_viewer(state: &ServerState) -> bool {
    match state.ctx.read(|persisted| {
            if !persisted.team.enabled {
                return Ok(false);
            }
            Ok(persisted.team.role.trim().eq_ignore_ascii_case("viewer"))
        }) {
        Ok(is_viewer) => is_viewer,
        Err(_) => {
            eprintln!("[k30_stream_relay] team role state unreadable; treating as viewer");
            true
        }
    }
}

/// Mount K30 video/touch stream endpoints (GET WebSocket upgrades).
pub(super) fn k30_stream_router() -> Router<Arc<ServerState>> {
    Router::new()
        .route("/remote/ws/edge/{db_id}/video", get(ws_edge_video))
        .route("/remote/ws/edge/{db_id}/touch", get(ws_edge_touch))
}

async fn ws_edge_video(
    State(state): State<Arc<ServerState>>,
    Path(db_id): Path<String>,
    Query(query): Query<StreamQuery>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    handle_stream(state, db_id, query.host_id, addr, headers, ws, StreamChannel::Video).await
}

async fn ws_edge_touch(
    State(state): State<Arc<ServerState>>,
    Path(db_id): Path<String>,
    Query(query): Query<StreamQuery>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    handle_stream(state, db_id, query.host_id, addr, headers, ws, StreamChannel::Touch).await
}

async fn handle_stream(
    state: Arc<ServerState>,
    db_id: String,
    host_id: Option<String>,
    addr: SocketAddr,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
    channel: StreamChannel,
) -> Response {
    if !is_valid_db_id(&db_id) {
        return stream_error(StatusCode::BAD_REQUEST, "INVALID_INPUT", "云手机 db_id 无效");
    }
    let identity = match resolve_team_identity(&headers) {
        Some(identity) => Some(identity),
        None => {
            if let Err(response) = check_auth(&state, &headers) {
                return response;
            }
            if let Err(reason) = verify_ws_origin(addr.ip(), &headers) {
                return stream_error(StatusCode::FORBIDDEN, "REMOTE_ORIGIN_FORBIDDEN", &reason);
            }
            None
        }
    };
    let host = match resolve_host_in(&state.ctx, host_id.as_deref()) {
        Ok(host) => host,
        Err(err) => return k30_stream_error(err),
    };
    if !host.share_via_relay {
        return stream_error(
            StatusCode::FORBIDDEN,
            "EDGE_RELAY_NOT_SHARED",
            "该 K30 宿主机尚未开启团队中继共享",
        );
    }
    if channel == StreamChannel::Touch {
        let viewer = identity
            .as_ref()
            .map(TeamIdentity::is_viewer)
            .unwrap_or_else(|| local_team_viewer(&state));
        if viewer {
            return stream_error(
                StatusCode::FORBIDDEN,
                "REMOTE_ROLE_FORBIDDEN",
                "当前角色仅可观看画面，禁止建立云手机触控写通道",
            );
        }
    }

    let client = match K30Client::new(&host.base_url) {
        Ok(client) => client,
        Err(err) => return k30_stream_error(err),
    };
    let db_value = match client
        .get_instances_db(Some(vec![db_id.clone()]))
        .await
    {
        Ok(value) => value,
        Err(err) => return k30_stream_error(err),
    };
    let endpoints = match resolve_stream_endpoints(&host.base_url, &db_id, &db_value) {
        Ok(endpoints) => endpoints,
        Err(err) => return k30_stream_error(err),
    };
    let upstream_port = match channel {
        StreamChannel::Video => endpoints.video_port,
        StreamChannel::Touch => endpoints.touch_port,
    };
    let Some(upstream_port) = upstream_port else {
        return stream_error(
            StatusCode::BAD_GATEWAY,
            "EDGE_STREAM_UNAVAILABLE",
            match channel {
                StreamChannel::Video => "云机未返回视频流端口 tcp_port，请确认实例正在运行",
                StreamChannel::Touch => "云机未返回触控端口 tcp_control_port，请确认实例正在运行",
            },
        );
    };

    // Pre-check conflicts before opening an upstream K30 touch socket. The
    // actual lease is acquired after the upstream touch channel is connected,
    // so a visible lock holder implies the touch path is ready.
    let touch_lease_identity = if channel == StreamChannel::Touch {
        let (holder_id, holder_username) = match &identity {
            Some(identity) => (identity.user_id.clone(), identity.username.clone()),
            None => ("remote-auth".to_string(), "remote".to_string()),
        };
        let now = Instant::now();
        if let Some(conflict) = state
            .k30_leases
            .check_conflict(&host.id, &db_id, &holder_id, now)
        {
            if !identity.as_ref().is_some_and(TeamIdentity::is_admin) {
                return stream_error_with_holder(&conflict.holder_username);
            }
            eprintln!(
                "[k30_stream_relay] admin force takeover host={} db={} new={} previous={}",
                host.id, db_id, holder_username, conflict.holder_username
            );
        }
        Some((holder_id, holder_username))
    } else {
        None
    };

    // A viewer has no touch channel (it is rejected with 403), but K30 only
    // starts emitting H.264 after its touch control channel is live. Open a
    // passive upstream touch socket for the video lifetime; viewer input never
    // reaches it, so this preserves read-only semantics.
    let passive_touch = if channel == StreamChannel::Video
        && identity.as_ref().is_some_and(TeamIdentity::is_viewer)
        && !state
            .k30_leases
            .has_active_lease(&host.id, &db_id, Instant::now())
    {
        match endpoints.touch_port {
            Some(touch_port) => match connect_k30_upstream(&endpoints.upstream_host, touch_port).await {
                Ok(stream) => Some(stream),
                Err(error) => {
                    eprintln!("[k30_stream_relay] viewer passive touch connect failed: {error}");
                    None
                }
            },
            None => None,
        }
    } else {
        None
    };
    let upstream = match connect_k30_upstream(&endpoints.upstream_host, upstream_port).await {
        Ok(stream) => stream,
        Err(UpstreamConnectError::Timeout) => {
            return stream_error(
                StatusCode::BAD_GATEWAY,
                "EDGE_STREAM_UPSTREAM_TIMEOUT",
                "连接云机流通道超时",
            );
        }
        Err(UpstreamConnectError::Failed(message)) => {
            return stream_error(
                StatusCode::BAD_GATEWAY,
                "EDGE_STREAM_UPSTREAM_FAILED",
                &message,
            );
        }
    };

    let lease_holder = if let Some((holder_id, holder_username)) = touch_lease_identity {
        let now = Instant::now();
        let acquired = if identity.as_ref().is_some_and(TeamIdentity::is_admin) {
            state
                .k30_leases
                .force_acquire_team(
                    &host.id,
                    &db_id,
                    &holder_id,
                    &holder_username,
                    LEASE_TTL_SECS,
                    now,
                )
                .map(|_| ())
                .map_err(|_| String::new())
        } else {
            state
                .k30_leases
                .acquire_team(
                    &host.id,
                    &db_id,
                    &holder_id,
                    &holder_username,
                    LEASE_TTL_SECS,
                    now,
                )
                .map(|_| ())
                .map_err(|conflict| conflict.holder_username)
        };
        match acquired {
            Ok(()) => Some((holder_id, holder_username)),
            Err(holder) => {
                drop(upstream);
                if holder.is_empty() {
                    return stream_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "EDGE_LOCK_UNAVAILABLE",
                        "K30 租约锁不可用",
                    );
                }
                return stream_error_with_holder(&holder);
            }
        }
    } else {
        None
    };

    let state_for_pump = state.clone();
    let host_id_for_pump = host.id.clone();
    let identity_label = identity
        .as_ref()
        .map(|identity| identity.username.clone())
        .unwrap_or_else(|| "remote".to_string());
    eprintln!(
        "[k30_stream_relay] connected host={} db={} channel={} user={}",
        host.id,
        db_id,
        channel.as_str(),
        identity_label
    );
    ws.on_upgrade(move |client_socket| {
        pump_stream(
            client_socket,
            upstream,
            state_for_pump,
            host_id_for_pump,
            db_id,
            channel,
            lease_holder,
            passive_touch,
        )
    })
}

fn stream_error_with_holder(holder_username: &str) -> Response {
    let mut response = (
        StatusCode::CONFLICT,
        Json(json!({
            "ok": false,
            "error": {
                "code": "EDGE_LOCK_CONFLICT",
                "message": format!("该 K30 实例当前由「{holder_username}」占用"),
                "holder": holder_username
            }
        })),
    )
        .into_response();
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap_or_else(|_| "no-store".parse().unwrap()));
    response
}

fn release_lease_if_held(
    state: &ServerState,
    host_id: &str,
    db_id: &str,
    lease: Option<&(String, String)>,
) {
    let Some((holder_id, _)) = lease else {
        return;
    };
    match state
        .k30_leases
        .release_team(host_id, db_id, holder_id, Instant::now())
    {
        Ok(()) => {}
        Err(conflict) => {
            eprintln!(
                "[k30_stream_relay] lease already released/overridden host={host_id} db={db_id} current={}",
                conflict.holder_username
            );
        }
    }
}

async fn pump_stream(
    client_socket: WebSocket,
    upstream: UpstreamSocket,
    state: Arc<ServerState>,
    host_id: String,
    db_id: String,
    channel: StreamChannel,
    lease: Option<(String, String)>,
    passive_touch: Option<UpstreamSocket>,
) {
    let (mut client_sink, mut client_stream) = client_socket.split();
    let (mut upstream_sink, mut upstream_stream) = upstream.split();
    let passive_task = passive_touch.map(|mut socket| {
        tokio::spawn(async move {
            while let Some(message) = socket.next().await {
                match message {
                    Ok(UpstreamMessage::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
    });
    let mut renew_tick = tokio::time::interval(Duration::from_secs(LEASE_RENEW_SECS));
    renew_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut watch_tick = tokio::time::interval(Duration::from_secs(LEASE_WATCH_SECS));
    watch_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            client_message = client_stream.next() => {
                match client_message {
                    Some(Ok(message)) => {
                        if !forward_client_to_upstream(message, &mut upstream_sink).await {
                            break;
                        }
                    }
                    Some(Err(_)) | None => break,
                }
            }
            upstream_message = upstream_stream.next() => {
                match upstream_message {
                    Some(Ok(message)) => {
                        if !forward_upstream_to_client(message, &mut client_sink).await {
                            break;
                        }
                    }
                    Some(Err(_)) | None => break,
                }
            }
            _ = renew_tick.tick(), if lease.is_some() => {
                if let Some((holder_id, holder_username)) = lease.as_ref() {
                    if state
                        .k30_leases
                        .acquire_team(
                            &host_id,
                            &db_id,
                            holder_id,
                            holder_username,
                            LEASE_TTL_SECS,
                            Instant::now(),
                        )
                        .is_err()
                    {
                        eprintln!(
                            "[k30_stream_relay] lease renewal lost host={host_id} db={db_id}; closing touch stream"
                        );
                        break;
                    }
                }
            }
            _ = watch_tick.tick(), if lease.is_some() => {
                if let Some((holder_id, _)) = lease.as_ref() {
                    if !state
                        .k30_leases
                        .is_owner(&host_id, &db_id, holder_id, Instant::now())
                    {
                        eprintln!(
                            "[k30_stream_relay] touch lease no longer owned host={host_id} db={db_id}; closing old stream"
                        );
                        break;
                    }
                }
            }
        }
    }
    let _ = client_sink.send(ClientMessage::Close(None)).await;
    let _ = upstream_sink.send(UpstreamMessage::Close(None)).await;
    if let Some(task) = passive_task {
        task.abort();
    }
    release_lease_if_held(&state, &host_id, &db_id, lease.as_ref());
    eprintln!(
        "[k30_stream_relay] disconnected host={} db={} channel={}",
        host_id,
        db_id,
        channel.as_str()
    );
}

async fn forward_client_to_upstream<S>(
    message: ClientMessage,
    sink: &mut S,
) -> bool
where
    S: Sink<UpstreamMessage> + Unpin,
{
    match message {
        ClientMessage::Text(text) => sink
            .send(UpstreamMessage::Text(text.to_string()))
            .await
            .is_ok(),
        ClientMessage::Binary(bytes) => sink
            .send(UpstreamMessage::Binary(bytes.to_vec()))
            .await
            .is_ok(),
        ClientMessage::Ping(payload) => sink
            .send(UpstreamMessage::Ping(payload.to_vec()))
            .await
            .is_ok(),
        ClientMessage::Pong(payload) => sink
            .send(UpstreamMessage::Pong(payload.to_vec()))
            .await
            .is_ok(),
        ClientMessage::Close(_) => {
            let _ = sink.send(UpstreamMessage::Close(None)).await;
            false
        }
    }
}

async fn forward_upstream_to_client<S>(
    message: UpstreamMessage,
    sink: &mut S,
) -> bool
where
    S: Sink<ClientMessage> + Unpin,
{
    match message {
        UpstreamMessage::Text(text) => sink
            .send(ClientMessage::Text(text.into()))
            .await
            .is_ok(),
        UpstreamMessage::Binary(bytes) => sink
            .send(ClientMessage::Binary(bytes.into()))
            .await
            .is_ok(),
        UpstreamMessage::Ping(payload) => sink
            .send(ClientMessage::Ping(payload.into()))
            .await
            .is_ok(),
        UpstreamMessage::Pong(payload) => sink
            .send(ClientMessage::Pong(payload.into()))
            .await
            .is_ok(),
        UpstreamMessage::Close(_) => {
            let _ = sink.send(ClientMessage::Close(None)).await;
            false
        }
        UpstreamMessage::Frame(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::k30_remote::K30LeaseStore;
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;

    #[test]
    fn db_id_validation_rejects_traversal_and_long_values() {
        assert!(is_valid_db_id("EDGEDEMO0001"));
        assert!(is_valid_db_id("edge-01_test"));
        assert!(!is_valid_db_id(""));
        assert!(!is_valid_db_id("../etc"));
        assert!(!is_valid_db_id("a/b"));
        assert!(!is_valid_db_id(&"a".repeat(65)));
    }

    #[test]
    fn stream_error_is_structured_json() {
        let response = stream_error_with_holder("alice");
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let _ = response;
    }

    #[test]
    fn lease_store_member_a_blocks_member_b_until_release_or_admin_takeover() {
        let store = K30LeaseStore::new();
        let now = Instant::now();
        assert_eq!(
            store.acquire_team("h1", "EDGE1", "user-a", "alice", 90, now),
            Ok(90)
        );
        let conflict = store
            .acquire_team("h1", "EDGE1", "user-b", "bob", 90, now)
            .expect_err("member B touch must be rejected");
        assert_eq!(conflict.holder_username, "alice");
        assert!(store
            .check_allowed_team("h1", "EDGE1", Some("user-b"), now)
            .is_err());
        assert!(store
            .check_allowed_team("h1", "EDGE1", Some("user-a"), now)
            .is_ok());
        assert_eq!(store.snapshot(now).get("h1::EDGE1").map(String::as_str), Some("alice"));

        store
            .release_team("h1", "EDGE1", "user-a", now)
            .expect("disconnect releases lease");
        assert!(store.snapshot(now).is_empty());
        assert!(store
            .acquire_team("h1", "EDGE1", "user-b", "bob", 90, now)
            .is_ok());

        store
            .force_acquire_team("h1", "EDGE1", "user-admin", "admin", 90, now)
            .expect("admin force takeover");
        assert!(store.is_owner("h1", "EDGE1", "user-admin", now));
        assert!(!store.is_owner("h1", "EDGE1", "user-b", now));
    }

    #[tokio::test]
    async fn mock_k30_websocket_connects_and_echoes_binary_frames() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock K30 ws");
        let port = listener.local_addr().expect("mock addr").port();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept mock K30");
            let ws = tokio_tungstenite::accept_async(tcp)
                .await
                .expect("mock K30 ws handshake");
            let (mut sink, mut incoming) = ws.split();
            while let Some(message) = incoming.next().await {
                match message {
                    Ok(UpstreamMessage::Binary(bytes)) => {
                        if sink.send(UpstreamMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Ok(UpstreamMessage::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });
        let mut upstream = connect_k30_upstream("127.0.0.1", port)
            .await
            .expect("connect mock K30 stream");
        let payload = vec![0x01, 0x02, 0x03, 0x04];
        upstream
            .send(UpstreamMessage::Binary(payload.clone()))
            .await
            .expect("send to mock K30");
        let echoed = tokio::time::timeout(Duration::from_secs(5), upstream.next())
            .await
            .expect("mock K30 echo timeout")
            .expect("mock K30 stream closed")
            .expect("mock K30 ws error");
        assert_eq!(echoed, UpstreamMessage::Binary(payload));
        let _ = upstream.close(None).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), server).await;
    }
}
