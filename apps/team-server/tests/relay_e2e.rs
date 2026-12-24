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
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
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
        token.clone(),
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

    // 2) API call with query string keeps the path intact host-side (authenticated).
    let api = server
        .client
        .get(format!("{}/relay/{HOST_ID}/remote/api/health?probe=1", server.base))
        .bearer_auth(&token)
        .send()
        .await
        .expect("api request");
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

    // 5) Browser-side WebSocket is bridged both ways (authenticated).
    let browser_ws_path = format!("/relay/{HOST_ID}/remote/ws/screencast/page1?quality=65");
    let stream = connect_ws_with_token(&server.addr, &browser_ws_path, &token)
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

    // 2) Connect viewer WebSocket (authenticated)
    let browser_ws_path = format!("/relay/{host_id}/remote/ws/screencast/tab1");
    let browser_ws = connect_ws_with_token(&server.addr, &browser_ws_path, &owner)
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
    let browser_ws_path = format!("/relay/{host_id}/remote/ws/legacy");
    let browser_ws = connect_ws_with_token(&server.addr, &browser_ws_path, &owner)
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

    let browser_ws_path = format!("/relay/{host_id}/remote/ws/stream");
    let browser_ws = connect_ws_with_token(&server.addr, &browser_ws_path, &owner)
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

type TurboWs = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn connect_ws_with_token(
    addr: &str,
    path: &str,
    token: &str,
) -> Result<TurboWs, u16> {
    let mut request = format!("ws://{addr}{path}")
        .into_client_request()
        .expect("build ws request");
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).expect("auth header"),
    );
    match tokio_tungstenite::connect_async(request).await {
        Ok((stream, _)) => Ok(stream),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(_) => Err(0),
    }
}

async fn connect_ws_with_headers(
    addr: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> Result<TurboWs, u16> {
    let mut request = format!("ws://{addr}{path}")
        .into_client_request()
        .expect("build ws request");
    for (name, value) in headers {
        request.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).expect("header name"),
            HeaderValue::from_str(value).expect("header value"),
        );
    }
    match tokio_tungstenite::connect_async(request).await {
        Ok((stream, _)) => Ok(stream),
        Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
            Err(response.status().as_u16())
        }
        Err(_) => Err(0),
    }
}

fn edge_bin(kind: u8, stream_id: u64, payload: &[u8]) -> Message {
    Message::Binary(encode_bin_frame(kind, stream_id, payload))
}

async fn spawn_shared_edge_host(
    addr: &str,
    token: &str,
    relay_host_id: &str,
    recorded: Arc<Mutex<Vec<Value>>>,
    ws_frames: Arc<Mutex<Vec<Value>>>,
    up_bin: Arc<Mutex<Vec<Vec<u8>>>>,
    send_ordered_count: usize,
    ordered_big_frame_bytes: usize,
) -> tokio::task::JoinHandle<()> {
    let addr = addr.to_string();
    let token = token.to_string();
    let relay_host_id = relay_host_id.to_string();
    tokio::spawn(async move {
        let url = format!("ws://{addr}/api/v1/relay/host?hostId={relay_host_id}");
        let mut request = url.into_client_request().expect("host request");
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {token}")).expect("host auth"),
        );
        let (stream, _) = tokio_tungstenite::connect_async(request)
            .await
            .expect("edge host connect");
        let (mut sink, mut incoming) = stream.split();
        let hello = json!({
            "type": "hello",
            "hostId": relay_host_id,
            "caps": ["ws_bin_v1", "ws_bin_v2"],
            "sharedEdgeHosts": [
                {
                    "id": "edge-a",
                    "name": "K30 A",
                    "instanceCount": 4,
                    "baseUrl": "http://192.168.1.106:18182",
                    "password": "must-not-leak"
                },
                { "id": "edge-b", "name": "K30 B", "instanceCount": 2 }
            ]
        });
        if sink.send(Message::Text(hello.to_string())).await.is_err() {
            return;
        }
        while let Some(message) = incoming.next().await {
            let Ok(message) = message else { break };
            match message {
                Message::Text(text) => {
                    let Ok(frame) = serde_json::from_str::<Value>(&text) else {
                        continue;
                    };
                    match frame["type"].as_str().unwrap_or_default() {
                        "ping" => {
                            let _ = sink
                                .send(Message::Text(json!({"type":"pong"}).to_string()))
                                .await;
                        }
                        "req" => {
                            recorded.lock().unwrap().push(frame.clone());
                            let reply = json!({
                                "type": "resp",
                                "id": frame["id"],
                                "status": 200,
                                "headers": { "content-type": "application/json" },
                                "body": BASE64.encode(br#"{"ok":true,"data":{"relay":"ok"}}"#),
                            });
                            if sink.send(Message::Text(reply.to_string())).await.is_err() {
                                break;
                            }
                        }
                        "ws_open" => {
                            ws_frames.lock().unwrap().push(frame.clone());
                            let id = frame["id"].as_u64().unwrap_or(0);
                            let ordered = frame["ordered"].as_bool().unwrap_or(false);
                            let path = frame["path"].as_str().unwrap_or_default();
                            if sink
                                .send(Message::Text(
                                    json!({"type":"ws_open_result","id":id,"ok":true})
                                        .to_string(),
                                ))
                                .await
                                .is_err()
                            {
                                break;
                            }
                            if ordered {
                                for sequence in 1..=send_ordered_count {
                                    let payload = if ordered_big_frame_bytes > 0 {
                                        let mut frame = vec![0u8; ordered_big_frame_bytes];
                                        frame[..8].copy_from_slice(&(sequence as u64).to_be_bytes());
                                        frame
                                    } else {
                                        format!("ordered-{sequence}").into_bytes()
                                    };
                                    if sink
                                        .send(edge_bin(0x06, id, &payload))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            } else if path.contains("/screencast/") {
                                // Exercise the legacy coalescing channel at the
                                // same time as the ordered stream.
                                for sequence in 1..=5 {
                                    if sink
                                        .send(edge_bin(
                                            0x02,
                                            id,
                                            format!("legacy-{sequence}").as_bytes(),
                                        ))
                                        .await
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                Message::Binary(data) => {
                    if let Some((kind, _id, payload)) = decode_bin_opt(&data) {
                        if kind == 0x05 {
                            up_bin.lock().unwrap().push(payload.to_vec());
                        }
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    })
}

fn decode_bin_opt(data: &[u8]) -> Option<(u8, u64, &[u8])> {
    if data.len() < 9 {
        return None;
    }
    let id_bytes: [u8; 8] = match data[1..9].try_into() {
        Ok(bytes) => bytes,
        Err(_) => return None,
    };
    let id = u64::from_be_bytes(id_bytes);
    Some((data[0], id, &data[9..]))
}

#[tokio::test]
async fn relay_edge_discovery_auth_headers_rbac_and_audit() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let operator = create_member_token(&server, &owner, "edge-op", "operator").await;
    let viewer = create_member_token(&server, &owner, "edge-viewer", "viewer").await;
    let operator_id: String = server
        .client
        .get(format!("{}/api/v1/auth/me", server.base))
        .bearer_auth(&operator)
        .send()
        .await
        .expect("me")
        .json::<Value>()
        .await
        .expect("me json")["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "k30-host",
        recorded.clone(),
        ws_frames.clone(),
        up_bin.clone(),
        0,
        0,
    )
    .await;

    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Unauthenticated discovery is rejected.
    let unauth = server.get("/api/v1/relay/edge/hosts").await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let discovery: Value = server
        .client
        .get(&discovery_url)
        .bearer_auth(&operator)
        .send()
        .await
        .expect("discovery json")
        .json()
        .await
        .expect("discovery body");
    let body = discovery.to_string();
    assert!(!body.contains("192.168."), "LAN IP leaked: {body}");
    assert!(!body.contains("baseUrl"));
    assert!(!body.contains("must-not-leak"));
    assert_eq!(discovery["hosts"][0]["relayHostId"], "k30-host");
    assert_eq!(discovery["hosts"][0]["ownerUsername"], OWNER_USERNAME);
    assert_eq!(discovery["hosts"][0]["supportsOrderedStream"], true);
    assert_eq!(discovery["hosts"][0]["sharedEdgeHosts"][0]["id"], "edge-a");
    assert_eq!(discovery["hosts"][0]["sharedEdgeHosts"][0]["instanceCount"], 4);
    assert_eq!(discovery["hosts"].as_array().map(Vec::len), Some(1));

    // Forged identity headers are stripped and replaced with the real member.
    let forwarded: reqwest::Response = server
        .client
        .get(format!(
            "{}/api/v1/relay/edge/k30-host/host/status?hostId=edge-a",
            server.base
        ))
        .bearer_auth(&operator)
        .header("x-xiya-team-role", "owner")
        .header("x-xiya-team-username", "forged-owner")
        .header("x-xiya-team-user-id", "forged-id")
        .send()
        .await
        .expect("edge get");
    assert_eq!(forwarded.status(), StatusCode::OK);
    let first = recorded.lock().unwrap().first().cloned().expect("host req");
    assert_eq!(
        first["path"],
        "/remote/api/edge/host/status?hostId=edge-a"
    );
    let headers = &first["headers"];
    assert_eq!(headers["x-xiya-team-role"], "operator");
    assert_eq!(headers["x-xiya-team-username"], "edge-op");
    assert_eq!(headers["x-xiya-team-user-id"], operator_id);
    assert_eq!(headers["x-requested-with"], "XiyaRemote");
    assert!(headers.get("authorization").is_none());
    assert!(headers.get("cookie").is_none());

    // Viewer may read but never write; viewer POST is rejected before reaching host.
    let viewer_write = server
        .client
        .post(format!(
            "{}/api/v1/relay/edge/k30-host/instances/EDGE1/action?hostId=edge-a",
            server.base
        ))
        .bearer_auth(&viewer)
        .json(&json!({"action":"reboot"}))
        .send()
        .await
        .expect("viewer write");
    assert_eq!(viewer_write.status(), StatusCode::FORBIDDEN);
    assert!(viewer_write.text().await.unwrap_or_default().contains("REMOTE_ROLE_FORBIDDEN"));
    assert_eq!(recorded.lock().unwrap().len(), 1);

    // Cross-host isolation: edge-c is not shared by k30-host.
    let cross_host = server
        .client
        .get(format!(
            "{}/api/v1/relay/edge/k30-host/host/status?hostId=edge-c",
            server.base
        ))
        .bearer_auth(&operator)
        .send()
        .await
        .expect("cross host");
    assert_eq!(cross_host.status(), StatusCode::FORBIDDEN);
    assert!(cross_host.text().await.unwrap_or_default().contains("edge_host_not_shared"));

    // Query must be exactly hostId (no alias, no extra parameters), and a
    // write body hostId cannot disagree with the audited/validated query host.
    for query in ["hostid=edge-a", "hostId=edge-a&extra=1"] {
        let rejected = server
            .client
            .get(format!(
                "{}/api/v1/relay/edge/k30-host/host/status?{query}",
                server.base
            ))
            .bearer_auth(&operator)
            .send()
            .await
            .expect("invalid query");
        assert_eq!(rejected.status(), StatusCode::BAD_REQUEST, "query={query}");
        assert!(rejected
            .text()
            .await
            .unwrap_or_default()
            .contains("invalid_query"));
    }
    let mismatch = server
        .client
        .post(format!(
            "{}/api/v1/relay/edge/k30-host/instances/EDGE1/action?hostId=edge-a",
            server.base
        ))
        .bearer_auth(&operator)
        .json(&json!({"action":"reboot","hostId":"edge-b"}))
        .send()
        .await
        .expect("hostId mismatch");
    assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);
    assert!(mismatch
        .text()
        .await
        .unwrap_or_default()
        .contains("host_id_mismatch"));
    assert_eq!(recorded.lock().unwrap().len(), 1);

    // Operator write is forwarded and recorded in team audit log as the member.
    let write = server
        .client
        .post(format!(
            "{}/api/v1/relay/edge/k30-host/instances/EDGE1/action?hostId=edge-a",
            server.base
        ))
        .bearer_auth(&operator)
        .json(&json!({"action":"reboot"}))
        .send()
        .await
        .expect("operator write");
    assert_eq!(write.status(), StatusCode::OK);
    let audit: Value = server
        .client
        .get(format!(
            "{}/api/v1/audit-logs?action=edge_instance_action&limit=10",
            server.base
        ))
        .bearer_auth(&owner)
        .send()
        .await
        .expect("audit logs")
        .json()
        .await
        .expect("audit json");
    let logs = audit["logs"].as_array().expect("audit logs array");
    assert!(
        logs.iter()
            .any(|log| log["actorUsername"] == "edge-op" && log["targetId"] == "EDGE1"),
        "missing member audit entry: {audit}"
    );

    // Unauthenticated WS and viewer touch WS are rejected before upgrade.
    let unauth_ws = connect_ws_with_headers(
        &server.addr,
        "/api/v1/relay/edge/k30-host/ws/edge/EDGE1/video?hostId=edge-a",
        &[],
    )
    .await
    .expect_err("missing bearer must be rejected");
    assert_eq!(unauth_ws, 401);
    let viewer_touch = connect_ws_with_token(
        &server.addr,
        "/api/v1/relay/edge/k30-host/ws/edge/EDGE1/touch?hostId=edge-a",
        &viewer,
    )
    .await
    .expect_err("viewer touch must be rejected");
    assert_eq!(viewer_touch, 403);
    host.abort();
}

#[tokio::test]
async fn relay_edge_ws_bin_v2_ordered_lossless_both_directions() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let operator = create_member_token(&server, &owner, "stream-op", "operator").await;
    let viewer = create_member_token(&server, &owner, "stream-viewer", "viewer").await;
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "k30-stream-host",
        recorded,
        ws_frames.clone(),
        up_bin.clone(),
        50,
        0,
    )
    .await;

    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Viewer is allowed to watch video (read-only), with ordered capability.
    let mut viewer_ws = connect_ws_with_token(
        &server.addr,
        "/api/v1/relay/edge/k30-stream-host/ws/edge/EDGE1/video?hostId=edge-a",
        &viewer,
    )
    .await
    .expect("viewer video ws");
    let mut received = Vec::new();
    for _ in 0..50 {
        let message = tokio::time::timeout(Duration::from_secs(5), viewer_ws.next())
            .await
            .expect("ordered frame timeout")
            .expect("stream closed early")
            .expect("ws error");
        match message {
            Message::Binary(data) => received.push(String::from_utf8_lossy(&data).to_string()),
            other => panic!("expected ordered binary frame, got {other:?}"),
        }
    }
    let expected: Vec<String> = (1..=50).map(|n| format!("ordered-{n}")).collect();
    assert_eq!(received, expected, "ordered stream lost or reordered frames");

    // Viewer→host ordered binary frames (0x05) preserve order as well.
    for sequence in 1..=50u8 {
        viewer_ws
            .send(Message::Binary(vec![sequence; 2]))
            .await
            .expect("send ordered binary");
    }
    for _ in 0..60 {
        if up_bin.lock().unwrap().len() >= 50 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let up = up_bin.lock().unwrap().clone();
    assert_eq!(up.len(), 50, "host lost upstream ordered frames");
    for (index, payload) in up.iter().enumerate() {
        assert_eq!(payload, &[((index + 1) as u8); 2]);
    }

    // Check ws_open negotiated ordered=true and carried trusted identity.
    {
        let frames = ws_frames.lock().unwrap();
        let open = frames
            .iter()
            .find(|frame| frame["path"].as_str().unwrap_or_default().contains("/edge/EDGE1/video"))
            .expect("host saw ws_open");
        assert_eq!(open["ordered"], true);
        assert_eq!(open["teamIdentity"]["role"], "viewer");
        assert_eq!(open["teamIdentity"]["username"], "stream-viewer");
        assert!(open["headers"].get("x-xiya-team-role").is_none());
    }

    // Legacy coalesced WS stream runs concurrently without touching ordered flow.
    let mut legacy_ws = connect_ws_with_token(
        &server.addr,
        "/relay/k30-stream-host/remote/ws/screencast/pc1",
        &owner,
    )
    .await
    .expect("legacy ws");
    let legacy_frame = tokio::time::timeout(Duration::from_secs(5), legacy_ws.next())
        .await
        .expect("legacy frame timeout")
        .expect("legacy stream closed")
        .expect("legacy ws error");
    assert!(matches!(legacy_frame, Message::Binary(data) if data.starts_with(b"legacy-")));

    // Member operator touch WS is accepted, ordered and marked operator.
    let mut operator_touch = connect_ws_with_token(
        &server.addr,
        "/api/v1/relay/edge/k30-stream-host/ws/edge/EDGE1/touch?hostId=edge-a",
        &operator,
    )
    .await
    .expect("operator touch ws");
    // It will receive the host stub's 50 ordered frames; read one to complete.
    let first_touch = tokio::time::timeout(Duration::from_secs(5), operator_touch.next())
        .await
        .expect("touch timeout")
        .expect("touch closed")
        .expect("touch error");
    assert!(matches!(first_touch, Message::Binary(_)));
    {
        let frames = ws_frames.lock().unwrap();
        let touch_open = frames
            .iter()
            .find(|frame| frame["path"].as_str().unwrap_or_default().contains("/edge/EDGE1/touch"))
            .expect("host saw touch ws_open");
        assert_eq!(touch_open["ordered"], true);
        assert_eq!(touch_open["teamIdentity"]["role"], "operator");
    }
    host.abort();
}

#[tokio::test]
async fn relay_edge_ordered_slow_consumer_is_closed_without_blocking_other_calls() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let operator = create_member_token(&server, &owner, "slow-member", "operator").await;
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    // 600 * 32 KiB = ~19.2 MiB, exceeding both the 512-frame and 16 MiB limits.
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "k30-slow-host",
        recorded,
        ws_frames,
        up_bin,
        600,
        32 * 1024,
    )
    .await;

    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let mut slow_ws = connect_ws_with_token(
        &server.addr,
        "/api/v1/relay/edge/k30-slow-host/ws/edge/EDGE1/video?hostId=edge-a",
        &operator,
    )
    .await
    .expect("slow viewer ws");

    // Do not poll `slow_ws` while the host floods ordered frames. While its
    // viewer queue is saturated, unrelated authenticated control-plane calls
    // and a second stream must still complete promptly.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let start = std::time::Instant::now();
    let control = server
        .client
        .get(&discovery_url)
        .bearer_auth(&owner)
        .send()
        .await
        .expect("control request");
    assert_eq!(control.status(), StatusCode::OK);
    assert!(
        start.elapsed() < Duration::from_secs(2),
        "slow stream blocked control plane for {:?}",
        start.elapsed()
    );

    // Keep the consumer blocked past the 5s grace period so the server closes
    // the stream; only then start draining to observe the close frame.
    tokio::time::sleep(Duration::from_millis(5200)).await;

    // After the 5s slow-consumer grace period the stream is explicitly closed.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut close_seen = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, slow_ws.next()).await {
            Ok(Some(Ok(Message::Close(frame)))) => {
                close_seen = Some(frame);
                break;
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => break,
        }
    }
    let close = close_seen.expect("expected explicit slow-consumer close frame");
    let close = close.expect("expected close code/reason");
    assert_eq!(u16::from(close.code), 1013, "expected WS 1013 Try Again Later");
    assert!(
        close.reason.to_string().contains("ordered_stream_slow"),
        "unexpected close reason: {}",
        close.reason
    );
    host.abort();
}

async fn create_member_with_groups(
    server: &TestServer,
    owner: &str,
    username: &str,
    role: &str,
    allowed_groups: Vec<&str>,
) -> (String, String) {
    let created = server
        .client
        .post(format!("{}/api/v1/members", server.base))
        .bearer_auth(owner)
        .json(&json!({
            "username": username,
            "password": "relaypass456",
            "role": role,
            "allowedGroups": allowed_groups,
        }))
        .send()
        .await
        .expect("create member request");
    assert_eq!(created.status(), StatusCode::CREATED, "create member failed");
    let created_json: Value = created.json().await.expect("member json");
    let user_id = created_json["id"].as_str().expect("member id").to_string();
    let login = server
        .client
        .post(format!("{}/api/v1/auth/login", server.base))
        .json(&json!({ "username": username, "password": "relaypass456" }))
        .send()
        .await
        .expect("member login request");
    assert_eq!(login.status(), StatusCode::OK, "member login failed");
    let body: Value = login.json().await.expect("member login json");
    let token = body["token"].as_str().expect("member token").to_string();
    (user_id, token)
}

#[tokio::test]
async fn relay_gateway_blocks_unauth_forged_headers_and_rbac_violations_with_zero_host_forwards() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let (op_id, operator) =
        create_member_with_groups(&server, &owner, "sec-op", "operator", vec!["team-a"]).await;
    let (_viewer_id, viewer) =
        create_member_with_groups(&server, &owner, "sec-viewer", "viewer", vec!["team-a"]).await;

    // Seed two profiles in different groups via team sync API.
    for (id, group) in [("prof-team-a", "team-a"), ("prof-team-b", "team-b")] {
        let put = server
            .client
            .put(format!("{}/api/v1/sync/profiles/{id}", server.base))
            .bearer_auth(&owner)
            .json(&json!({
                "group": group,
                "expectedRevision": 0,
                "encryptedMetadata": "enc-meta",
            }))
            .send()
            .await
            .expect("seed profile");
        assert_eq!(put.status(), StatusCode::OK, "seed {id} failed");
    }

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "sec-host",
        recorded.clone(),
        ws_frames.clone(),
        up_bin,
        0,
        0,
    )
    .await;

    // Wait for host registration via discovery.
    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // 1) Unauthenticated requests to API, login endpoint, ADB, overview, and WS must return 401.
    for path in [
        "/relay/sec-host/remote/api/overview",
        "/relay/sec-host/remote/api/adb",
        "/relay/sec-host/remote/api/shell",
        "/relay/sec-host/remote/api/login",
    ] {
        let resp = server.get(path).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "expected 401 for {path}");
    }
    let bad_bearer_login_page = server
        .client
        .get(format!("{}/relay/sec-host/remote", server.base))
        .bearer_auth("invalid-token")
        .send()
        .await
        .expect("bad bearer on static page");
    assert_eq!(bad_bearer_login_page.status(), StatusCode::UNAUTHORIZED);

    for ws_path in [
        "/relay/sec-host/remote/ws/adb",
        "/relay/sec-host/remote/ws/shell",
        "/relay/sec-host/remote/ws/edge/EDGE1/touch?hostId=edge-a",
        "/relay/sec-host/remote/ws/screencast/prof-team-a",
    ] {
        let status = connect_ws_with_headers(&server.addr, ws_path, &[])
            .await
            .expect_err("unauth WS must fail");
        assert_eq!(status, 401, "expected 401 WS for {ws_path}");
    }

    // 2) Viewer forbidden from writes, K30 write proxy, and touch WS -> 403.
    for (method, path) in [
        (reqwest::Method::POST, "/relay/sec-host/remote/api/edge/instances/EDGE1/proxy?hostId=edge-a"),
        (reqwest::Method::PUT, "/relay/sec-host/remote/api/profiles/prof-team-a/launch"),
        (reqwest::Method::PATCH, "/relay/sec-host/remote/api/edge/instances/EDGE1?hostId=edge-a"),
        (reqwest::Method::DELETE, "/relay/sec-host/remote/api/profiles/prof-team-a"),
    ] {
        let resp = server
            .client
            .request(method.clone(), format!("{}{path}", server.base))
            .bearer_auth(&viewer)
            .json(&json!({"action": "write"}))
            .send()
            .await
            .expect("viewer write");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "viewer {method} {path}");
    }
    assert_eq!(
        connect_ws_with_token(
            &server.addr,
            "/relay/sec-host/remote/ws/edge/EDGE1/touch?hostId=edge-a",
            &viewer
        )
        .await
        .expect_err("viewer touch WS must be forbidden"),
        403
    );

    // 3) Viewer & operator forbidden from /shell, /adb, encoded variants (HTTP & WS) -> 403.
    for role_token in [&viewer, &operator] {
        for path in [
            "/relay/sec-host/remote/api/shell",
            "/relay/sec-host/remote/api/adb",
            "/relay/sec-host/remote/api/%61%64%62",
            "/relay/sec-host/remote/api/edge/instances/EDGE1/adb_exec?hostId=edge-a",
            "/relay/sec-host/remote/api/edge/instances/EDGE1/adb-shell?hostId=edge-a",
        ] {
            let resp = server
                .client
                .get(format!("{}{path}", server.base))
                .bearer_auth(role_token)
                .send()
                .await
                .expect("non-admin shell/adb http");
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "path={path}");
        }
        for ws_path in [
            "/relay/sec-host/remote/ws/shell",
            "/relay/sec-host/remote/ws/adb",
            "/relay/sec-host/remote/ws/%61%64%62",
        ] {
            assert_eq!(
                connect_ws_with_token(&server.addr, ws_path, role_token)
                    .await
                    .expect_err("non-admin shell/adb ws must be forbidden"),
                403,
                "ws_path={ws_path}"
            );
        }
    }

    // 4) Cross-group profile / query / unshared edge hostId -> 403.
    for path in [
        "/relay/sec-host/remote/api/profiles/prof-team-b/launch",
        "/relay/sec-host/remote/api/profiles/unshared-local-id/launch",
        "/relay/sec-host/remote/api/overview?group=team-b",
        "/relay/sec-host/remote/api/edge/host/status?hostId=edge-unshared",
    ] {
        let resp = server
            .client
            .get(format!("{}{path}", server.base))
            .bearer_auth(&operator)
            .send()
            .await
            .expect("cross-group http");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "cross-group path={path}");
    }
    assert_eq!(
        connect_ws_with_token(
            &server.addr,
            "/relay/sec-host/remote/ws/screencast/prof-team-b",
            &operator
        )
        .await
        .expect_err("cross-group screencast ws must be forbidden"),
        403
    );

    // Zero illegal requests or WS upgrades reached the mock host!
    assert_eq!(recorded.lock().unwrap().len(), 0, "illegal HTTP leaked to host");
    assert_eq!(ws_frames.lock().unwrap().len(), 0, "illegal WS leaked to host");

    // 5) Allowed operator call strips forged x-xiya-team-* and x-xiya-relay-* headers and injects verified identity.
    let ok = server
        .client
        .get(format!("{}/relay/sec-host/remote/api/overview?group=team-a", server.base))
        .bearer_auth(&operator)
        .header("x-xiya-team-role", "owner")
        .header("x-xiya-team-username", "forged-owner")
        .header("x-xiya-team-user-id", "forged-id")
        .header("x-xiya-relay-via", "1")
        .header("x-xiya-relay-internal", "forged-secret")
        .send()
        .await
        .expect("allowed operator overview");
    assert_eq!(ok.status(), StatusCode::OK);
    let forwarded = recorded.lock().unwrap().clone();
    assert_eq!(forwarded.len(), 1);
    let headers = &forwarded[0]["headers"];
    assert_eq!(headers["x-xiya-team-role"], "operator");
    assert_eq!(headers["x-xiya-team-username"], "sec-op");
    assert_eq!(headers["x-xiya-team-user-id"], op_id);
    assert!(headers.get("authorization").is_none());
    assert!(headers.get("x-xiya-relay-via").is_none());
    assert!(headers.get("x-xiya-relay-internal").is_none());

    host.abort();
}

#[tokio::test]
async fn relay_ws_bin_v2_50_frame_zero_delay_burst_lossless() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "burst-host",
        recorded,
        ws_frames,
        up_bin,
        50,
        0,
    )
    .await;

    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let mut ws = connect_ws_with_token(
        &server.addr,
        "/relay/burst-host/remote/ws/edge/EDGE1/touch?hostId=edge-a",
        &owner,
    )
    .await
    .expect("ordered relay ws connect");
    let mut received = Vec::with_capacity(50);
    for _ in 0..50 {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("ordered burst frame timeout")
            .expect("ordered burst closed early")
            .expect("ordered burst ws error");
        match msg {
            Message::Binary(data) => received.push(String::from_utf8_lossy(&data).to_string()),
            other => panic!("expected ordered binary frame, got {other:?}"),
        }
    }
    let expected: Vec<String> = (1..=50).map(|n| format!("ordered-{n}")).collect();
    assert_eq!(received, expected, "expected 50/50 strictly ordered zero-loss frames");
    host.abort();
}

#[tokio::test]
async fn relay_ws_bin_v2_300x64kib_slow_consumer_triggers_1013() {
    let server = TestServer::start().await;
    let owner = server.login_owner().await;
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let ws_frames = Arc::new(Mutex::new(Vec::new()));
    let up_bin = Arc::new(Mutex::new(Vec::new()));
    // 300 * 64 KiB = 19.2 MiB, exceeding ORDERED_MAX_FRAMES (256) and ORDERED_MAX_BYTES (8 MiB).
    let host = spawn_shared_edge_host(
        &server.addr,
        &owner,
        "slow-300-host",
        recorded,
        ws_frames,
        up_bin,
        300,
        64 * 1024,
    )
    .await;

    let discovery_url = format!("{}/api/v1/relay/edge/hosts", server.base);
    for _ in 0..60 {
        let response = server
            .client
            .get(&discovery_url)
            .bearer_auth(&owner)
            .send()
            .await
            .expect("discovery");
        if response.status() == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let mut slow_ws = connect_ws_with_token(
        &server.addr,
        "/relay/slow-300-host/remote/ws/edge/EDGE1/touch?hostId=edge-a",
        &owner,
    )
    .await
    .expect("slow relay ws connect");

    // Pause reader while host floods 300 x 64 KiB frames.
    tokio::time::sleep(Duration::from_secs(6)).await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut close_seen = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, slow_ws.next()).await {
            Ok(Some(Ok(Message::Close(frame)))) => {
                close_seen = Some(frame);
                break;
            }
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(_))) | Ok(None) => break,
            Err(_) => break,
        }
    }
    let close = close_seen
        .expect("expected WS Close frame on slow consumer")
        .expect("expected close code and reason");
    assert_eq!(u16::from(close.code), 1013, "expected WS 1013 Try Again Later");
    assert!(
        close.reason.to_string().contains("ordered_stream_slow"),
        "unexpected close reason: {}",
        close.reason
    );
    host.abort();
}
