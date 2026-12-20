//! K30 实时投屏与触控的本地 Loopback TCP/WebSocket 桥接模块。
//!
//! - 前端 `@vmosedge/web-sdk` 连接 `ws://127.0.0.1:<ephemeral_port>`，无需放宽 Tauri CSP 到任意局域网地址。
//! - 每次建链前实时读取 K30 `get_db`，自动适配 `bridge`（`host:tcp_port / tcp_control_port`）与
//!   `macvlan`（`device_ip:9999 / 9997`）两种网络模式。
//! - 双向透传原始字节流（`tokio::io::copy_bidirectional` + `TCP_NODELAY`），保持零重封装延迟，
//!   同时支持群控从机 `touch_only` 模式（仅绑定触控端口，不占视频通道）。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use uuid::Uuid;

use super::client::K30Client;
use super::models::{K30Error, K30HostConfig};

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
}

struct ActiveBridgeSession {
    info: K30StreamSessionInfo,
    shutdown_tx: watch::Sender<bool>,
    created_at: Instant,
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
        };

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
            session_id,
            ActiveBridgeSession {
                info: info.clone(),
                shutdown_tx,
                created_at: Instant::now(),
            },
        );
        Ok(info)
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn resolves_bridge_ports_falling_back_to_base_url_host() {
        let payload = json!({
            "code": 200,
            "data": {
                "list": [{
                    "db_id": "EDGENE2KN61NJZ6N",
                    "network_mode": "bridge",
                    "is_macvlan": false,
                    "ip": "172.17.0.3",
                    "tcp_port": 25001,
                    "tcp_control_port": 29001
                }]
            }
        });
        let ep = resolve_stream_endpoints("http://192.168.1.106:18182", "EDGENE2KN61NJZ6N", &payload)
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
}
