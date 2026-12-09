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
