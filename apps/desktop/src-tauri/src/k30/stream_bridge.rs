//! K30 实时投屏与触控的本地 Loopback TCP/WebSocket 桥接模块。
//!
//! - 前端 `@vmosedge/web-sdk` 连接 `ws://127.0.0.1:<ephemeral_port>`，无需放宽 Tauri CSP 到任意局域网地址。
//! - 每次建链前实时读取 K30 `get_db`，自动适配 `bridge`（`host:tcp_port / tcp_control_port`）与
//!   `macvlan`（`device_ip:9999 / 9997`）两种网络模式。
//! - 双向透传原始字节流（`tokio::io::copy_bidirectional` + `TCP_NODELAY`），保持零重封装延迟，
//!   同时支持群控从机 `touch_only` 模式（仅绑定触控端口，不占视频通道）。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use uuid::Uuid;

use super::client::K30Client;
use super::models::{K30Error, K30ErrorCode, K30HostConfig};
use super::relay_client::{
    relay_host_supports_ordered, relay_lock_holder, relay_unlock, relay_ws_url, team_session,
    RelayHostRef,
};
use crate::AppContext;

pub const MACVLAN_VIDEO_PORT: u16 = 9999;
pub const MACVLAN_TOUCH_PORT: u16 = 9997;
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_ACTIVE_SESSIONS: usize = 32;

/// 从 K30 `get_db` 解析出的上游实时流端点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct K30StreamEndpoints {
    pub device_id: String,
    pub network_mode: String,
    pub upstream_host: String,
    pub video_port: Option<u16>,
    pub touch_port: Option<u16>,
}

/// 返回给前端 `@vmosedge/web-sdk` 使用的本地桥接会话描述。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct K30StreamSessionInfo {
    pub session_id: String,
    pub host_id: String,
    pub device_id: String,
    pub ip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub touch_port: Option<u16>,
    pub network_mode: String,
    pub upstream_host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_video_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_touch_port: Option<u16>,
    pub touch_only: bool,
    /// True when the stream is carried through Team Server's ordered relay.
    #[serde(default)]
    pub relay_mode: bool,
    /// Viewer / lock-conflict sessions are video-only; touch goes to a local
    /// discard sink so `@vmosedge/web-sdk` can still render the read-only feed.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_holder: Option<String>,
}

struct ActiveBridgeSession {
    info: K30StreamSessionInfo,
    shutdown_tx: watch::Sender<bool>,
    created_at: Instant,
    rtt_probe: Option<Arc<RelayRttProbe>>,
}

#[derive(Clone, Copy)]
struct RelayRttSample {
    ms: u64,
    at: Instant,
}

/// Last measured relay WebSocket ping/pong RTT for one stream session.
#[derive(Default)]
struct RelayRttProbe {
    sample: Mutex<Option<RelayRttSample>>,
}

impl RelayRttProbe {
    fn record(&self, ms: u64) {
        match self.sample.lock() {
            Ok(mut guard) => {
                *guard = Some(RelayRttSample {
                    ms,
                    at: Instant::now(),
                });
            }
            Err(_) => {}
        }
    }

    fn clear(&self) {
        match self.sample.lock() {
            Ok(mut guard) => {
                *guard = None;
            }
            Err(_) => {}
        }
    }

    fn snapshot(&self, max_age: Duration) -> Option<u64> {
        let guard = match self.sample.lock() {
            Ok(guard) => guard,
            Err(_) => return None,
        };
        guard
            .filter(|sample| sample.at.elapsed() <= max_age)
            .map(|sample| sample.ms)
    }
}

#[derive(Default)]
pub struct K30StreamBridgeManager {
    sessions: Mutex<HashMap<String, ActiveBridgeSession>>,
}

static GLOBAL_STREAM_BRIDGE: OnceLock<K30StreamBridgeManager> = OnceLock::new();

pub fn global_stream_bridge() -> &'static K30StreamBridgeManager {
    GLOBAL_STREAM_BRIDGE.get_or_init(K30StreamBridgeManager::default)
}

fn pick_str(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(s) = val.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn pick_u16(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u16> {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(n) = val.as_u64() {
                if n > 0 && n <= u16::MAX as u64 {
                    return Some(n as u16);
                }
            } else if let Some(s) = val.as_str() {
                if let Ok(parsed) = s.trim().parse::<u16>() {
                    if parsed > 0 {
                        return Some(parsed);
                    }
                }
            }
        }
    }
    None
}

fn pick_bool(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> bool {
    for key in keys {
        if let Some(val) = obj.get(*key) {
            if let Some(b) = val.as_bool() {
                return b;
            }
            if let Some(n) = val.as_i64() {
                return n != 0;
            }
            if let Some(s) = val.as_str() {
                let lower = s.trim().to_ascii_lowercase();
                if matches!(lower.as_str(), "true" | "1" | "yes") {
                    return true;
                }
            }
        }
    }
    false
}

fn extract_host_from_base_url(base_url: &str) -> Result<String, K30Error> {
    let parsed = reqwest::Url::parse(base_url)
        .map_err(|err| K30Error::invalid_input(format!("无效的 K30 宿主机地址: {err}")))?;
    let host = parsed
        .host_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| K30Error::invalid_input("K30 宿主机地址缺少主机名或 IP"))?;
    Ok(host.to_string())
}

/// 从 K30 `get_db` 响应中提取指定云机的实时视频/触控端口与目标主机。
pub fn resolve_stream_endpoints(
    base_url: &str,
    db_id: &str,
    get_db_value: &Value,
) -> Result<K30StreamEndpoints, K30Error> {
    let target_id = db_id.trim();
    if target_id.is_empty() {
        return Err(K30Error::invalid_input("db_id 不能为空"));
    }

    let list = get_db_value
        .get("data")
        .and_then(|d| {
            d.get("list")
                .and_then(Value::as_array)
                .or_else(|| d.as_array())
        })
        .or_else(|| get_db_value.get("list").and_then(Value::as_array))
        .or_else(|| get_db_value.as_array())
        .ok_or_else(|| K30Error::invalid_response("K30 get_db 响应缺少实例列表"))?;

    let matched = list
        .iter()
        .filter_map(Value::as_object)
        .find(|obj| {
            pick_str(obj, &["db_id", "dbId", "name", "id"])
                .map(|id| id.eq_ignore_ascii_case(target_id))
                .unwrap_or(false)
        })
        .or_else(|| {
            if list.len() == 1 {
                list[0].as_object()
            } else {
                None
            }
        })
        .ok_or_else(|| K30Error::invalid_response(format!("未在 K30 实例列表中找到 {target_id}")))?;

    let mode_raw = pick_str(matched, &["network_mode", "networkMode"]).unwrap_or_default();
    let is_macvlan =
        mode_raw.eq_ignore_ascii_case("macvlan") || pick_bool(matched, &["is_macvlan", "isMacvlan"]);
    let host_from_url = extract_host_from_base_url(base_url)?;

    if is_macvlan {
        let device_ip = pick_str(matched, &["macvlan_ip", "macvlanIp", "ip"])
            .ok_or_else(|| K30Error::invalid_response("Macvlan 云机缺少有效 IP 地址"))?;
        Ok(K30StreamEndpoints {
            device_id: target_id.to_string(),
            network_mode: "macvlan".to_string(),
            upstream_host: device_ip,
            video_port: Some(MACVLAN_VIDEO_PORT),
            touch_port: Some(MACVLAN_TOUCH_PORT),
        })
    } else {
        let upstream_host =
            pick_str(matched, &["host_ip", "hostIp"]).unwrap_or(host_from_url);
        let video_port = pick_u16(matched, &["tcp_port", "tcpPort"]);
        let touch_port = pick_u16(matched, &["tcp_control_port", "tcpControlPort"]);
        Ok(K30StreamEndpoints {
            device_id: target_id.to_string(),
            network_mode: "bridge".to_string(),
            upstream_host,
            video_port,
            touch_port,
        })
    }
}

async fn spawn_tcp_forwarder(
    upstream_host: String,
    upstream_port: u16,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<u16, K30Error> {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| K30Error::network(format!("绑定本地投屏桥接端口失败: {err}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|err| K30Error::network(format!("读取本地投屏桥接端口失败: {err}")))?
        .port();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let (mut local_stream, _) = match accepted {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    let target_host = upstream_host.clone();
                    let mut conn_shutdown = shutdown_rx.clone();
                    tokio::spawn(async move {
                        let _ = local_stream.set_nodelay(true);
                        let connect_fut = TcpStream::connect((target_host.as_str(), upstream_port));
                        let mut upstream_stream = match tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, connect_fut).await {
                            Ok(Ok(stream)) => stream,
                            Ok(Err(_)) | Err(_) => return,
                        };
                        let _ = upstream_stream.set_nodelay(true);
                        tokio::select! {
                            _ = copy_bidirectional(&mut local_stream, &mut upstream_stream) => {}
                            _ = conn_shutdown.changed() => {}
                        }
                    });
                }
            }
        }
    });

    Ok(local_port)
}

async fn reject_local_ws(local: tokio_tungstenite::WebSocketStream<TcpStream>, reason: &str) {
    let (mut sink, _stream) = local.split();
    let _ = sink
        .send(WsMessage::Close(Some(
            tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Again,
                reason: reason.to_string().into(),
            },
        )))
        .await;
}

async fn bridge_local_and_upstream<L, U>(
    local: L,
    upstream: U,
    mut shutdown: watch::Receiver<bool>,
    rtt_probe: Option<Arc<RelayRttProbe>>,
) where
    L: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
    U: futures_util::Stream<Item = Result<WsMessage, tokio_tungstenite::tungstenite::Error>>
        + futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error>
        + Unpin,
{
    let (mut local_sink, mut local_stream) = local.split();
    let (mut upstream_sink, mut upstream_stream) = upstream.split();
    let mut ping_interval = tokio::time::interval(Duration::from_secs(1));
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ping_seq = 0u64;
    let mut pending_ping: Option<(Instant, Vec<u8>)> = None;
    loop {
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            message = local_stream.next() => {
                match message {
                    Some(Ok(WsMessage::Text(text))) => {
                        if upstream_sink.send(WsMessage::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if upstream_sink.send(WsMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if upstream_sink.send(WsMessage::Ping(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Pong(payload))) => {
                        if upstream_sink.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        let _ = upstream_sink.send(WsMessage::Close(None)).await;
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            message = upstream_stream.next() => {
                match message {
                    Some(Ok(WsMessage::Text(text))) => {
                        if local_sink.send(WsMessage::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Binary(bytes))) => {
                        if local_sink.send(WsMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if local_sink.send(WsMessage::Ping(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Pong(payload))) => {
                        if payload.starts_with(b"xiya-rtt:") {
                            let matched = pending_ping
                                .as_ref()
                                .is_some_and(|(_, expected)| expected == &payload);
                            if matched {
                                if let Some((sent, _)) = pending_ping.take() {
                                    if let Some(probe) = rtt_probe.as_ref() {
                                        probe.record(sent.elapsed().as_millis() as u64);
                                    }
                                }
                            }
                            continue;
                        }
                        if local_sink.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        let _ = local_sink.send(WsMessage::Close(None)).await;
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            _ = ping_interval.tick(), if rtt_probe.is_some() => {
                if let Some((sent, _)) = pending_ping.as_ref() {
                    if sent.elapsed() < Duration::from_secs(2) {
                        continue;
                    }
                    if let Some(probe) = rtt_probe.as_ref() {
                        probe.clear();
                    }
                }
                let mut payload = b"xiya-rtt:".to_vec();
                ping_seq = ping_seq.wrapping_add(1);
                payload.extend_from_slice(&ping_seq.to_be_bytes());
                let sent_at = Instant::now();
                if upstream_sink.send(WsMessage::Ping(payload.clone())).await.is_err() {
                    break;
                }
                pending_ping = Some((sent_at, payload));
            }
        }
    }
    if let Some(probe) = rtt_probe.as_ref() {
        probe.clear();
    }
    let _ = local_sink.send(WsMessage::Close(None)).await;
    let _ = upstream_sink.send(WsMessage::Close(None)).await;
}

/// Local loopback listener that accepts `@vmosedge/web-sdk` WebSockets and
/// bridges each one to a Team Server ordered stream with `Authorization:
/// Bearer <team token>` (never in the URL).
async fn spawn_relay_ws_forwarder(
    upstream_url: String,
    team_token: String,
    mut shutdown_rx: watch::Receiver<bool>,
    release: Option<(AppContext, RelayHostRef, String, String)>,
    rtt_probe: Option<Arc<RelayRttProbe>>,
) -> Result<u16, K30Error> {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| K30Error::network(format!("绑定本地中继投屏端口失败: {err}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|err| K30Error::network(format!("读取本地中继投屏端口失败: {err}")))?
        .port();

    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let (tcp, _) = match accepted {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    let url = upstream_url.clone();
                    let token = team_token.clone();
                    let conn_shutdown = shutdown_rx.clone();
                    let release_for_conn = release.clone();
                    let rtt_for_conn = rtt_probe.clone();
                    tokio::spawn(async move {
                        let _ = tcp.set_nodelay(true);
                        let touch_mode = release_for_conn.is_some();
                        let mut tcp = Some(tcp);
                        let mut early_local = None;
                        if !touch_mode {
                            let stream = match tcp.take() {
                                Some(stream) => stream,
                                None => return,
                            };
                            early_local = match tokio_tungstenite::accept_async(stream).await {
                                Ok(ws) => Some(ws),
                                Err(_) => return,
                            };
                        }
                        let mut request = match url.into_client_request() {
                            Ok(request) => request,
                            Err(_) => {
                                if let Some(local_ws) = early_local {
                                    reject_local_ws(local_ws, "relay_bad_upstream_url").await;
                                }
                                return;
                            }
                        };
                        match HeaderValue::from_str(&format!("Bearer {token}")) {
                            Ok(value) => {
                                request.headers_mut().insert("authorization", value);
                            }
                            Err(_) => {
                                if let Some(local_ws) = early_local {
                                    reject_local_ws(local_ws, "relay_invalid_token").await;
                                }
                                return;
                            }
                        }
                        let upstream = match tokio::time::timeout(
                            UPSTREAM_CONNECT_TIMEOUT,
                            tokio_tungstenite::connect_async_with_config(request, None, true),
                        )
                        .await
                        {
                            Ok(Ok((stream, _response))) => stream,
                            Ok(Err(error)) => {
                                let reason = match &error {
                                    tokio_tungstenite::tungstenite::Error::Http(response) => {
                                        match response.status().as_u16() {
                                            403 => "relay_role_or_origin_forbidden",
                                            404 => "relay_host_offline",
                                            409 => "relay_lock_conflict",
                                            _ => "relay_upstream_rejected",
                                        }
                                    }
                                    _ => "relay_upstream_error",
                                };
                                eprintln!("[k30_stream_bridge] relay upstream rejected: {reason}");
                                if let Some(local_ws) = early_local {
                                    reject_local_ws(local_ws, reason).await;
                                }
                                return;
                            }
                            Err(_) => {
                                eprintln!("[k30_stream_bridge] relay upstream connect timeout");
                                if let Some(local_ws) = early_local {
                                    reject_local_ws(local_ws, "relay_upstream_timeout").await;
                                }
                                return;
                            }
                        };
                        let local_ws = if let Some(local_ws) = early_local {
                            local_ws
                        } else {
                            // Touch mode: wait until the host-side lease is
                            // visible (acquired after K30 touch is connected)
                            // before completing the local web-sdk handshake.
                            // This guarantees the touch channel is live before
                            // the SDK opens video.
                            let Some((ctx, target, db_id, expected_holder)) =
                                release_for_conn.as_ref()
                            else {
                                return;
                            };
                            let mut ready = false;
                            for _ in 0..60 {
                                match relay_lock_holder(ctx, target, db_id).await {
                                    Ok(Some(holder)) if holder == *expected_holder => {
                                        ready = true;
                                        break;
                                    }
                                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                                }
                            }
                            if !ready {
                                eprintln!(
                                    "[k30_stream_bridge] relay touch lock not acquired within 6s"
                                );
                                return;
                            }
                            let Some(stream) = tcp.take() else {
                                return;
                            };
                            match tokio_tungstenite::accept_async(stream).await {
                                Ok(ws) => ws,
                                Err(_) => return,
                            }
                        };
                        bridge_local_and_upstream(local_ws, upstream, conn_shutdown, rtt_for_conn)
                            .await;
                    });
                }
            }
        }
        // Session closed: actively release the host-side touch lease as well as
        // closing the upstream WebSockets.
        if let Some((ctx, target, db_id, _)) = release {
            if let Err(error) = relay_unlock(&ctx, &target, &db_id).await {
                eprintln!(
                    "[k30_stream_bridge] relay unlock after session close failed: {}",
                    error.message
                );
            }
        }
    });

    Ok(local_port)
}

/// Read-only touch sink for viewer/lock-conflict sessions. The SDK still opens
/// a touch channel during its handshake; messages are discarded locally and no
/// host touch connection is ever created.
async fn spawn_relay_ws_sink(mut shutdown_rx: watch::Receiver<bool>) -> Result<u16, K30Error> {
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|err| K30Error::network(format!("绑定只读触控端口失败: {err}")))?;
    let local_port = listener
        .local_addr()
        .map_err(|err| K30Error::network(format!("读取只读触控端口失败: {err}")))?
        .port();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let (tcp, _) = match accepted {
                        Ok(pair) => pair,
                        Err(_) => break,
                    };
                    let mut conn_shutdown = shutdown_rx.clone();
                    tokio::spawn(async move {
                        let mut ws = match tokio_tungstenite::accept_async(tcp).await {
                            Ok(ws) => ws,
                            Err(_) => return,
                        };
                        loop {
                            tokio::select! {
                                changed = conn_shutdown.changed() => {
                                    if changed.is_err() || *conn_shutdown.borrow() {
                                        break;
                                    }
                                }
                                message = ws.next() => {
                                    match message {
                                        Some(Ok(WsMessage::Close(_))) | None => break,
                                        Some(Ok(_)) => {}
                                        Some(Err(_)) => break,
                                    }
                                }
                            }
                        }
                        let _ = ws.close(None).await;
                    });
                }
            }
        }
    });
    Ok(local_port)
}

impl K30StreamBridgeManager {
    /// 打开指定上游端点的本地桥接（便于单元测试与真实连接复用）。
    pub async fn open_with_endpoints(
        &self,
        host_id: &str,
        endpoints: K30StreamEndpoints,
        touch_only: bool,
    ) -> Result<K30StreamSessionInfo, K30Error> {
        let upstream_touch = endpoints.touch_port.ok_or_else(|| {
            K30Error::invalid_response(format!(
                "云机 {} 未返回触控端口（tcp_control_port），请确认实例正在运行",
                endpoints.device_id
            ))
        })?;
        let upstream_video = if touch_only {
            None
        } else {
            Some(endpoints.video_port.ok_or_else(|| {
                K30Error::invalid_response(format!(
                    "云机 {} 未返回视频流端口（tcp_port），请确认实例正在运行",
                    endpoints.device_id
                ))
            })?)
        };

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let local_video_port = match upstream_video {
            Some(port) => Some(
                spawn_tcp_forwarder(
                    endpoints.upstream_host.clone(),
                    port,
                    shutdown_rx.clone(),
                )
                .await?,
            ),
            None => None,
        };
        let local_touch_port = match spawn_tcp_forwarder(
            endpoints.upstream_host.clone(),
            upstream_touch,
            shutdown_rx,
        )
        .await
        {
            Ok(port) => Some(port),
            Err(err) => {
                let _ = shutdown_tx.send(true);
                return Err(err);
            }
        };

        let session_id = format!("k30s-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let info = K30StreamSessionInfo {
            session_id: session_id.clone(),
            host_id: host_id.to_string(),
            device_id: endpoints.device_id,
            ip: "127.0.0.1".to_string(),
            video_port: local_video_port,
            touch_port: local_touch_port,
            network_mode: endpoints.network_mode,
            upstream_host: endpoints.upstream_host,
            upstream_video_port: upstream_video,
            upstream_touch_port: Some(upstream_touch),
            touch_only,
            relay_mode: false,
            read_only: false,
            read_only_reason: None,
            lock_holder: None,
        };

        self.insert_session(info.clone(), shutdown_tx, None)?;
        Ok(info)
    }

    fn insert_session(
        &self,
        info: K30StreamSessionInfo,
        shutdown_tx: watch::Sender<bool>,
        rtt_probe: Option<Arc<RelayRttProbe>>,
    ) -> Result<(), K30Error> {
        let mut map = self
            .sessions
            .lock()
            .map_err(|_| K30Error::storage("投屏桥接会话锁不可用"))?;
        // 超过上限时优先回收最早建立的会话，防止文件描述符泄露
        while map.len() >= MAX_ACTIVE_SESSIONS {
            let oldest_id = map
                .iter()
                .min_by_key(|(_, session)| session.created_at)
                .map(|(k, _)| k.clone());
            match oldest_id {
                Some(old_key) => {
                    if let Some(removed) = map.remove(&old_key) {
                        let _ = removed.shutdown_tx.send(true);
                    }
                }
                None => break,
            }
        }
        map.insert(
            info.session_id.clone(),
            ActiveBridgeSession {
                info,
                shutdown_tx,
                created_at: Instant::now(),
                rtt_probe,
            },
        );
        Ok(())
    }

    /// 根据宿主机配置与 `db_id` 动态查询 `get_db` 并建立本地投屏桥接。
    pub async fn open_for_host(
        &self,
        host: &K30HostConfig,
        db_id: &str,
        touch_only: bool,
    ) -> Result<K30StreamSessionInfo, K30Error> {
        let client = K30Client::new(&host.base_url)?;
        let db_val = client
            .get_instances_db(Some(vec![db_id.trim().to_string()]))
            .await?;
        let endpoints = resolve_stream_endpoints(&host.base_url, db_id, &db_val)?;
        self.open_with_endpoints(&host.id, endpoints, touch_only)
            .await
    }

    /// Open a stream session whose upstream is Team Server's ordered relay
    /// (`ws_bin_v2`). The frontend keeps connecting to `ws://127.0.0.1:<port>`
    /// exactly like direct mode; only the member-side bridge speaks to Team
    /// Server with the team Bearer token.
    pub async fn open_for_relay(
        &self,
        ctx: &AppContext,
        target: RelayHostRef,
        db_id: &str,
        touch_only: bool,
    ) -> Result<K30StreamSessionInfo, K30Error> {
        let db_id = db_id.trim();
        if db_id.is_empty()
            || db_id.len() > 64
            || !db_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(K30Error::invalid_input("云手机 db_id 无效"));
        }
        let Some(session) = team_session(ctx)? else {
            return Err(K30Error::new(
                K30ErrorCode::Network,
                "请先在团队管理中连接 Team Server 并登录",
            ));
        };
        if !relay_host_supports_ordered(ctx, &target).await? {
            return Err(K30Error::new(
                K30ErrorCode::TeamRelayUpgradeRequired,
                "宿主机尚不支持 ws_bin_v2 有序云手机中继流，请升级宿主机桌面端并确认 Team Server ≥ v0.8.0",
            ));
        }
        let lock_holder = relay_lock_holder(ctx, &target, db_id).await?;
        let is_viewer = session.role.eq_ignore_ascii_case("viewer");
        let is_admin = matches!(session.role.as_str(), "owner" | "admin");
        let held_by_other = lock_holder
            .as_deref()
            .is_some_and(|holder| !holder.eq_ignore_ascii_case(&session.username));
        let read_only_reason = if is_viewer {
            Some("viewer".to_string())
        } else if held_by_other && !is_admin {
            Some("lock_held".to_string())
        } else {
            None
        };
        let read_only = read_only_reason.is_some();
        if touch_only && read_only {
            return Err(if is_viewer {
                K30Error::new(
                    K30ErrorCode::RemoteRoleForbidden,
                    "当前角色仅可观看画面，不能加入群控写通道",
                )
            } else {
                K30Error::new(
                    K30ErrorCode::EdgeLockConflict,
                    format!(
                        "该云机正被 @{} 使用，只读模式无法加入群控，请稍后重试",
                        lock_holder.as_deref().unwrap_or("其他成员")
                    ),
                )
            });
        }

        let logical_host_id = format!("relay::{}::{}", target.relay_host_id, target.edge_host_id);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let relay_rtt_probe = if touch_only {
            None
        } else {
            Some(Arc::new(RelayRttProbe::default()))
        };
        let video_url = if touch_only {
            None
        } else {
            Some(relay_ws_url(&session, &target, db_id, "video")?)
        };
        let touch_url = if read_only {
            None
        } else {
            Some(relay_ws_url(&session, &target, db_id, "touch")?)
        };

        let local_video_port = match video_url {
            Some(url) => Some(
                spawn_relay_ws_forwarder(
                    url,
                    session.token.clone(),
                    shutdown_rx.clone(),
                    None,
                    relay_rtt_probe.clone(),
                )
                .await?,
            ),
            None => None,
        };
        let local_touch_port = if read_only {
            match spawn_relay_ws_sink(shutdown_rx).await {
                Ok(port) => Some(port),
                Err(err) => {
                    let _ = shutdown_tx.send(true);
                    return Err(err);
                }
            }
        } else {
            let url = match touch_url {
                Some(url) => url,
                None => {
                    let _ = shutdown_tx.send(true);
                    return Err(K30Error::invalid_input("缺少触控中继地址"));
                }
            };
            match spawn_relay_ws_forwarder(
                url,
                session.token.clone(),
                shutdown_rx,
                Some((
                    ctx.clone(),
                    target.clone(),
                    db_id.to_string(),
                    session.username.clone(),
                )),
                None,
            )
            .await
            {
                Ok(port) => Some(port),
                Err(err) => {
                    let _ = shutdown_tx.send(true);
                    return Err(err);
                }
            }
        };

        let session_id = format!("k30r-{}", &Uuid::new_v4().simple().to_string()[..12]);
        let info = K30StreamSessionInfo {
            session_id,
            host_id: logical_host_id,
            device_id: db_id.to_string(),
            ip: "127.0.0.1".to_string(),
            video_port: local_video_port,
            touch_port: local_touch_port,
            network_mode: "team_relay".to_string(),
            upstream_host: "team-relay".to_string(),
            upstream_video_port: None,
            upstream_touch_port: None,
            touch_only,
            relay_mode: true,
            read_only,
            read_only_reason,
            lock_holder,
        };
        self.insert_session(info.clone(), shutdown_tx, relay_rtt_probe)?;
        Ok(info)
    }

    /// Latest ping/pong RTT (ms) for a relay stream session, or `None` when
    /// the session is unknown, direct, idle, or the sample is stale.
    pub fn relay_rtt_ms(&self, session_id: &str) -> Result<Option<u64>, K30Error> {
        let target = session_id.trim();
        if target.is_empty() {
            return Ok(None);
        }
        let map = self
            .sessions
            .lock()
            .map_err(|_| K30Error::storage("投屏桥接会话锁不可用"))?;
        let Some(session) = map.get(target) else {
            return Ok(None);
        };
        Ok(session
            .rtt_probe
            .as_ref()
            .and_then(|probe| probe.snapshot(Duration::from_secs(4))))
    }

    pub fn close_session(&self, session_id: &str) -> Result<bool, K30Error> {
        let target = session_id.trim();
        if target.is_empty() {
            return Ok(false);
        }
        let mut map = self
            .sessions
            .lock()
            .map_err(|_| K30Error::storage("投屏桥接会话锁不可用"))?;
        if let Some(removed) = map.remove(target) {
            let _ = removed.shutdown_tx.send(true);
            return Ok(true);
        }
        Ok(false)
    }

    pub fn list_sessions(&self) -> Result<Vec<K30StreamSessionInfo>, K30Error> {
        let map = self
            .sessions
            .lock()
            .map_err(|_| K30Error::storage("投屏桥接会话锁不可用"))?;
        Ok(map.values().map(|s| s.info.clone()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn resolves_bridge_ports_falling_back_to_base_url_host() {
        let payload = json!({
            "code": 200,
            "data": {
                "list": [{
                    "db_id": "EDGE_TEST_01",
                    "network_mode": "bridge",
                    "is_macvlan": false,
                    "ip": "172.17.0.3",
                    "tcp_port": 25001,
                    "tcp_control_port": 29001
                }]
            }
        });
        let ep = resolve_stream_endpoints("http://192.168.1.106:18182", "EDGE_TEST_01", &payload)
            .expect("resolve bridge endpoints");
        assert_eq!(ep.network_mode, "bridge");
        assert_eq!(ep.upstream_host, "192.168.1.106");
        assert_eq!(ep.video_port, Some(25001));
        assert_eq!(ep.touch_port, Some(29001));
    }

    #[test]
    fn resolves_macvlan_fixed_ports_and_device_ip() {
        let payload = json!({
            "code": 200,
            "data": {
                "list": [{
                    "db_id": "EDGEMACVLAN01",
                    "network_mode": "macvlan",
                    "is_macvlan": true,
                    "macvlan_ip": "192.168.1.210",
                    "tcp_port": 0,
                    "tcp_control_port": 0
                }]
            }
        });
        let ep = resolve_stream_endpoints("http://192.168.1.106:18182", "EDGEMACVLAN01", &payload)
            .expect("resolve macvlan endpoints");
        assert_eq!(ep.network_mode, "macvlan");
        assert_eq!(ep.upstream_host, "192.168.1.210");
        assert_eq!(ep.video_port, Some(9999));
        assert_eq!(ep.touch_port, Some(9997));
    }

    #[test]
    fn rejects_missing_instance() {
        let payload = json!({ "code": 200, "data": { "list": [] } });
        let err = resolve_stream_endpoints("http://192.168.1.106:18182", "MISSING", &payload)
            .expect_err("must fail on missing instance");
        assert_eq!(err.code, crate::k30::models::K30ErrorCode::InvalidResponse);
    }

    #[tokio::test]
    async fn local_bridge_forwards_bytes_and_closes_cleanly() {
        // 启动一对本地回显服务模拟 K30 video/touch 端口
        async fn spawn_echo() -> u16 {
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
            let port = listener.local_addr().expect("addr").port();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 64];
                    if let Ok(n) = sock.read(&mut buf).await {
                        let _ = sock.write_all(&buf[..n]).await;
                    }
                }
            });
            port
        }

        let echo_video = spawn_echo().await;
        let echo_touch = spawn_echo().await;
        let mgr = K30StreamBridgeManager::default();
        let session = mgr
            .open_with_endpoints(
                "k30-test",
                K30StreamEndpoints {
                    device_id: "EDGE1".to_string(),
                    network_mode: "bridge".to_string(),
                    upstream_host: "127.0.0.1".to_string(),
                    video_port: Some(echo_video),
                    touch_port: Some(echo_touch),
                },
                false,
            )
            .await
            .expect("open bridge session");

        assert_eq!(session.ip, "127.0.0.1");
        let vport = session.video_port.expect("video port");
        let tport = session.touch_port.expect("touch port");

        let mut client = TcpStream::connect(("127.0.0.1", vport))
            .await
            .expect("connect video bridge");
        client.write_all(b"h264-frame").await.expect("write");
        let mut resp = [0u8; 10];
        client.read_exact(&mut resp).await.expect("read");
        assert_eq!(&resp, b"h264-frame");

        let mut touch_client = TcpStream::connect(("127.0.0.1", tport))
            .await
            .expect("connect touch bridge");
        touch_client.write_all(b"tap-1").await.expect("write");
        let mut tresp = [0u8; 5];
        touch_client.read_exact(&mut tresp).await.expect("read");
        assert_eq!(&tresp, b"tap-1");

        assert!(mgr.close_session(&session.session_id).expect("close"));
        assert!(!mgr.close_session(&session.session_id).expect("close again"));
    }

    #[tokio::test]
    async fn touch_only_mode_skips_video_port() {
        let mgr = K30StreamBridgeManager::default();
        let session = mgr
            .open_with_endpoints(
                "k30-test",
                K30StreamEndpoints {
                    device_id: "EDGE2".to_string(),
                    network_mode: "bridge".to_string(),
                    upstream_host: "127.0.0.1".to_string(),
                    video_port: None,
                    touch_port: Some(29002),
                },
                true,
            )
            .await
            .expect("open touch-only session");
        assert!(session.video_port.is_none());
        assert!(session.touch_port.is_some());
        assert!(session.touch_only);
        let _ = mgr.close_session(&session.session_id);
    }

    #[tokio::test]
    async fn relay_ws_bridge_forwards_binary_frames_and_uses_auth_header() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::sync::watch;
        use tokio_tungstenite::tungstenite::Message;

        let upstream = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock team server");
        let upstream_addr = upstream.local_addr().expect("mock addr");
        let seen = Arc::new(Mutex::new(None::<(String, String)>));
        let seen_for_server = seen.clone();
        let server_task = tokio::spawn(async move {
            let (tcp, _) = upstream.accept().await.expect("accept mock ws");
            let seen_capture = seen_for_server.clone();
            let ws = tokio_tungstenite::accept_hdr_async(tcp, move |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response: tokio_tungstenite::tungstenite::handshake::server::Response| {
                let auth = request
                    .headers()
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                *seen_capture.lock().unwrap() = Some((request.uri().to_string(), auth));
                Ok(response)
            })
            .await
            .expect("accept_hdr_async");
            let (mut sink, mut incoming) = ws.split();
            while let Some(message) = incoming.next().await {
                match message {
                    Ok(Message::Binary(bytes)) => {
                        if sink.send(Message::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let local_port = spawn_relay_ws_forwarder(
            format!("ws://{upstream_addr}/team-relay-test"),
            "team-secret-token".to_string(),
            shutdown_rx,
            None,
            None,
        )
        .await
        .expect("start relay forwarder");
        let (mut local_ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local_port}"))
            .await
            .expect("connect local relay bridge");
        for sequence in 1..=50u8 {
            local_ws
                .send(Message::Binary(vec![sequence; 3]))
                .await
                .expect("send binary");
            let echoed = tokio::time::timeout(Duration::from_secs(5), local_ws.next())
                .await
                .expect("echo timeout")
                .expect("echo stream closed")
                .expect("echo error");
            assert_eq!(echoed, Message::Binary(vec![sequence; 3]));
        }
        let (uri, auth) = seen.lock().unwrap().clone().expect("captured upstream request");
        assert_eq!(auth, "Bearer team-secret-token");
        assert!(
            !uri.contains("team-secret-token"),
            "token must not be in URL: {uri}"
        );
        let _ = local_ws.close(None).await;
        let _ = shutdown_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
    }

    #[tokio::test]
    async fn relay_rtt_probe_measures_upstream_ping_pong() {
        use futures_util::{SinkExt, StreamExt};
        use tokio::sync::watch;
        use tokio_tungstenite::tungstenite::Message;

        let upstream = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock team server");
        let upstream_addr = upstream.local_addr().expect("mock addr");
        let server_task = tokio::spawn(async move {
            let (tcp, _) = upstream.accept().await.expect("accept mock ws");
            let ws = tokio_tungstenite::accept_async(tcp)
                .await
                .expect("accept ws");
            let (mut sink, mut incoming) = ws.split();
            while let Some(message) = incoming.next().await {
                match message {
                    Ok(Message::Ping(payload)) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Ok(Message::Close(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        });

        let probe = Arc::new(RelayRttProbe::default());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let local_port = spawn_relay_ws_forwarder(
            format!("ws://{upstream_addr}/team-relay-test"),
            "team-secret-token".to_string(),
            shutdown_rx,
            None,
            Some(probe.clone()),
        )
        .await
        .expect("start relay forwarder");
        let (mut local_ws, _) =
            tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{local_port}"))
                .await
                .expect("connect local relay bridge");
        let mut measured = None;
        for _ in 0..40 {
            if let Some(ms) = probe.snapshot(Duration::from_secs(2)) {
                measured = Some(ms);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(measured.is_some(), "relay ping/pong RTT was not measured");
        let _ = local_ws.close(None).await;
        let _ = shutdown_tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
    }

    /// 真机桥接首帧验证（不随普通单测运行）：
    /// 必需：`XIYA_K30_E2E_BASE_URL`、`XIYA_K30_E2E_DB_ID`
    /// 通过 Rust 本地 loopback 桥接连接 K30 实时视频/触控通道，并断言收到首帧二进制视频数据。
    #[tokio::test]
    #[ignore = "requires a live K30 host and XIYA_K30_E2E_BASE_URL/XIYA_K30_E2E_DB_ID"]
    async fn live_k30_stream_bridge_serves_first_video_frame() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;

        let base_url = std::env::var("XIYA_K30_E2E_BASE_URL")
            .expect("missing required environment variable XIYA_K30_E2E_BASE_URL");
        let db_id = std::env::var("XIYA_K30_E2E_DB_ID")
            .expect("missing required environment variable XIYA_K30_E2E_DB_ID");
        let host = K30HostConfig {
            id: "k30-live".to_string(),
            name: "k30-live".to_string(),
            base_url,
            note: String::new(),
            is_default: false,
            ..K30HostConfig::default()
        };
        let manager = K30StreamBridgeManager::default();
        let session = manager
            .open_for_host(&host, &db_id, false)
            .await
            .expect("open live K30 stream bridge");
        assert_eq!(session.network_mode, "bridge");
        let video_port = session.video_port.expect("bridge video port");
        let touch_port = session.touch_port.expect("bridge touch port");

        let video_url = format!("ws://127.0.0.1:{video_port}");
        let video_connect = tokio::time::timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&video_url),
        )
        .await
        .expect("video websocket connect timeout")
        .expect("video websocket handshake");
        assert_eq!(video_connect.1.status().as_u16(), 101);
        let (mut video_ws, _) = video_connect;
        let frame = tokio::time::timeout(Duration::from_secs(12), video_ws.next())
            .await
            .expect("first video frame timeout")
            .expect("video websocket closed before first frame")
            .expect("video websocket frame error");
        let (binary, frame_len) = match frame {
            Message::Binary(bytes) => (true, bytes.len()),
            Message::Text(text) => (false, text.len()),
            Message::Ping(bytes) => (false, bytes.len()),
            Message::Pong(bytes) => (false, bytes.len()),
            Message::Close(_) => (false, 0),
            Message::Frame(_) => (false, 0),
        };
        assert!(binary, "first video message should be binary");
        assert!(frame_len > 0, "first video frame must not be empty");

        let touch_url = format!("ws://127.0.0.1:{touch_port}");
        let touch_connect = tokio::time::timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&touch_url),
        )
        .await
        .expect("touch websocket connect timeout")
        .expect("touch websocket handshake");
        assert_eq!(touch_connect.1.status().as_u16(), 101);
        let (mut touch_ws, _) = touch_connect;
        let _ = touch_ws.close(None).await;
        let _ = video_ws.close(None).await;
        assert!(manager
            .close_session(&session.session_id)
            .expect("close live bridge session"));
        println!(
            "k30 stream bridge first video frame: {frame_len} bytes (binary={binary}), touch handshake=101"
        );
    }

    /// Full member-side live E2E: real Team Server + real host desktop app +
    /// real K30. Env vars:
    /// XIYA_E2E_TEAM_URL, XIYA_E2E_MEMBER_TOKEN, XIYA_E2E_VIEWER_TOKEN,
    /// XIYA_E2E_RELAY_HOST_ID, XIYA_E2E_EDGE_HOST_ID, XIYA_E2E_DB_ID.
    #[tokio::test]
    #[ignore = "requires live Team Server, shared K30 host, and member/viewer tokens"]
    async fn live_team_relay_edge_video_touch_and_lock_release() {
        use crate::k30::relay_client::{list_relay_hosts, parse_relay_host_id, relay_lock_holder};
        use std::sync::{Arc, Mutex};
        use tokio::time::{timeout, Instant};

        let team_url = std::env::var("XIYA_E2E_TEAM_URL").expect("XIYA_E2E_TEAM_URL");
        let member_token =
            std::env::var("XIYA_E2E_MEMBER_TOKEN").expect("XIYA_E2E_MEMBER_TOKEN");
        let viewer_token =
            std::env::var("XIYA_E2E_VIEWER_TOKEN").expect("XIYA_E2E_VIEWER_TOKEN");
        let relay_host_id =
            std::env::var("XIYA_E2E_RELAY_HOST_ID").expect("XIYA_E2E_RELAY_HOST_ID");
        let edge_host_id =
            std::env::var("XIYA_E2E_EDGE_HOST_ID").expect("XIYA_E2E_EDGE_HOST_ID");
        let db_id = std::env::var("XIYA_E2E_DB_ID").expect("XIYA_E2E_DB_ID");

        let make_ctx = |token: &str, username: &str, role: &str| {
            let mut state = crate::storage::default_state();
            state.team.enabled = true;
            state.team.server_url = team_url.clone();
            state.team.session_token = token.to_string();
            state.team.username = username.to_string();
            state.team.role = role.to_string();
            crate::AppContext {
                data_dir: std::env::temp_dir().join(format!(
                    "xiya-relay-e2e-{}",
                    uuid::Uuid::new_v4()
                )),
                persisted: Arc::new(Mutex::new(Ok(state))),
                sessions: Default::default(),
                profile_lifecycle: Default::default(),
                local_api: Default::default(),
                remote_console: Default::default(),
                relay: Default::default(),
                local_team_server: Default::default(),
                team: Default::default(),
            }
        };

        let member_ctx = make_ctx(&member_token, "e2e-member", "operator");
        let discovered = list_relay_hosts(&member_ctx)
            .await
            .expect("member discovery");
        assert!(!discovered.upgrade_required);
        let logical = format!("relay::{relay_host_id}::{edge_host_id}");
        let host = discovered
            .hosts
            .iter()
            .find(|host| host.id == logical)
            .expect("shared edge host not discovered");
        assert_eq!(host.supports_ordered_stream, Some(true));
        let target = parse_relay_host_id(&host.id).expect("parse relay target");

        let manager = K30StreamBridgeManager::default();
        let session = timeout(
            Duration::from_secs(20),
            manager.open_for_relay(&member_ctx, target.clone(), &db_id, false),
        )
        .await
        .expect("open relay session timeout")
        .expect("open relay session");
        assert!(session.relay_mode);
        assert!(!session.read_only);
        assert!(session.video_port.is_some());
        assert!(session.touch_port.is_some());

        // Touch: local loopback WebSocket → relay touch → host lease.
        // Open touch first, matching @vmosedge/web-sdk startup order: K30's
        // video encoder starts emitting H.264 once the touch channel is live.
        let touch_url = format!("ws://127.0.0.1:{}", session.touch_port.expect("touch port"));
        let (mut touch_ws, touch_resp) = timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&touch_url),
        )
        .await
        .expect("touch ws connect timeout")
        .expect("touch ws connect");
        assert_eq!(touch_resp.status().as_u16(), 101);
        let mut holder = None;
        for _ in 0..80 {
            holder = relay_lock_holder(&member_ctx, &target, &db_id)
                .await
                .expect("lock holder query");
            if holder.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(holder.as_deref(), Some("e2e-member"));

        // Video: local loopback WebSocket → member stream_bridge → Team Server
        // ws_bin_v2 → host k30_stream_relay → K30 tcp_port.
        let video_url = format!("ws://127.0.0.1:{}", session.video_port.expect("video port"));
        let started = Instant::now();
        let (mut video_ws, video_resp) = timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&video_url),
        )
        .await
        .expect("video ws connect timeout")
        .expect("video ws connect");
        assert_eq!(video_resp.status().as_u16(), 101);
        let mut frames = 0usize;
        let mut large_frames = 0usize;
        let mut first_frame_ms = 0u128;
        let mut first_frame_len = 0usize;
        let mut first_large_ms = 0u128;
        let mut total_bytes = 0usize;
        while frames < 10 {
            let message = timeout(Duration::from_secs(15), video_ws.next())
                .await
                .expect("video frame timeout")
                .expect("video ws closed early")
                .expect("video ws error");
            match message {
                WsMessage::Binary(bytes) => {
                    if frames == 0 {
                        first_frame_ms = started.elapsed().as_millis();
                        first_frame_len = bytes.len();
                    }
                    if bytes.len() > 1024 {
                        if large_frames == 0 {
                            first_large_ms = started.elapsed().as_millis();
                        }
                        large_frames += 1;
                    }
                    frames += 1;
                    total_bytes += bytes.len();
                }
                WsMessage::Text(_) | WsMessage::Ping(_) | WsMessage::Pong(_) => {}
                WsMessage::Close(_) => panic!("video stream closed before 10 frames"),
                WsMessage::Frame(_) => {}
            }
        }
        assert_eq!(frames, 10);
        assert!(first_frame_len > 0);
        assert!(large_frames > 0, "no H.264-sized frame received");
        assert!(total_bytes > 0);

        // Viewer touch WS must be rejected with 403 by Team Server.
        let viewer_ws_url = format!(
            "{}/api/v1/relay/edge/{relay_host_id}/ws/edge/{db_id}/touch?hostId={edge_host_id}",
            team_url.trim_end_matches('/').replacen("http://", "ws://", 1)
        );
        let mut request = viewer_ws_url
            .into_client_request()
            .expect("viewer ws request");
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {viewer_token}")).expect("viewer auth"),
        );
        let viewer_reject = tokio_tungstenite::connect_async(request)
            .await
            .expect_err("viewer touch must be rejected");
        match viewer_reject {
            tokio_tungstenite::tungstenite::Error::Http(response) => {
                assert_eq!(response.status().as_u16(), 403);
            }
            other => panic!("expected 403 handshake rejection, got {other:?}"),
        }

        let _ = touch_ws.close(None).await;
        let _ = video_ws.close(None).await;
        let _ = manager.close_session(&session.session_id);
        let mut released = false;
        for _ in 0..80 {
            let current = relay_lock_holder(&member_ctx, &target, &db_id)
                .await
                .expect("lock holder after release");
            if current.is_none() {
                released = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(released, "touch lease was not released after session close");

        // Viewer: read-only session (video works, touch is a local discard
        // sink; host touch WS remains 403 as asserted above).
        tokio::time::sleep(Duration::from_secs(1)).await;
        let viewer_ctx = make_ctx(&viewer_token, "e2e-viewer", "viewer");
        let viewer_session = timeout(
            Duration::from_secs(20),
            manager.open_for_relay(&viewer_ctx, target.clone(), &db_id, false),
        )
        .await
        .expect("open viewer relay session timeout")
        .expect("open viewer relay session");
        assert!(viewer_session.relay_mode);
        assert!(viewer_session.read_only);
        assert_eq!(viewer_session.read_only_reason.as_deref(), Some("viewer"));
        assert!(viewer_session.video_port.is_some());
        assert!(viewer_session.touch_port.is_some());
        let viewer_touch_url = format!(
            "ws://127.0.0.1:{}",
            viewer_session.touch_port.expect("viewer sink port")
        );
        let (mut viewer_touch_sink, _) = timeout(
            Duration::from_secs(8),
            tokio_tungstenite::connect_async(&viewer_touch_url),
        )
        .await
        .expect("viewer local sink connect timeout")
        .expect("viewer local sink connect");
        // Sending touch data to the local sink must not reach the host/K30.
        let _ = viewer_touch_sink
            .send(WsMessage::Binary(vec![17]))
            .await;
        let viewer_video_url = format!(
            "ws://127.0.0.1:{}",
            viewer_session.video_port.expect("viewer video port")
        );
        let (mut viewer_video_ws, _) = timeout(
            Duration::from_secs(12),
            tokio_tungstenite::connect_async(&viewer_video_url),
        )
        .await
        .expect("viewer video connect timeout")
        .expect("viewer video connect");
        let mut viewer_frames = 0usize;
        let mut viewer_large = 0usize;
        while viewer_frames < 4 {
            let message = timeout(Duration::from_secs(15), viewer_video_ws.next())
                .await
                .expect("viewer video frame timeout")
                .expect("viewer video closed early")
                .expect("viewer video error");
            if let WsMessage::Binary(bytes) = message {
                viewer_frames += 1;
                if bytes.len() > 1024 {
                    viewer_large += 1;
                }
            }
        }
        assert!(viewer_large > 0, "viewer read-only video received no H.264 frame");
        let _ = viewer_video_ws.close(None).await;
        let _ = viewer_touch_sink.close(None).await;
        let _ = manager.close_session(&viewer_session.session_id);
        println!(
            "relay E2E OK: first_frame_ms={first_frame_ms}, first_frame_len={first_frame_len}, first_large_ms={first_large_ms}, large_frames={large_frames}, frames={frames}, total_bytes={total_bytes}, member_lock=held->released, viewer_touch=403, viewer_readonly_frames={viewer_frames}, viewer_large={viewer_large}"
        );
    }
}
