//! K30 模块单元测试 — 使用本地 axum mock server 验证协议、错误码与关键业务流。
#![cfg(test)]

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use axum::Router;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

use super::*;
use crate::models::ProxyConfig;
use super::client::K30Client;

// ------------------------- 测试辅助 -------------------------

async fn spawn_mock(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock listener");
    let addr = listener.local_addr().expect("mock local_addr");
    tokio::spawn(async move {
        // 关闭时忽略错误,避免测试结束时的噪声
        let _ = axum::serve(listener, router).await;
    });
    format!("http://{}", addr)
}

fn ok_envelope() -> serde_json::Value {
    serde_json::json!({ "code": 200, "data": null, "msg": "success" })
}

fn simple_proxy() -> K30ProxyRequest {
    K30ProxyRequest {
        name: None,
        proxy_type: Some("socks5".to_string()),
        server: Some("1.2.3.4".to_string()),
        port: Some(1080),
        proxy_url: None,
        extra: None,
        transit: None,
        bypass_ip_list: vec![],
        bypass_domain_list: vec![],
        rules: vec![],
        udp_disabled: None,
    }
}

// ------------------------- 1. normalize_base_url -------------------------

#[test]
fn normalize_base_url_rejects_empty() {
    let err = normalize_base_url("").expect_err("应拒绝空字符串");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

#[test]
fn normalize_base_url_rejects_non_http_scheme() {
    let err = normalize_base_url("ftp://example.com").expect_err("应拒绝 ftp scheme");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    let err = normalize_base_url("ws://example.com").expect_err("应拒绝 ws scheme");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

#[test]
fn normalize_base_url_rejects_userinfo() {
    let err = normalize_base_url("http://user:pass@example.com:8080")
        .expect_err("应拒绝带 userinfo 的 URL");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

#[test]
fn normalize_base_url_trims_trailing_slashes() {
    let url = normalize_base_url("http://example.com:8080///").expect("合法 URL");
    assert_eq!(url, "http://example.com:8080");

    let url2 = normalize_base_url("https://k30.lan/").expect("合法 URL");
    assert_eq!(url2, "https://k30.lan");
}

// ------------------------- 2. validate_db_id -------------------------

#[test]
fn validate_db_id_accepts_valid() {
    assert!(validate_db_id("abc123").is_ok());
    assert!(validate_db_id("inst_001").is_ok());
    assert!(validate_db_id("A-B-C.1").is_ok());
}

#[test]
fn validate_db_id_rejects_traversal() {
    let err = validate_db_id("../secret").expect_err("应拒绝路径穿越");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    let err = validate_db_id("/etc/passwd").expect_err("应拒绝绝对路径");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    let err = validate_db_id("").expect_err("应拒绝空字符串");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

// ------------------------- 3. proxy_config_to_k30_request -------------------------

#[test]
fn proxy_config_to_k30_request_single_hop_socks5() {
    let exit = ProxyConfig {
        id: "p1".to_string(),
        label: "us-exit".to_string(),
        proxy_type: "socks5".to_string(),
        host: "1.2.3.4".to_string(),
        port: 1080,
        username: "user1".to_string(),
        password: "pass1".to_string(),
        expected_country: "US".to_string(),
        last_check: None,
    };
    let req = proxy_config_to_k30_request(&exit, None, vec![], vec![]).expect("合法配置");
    assert_eq!(req.proxy_type.as_deref(), Some("socks5"));
    assert_eq!(req.server.as_deref(), Some("1.2.3.4"));
    assert_eq!(req.port, Some(1080));

    let extra = req.extra.expect("extra 必须存在");
    assert_eq!(extra.get("username").and_then(|v| v.as_str()), Some("user1"));
    assert_eq!(extra.get("password").and_then(|v| v.as_str()), Some("pass1"));
    assert!(req.transit.is_none(), "无 transit 时 transit 应为 None");
}

#[test]
fn proxy_config_to_k30_request_chained() {
    let exit = ProxyConfig {
        id: "p1".to_string(),
        label: "us-exit".to_string(),
        proxy_type: "socks5".to_string(),
        host: "1.2.3.4".to_string(),
        port: 1080,
        username: "u1".to_string(),
        password: "p1".to_string(),
        expected_country: "US".to_string(),
        last_check: None,
    };
    let transit = ProxyConfig {
        id: "p2".to_string(),
        label: "hk-relay".to_string(),
        proxy_type: "socks5".to_string(),
        host: "5.6.7.8".to_string(),
        port: 1080,
        username: "u2".to_string(),
        password: "p2".to_string(),
        expected_country: "HK".to_string(),
        last_check: None,
    };
    let req = proxy_config_to_k30_request(&exit, Some(&transit), vec![], vec![])
        .expect("合法链式配置");
    let t = req.transit.expect("链式代理必须带 transit");
    assert_eq!(t.server, "5.6.7.8");
    assert_eq!(t.port, 1080);
    assert_eq!(t.proxy_type, "socks5");
    let extra = t.extra.expect("transit extra 必须存在");
    assert_eq!(extra.get("username").and_then(|v| v.as_str()), Some("u2"));
    assert_eq!(extra.get("password").and_then(|v| v.as_str()), Some("p2"));
}

// ------------------------- 4. redact_* -------------------------

#[test]
fn redact_proxy_url_masks_password() {
    let redacted = redact_proxy_url("socks5://user:supersecret@1.2.3.4:1080");
    assert!(
        !redacted.contains("supersecret"),
        "原始密码泄露: {}",
        redacted
    );
    assert!(
        redacted.contains("1.2.3.4:1080"),
        "主机端口应保留: {}",
        redacted
    );
}

#[test]
fn redact_proxy_url_masks_uuid_secret() {
    let raw = "socks5://user:12345678-1234-1234-1234-123456789abc@1.2.3.4:1080";
    let redacted = redact_proxy_url(raw);
    assert!(
        !redacted.contains("12345678-1234-1234-1234-123456789abc"),
        "UUID 形式的 secret 泄露: {}",
        redacted
    );
}

#[test]
fn redact_proxy_request_masks_password() {
    let mut extra = serde_json::Map::new();
    extra.insert("username".to_string(), serde_json::json!("user"));
    extra.insert("password".to_string(), serde_json::json!("topsecretpw"));
    let req = K30ProxyRequest {
        name: Some("测试代理".to_string()),
        proxy_type: Some("socks5".to_string()),
        server: Some("1.2.3.4".to_string()),
        port: Some(1080),
        proxy_url: None,
        extra: Some(extra),
        transit: None,
        bypass_ip_list: vec![],
        bypass_domain_list: vec![],
        rules: vec![],
        udp_disabled: None,
    };
    let redacted = redact_proxy_request(&req);
    let s = serde_json::to_string(&redacted).expect("序列化 redacted 结果");
    assert!(!s.contains("topsecretpw"), "请求密码泄露: {}", s);
}

// ------------------------- 5. heartbeat OK -------------------------

#[tokio::test]
async fn heartbeat_ok() {
    let router = Router::new().fallback(|| async { Json(ok_envelope()) });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let res = client.heartbeat().await;
    assert!(res.is_ok(), "heartbeat 失败: {:?}", res);
}

// ------------------------- 6. list_images null data -------------------------

#[tokio::test]
async fn list_images_handles_null_data() {
    let router = Router::new().fallback(|| async {
        Json(serde_json::json!({ "code": 200, "data": null, "msg": "success" }))
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let images = client
        .list_images()
        .await
        .expect("data=null 应作为空集合处理");
    assert!(images.is_empty(), "空数据应返回空 Vec");
}

// ------------------------- 7. business error -------------------------

#[tokio::test]
async fn business_error_returns_api_business_error() {
    let router = Router::new().fallback(|| async {
        Json(serde_json::json!({ "code": 500, "msg": "boom" }))
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client.heartbeat().await.expect_err("应返回业务错误");
    assert_eq!(err.code, K30ErrorCode::ApiBusinessError);
    assert_eq!(err.api_code, Some(500));
}

// ------------------------- 8. proxy_set 409 legacy conflict -------------------------

#[tokio::test]
async fn proxy_set_409_legacy_conflict() {
    let router = Router::new().fallback(|| async {
        (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "code": 409, "msg": "legacy proxy in use" })),
        )
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .proxy_set("EDGE_1", &simple_proxy())
        .await
        .expect_err("应返回 legacy 冲突错误");
    assert_eq!(err.code, K30ErrorCode::LegacyProxyConflict);
}

// ------------------------- 9. switch_from_legacy_proxy order -------------------------

#[tokio::test]
async fn switch_from_legacy_proxy_hits_proxy_stop_then_cbs_proxy_set() {
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let order_for_state = order.clone();

    async fn handle_all(
        State(order): State<Arc<Mutex<Vec<String>>>>,
        req: Request,
    ) -> impl IntoResponse {
        let path = req.uri().path().to_string();
        order.lock().expect("order mutex").push(path);
        Json(ok_envelope())
    }

    let router = Router::new()
        .fallback(handle_all)
        .with_state(order_for_state);

    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    client
        .switch_from_legacy_proxy("EDGE_1", &simple_proxy())
        .await
        .expect("切换代理应成功");

    let recorded = order.lock().expect("order mutex").clone();
    assert_eq!(recorded.len(), 2, "应恰好 2 次调用, 实际: {:?}", recorded);
    assert!(
        recorded[0].contains("proxy_stop"),
        "首次调用应为 proxy_stop, 实际: {}",
        recorded[0]
    );
    assert!(
        recorded[1].contains("cbs_proxy_set"),
        "第二次调用应为 cbs_proxy_set, 实际: {}",
        recorded[1]
    );
}

// ------------------------- 10. control_forward traversal -------------------------

#[tokio::test]
async fn control_forward_rejects_traversal() {
    let router = Router::new().fallback(|| async { Json(ok_envelope()) });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .control_forward("EDGE_1", "GET", "../secret", None)
        .await
        .expect_err("应拒绝路径穿越");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

// ------------------------- 11. unreachable -> Network -------------------------

#[tokio::test]
async fn unreachable_returns_network_error() {
    // 端口 1 通常未监听,用于触发连接失败类网络错误
    let client = K30Client::new("http://127.0.0.1:1").expect("构建 client");

    let err = client.heartbeat().await.expect_err("应返回网络错误");
    assert_eq!(err.code, K30ErrorCode::Network);
}

// ------------------------- 12. screenshot_data_url -------------------------

#[tokio::test]
async fn screenshot_data_url_encodes_png() {
    // 合法 PNG 头 + 少量伪造字节即可验证编码路径
    let png_bytes: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52,
    ];
    let bytes_for_handler = png_bytes.clone();

    let router = Router::new().fallback(move || {
        let bytes = bytes_for_handler.clone();
        async move { (StatusCode::OK, [("content-type", "image/png")], bytes) }
    });

    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let resp = client
        .screenshot_data_url("valid_id")
        .await
        .expect("截图应成功");

    let data_url = resp.get("dataUrl").and_then(serde_json::Value::as_str).unwrap_or("");
    assert!(
        data_url.starts_with("data:image/png;base64,"),
        "应以 data URL 前缀开头, 实际: {}",
        data_url
    );
    let b64_part = data_url.trim_start_matches("data:image/png;base64,");
    assert!(!b64_part.is_empty(), "base64 部分不能为空");
    // PNG magic 的 base64 前缀固定为 iVBORw0KGgo
    assert!(
        b64_part.starts_with("iVBORw0KGgo"),
        "base64 应包含 PNG magic, 实际前缀: {}",
        &b64_part[..b64_part.len().min(16)]
    );
}

#[tokio::test]
async fn batch_ops_validate_inputs_and_hit_expected_endpoints() {
    use axum::routing::post;
    use axum::Json;

    let router = Router::new()
        .route(
            "/android_api/v1/shell/{db_id}",
            post(|Json(body): Json<serde_json::Value>| async move {
                assert!(body.get("cmd").and_then(|v| v.as_str()).is_some());
                Json(serde_json::json!({ "code": 200, "msg": "ok" }))
            }),
        )
        .route(
            "/android_api/v1/gps_inject/{db_id}",
            post(|Json(body): Json<serde_json::Value>| async move {
                assert!(body.get("latitude").is_some() && body.get("longitude").is_some());
                Json(serde_json::json!({ "code": 200, "msg": "ok" }))
            }),
        )
        .route(
            "/android_api/v1/install_apk_from_url_batch",
            post(|Json(body): Json<serde_json::Value>| async move {
                assert_eq!(body["db_ids"], "ID1,ID2");
                Json(serde_json::json!({ "code": 200, "data": { "list": [] } }))
            }),
        )
        .route(
            "/android_api/v1/upload_file_from_url_batch",
            post(|Json(body): Json<serde_json::Value>| async move {
                assert_eq!(body["path"], "/storage/emulated/0/Download");
                Json(serde_json::json!({ "code": 200, "data": { "list": [] } }))
            }),
        )
        .route(
            "/container_api/v1/update_user_prop",
            post(|Json(body): Json<serde_json::Value>| async move {
                assert!(body.get("user_prop").and_then(|v| v.as_str()).is_some());
                Json(serde_json::json!({ "code": 200, "msg": "ok" }))
            }),
        );

    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let ids = vec!["ID1".to_string(), "ID2".to_string()];

    assert!(client.exec_shell("ID1", "pm list packages -3").await.is_ok());
    assert!(client.exec_shell("ID1", "  ").await.is_err());

    assert!(client
        .gps_inject("ID1", &serde_json::json!({ "latitude": 1.35, "longitude": 103.82 }))
        .await
        .is_ok());
    assert!(client
        .gps_inject("ID1", &serde_json::json!({ "latitude": 1.35 }))
        .await
        .is_err());

    assert!(client
        .install_apk_from_url_batch(&ids, "https://example.com/app.apk")
        .await
        .is_ok());
    assert!(client
        .install_apk_from_url_batch(&ids, "file:///tmp/a.apk")
        .await
        .is_err());

    assert!(client
        .upload_file_from_url_batch(&ids, "https://example.com/file.zip", None)
        .await
        .is_ok());
    assert!(client
        .update_user_prop(
            &ids,
            &serde_json::json!({ "persist.sys.timezone": "Asia/Singapore" }),
            false,
        )
        .await
        .is_ok());
}

#[test]
fn sanitize_instance_and_proxy_url_cover_new_schemes_and_adi_pass() {
    use super::models::sanitize_instance_json;

    assert_eq!(redact_proxy_url("ssr://c2VjcmV0"), "ssr://***REDACTED***");
    assert_eq!(
        redact_proxy_url("hysteria2://secret@example.com:443#JP"),
        "hysteria2://***REDACTED***"
    );
    assert_eq!(
        redact_proxy_url("hy2://secret@example.com:443#JP"),
        "hy2://***REDACTED***"
    );
    assert_eq!(
        redact_proxy_url("anytls://secret@example.com:7001#JP"),
        "anytls://***REDACTED***"
    );

    let raw = serde_json::json!({
        "db_id": "EDGE1",
        "adi_pass": "should-strip",
        "adiPass": "should-strip-2",
        "s5_text": "socks5://u:p@1.2.3.4:1080",
        "proxy_config": { "password": "secret" }
    });
    let cleaned = sanitize_instance_json(&raw);
    assert!(cleaned.get("adi_pass").is_none());
    assert!(cleaned.get("adiPass").is_none());
    assert!(cleaned.get("s5_text").is_none());
    assert_eq!(cleaned["proxy_config"]["password"], "***REDACTED***");
}

#[tokio::test]
async fn control_forward_rejects_encoded_traversal() {
    let client = K30Client::new("http://127.0.0.1:1").expect("构建 client");
    assert!(client
        .control_forward("EDGE1", "GET", "base/%2e%2e/secret", None)
        .await
        .is_err());
    assert!(client
        .control_forward("EDGE1", "GET", "base/%5c/secret", None)
        .await
        .is_err());
}
