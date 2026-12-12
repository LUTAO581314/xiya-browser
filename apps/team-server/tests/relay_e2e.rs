//! End-to-end integration tests for the M5 relay tunnel.
//!
//! These tests exercise the real router and WebSocket pipelines without the
//! desktop app: a "host" WebSocket stub mimics the desktop relay client (the
//! exact frame shapes it sends), and reqwest / tokio-tungstenite act as the
//! phone browser hitting `/relay/<hostId>/remote/...`.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use xiya_team_server::{build_router, AppState, Config};

const OWNER_USERNAME: &str = "relay-owner";
const OWNER_PASSWORD: &str = "relaypass123";
const HOST_ID: &str = "e2e-pc";

struct TestServer {
    dir: TempDir,
    base: String,
    addr: String,
    client: Client,
    handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let config = Config::for_test(dir.path().to_path_buf(), 30, 1024 * 1024);
        let state = AppState::new(config).expect("create app state");
        let router = build_router(state);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("read listener addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("build http client");
        Self {
            dir,
            base: format!("http://{addr}"),
            addr: addr.to_string(),
            client,
            handle,
        }
    }

    #[allow(dead_code)]
    fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    async fn login_owner(&self) -> String {
        let response = self
            .client
            .post(format!("{}/api/v1/auth/bootstrap", self.base))
            .json(&json!({ "username": OWNER_USERNAME, "password": OWNER_PASSWORD }))
            .send()
            .await
            .expect("bootstrap request");
        assert_eq!(response.status(), StatusCode::CREATED);
        let body: Value = response.json().await.expect("bootstrap json");
        body["token"].as_str().expect("bootstrap token").to_string()
    }

    async fn get(&self, path: &str) -> reqwest::Response {
        self.client
            .get(format!("{}{}", self.base, path))
            .send()
            .await
            .expect("GET request failed")
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// Mimic of the desktop relay host connection: forwards every host-facing
/// frame to `HTTP` style responses, records request paths, and echoes frames.
async fn spawn_host_stub(
    addr: String,
    token: String,
    seen: Arc<Mutex<Vec<String>>>,
    ws_ok: Arc<Mutex<bool>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let url = format!("ws://{addr}/api/v1/relay/host?hostId={HOST_ID}");
        let mut request = url.into_client_request().expect("build host request");
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).expect("auth header"),
        );
        let (stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("host websocket connect");
        let (mut sink, mut incoming) = stream.split();
        while let Some(message) = incoming.next().await {
            let Ok(message) = message else { break };
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = match serde_json::from_str(&text) {
                Ok(frame) => frame,
                Err(_) => continue,
            };
            match frame["type"].as_str().unwrap_or_default() {
                "req" => {
                    let path = frame["path"].as_str().unwrap_or_default().to_string();
                    seen.lock().unwrap().push(path.clone());
                    let cookie = if path.starts_with("/remote/api/") {
                        Vec::<String>::new()
                    } else {
                        vec!["sid=abc123; Path=/remote; HttpOnly; SameSite=Strict".to_string()]
                    };
                    let mut reply = json!({
                        "type": "resp",
                        "id": frame["id"],
                        "status": 200,
                        "headers": { "content-type": "text/html; charset=utf-8" },
                        "body": BASE64.encode(b"<html>relay-ok</html>"),
                    });
                    if !cookie.is_empty() {
                        reply["setCookie"] = json!(cookie);
                    }
                    if sink.send(Message::Text(reply.to_string())).await.is_err() {
                        break;
                    }
                }
                "ws_open" => {
                    let path = frame["path"].as_str().unwrap_or_default().to_string();
                    seen.lock().unwrap().push(format!("ws:{path}"));
                    let id = frame["id"].clone();
                    let opened = json!({
                        "type": "ws_open_result",
                        "id": id,
                        "ok": true,
                    });
                    if sink.send(Message::Text(opened.to_string())).await.is_err() {
                        break;
                    }
                    // Push one host→browser frame right after the upgrade.
                    let hello = json!({ "type": "ws_frame", "id": id, "text": "from-host" });
                    if sink.send(Message::Text(hello.to_string())).await.is_err() {
                        break;
                    }
                    *ws_ok.lock().unwrap() = true;
                }
                "ws_frame" => {
                    let text = frame["text"].as_str().unwrap_or_default();
                    let echo = json!({
                        "type": "ws_frame",
                        "id": frame["id"],
                        "text": format!("echo:{text}"),
                    });
                    if sink.send(Message::Text(echo.to_string())).await.is_err() {
                        break;
                    }
                }
                "ping" => {
                    if sink
                        .send(Message::Text(json!({ "type": "pong" }).to_string()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                _ => {}
            }
        }
    })
}

#[tokio::test]
async fn relay_end_to_end_http_websocket_and_offline_targets() {
    let server = TestServer::start().await;
    let token = server.login_owner().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let ws_ok = Arc::new(Mutex::new(false));
    let host = spawn_host_stub(
        server.addr.clone(),
        token,
        seen.clone(),
        ws_ok.clone(),
    )
    .await;

    // Wait until the host registers (the relay table is keyed by hostId).
    for _ in 0..40 {
        let probe = server.get(&format!("/relay/{HOST_ID}/remote")).await;
        if probe.status() != StatusCode::NOT_FOUND {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // 1) Public HTML page through the tunnel, with Set-Cookie path rewriting.
    let page = server.get(&format!("/relay/{HOST_ID}/remote")).await;
    assert_eq!(page.status(), StatusCode::OK);
    let cookie_path = page
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>();
    assert!(
        cookie_path
            .iter()
            .any(|value| value.contains(&format!("Path=/relay/{HOST_ID}/remote"))),
        "set-cookie path not rewritten: {cookie_path:?}"
    );
    let body = page.text().await.expect("page body");
    assert!(body.contains("relay-ok"));

    // 2) API call with query string keeps the path intact host-side.
    let api = server
        .get(&format!("/relay/{HOST_ID}/remote/api/health?probe=1"))
        .await;
    assert_eq!(api.status(), StatusCode::OK);
    {
        let paths = seen.lock().unwrap();
        assert!(
            paths
                .iter()
                .any(|path| path == "/remote/api/health?probe=1"),
            "host did not see the original path: {paths:?}"
        );
    }

    // 3) Unknown host id → 400, offline host → 404 host_offline.
    assert_eq!(
        server.get("/relay/bad host/remote").await.status(),
        StatusCode::BAD_REQUEST
    );
    let offline = server.get("/relay/nobody/remote").await;
    assert_eq!(offline.status(), StatusCode::NOT_FOUND);
    assert!(offline.text().await.unwrap_or_default().contains("host_offline"));

    // 4) Unauthenticated host WebSocket is rejected with 401.
    let no_auth = format!("ws://{}/api/v1/relay/host?hostId=x", server.addr);
    let rejected = tokio_tungstenite::connect_async(
        no_auth.into_client_request().expect("build request"),
    )
    .await;
    match rejected {
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected 401 handshake rejection, got {other:?}"),
    }

    // 5) Browser-side WebSocket is bridged both ways.
    let browser_ws = format!(
        "ws://{}/relay/{HOST_ID}/remote/ws/screencast/page1?quality=65",
        server.addr
    );
    let (stream, _) = tokio_tungstenite::connect_async(
        browser_ws.into_client_request().expect("browser ws request"),
    )
    .await
    .expect("browser websocket connect");
    let (mut browser_sink, mut browser_in) = stream.split();
    let first = tokio::time::timeout(Duration::from_secs(5), browser_in.next())
        .await
        .expect("waiting for host frame timed out");
    let first = first.expect("browser ws closed early").expect("ws error");
    assert_eq!(first, Message::Text("from-host".to_string()));

    browser_sink
        .send(Message::Text("ping-from-phone".to_string()))
        .await
        .expect("send browser frame");
    let echoed = tokio::time::timeout(Duration::from_secs(5), browser_in.next())
        .await
        .expect("waiting for echo timed out");
    let echoed = echoed.expect("browser ws closed").expect("ws error");
    assert_eq!(echoed, Message::Text("echo:ping-from-phone".to_string()));

    {
        let paths = seen.lock().unwrap();
        assert!(
            paths
                .iter()
                .any(|path| path == "ws:/remote/ws/screencast/page1?quality=65"),
            "host saw unexpected ws path: {paths:?}"
        );
    }
    assert!(*ws_ok.lock().unwrap(), "host websocket open was not handled");

    drop(browser_sink);
    host.abort();
}

async fn create_member_token(server: &TestServer, owner: &str, username: &str, role: &str) -> String {
    let created = server
        .client
        .post(format!("{}/api/v1/members", server.base))
        .bearer_auth(owner)
        .json(&json!({
            "username": username,
            "password": "relaypass456",
            "role": role,
            "allowedGroups": [],
        }))
        .send()
        .await
        .expect("create member request");
    assert_eq!(created.status(), StatusCode::CREATED, "create member failed");
    let login = server
        .client
        .post(format!("{}/api/v1/auth/login", server.base))
        .json(&json!({ "username": username, "password": "relaypass456" }))
        .send()
        .await
        .expect("member login request");
    assert_eq!(login.status(), StatusCode::OK, "member login failed");
    let body: Value = login.json().await.expect("member login json");
    body["token"].as_str().expect("member token").to_string()
}

type HostWs = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn connect_host_ws(
    addr: &str,
    token: &str,
    host_id: &str,
) -> Result<HostWs, u16> {
    let url = format!("ws://{addr}/api/v1/relay/host?hostId={host_id}");
    let mut request = url.into_client_request().expect("build host request");
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).expect("auth header"),
    );
    match tokio_tungstenite::connect_async(request).await {
        Ok((stream, _response)) => Ok(stream),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(_) => Err(0),
    }
}

/// 反向中继主机的角色与 hostId 归属校验：
/// - `viewer` 不允许注册中继主机（403）；
/// - 他人的 hostId 在线期间，普通成员不能抢占（409），owner/admin 可以。
#[tokio::test]
async fn relay_host_rejects_viewer_and_host_id_hijack() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let member_a = create_member_token(&server, &owner, "relay-member-a", "operator").await;
    let member_b = create_member_token(&server, &owner, "relay-member-b", "operator").await;
    let viewer = create_member_token(&server, &owner, "relay-viewer", "viewer").await;

    let err = connect_host_ws(&server.addr, &viewer, "shared-pc")
        .await
        .expect_err("viewer must not register a relay host");
    assert_eq!(err, 403, "viewer should get 403");

    let host_stream = connect_host_ws(&server.addr, &member_a, "shared-pc")
        .await
        .expect("member-a connects its host");
    // 让服务端先完成注册，再尝试抢占。
    tokio::time::sleep(Duration::from_millis(100)).await;

    let err = connect_host_ws(&server.addr, &member_b, "shared-pc")
        .await
        .expect_err("another member must not hijack a live hostId");
    assert_eq!(err, 409, "conflicting hostId should get 409");

    // owner 可以接管同一 hostId（重连/排障场景），且不 panic。
    let _owner_stream = connect_host_ws(&server.addr, &owner, "shared-pc")
        .await
        .expect("owner may take over");
    drop(host_stream);
}

fn encode_bin_frame(kind: u8, stream_id: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(9 + payload.len());
    out.push(kind);
    out.extend_from_slice(&stream_id.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn decode_bin_frame(data: &[u8]) -> (u8, u64, &[u8]) {
    assert!(data.len() >= 9, "binary frame too short: {}", data.len());
    let kind = data[0];
    let id = u64::from_be_bytes(data[1..9].try_into().unwrap());
    (kind, id, &data[9..])
}

#[tokio::test]
async fn relay_ws_bin_v1_negotiation_and_xyf1_binary_roundtrip() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let host_id = "bin-pc";
    let mut host_ws = connect_host_ws(&server.addr, &owner, host_id)
        .await
        .expect("host connect");

    // 1) hello -> hello_ack negotiation for ws_bin_v1
    host_ws
        .send(Message::Text(
            json!({
                "type": "hello",
                "hostId": host_id,
                "caps": ["ws_bin_v1"],
            })
            .to_string(),
        ))
        .await
        .expect("send hello");

    let ack_msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("hello_ack timeout")
        .expect("host stream ended")
        .expect("ws error");
    let Message::Text(ack_text) = ack_msg else {
        panic!("expected text hello_ack, got {ack_msg:?}");
    };
    let ack: Value = serde_json::from_str(&ack_text).expect("hello_ack json");
    assert_eq!(ack["type"], "hello_ack");
    assert_eq!(ack["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(ack["caps"], json!(["ws_bin_v1"]));

    // 2) Connect viewer WebSocket
    let browser_url = format!(
        "ws://{}/relay/{host_id}/remote/ws/screencast/tab1",
        server.addr
    );
    let (browser_ws, _) = tokio_tungstenite::connect_async(
        browser_url
            .into_client_request()
            .expect("browser ws request"),
    )
    .await
    .expect("browser ws connect");
    let (mut browser_sink, mut browser_in) = browser_ws.split();

    // Host receives ws_open and responds ws_open_result
    let open_msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("ws_open timeout")
        .expect("host closed")
        .expect("ws_open error");
    let Message::Text(open_text) = open_msg else {
        panic!("expected ws_open text, got {open_msg:?}");
    };
    let open: Value = serde_json::from_str(&open_text).expect("ws_open json");
    assert_eq!(open["type"], "ws_open");
    let stream_id = open["id"].as_u64().expect("stream id");

    host_ws
        .send(Message::Text(
            json!({"type": "ws_open_result", "id": stream_id, "ok": true}).to_string(),
        ))
        .await
        .expect("send ws_open_result");

    // 3) Host -> Viewer raw Message::Binary (0x02) carrying an XYF1 frame
    let mut xyf1_payload = Vec::from(&b"XYF1\x01\x00\x00\x00"[..]);
    xyf1_payload.extend_from_slice(&1280u16.to_be_bytes());
    xyf1_payload.extend_from_slice(&800u16.to_be_bytes());
    xyf1_payload.extend_from_slice(&1700000000000u64.to_be_bytes());
    xyf1_payload.extend_from_slice(b"\xff\xd8\xff\xe0FAKEJPEG");

    host_ws
        .send(Message::Binary(encode_bin_frame(
            0x02,
            stream_id,
            &xyf1_payload,
        )))
        .await
        .expect("send host 0x02 binary");

    let viewer_bin = tokio::time::timeout(Duration::from_secs(5), browser_in.next())
        .await
        .expect("viewer binary timeout")
        .expect("viewer closed")
        .expect("viewer ws error");
    assert_eq!(viewer_bin, Message::Binary(xyf1_payload.clone()));

    // 4) Host -> Viewer UTF-8 text via 0x04 binary frame
    let ctrl_json = r#"{"type":"pong","ts":12345}"#;
    host_ws
        .send(Message::Binary(encode_bin_frame(
            0x04,
            stream_id,
            ctrl_json.as_bytes(),
        )))
        .await
        .expect("send host 0x04 text");

    let viewer_txt = tokio::time::timeout(Duration::from_secs(5), browser_in.next())
        .await
        .expect("viewer text timeout")
        .expect("viewer closed")
        .expect("viewer ws error");
    assert_eq!(viewer_txt, Message::Text(ctrl_json.to_string()));

    // 5) Viewer -> Host raw Message::Binary (0x01) and Message::Text (0x03)
    let viewer_bytes = b"XYF1-viewer-bin".to_vec();
    browser_sink
        .send(Message::Binary(viewer_bytes.clone()))
        .await
        .expect("send viewer binary");
    browser_sink
        .send(Message::Text(r#"{"type":"click","x":42,"y":84}"#.to_string()))
        .await
        .expect("send viewer text");

    let mut saw_01 = false;
    let mut saw_03 = false;
    for _ in 0..4 {
        if saw_01 && saw_03 {
            break;
        }
        let msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
            .await
            .expect("host recv timeout")
            .expect("host closed")
            .expect("host ws error");
        if let Message::Binary(raw) = msg {
            let (kind, id, payload) = decode_bin_frame(&raw);
            assert_eq!(id, stream_id);
            match kind {
                0x01 => {
                    assert_eq!(payload, viewer_bytes.as_slice());
                    saw_01 = true;
                }
                0x03 => {
                    assert_eq!(payload, br#"{"type":"click","x":42,"y":84}"#);
                    saw_03 = true;
                }
                other => panic!("unexpected binary kind: {other:#x}"),
            }
        }
    }
    assert!(saw_01 && saw_03, "saw_01={saw_01}, saw_03={saw_03}");

    drop(browser_sink);
    drop(host_ws);
}

#[tokio::test]
async fn relay_legacy_host_without_hello_uses_json_ws_frame() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let host_id = "legacy-pc";
    let mut host_ws = connect_host_ws(&server.addr, &owner, host_id)
        .await
        .expect("legacy host connect");

    // Deliberately do NOT send `hello` (<= v0.2.5 compatibility).
    let browser_url = format!("ws://{}/relay/{host_id}/remote/ws/legacy", server.addr);
    let (browser_ws, _) = tokio_tungstenite::connect_async(
        browser_url
            .into_client_request()
            .expect("browser ws request"),
    )
    .await
    .expect("browser ws connect");
    let (mut browser_sink, mut browser_in) = browser_ws.split();

    let open_msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("ws_open timeout")
        .expect("host closed")
        .expect("ws error");
    let Message::Text(open_text) = open_msg else {
        panic!("expected text ws_open, got {open_msg:?}");
    };
    let open: Value = serde_json::from_str(&open_text).expect("ws_open json");
    let stream_id = open["id"].as_u64().expect("stream id");

    host_ws
        .send(Message::Text(
            json!({"type": "ws_open_result", "id": stream_id, "ok": true}).to_string(),
        ))
        .await
        .expect("send ws_open_result");

    // Viewer sends a binary frame (ignored in legacy mode) then a text frame (JSON ws_frame).
    browser_sink
        .send(Message::Binary(b"ignored-in-legacy".to_vec()))
        .await
        .expect("send binary");
    browser_sink
        .send(Message::Text("legacy-hello".to_string()))
        .await
        .expect("send text");

    let host_msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("host ws_frame timeout")
        .expect("host closed")
        .expect("ws error");
    let Message::Text(host_text) = host_msg else {
        panic!("legacy host must receive JSON text ws_frame, got {host_msg:?}");
    };
    let frame: Value = serde_json::from_str(&host_text).expect("ws_frame json");
    assert_eq!(frame["type"], "ws_frame");
    assert_eq!(frame["id"], stream_id);
    assert_eq!(frame["text"], "legacy-hello");

    host_ws
        .send(Message::Text(
            json!({"type": "ws_frame", "id": stream_id, "text": "legacy-ack"}).to_string(),
        ))
        .await
        .expect("send legacy ws_frame reply");

    let reply = tokio::time::timeout(Duration::from_secs(5), browser_in.next())
        .await
        .expect("viewer reply timeout")
        .expect("viewer closed")
        .expect("ws error");
    assert_eq!(reply, Message::Text("legacy-ack".to_string()));

    drop(browser_sink);
    drop(host_ws);
}

#[tokio::test]
async fn relay_high_priority_text_not_blocked_by_queued_binary_frames() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let host_id = "prio-pc";
    let mut host_ws = connect_host_ws(&server.addr, &owner, host_id)
        .await
        .expect("host connect");

    host_ws
        .send(Message::Text(
            json!({"type": "hello", "hostId": host_id, "caps": ["ws_bin_v1"]}).to_string(),
        ))
        .await
        .expect("send hello");
    let _ = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("hello_ack timeout");

    let browser_url = format!("ws://{}/relay/{host_id}/remote/ws/stream", server.addr);
    let (browser_ws, _) = tokio_tungstenite::connect_async(
        browser_url
            .into_client_request()
            .expect("browser ws request"),
    )
    .await
    .expect("browser ws connect");
    let (mut browser_sink, mut browser_in) = browser_ws.split();

    let open_msg = tokio::time::timeout(Duration::from_secs(5), host_ws.next())
        .await
        .expect("ws_open timeout")
        .expect("host closed")
        .expect("ws error");
    let open: Value = serde_json::from_str(open_msg.to_text().expect("text")).expect("json");
    let stream_id = open["id"].as_u64().expect("stream id");

    host_ws
        .send(Message::Text(
            json!({"type": "ws_open_result", "id": stream_id, "ok": true}).to_string(),
        ))
        .await
        .expect("send ws_open_result");

    // Viewer blasts 30 x 64 KiB binary frames followed immediately by a high-priority text frame.
    let big_chunk = vec![0xABu8; 64 * 1024];
    for _ in 0..30 {
        browser_sink
            .send(Message::Binary(big_chunk.clone()))
            .await
            .expect("send binary burst");
    }
    browser_sink
        .send(Message::Text(r#"{"type":"urgent-input"}"#.to_string()))
        .await
        .expect("send urgent text");

    // Host must promptly observe the 0x03 text frame without stalling behind all 30 binary frames.
    let mut saw_urgent_text = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let Ok(Some(Ok(msg))) = tokio::time::timeout(remaining, host_ws.next()).await else {
            break;
        };
        if let Message::Binary(raw) = msg {
            let (kind, id, payload) = decode_bin_frame(&raw);
            assert_eq!(id, stream_id);
            if kind == 0x03 && payload == br#"{"type":"urgent-input"}"# {
                saw_urgent_text = true;
                break;
            }
        }
    }
    assert!(
        saw_urgent_text,
        "high-priority 0x03 text frame was not delivered promptly"
    );

    // Host blasts 30 x 64 KiB binary frames (0x02) + urgent 0x04 control frame to viewer.
    for i in 0u8..30 {
        let mut frame = vec![i; 64 * 1024];
        frame[0] = i;
        host_ws
            .send(Message::Binary(encode_bin_frame(0x02, stream_id, &frame)))
            .await
            .expect("send host binary burst");
    }
    host_ws
        .send(Message::Binary(encode_bin_frame(
            0x04,
            stream_id,
            br#"{"type":"urgent-ctrl"}"#,
        )))
        .await
        .expect("send urgent 0x04 ctrl");

    let mut saw_viewer_ctrl = false;
    let viewer_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < viewer_deadline {
        let remaining = viewer_deadline.saturating_duration_since(tokio::time::Instant::now());
        let Ok(Some(Ok(msg))) = tokio::time::timeout(remaining, browser_in.next()).await else {
            break;
        };
        if msg == Message::Text(r#"{"type":"urgent-ctrl"}"#.to_string()) {
            saw_viewer_ctrl = true;
            break;
        }
    }
    assert!(
        saw_viewer_ctrl,
        "high-priority 0x04 ctrl frame did not reach viewer promptly"
    );

    drop(browser_sink);
    drop(host_ws);
}
