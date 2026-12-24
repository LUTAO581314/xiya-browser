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
        udp: None,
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
        relay: None,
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
        relay: None,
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
        relay: None,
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
        udp: None,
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
        recorded[0].ends_with("/proxy_stop/EDGE_1"),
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

// ------------------------- 13. K30 代理请求体：双形态 + transit type -------------------------

#[test]
fn transit_serializes_type_field_and_accepts_legacy_proxy_type() {
    let transit = K30ProxyTransit {
        name: Some("relay".to_string()),
        proxy_type: "socks5".to_string(),
        server: "5.6.7.8".to_string(),
        port: 1080,
        extra: None,
    };
    let value = serde_json::to_value(&transit).expect("序列化 transit");
    let obj = value.as_object().expect("transit 应为 JSON 对象");
    assert_eq!(obj.get("type").and_then(|v| v.as_str()), Some("socks5"));
    assert!(obj.get("proxyType").is_none(), "transit 不得输出 proxyType: {value}");
    let serialized = serde_json::to_string(&transit).expect("序列化 transit 字符串");
    assert!(serialized.contains("\"type\":\"socks5\""));
    assert!(!serialized.contains("proxyType"));

    let from_type: K30ProxyTransit = serde_json::from_value(serde_json::json!({
        "name": "relay", "type": "socks5", "server": "5.6.7.8", "port": 1080
    }))
    .expect("反序列化 type");
    assert_eq!(from_type.proxy_type, "socks5");
    let from_legacy: K30ProxyTransit = serde_json::from_value(serde_json::json!({
        "name": "relay", "proxyType": "socks5", "server": "5.6.7.8", "port": 1080
    }))
    .expect("反序列化旧字段 proxyType");
    assert_eq!(from_legacy.proxy_type, "socks5");
}

#[test]
fn proxy_set_body_contains_modern_and_legacy_dual_shape() {
    let mut extra = serde_json::Map::new();
    extra.insert("uuid".to_string(), serde_json::json!("11111111-2222-3333-4444-555555555555"));
    extra.insert("flow".to_string(), serde_json::json!("xtls-rprx-vision"));
    extra.insert("tls".to_string(), serde_json::json!(true));
    extra.insert("servername".to_string(), serde_json::json!("example.com"));
    extra.insert("network".to_string(), serde_json::json!("tcp"));
    // 受保护字段即便出现在 extra 中也不得覆盖顶层现代/兼容字段
    extra.insert("server".to_string(), serde_json::json!("should-not-overwrite"));
    extra.insert("port".to_string(), serde_json::json!(1));
    extra.insert("proxyType".to_string(), serde_json::json!("trojan"));
    extra.insert("name".to_string(), serde_json::json!("evil"));
    extra.insert("type".to_string(), serde_json::json!("trojan"));
    extra.insert("proxyName".to_string(), serde_json::json!("trojan"));
    extra.insert("ip".to_string(), serde_json::json!("198.51.100.99"));
    extra.insert("nodes".to_string(), serde_json::json!(["bad"]));

    let req = K30ProxyRequest {
        name: Some("node-1".to_string()),
        proxy_type: Some("vless".to_string()),
        server: Some("203.0.113.10".to_string()),
        port: Some(443),
        proxy_url: None,
        udp: None,
        extra: Some(extra),
        transit: Some(K30ProxyTransit {
            name: Some("relay".to_string()),
            proxy_type: "socks5".to_string(),
            server: "198.51.100.5".to_string(),
            port: 1080,
            extra: None,
        }),
        bypass_ip_list: vec!["192.168.1.0/24".to_string()],
        bypass_domain_list: vec![],
        rules: vec![],
        udp_disabled: None,
    };

    let body = build_k30_proxy_set_body(&req).expect("构造代理请求体");
    // 现代字段保留且不被 extra 覆盖
    assert_eq!(body["name"], "node-1");
    assert_eq!(body["proxyType"], "vless");
    assert_eq!(body["server"], "203.0.113.10");
    assert_eq!(body["port"], 443);
    // 兼容顶层字段
    assert_eq!(body["proxyName"], "vless");
    assert_eq!(body["type"], "vless");
    assert_eq!(body["ip"], "203.0.113.10");
    assert_eq!(body["udp"], true);
    assert_eq!(body["udpDisabled"], false);
    // extra 保留 + 展平到顶层
    assert_eq!(body["extra"]["uuid"], "11111111-2222-3333-4444-555555555555");
    assert_eq!(body["uuid"], "11111111-2222-3333-4444-555555555555");
    assert_eq!(body["flow"], "xtls-rprx-vision");
    assert_eq!(body["tls"], true);
    assert_eq!(body["servername"], "example.com");
    assert_eq!(body["network"], "tcp");
    // transit 保持 type 字段
    assert_eq!(body["transit"]["type"], "socks5");
    assert_eq!(body["transit"]["server"], "198.51.100.5");
    assert!(body["transit"].get("proxyType").is_none());
    assert_eq!(body["bypassIpList"][0], "192.168.1.0/24");
    // 与顶层保留字段冲突的 extra 键被剔除，不会污染嵌套 extra
    assert!(body["extra"].get("server").is_none());
    assert!(body["extra"].get("port").is_none());
    assert!(body["extra"].get("proxyType").is_none());
    assert!(body["extra"].get("name").is_none());
    assert!(body["extra"].get("type").is_none());
    assert!(body["extra"].get("proxyName").is_none());
    assert!(body["extra"].get("ip").is_none());
    assert!(body["extra"].get("nodes").is_none());
    // transit 链式请求：nodes 顺序为 [transit, exit]，exit 位于末尾
    assert_eq!(body["nodes"].as_array().map(Vec::len), Some(2));
    let transit_node = &body["nodes"][0];
    assert_eq!(transit_node["name"], "relay");
    assert_eq!(transit_node["server"], "198.51.100.5");
    assert_eq!(transit_node["port"], 1080);
    assert_eq!(transit_node["type"], "socks5");
    // exit 节点兼容字段
    let node = &body["nodes"][1];
    assert_eq!(node["name"], "node-1");
    assert_eq!(node["ip"], "203.0.113.10");
    assert_eq!(node["server"], "203.0.113.10");
    assert_eq!(node["port"], 443);
    assert_eq!(node["proxyName"], "vless");
    assert_eq!(node["type"], "vless");
    assert_eq!(node["uuid"], "11111111-2222-3333-4444-555555555555");
    assert_eq!(node["flow"], "xtls-rprx-vision");
    assert_eq!(node["tls"], true);
    assert_eq!(node["servername"], "example.com");
    assert_eq!(node["network"], "tcp");

    // 仅 proxyUrl 模式不伪造 nodes / legacy 字段
    let url_req =
        parse_proxy_uri_to_request("socks5://user:pass@1.2.3.4:1080", Some("p".to_string()))
            .expect("解析 proxyUrl");
    let url_body = build_k30_proxy_set_body(&url_req).expect("构造 proxyUrl 请求体");
    assert_eq!(url_body["proxyUrl"], "socks5://user:pass@1.2.3.4:1080");
    assert!(url_body.get("nodes").is_none());
    assert!(url_body.get("type").is_none());
    assert!(url_body.get("proxyName").is_none());
}

#[test]
fn proxy_set_body_shadowsocks_legacy_compat_and_extra_sanitization() {
    use serde_json::Value;

    let mut extra = serde_json::Map::new();
    extra.insert("method".to_string(), serde_json::json!("aes-256-gcm"));
    extra.insert("password".to_string(), serde_json::json!("secret"));
    extra.insert("udp".to_string(), serde_json::json!(true));
    extra.insert("flow".to_string(), serde_json::json!("null"));
    extra.insert("sni".to_string(), serde_json::json!(""));
    extra.insert("tls".to_string(), serde_json::Value::Null);
    extra.insert("plugin".to_string(), serde_json::json!(" undefined "));
    extra.insert("only-spaces".to_string(), serde_json::json!("   "));
    extra.insert("server".to_string(), serde_json::json!("should-not-overwrite"));
    extra.insert(
        "reality-opts".to_string(),
        serde_json::json!({
            "public-key": "pubkey-value",
            "short-id": null,
            "empty": "undefined",
            "blank": "  ",
            "nested": { "keep": "yes", "drop": "null" }
        }),
    );
    extra.insert(
        "alpn".to_string(),
        serde_json::json!(["h2", null, "", "undefined", "http/1.1"]),
    );

    let req = K30ProxyRequest {
        name: Some("ss-node".to_string()),
        proxy_type: Some("ss".to_string()),
        server: Some("203.0.113.20".to_string()),
        port: Some(8388),
        proxy_url: None,
        udp: None,
        extra: Some(extra),
        transit: None,
        bypass_ip_list: vec![],
        bypass_domain_list: vec![],
        rules: vec![],
        udp_disabled: None,
    };
    let body = build_k30_proxy_set_body(&req).expect("构造 SS 代理请求体");

    // 现代 proxyType 保持请求原值；旧版兼容字段镜像实机已验证的 SS 形态
    assert_eq!(body["proxyType"], "ss");
    assert_eq!(body["type"], "ss");
    assert_eq!(body["proxyName"], "shadowsocks");
    assert_eq!(body["name"], "ss-node");
    assert_eq!(body["server"], "203.0.113.20");
    assert_eq!(body["ip"], "203.0.113.20");
    assert_eq!(body["port"], 8388);
    assert_eq!(body["udp"], true);
    assert_eq!(body["udpDisabled"], false);

    let node = &body["nodes"][0];
    assert_eq!(node["name"], "ss-node");
    assert_eq!(node["ip"], "203.0.113.20");
    assert_eq!(node["server"], "203.0.113.20");
    assert_eq!(node["port"], 8388);
    assert_eq!(node["type"], "ss");
    assert_eq!(node["proxyName"], "shadowsocks");

    // extra：空值（null/空串/空白/"null"/"undefined"）在顶层与嵌套结构中被递归剔除
    let extra_out = body["extra"].as_object().expect("extra 对象");
    assert_eq!(extra_out.get("method").and_then(Value::as_str), Some("aes-256-gcm"));
    assert_eq!(extra_out.get("password").and_then(Value::as_str), Some("secret"));
    for dropped in ["udp", "flow", "sni", "tls", "plugin", "only-spaces", "server"] {
        assert!(!extra_out.contains_key(dropped), "extra 应剔除键 {dropped}: {extra_out:?}");
    }
    let reality = extra_out
        .get("reality-opts")
        .and_then(Value::as_object)
        .expect("嵌套 reality-opts");
    assert_eq!(reality.get("public-key").and_then(Value::as_str), Some("pubkey-value"));
    assert!(!reality.contains_key("short-id"));
    assert!(!reality.contains_key("empty"));
    assert!(!reality.contains_key("blank"));
    let nested = reality.get("nested").and_then(Value::as_object).expect("嵌套对象");
    assert_eq!(nested.get("keep").and_then(Value::as_str), Some("yes"));
    assert!(!nested.contains_key("drop"));
    assert_eq!(
        extra_out.get("alpn"),
        Some(&serde_json::json!(["h2", "http/1.1"]))
    );

    // 清理后的 extra 展平到顶层与 nodes[0]
    assert_eq!(body["method"], "aes-256-gcm");
    assert_eq!(body["password"], "secret");
    assert_eq!(body["reality-opts"]["public-key"], "pubkey-value");
    assert_eq!(body["alpn"], serde_json::json!(["h2", "http/1.1"]));
    assert!(body.get("flow").is_none());
    assert!(body.get("sni").is_none());
    assert!(body.get("tls").is_none());
    assert!(body.get("plugin").is_none());
    assert_eq!(body["server"], "203.0.113.20", "顶层 server 不得被 extra 覆盖");
    assert_eq!(node["method"], "aes-256-gcm");
    assert_eq!(node["password"], "secret");
    assert_eq!(node["reality-opts"]["public-key"], "pubkey-value");
    assert!(node.get("flow").is_none());
    assert!(node.get("sni").is_none());
    assert!(node.get("server").and_then(Value::as_str) == Some("203.0.113.20"));

    // 请求使用 "shadowsocks" 时：现代 proxyType 保持 "shadowsocks"，旧版兼容字段仍为 type=ss / proxyName=shadowsocks
    let req_shadowsocks = K30ProxyRequest {
        proxy_type: Some("shadowsocks".to_string()),
        ..req
    };
    let body_shadowsocks =
        build_k30_proxy_set_body(&req_shadowsocks).expect("构造 shadowsocks 请求体");
    assert_eq!(body_shadowsocks["proxyType"], "shadowsocks");
    assert_eq!(body_shadowsocks["type"], "ss");
    assert_eq!(body_shadowsocks["proxyName"], "shadowsocks");
    assert_eq!(body_shadowsocks["nodes"][0]["type"], "ss");
    assert_eq!(body_shadowsocks["nodes"][0]["proxyName"], "shadowsocks");
}

#[test]
fn proxy_set_body_drops_extra_when_all_values_blank() {
    let mut extra = serde_json::Map::new();
    extra.insert("uuid".to_string(), serde_json::json!("null"));
    extra.insert("flow".to_string(), serde_json::json!("null"));
    extra.insert("tls".to_string(), serde_json::Value::Null);
    let req = K30ProxyRequest {
        name: Some("vless-node".to_string()),
        proxy_type: Some("vless".to_string()),
        server: Some("203.0.113.30".to_string()),
        port: Some(443),
        extra: Some(extra),
        ..Default::default()
    };
    let body = build_k30_proxy_set_body(&req).expect("构造请求体");
    assert!(body.get("extra").is_none(), "extra 全空时应省略: {body}");
    assert!(body.get("uuid").is_none());
    assert!(body.get("flow").is_none());
    assert!(body.get("tls").is_none());
    assert_eq!(body["nodes"][0]["type"], "vless");
    assert_eq!(body["nodes"][0]["proxyName"], "vless");
}

#[test]
fn proxy_set_body_socks_http_auth_sets_account_and_redacts_password() {
    for proxy_type in ["socks5", "http"] {
        let mut extra = serde_json::Map::new();
        extra.insert("username".to_string(), serde_json::json!("proxy-user"));
        extra.insert("password".to_string(), serde_json::json!("super-secret-pass"));
        let req = K30ProxyRequest {
            name: Some("auth-node".to_string()),
            proxy_type: Some(proxy_type.to_string()),
            server: Some("203.0.113.5".to_string()),
            port: Some(1080),
            extra: Some(extra),
            ..Default::default()
        };
        let body = build_k30_proxy_set_body(&req).expect("构造带账密请求体");
        for container in [&body, &body["extra"], &body["nodes"][0]] {
            assert_eq!(container["username"], "proxy-user");
            assert_eq!(container["account"], "proxy-user");
            assert_eq!(container["password"], "super-secret-pass");
        }
        let redacted = redact_proxy_request(&req).to_string();
        assert!(
            !redacted.contains("super-secret-pass"),
            "脱敏视图不得回显密码: {redacted}"
        );
        let body_redacted = redact_json_secrets(&body).to_string();
        assert!(
            !body_redacted.contains("super-secret-pass"),
            "请求体脱敏不得回显密码: {body_redacted}"
        );

        let mut no_user_extra = serde_json::Map::new();
        no_user_extra.insert("password".to_string(), serde_json::json!("stale-pass"));
        let no_user = K30ProxyRequest {
            name: Some("no-auth-node".to_string()),
            proxy_type: Some(proxy_type.to_string()),
            server: Some("203.0.113.6".to_string()),
            port: Some(1080),
            extra: Some(no_user_extra),
            ..Default::default()
        };
        let no_user_body = build_k30_proxy_set_body(&no_user).expect("构造无账密请求体");
        for container in [&no_user_body, &no_user_body["extra"], &no_user_body["nodes"][0]] {
            assert_eq!(container["account"], "");
            assert!(container.get("username").is_none());
            assert!(container.get("password").is_none());
        }
        assert_eq!(no_user_body["extra"]["account"], "");
    }
}

#[test]
fn proxy_set_body_normalizes_cached_vless_ws_and_preserves_modern_fields() {
    let mut extra = serde_json::Map::new();
    extra.insert(
        "uuid".to_string(),
        serde_json::json!("11111111-2222-3333-4444-555555555555"),
    );
    extra.insert("network".to_string(), serde_json::json!("ws"));
    extra.insert("tls".to_string(), serde_json::json!(true));
    extra.insert("servername".to_string(), serde_json::json!("sni.example.com"));
    extra.insert("flow".to_string(), serde_json::json!("null"));
    extra.insert("insecure".to_string(), serde_json::json!("~"));
    extra.insert("empty".to_string(), serde_json::json!(""));
    extra.insert("skip-cert-verify".to_string(), serde_json::json!(true));
    extra.insert("client-fingerprint".to_string(), serde_json::json!("chrome"));
    extra.insert("ws-opts".to_string(), serde_json::json!("{ path: /3021/index"));
    extra.insert(
        "headers".to_string(),
        serde_json::json!("{ Host: sm-kr1.ilovecncertcc.bid } }"),
    );
    extra.insert(
        "alpn".to_string(),
        serde_json::json!(["h2", "~", "none", "", "http/1.1"]),
    );
    let req = K30ProxyRequest {
        name: Some("韩国 CDN".to_string()),
        proxy_type: Some("vless".to_string()),
        server: Some("cdn.example.com".to_string()),
        port: Some(443),
        extra: Some(extra),
        transit: Some(K30ProxyTransit {
            name: Some("hy2-relay".to_string()),
            proxy_type: "hysteria2".to_string(),
            server: "relay.example.com".to_string(),
            port: 5001,
            extra: Some(serde_json::Map::from_iter([
                (
                    "password".to_string(),
                    serde_json::json!("relay-secret"),
                ),
                ("sni".to_string(), serde_json::json!("api.push.apple.com")),
                ("skip-cert-verify".to_string(), serde_json::json!(true)),
                ("obfs".to_string(), serde_json::json!("salamander")),
                ("obfs-password".to_string(), serde_json::json!("obfs-secret")),
            ])),
        }),
        ..Default::default()
    };
    let body = build_k30_proxy_set_body(&req).expect("构造 VLESS WS 请求体");
    let text = body.to_string();
    assert!(!text.contains("\"flow\""), "不得下发流控占位符: {text}");
    assert!(!text.contains("\"insecure\""));
    assert!(!text.contains("\"empty\""));
    assert_eq!(body["extra"]["skip-cert-verify"], true);
    assert_eq!(body["extra"]["client-fingerprint"], "chrome");
    assert_eq!(body["extra"]["alpn"], serde_json::json!(["h2", "http/1.1"]));
    assert_eq!(body["extra"]["ws-opts"]["path"], "/3021/index");
    assert_eq!(
        body["extra"]["ws-opts"]["headers"]["Host"],
        "sm-kr1.ilovecncertcc.bid"
    );
    assert_eq!(body["nodes"][1]["ws-opts"]["path"], "/3021/index");
    assert_eq!(
        body["nodes"][1]["ws-opts"]["headers"]["Host"],
        "sm-kr1.ilovecncertcc.bid"
    );
    assert_eq!(body["nodes"][1]["skip-cert-verify"], true);
    // 双跳链：nodes[0] 为中转 hysteria2，nodes[1] 为出口 VLESS
    assert_eq!(body["nodes"].as_array().map(Vec::len), Some(2));
    let transit_node = &body["nodes"][0];
    assert_eq!(transit_node["name"], "hy2-relay");
    assert_eq!(transit_node["type"], "hysteria2");
    assert_eq!(transit_node["password"], "relay-secret");
    assert_eq!(transit_node["sni"], "api.push.apple.com");
    assert_eq!(transit_node["skip-cert-verify"], true);
    assert_eq!(transit_node["obfs"], "salamander");
    assert_eq!(transit_node["obfs-password"], "obfs-secret");
    assert_eq!(body["transit"]["type"], "hysteria2");
    assert_eq!(body["transit"]["extra"]["skip-cert-verify"], true);
}

#[test]
fn commands_proxy_request_to_transit_validates_structured_fields() {
    use super::commands::proxy_request_to_transit;

    let req = K30ProxyRequest {
        name: Some("VPN relay".to_string()),
        proxy_type: Some("shadowsocks".to_string()),
        server: Some("relay.example.com".to_string()),
        port: Some(443),
        extra: Some(serde_json::Map::from_iter([(
            "password".to_string(),
            serde_json::json!("secret"),
        )])),
        ..Default::default()
    };
    let transit = proxy_request_to_transit(&req).expect("结构化中转应可转换");
    assert_eq!(transit.name.as_deref(), Some("VPN relay"));
    assert_eq!(transit.proxy_type, "ss");
    assert_eq!(transit.server, "relay.example.com");
    assert_eq!(transit.port, 443);

    let proxy_url_only = K30ProxyRequest {
        proxy_url: Some("socks5://u:p@1.2.3.4:1080".to_string()),
        ..Default::default()
    };
    let err = proxy_request_to_transit(&proxy_url_only).expect_err("proxyUrl 中转应拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert!(!err.message.contains(":p@"));
}

#[test]
fn proxy_request_udp_serialization_skips_none_and_emits_some() {
    let mut req = simple_proxy();
    let none_value = serde_json::to_value(&req).expect("序列化默认请求");
    assert!(none_value.get("udp").is_none(), "udp=None 不应输出");
    req.udp = Some(true);
    let some_value = serde_json::to_value(&req).expect("序列化 udp 请求");
    assert_eq!(some_value["udp"], true);
}

// ------------------------- 14. 代理请求校验 -------------------------

#[test]
fn validate_k30_proxy_request_covers_modes_and_whitelist() {
    let valid_types = ["socks5", "http", "ss", "shadowsocks", "vmess", "vless", "hysteria2", "SOCKS5"];
    for proxy_type in valid_types {
        let req = K30ProxyRequest {
            proxy_type: Some(proxy_type.to_string()),
            server: Some("203.0.113.10".to_string()),
            port: Some(1080),
            ..Default::default()
        };
        assert!(
            validate_k30_proxy_request(&req).is_ok(),
            "应接受代理类型 {proxy_type}"
        );
    }

    for unsupported in ["trojan", "anytls", "", "ftp"] {
        let req = K30ProxyRequest {
            proxy_type: Some(unsupported.to_string()),
            server: Some("203.0.113.10".to_string()),
            port: Some(1080),
            ..Default::default()
        };
        let err = validate_k30_proxy_request(&req).expect_err("应拒绝不支持的代理类型");
        assert_eq!(err.code, K30ErrorCode::InvalidInput);
    }

    // 缺 proxyUrl 且缺结构化字段
    let err = validate_k30_proxy_request(&K30ProxyRequest::default())
        .expect_err("空请求应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert!(err.message.contains("proxyUrl"));

    // server 为空 / port 为 0 / 缺 port
    let empty_server = K30ProxyRequest {
        proxy_type: Some("socks5".to_string()),
        server: Some("  ".to_string()),
        port: Some(1080),
        ..Default::default()
    };
    assert_eq!(
        validate_k30_proxy_request(&empty_server)
            .expect_err("空 server 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
    let zero_port = K30ProxyRequest {
        proxy_type: Some("socks5".to_string()),
        server: Some("203.0.113.10".to_string()),
        port: Some(0),
        ..Default::default()
    };
    assert_eq!(
        validate_k30_proxy_request(&zero_port)
            .expect_err("port=0 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
    let no_port = K30ProxyRequest {
        proxy_type: Some("socks5".to_string()),
        server: Some("203.0.113.10".to_string()),
        port: None,
        ..Default::default()
    };
    assert_eq!(
        validate_k30_proxy_request(&no_port)
            .expect_err("缺 port 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );

    // proxyUrl 模式
    for uri in [
        "socks5://user:pass@1.2.3.4:1080",
        "http://user:pass@1.2.3.4:8080",
        "https://1.2.3.4:443",
        "ss://BASE64",
        "vmess://BASE64",
        "vless://uuid@1.2.3.4:443",
    ] {
        let req = parse_proxy_uri_to_request(uri, Some("p".to_string())).expect("解析 URI");
        assert!(validate_k30_proxy_request(&req).is_ok(), "应接受 {uri}");
    }
    let bad_scheme = parse_proxy_uri_to_request("socks5://u:secretpw@1.2.3.4:1080", None)
        .expect("解析 URI");
    let mut bad_scheme = bad_scheme;
    bad_scheme.proxy_url = Some("ftp://u:secretpw@1.2.3.4:21".to_string());
    let err = validate_k30_proxy_request(&bad_scheme).expect_err("非法 scheme 应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert!(
        !err.message.contains("secretpw") && !err.message.contains("ftp://"),
        "错误信息不得回显完整 proxyUrl: {}",
        err.message
    );
    let no_host = K30ProxyRequest {
        proxy_url: Some("socks5://".to_string()),
        ..Default::default()
    };
    assert_eq!(
        validate_k30_proxy_request(&no_host)
            .expect_err("缺主机应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );

    // transit 校验
    let mut with_bad_transit = simple_proxy();
    with_bad_transit.transit = Some(K30ProxyTransit {
        name: None,
        proxy_type: "anytls".to_string(),
        server: "198.51.100.5".to_string(),
        port: 443,
        extra: None,
    });
    assert_eq!(
        validate_k30_proxy_request(&with_bad_transit)
            .expect_err("不支持的 transit 类型应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
    with_bad_transit.transit = Some(K30ProxyTransit {
        name: None,
        proxy_type: "socks5".to_string(),
        server: "198.51.100.5".to_string(),
        port: 0,
        extra: None,
    });
    assert_eq!(
        validate_k30_proxy_request(&with_bad_transit)
            .expect_err("transit port=0 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
    with_bad_transit.transit = Some(K30ProxyTransit {
        name: None,
        proxy_type: "socks5".to_string(),
        server: "198.51.100.5".to_string(),
        port: 1080,
        extra: None,
    });
    assert!(validate_k30_proxy_request(&with_bad_transit).is_ok());
}

#[test]
fn proxy_url_validation_requires_host_and_explicit_port_without_echo() {
    use super::proxy_payload::validate_k30_proxy_url_value;

    for valid in [
        "socks5://user:pass@1.2.3.4:1080",
        "http://1.2.3.4:8080",
        "https://1.2.3.4:443",
        "http://1.2.3.4:80",
        "socks5://[2001:db8::1]:1080",
        "ss://BASE64",
        "vmess://BASE64",
        "vless://uuid@1.2.3.4:443",
    ] {
        assert!(
            validate_k30_proxy_url_value(valid).is_ok(),
            "应接受合法 proxyUrl: {valid}"
        );
    }

    for invalid in [
        "socks5://",
        "http://",
        "https:///path",
        "http://:8080",
        "socks5://user:secretpw@:1080",
        "http://1.2.3.4",
        "https://example.com",
        "socks5://user:secretpw@1.2.3.4",
        "socks5://user:secretpw@1.2.3.4:",
        "http://1.2.3.4:0",
        "ftp://user:secretpw@1.2.3.4:21",
        "http://1.2.3.4:8080/path with space",
        "http://1.2.3.4:8080/x\ny",
    ] {
        let err = validate_k30_proxy_url_value(invalid).expect_err("非法 proxyUrl 应被拒绝");
        assert_eq!(err.code, K30ErrorCode::InvalidInput, "input: {invalid:?}");
        assert!(
            !err.message.contains("secretpw"),
            "错误信息不得回显口令: {}",
            err.message
        );
        assert!(
            !err.message.contains("ftp://"),
            "错误信息不得回显完整 URL: {}",
            err.message
        );
        assert!(
            !err.message.contains("1.2.3.4") && !err.message.contains("example.com"),
            "错误信息不得回显主机: {}",
            err.message
        );
    }
}

#[test]
fn build_k30_proxy_set_body_validates_request() {
    let err = build_k30_proxy_set_body(&K30ProxyRequest {
        proxy_type: Some("trojan".to_string()),
        server: Some("1.2.3.4".to_string()),
        port: Some(1080),
        ..Default::default()
    })
    .expect_err("非法代理类型应在构造请求体前拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    let err = build_k30_proxy_set_body(&K30ProxyRequest {
        proxy_url: Some("socks5://u:secretpw@1.2.3.4".to_string()),
        ..Default::default()
    })
    .expect_err("缺少显式端口应在构造请求体前拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert!(
        !err.message.contains("secretpw"),
        "错误信息不得回显口令: {}",
        err.message
    );
}

// ------------------------- 15. userProp 归一化 -------------------------

#[test]
fn normalize_user_prop_value_accepts_object_or_object_string() {
    let object = serde_json::json!({ "persist.sys.timezone": "Asia/Singapore", "ro.product.model": "K30" });
    let from_object = normalize_user_prop_value(&object).expect("JSON 对象应被接受");
    let parsed_object: serde_json::Value =
        serde_json::from_str(&from_object).expect("归一化结果应为合法 JSON");
    assert_eq!(parsed_object, object);

    let from_string = normalize_user_prop_value(&serde_json::json!(
        "  {\"persist.sys.timezone\": \"Asia/Singapore\", \"ro.product.model\": \"K30\"}  "
    ))
    .expect("JSON 对象字符串应被接受");
    assert_eq!(from_string, from_object, "两种形式应归一化为同一字符串");

    let rejected_values = [
        serde_json::json!("not-json"),
        serde_json::json!("[1,2,3]"),
        serde_json::json!(""),
        serde_json::json!("   "),
        serde_json::json!([1, 2, 3]),
        serde_json::json!(42),
        serde_json::json!(true),
        serde_json::json!(null),
    ];
    for value in rejected_values {
        let err = normalize_user_prop_value(&value).expect_err("非法 userProp 应被拒绝");
        assert_eq!(err.code, K30ErrorCode::InvalidInput);
        assert_eq!(err.message, USER_PROP_INVALID_MESSAGE, "错误消息应保持一致");
    }
}

#[tokio::test]
async fn update_user_prop_sends_same_payload_for_object_and_string() {
    use axum::routing::post;
    let captured: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_for_handler = captured.clone();
    let router = Router::new().route(
        "/container_api/v1/update_user_prop",
        post(move |Json(body): Json<serde_json::Value>| {
            let captured = captured_for_handler.clone();
            async move {
                captured.lock().expect("captured mutex").push(
                    body.get("user_prop")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                );
                Json(ok_envelope())
            }
        }),
    );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let ids = vec!["ID1".to_string()];

    client
        .update_user_prop(
            &ids,
            &serde_json::json!({ "persist.sys.timezone": "Asia/Singapore" }),
            false,
        )
        .await
        .expect("对象形式应成功");
    client
        .update_user_prop(
            &ids,
            &serde_json::json!(" {\"persist.sys.timezone\": \"Asia/Singapore\"} "),
            false,
        )
        .await
        .expect("字符串形式应成功");

    let sent = captured.lock().expect("captured mutex").clone();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1], "两种形式应发送相同 user_prop");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sent[0]).expect("user_prop JSON"),
        serde_json::json!({ "persist.sys.timezone": "Asia/Singapore" })
    );

    let err = client
        .update_user_prop(&ids, &serde_json::json!("not-json"), false)
        .await
        .expect_err("非法字符串应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert_eq!(err.message, USER_PROP_INVALID_MESSAGE);
    let err = client
        .update_user_prop(&ids, &serde_json::json!([1, 2]), false)
        .await
        .expect_err("数组应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert_eq!(err.message, USER_PROP_INVALID_MESSAGE);
}

// ------------------------- 16. GPS 校验 -------------------------

#[test]
fn gps_validation_accepts_boundaries_and_rejects_invalid_payloads() {
    use super::validation::validate_gps_payload;

    for payload in [
        serde_json::json!({ "latitude": 90.0, "longitude": 180.0 }),
        serde_json::json!({ "latitude": -90.0, "longitude": -180.0 }),
        serde_json::json!({ "latitude": 0, "longitude": 0 }),
        serde_json::json!({
            "latitude": 1.35,
            "longitude": 103.82,
            "altitude": null,
            "speed": null,
            "bearing": null,
            "horizontalAccuracyMeters": null
        }),
        serde_json::json!({ "latitude": 0, "longitude": 0, "altitude": null }),
        serde_json::json!({
            "latitude": 1.35,
            "longitude": 103.82,
            "altitude": 12.5,
            "speed": 0,
            "bearing": 90.0,
            "horizontalAccuracyMeters": 5
        }),
    ] {
        assert!(
            validate_gps_payload(&payload).is_ok(),
            "应接受合法 GPS: {payload}"
        );
    }

    let invalid_payloads = [
        serde_json::json!({ "latitude": 999, "longitude": 999 }),
        serde_json::json!({ "latitude": 90.0001, "longitude": 0 }),
        serde_json::json!({ "latitude": -90.0001, "longitude": 0 }),
        serde_json::json!({ "latitude": 0, "longitude": 180.0001 }),
        serde_json::json!({ "latitude": 0, "longitude": -180.0001 }),
        serde_json::json!({ "latitude": "1.35", "longitude": 103.82 }),
        serde_json::json!({ "latitude": true, "longitude": 0 }),
        serde_json::json!({ "latitude": null, "longitude": 0 }),
        serde_json::json!({ "longitude": 0 }),
        serde_json::json!({ "latitude": 0 }),
        serde_json::json!({ "latitude": 1.35, "longitude": 103.82, "altitude": "100" }),
        serde_json::json!({ "latitude": 1.35, "longitude": 103.82, "speed": true }),
        serde_json::json!({ "latitude": 1.35, "longitude": 103.82, "horizontalAccuracyMeters": [5] }),
        serde_json::json!([1, 2]),
    ];
    for payload in invalid_payloads {
        let err = validate_gps_payload(&payload).expect_err("应拒绝非法 GPS");
        assert_eq!(err.code, K30ErrorCode::InvalidInput, "payload: {payload}");
    }

    // JSON 传输层不接受 NaN / Infinity；serde_json 将非有限浮点转为 Null，同样应被拒绝。
    assert!(serde_json::from_str::<serde_json::Value>(
        "{\"latitude\":NaN,\"longitude\":0}"
    )
    .is_err());
    assert!(serde_json::from_str::<serde_json::Value>(
        "{\"latitude\":0,\"longitude\":Infinity}"
    )
    .is_err());
    let nan_payload = serde_json::json!({ "latitude": f64::NAN, "longitude": 0.0 });
    assert_eq!(nan_payload["latitude"], serde_json::Value::Null);
    assert_eq!(
        validate_gps_payload(&nan_payload)
            .expect_err("NaN 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
    let inf_payload = serde_json::json!({ "latitude": 0.0, "longitude": f64::INFINITY });
    assert_eq!(
        validate_gps_payload(&inf_payload)
            .expect_err("Infinity 应被拒绝")
            .code,
        K30ErrorCode::InvalidInput
    );
}

#[tokio::test]
async fn gps_and_upload_validation_reject_before_network() {
    let client = K30Client::new("http://127.0.0.1:1").expect("构建 client");
    let ids = vec!["ID1".to_string()];

    let err = client
        .gps_inject("EDGE_1", &serde_json::json!({ "latitude": 999, "longitude": 0 }))
        .await
        .expect_err("越界 GPS 应本地拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    let err = client
        .upload_file_from_url_batch(&ids, "https://example.com/a.zip", Some("../../etc"))
        .await
        .expect_err("路径穿越应本地拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

// ------------------------- 17. 上传路径校验 -------------------------

#[test]
fn upload_path_validation_enforces_safe_prefixes_and_rejects_traversal() {
    use super::validation::validate_upload_target_path;

    assert_eq!(
        validate_upload_target_path(None).expect("默认路径应合法"),
        "/storage/emulated/0/Download"
    );
    assert_eq!(
        validate_upload_target_path(Some("")).expect("空串应回退默认路径"),
        "/storage/emulated/0/Download"
    );
    assert_eq!(
        validate_upload_target_path(Some("   ")).expect("空白应回退默认路径"),
        "/storage/emulated/0/Download"
    );

    for allowed in [
        "/storage/emulated/0/Download",
        "/storage/emulated/0/Pictures/a.zip",
        "/sdcard/Download/file.apk",
        "/data/local/tmp/test.bin",
        "  /sdcard/Download/x  ",
        "/storage/emulated/0/Download/app..v2.apk",
        "/sdcard/a..b",
    ] {
        assert!(
            validate_upload_target_path(Some(allowed)).is_ok(),
            "应接受安全路径: {allowed}"
        );
    }

    let rejected = [
        "../../etc",
        "/sdcard/../../etc/passwd",
        "/sdcard/../secret",
        "/data/local/tmp/../x",
        "/sdcard/a/../b",
        "/sdcard/..",
        "/storage/emulated/0/Download/../x",
        "/data/local/tmp/a/../b",
        "/storage/emulated/0/../../etc",
        "/etc/passwd",
        "/sdcard",
        "/storage/emulated/0",
        "/data/local/tmp",
        "/sdcardx/y",
        "/storage/emulated/0evil/y",
        "relative/path",
        "/sdcard/a\\b",
        "/sdcard/a\0b",
        "/sdcard/a\nb",
        "/sdcard/a\tb",
        "/sdcard/a\u{7f}b",
    ];
    for path in rejected {
        let err = validate_upload_target_path(Some(path)).expect_err("应拒绝不安全路径");
        assert_eq!(err.code, K30ErrorCode::InvalidInput, "path: {path:?}");
    }
}

// ------------------------- 18. 截图 MIME 归一化 -------------------------

#[test]
fn screenshot_mime_normalizes_jpg_variants() {
    use super::validation::normalize_screenshot_mime;

    assert_eq!(normalize_screenshot_mime("image/jpg"), "image/jpeg");
    assert_eq!(normalize_screenshot_mime("image/x-jpg"), "image/jpeg");
    assert_eq!(
        normalize_screenshot_mime("image/pjpeg; charset=binary"),
        "image/jpeg"
    );
    assert_eq!(
        normalize_screenshot_mime(" IMAGE/JPG ; foo=bar"),
        "image/jpeg"
    );
    assert_eq!(normalize_screenshot_mime("image/jpeg"), "image/jpeg");
    assert_eq!(normalize_screenshot_mime("image/png"), "image/png");
    assert_eq!(normalize_screenshot_mime("image/webp; q=1"), "image/webp");
    assert_eq!(normalize_screenshot_mime(""), "image/png");
}

#[tokio::test]
async fn screenshot_data_url_normalizes_image_jpg_content_type() {
    let bytes: Vec<u8> = vec![0xFF, 0xD8, 0xFF, 0xE0];
    let router = Router::new().fallback(move || {
        let bytes = bytes.clone();
        async move {
            (
                StatusCode::OK,
                [("content-type", "image/jpg; charset=binary")],
                bytes,
            )
        }
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let resp = client
        .screenshot_data_url("valid_id")
        .await
        .expect("截图应成功");
    assert_eq!(resp["contentType"], "image/jpeg");
    let data_url = resp["dataUrl"].as_str().unwrap_or("");
    assert!(
        data_url.starts_with("data:image/jpeg;base64,"),
        "应归一化为 image/jpeg, 实际: {data_url}"
    );
}

// ------------------------- 19. 代理绑定清理 / 替换 -------------------------

#[tokio::test]
async fn proxy_replace_legacy_engine_clears_both_bindings_before_set() {
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let order_for_state = order.clone();
    let captured_body: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_for_state = captured_body.clone();

    async fn handle_all(
        State((order, captured)): State<(
            Arc<Mutex<Vec<String>>>,
            Arc<Mutex<Option<serde_json::Value>>>,
        )>,
        req: Request,
    ) -> impl IntoResponse {
        let path = req.uri().path().to_string();
        order.lock().expect("order mutex").push(path.clone());
        if path.contains("cbs_proxy_get") {
            return Json(serde_json::json!({
                "code": 200,
                "msg": "success",
                "data": {
                    "engineType": 1,
                    "applied_rev": 0,
                    "healthy": true,
                    "proxy_config": { "enabled": true, "name": "old" }
                }
            }));
        }
        if path.contains("cbs_proxy_set") {
            let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .unwrap_or_default();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            *captured.lock().expect("captured mutex") = Some(body);
        }
        Json(ok_envelope())
    }

    let router = Router::new()
        .fallback(handle_all)
        .with_state((order_for_state, captured_for_state));
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect("替换代理应成功");

    let recorded = order.lock().expect("order mutex").clone();
    assert_eq!(
        recorded,
        vec![
            "/android_api/v1/cbs_proxy_get/EDGE_1".to_string(),
            "/android_api/v1/proxy_stop/EDGE_1".to_string(),
            "/android_api/v1/cbs_proxy_stop/EDGE_1".to_string(),
            "/android_api/v1/cbs_proxy_set/EDGE_1".to_string(),
        ],
        "engineType=1 固件必须先清理两套旧绑定再设置新代理"
    );
    let body = captured_body
        .lock()
        .expect("captured mutex")
        .clone()
        .expect("应捕获 cbs_proxy_set 请求体");
    assert_eq!(body["proxyType"], "socks5");
    assert_eq!(body["type"], "socks5");
    assert_eq!(body["proxyName"], "socks5");
    assert_eq!(body["server"], "1.2.3.4");
    assert_eq!(body["ip"], "1.2.3.4");
    assert_eq!(body["port"], 1080);
    assert_eq!(body["udp"], true);
    assert_eq!(body["udpDisabled"], false);
    assert_eq!(body["nodes"][0]["server"], "1.2.3.4");
    assert_eq!(body["nodes"][0]["type"], "socks5");
}

#[tokio::test]
async fn proxy_replace_engine_type_2_overwrites_directly_without_stop() {
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let order_for_state = order.clone();
    let captured_body: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
    let captured_for_state = captured_body.clone();

    async fn handle_all(
        State((order, captured)): State<(
            Arc<Mutex<Vec<String>>>,
            Arc<Mutex<Option<serde_json::Value>>>,
        )>,
        req: Request,
    ) -> impl IntoResponse {
        let path = req.uri().path().to_string();
        order.lock().expect("order mutex").push(path.clone());
        if path.contains("cbs_proxy_get") {
            return Json(serde_json::json!({
                "code": 200,
                "msg": "success",
                "data": {
                    "engineType": 2,
                    "applied_rev": 1,
                    "healthy": true,
                    "proxy_config": { "enabled": true, "name": "old" }
                }
            }));
        }
        if path.contains("cbs_proxy_set") {
            let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
                .await
                .unwrap_or_default();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            *captured.lock().expect("captured mutex") = Some(body);
        }
        Json(ok_envelope())
    }

    let router = Router::new()
        .fallback(handle_all)
        .with_state((order_for_state, captured_for_state));
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect("engineType=2 直接覆盖应成功");

    let recorded = order.lock().expect("order mutex").clone();
    assert_eq!(
        recorded,
        vec![
            "/android_api/v1/cbs_proxy_get/EDGE_1".to_string(),
            "/android_api/v1/cbs_proxy_set/EDGE_1".to_string(),
        ],
        "engineType=2 必须直接覆盖 cbs_proxy_set，不得先调用 stop"
    );
    let body = captured_body
        .lock()
        .expect("captured mutex")
        .clone()
        .expect("应捕获 cbs_proxy_set 请求体");
    assert_eq!(body["proxyType"], "socks5");
    assert_eq!(body["server"], "1.2.3.4");
    assert_eq!(body["port"], 1080);
}

#[tokio::test]
async fn proxy_replace_engine_type_2_propagates_legacy_conflict_without_stop() {
    use axum::routing::{get, post};

    let stop_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stop_calls_for_handler = stop_calls.clone();
    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": { "engineType": 2, "applied_rev": 1 }
                }))
            }),
        )
        .route(
            "/android_api/v1/cbs_proxy_set/{db_id}",
            post(|| async {
                (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({ "code": 409, "msg": "legacy proxy in use" })),
                )
            }),
        )
        .route(
            "/android_api/v1/proxy_stop/{db_id}",
            get(move || {
                let calls = stop_calls_for_handler.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(ok_envelope())
                }
            }),
        );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect_err("应原样返回 legacy 冲突，等待用户确认");
    assert_eq!(err.code, K30ErrorCode::LegacyProxyConflict);
    assert_eq!(
        stop_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "未经用户确认不得自动 proxy_stop"
    );
}

#[tokio::test]
async fn proxy_replace_tolerates_single_stop_failure() {
    use axum::routing::{get, post};
    use serde_json::Value;
    let set_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let set_calls_for_handler = set_calls.clone();
    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": { "engineType": 1, "applied_rev": 0 }
                }))
            }),
        )
        .route(
            "/android_api/v1/proxy_stop/{db_id}",
            get(|| async { Json(ok_envelope()) }),
        )
        .route(
            "/android_api/v1/cbs_proxy_stop/{db_id}",
            get(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "code": 500, "msg": "stop failed" })),
                )
            }),
        )
        .route(
            "/android_api/v1/cbs_proxy_set/{db_id}",
            post(move || {
                let calls = set_calls_for_handler.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(ok_envelope())
                }
            }),
        );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let applied = client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect("单侧 stop 失败（另一侧已清理）不应阻断绑定");
    assert_eq!(applied.get("code").and_then(Value::as_i64), Some(200));
    assert_eq!(
        set_calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "单侧 stop 失败后仍应调用 cbs_proxy_set"
    );
}

#[tokio::test]
async fn proxy_replace_reports_error_when_both_stops_fail() {
    use axum::routing::{get, post};
    let set_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let set_calls_for_handler = set_calls.clone();
    let fail = || async {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "code": 500, "msg": "stop failed" })),
        )
    };
    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": { "engineType": 1, "applied_rev": 0 }
                }))
            }),
        )
        .route("/android_api/v1/proxy_stop/{db_id}", get(fail))
        .route("/android_api/v1/cbs_proxy_stop/{db_id}", get(fail))
        .route(
            "/android_api/v1/cbs_proxy_set/{db_id}",
            post(move || {
                let calls = set_calls_for_handler.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(ok_envelope())
                }
            }),
        );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect_err("双侧 stop 都真实失败时不得继续设置并返回成功");
    assert_eq!(err.code, K30ErrorCode::HttpStatus);
    assert!(
        err.message.contains("proxy_stop") && err.message.contains("cbs_proxy_stop"),
        "错误应指出两侧失败步骤: {}",
        err.message
    );
    assert_eq!(
        set_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "双侧 stops 失败时不应调用 cbs_proxy_set"
    );
}

#[tokio::test]
async fn proxy_replace_validation_failure_does_not_clear_bindings() {
    let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let hits_for_state = hits.clone();
    async fn record(
        State(hits): State<Arc<Mutex<Vec<String>>>>,
        req: Request,
    ) -> impl IntoResponse {
        hits.lock().expect("hits mutex").push(req.uri().path().to_string());
        Json(ok_envelope())
    }
    let router = Router::new().fallback(record).with_state(hits_for_state);
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let invalid_requests = [
        K30ProxyRequest {
            proxy_url: Some("socks5://user:secretpw@1.2.3.4".to_string()),
            ..Default::default()
        },
        K30ProxyRequest {
            proxy_type: Some("trojan".to_string()),
            server: Some("1.2.3.4".to_string()),
            port: Some(1080),
            ..Default::default()
        },
    ];
    for req in invalid_requests {
        let err = client
            .proxy_replace("EDGE_1", &req)
            .await
            .expect_err("非法请求应在清理旧绑定之前被拒绝");
        assert_eq!(err.code, K30ErrorCode::InvalidInput);
        assert!(
            !err.message.contains("secretpw"),
            "错误信息不得回显口令: {}",
            err.message
        );
        assert!(
            !err.message.contains("socks5://user"),
            "错误信息不得回显完整 URL: {}",
            err.message
        );
    }
    assert!(
        hits.lock().expect("hits mutex").is_empty(),
        "输入校验失败时不得请求任何停止/设置接口"
    );
}

#[tokio::test]
async fn proxy_set_rejects_invalid_request_before_network() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_state = hits.clone();
    let router = Router::new().fallback(move || {
        let hits = hits_for_state.clone();
        async move {
            hits.fetch_add(1, Ordering::SeqCst);
            Json(ok_envelope())
        }
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .proxy_set(
            "EDGE_1",
            &K30ProxyRequest {
                proxy_url: Some("http://user:secretpw@1.2.3.4".to_string()),
                ..Default::default()
            },
        )
        .await
        .expect_err("缺少显式端口的 proxyUrl 应本地拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    assert!(!err.message.contains("secretpw"));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "校验失败不得发起网络请求");
}

#[tokio::test]
async fn proxy_replace_treats_no_binding_stop_response_as_success() {
    let order: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let order_for_state = order.clone();
    async fn handle_no_binding(
        State(order): State<Arc<Mutex<Vec<String>>>>,
        req: Request,
    ) -> impl IntoResponse {
        let path = req.uri().path().to_string();
        let is_set = path.contains("cbs_proxy_set");
        let is_get = path.contains("cbs_proxy_get");
        order.lock().expect("order mutex").push(path);
        if is_get {
            Json(serde_json::json!({
                "code": 200,
                "data": { "engineType": 1, "applied_rev": 0 }
            }))
        } else if is_set {
            Json(ok_envelope())
        } else {
            Json(serde_json::json!({ "code": 0, "msg": "未设置代理" }))
        }
    }
    let router = Router::new()
        .fallback(handle_no_binding)
        .with_state(order_for_state);
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let applied = client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect("空实例首次绑定应把未设置代理响应视为成功");
    assert_eq!(applied.get("code").and_then(serde_json::Value::as_i64), Some(200));
    assert_eq!(
        order.lock().expect("order mutex").clone(),
        vec![
            "/android_api/v1/cbs_proxy_get/EDGE_1".to_string(),
            "/android_api/v1/proxy_stop/EDGE_1".to_string(),
            "/android_api/v1/cbs_proxy_stop/EDGE_1".to_string(),
            "/android_api/v1/cbs_proxy_set/EDGE_1".to_string(),
        ]
    );
}

#[tokio::test]
async fn proxy_replace_set_failure_appends_fail_open_warning() {
    use axum::routing::{get, post};

    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": { "engineType": 1, "applied_rev": 0 }
                }))
            }),
        )
        .route(
            "/android_api/v1/proxy_stop/{db_id}",
            get(|| async { Json(ok_envelope()) }),
        )
        .route(
            "/android_api/v1/cbs_proxy_stop/{db_id}",
            get(|| async { Json(ok_envelope()) }),
        )
        .route(
            "/android_api/v1/cbs_proxy_set/{db_id}",
            post(|| async { Json(serde_json::json!({ "code": 500, "msg": "set failed" })) }),
        );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let err = client
        .proxy_replace("EDGE_1", &simple_proxy())
        .await
        .expect_err("设置新代理失败应返回结构化错误");
    assert_eq!(err.code, K30ErrorCode::ProxyClearedRebindFailed);
    assert_eq!(err.api_code, Some(500));
    assert!(err.message.contains("set failed"));
    assert!(
        err.message
            .ends_with(super::client::PROXY_REPLACE_FAIL_OPEN_WARNING),
        "应附带 fail-open 提示: {}",
        err.message
    );
    assert_eq!(
        super::client::PROXY_REPLACE_FAIL_OPEN_WARNING,
        "旧代理已清除，当前实例已回退宿主机直连（fail-open），请立即重绑或关机"
    );
}

#[test]
fn no_binding_response_helper_recognizes_only_business_no_binding_messages() {
    use super::client::is_no_binding_response_error;

    for msg in [
        "未设置代理",
        "当前未绑定代理",
        "no proxy configured",
        "proxy not set",
        "not bound",
    ] {
        assert!(
            is_no_binding_response_error(&K30Error::business(0, msg)),
            "应识别未绑定响应: {msg}"
        );
    }
    assert!(!is_no_binding_response_error(&K30Error::business(0, "配置测试失败")));
    assert!(!is_no_binding_response_error(&K30Error::business(500, "boom")));
    assert!(!is_no_binding_response_error(&K30Error::http_status(500, "未设置代理")));
    assert!(!is_no_binding_response_error(&K30Error::network("未设置代理")));
}

// ------------------------- 20. 出口探测：纯函数 -------------------------

#[test]
fn probe_output_parser_handles_markers_fallback_and_malformed() {
    use super::probe::{evaluate_probe_output, parse_probe_output, ProbeOutput};

    let output = parse_probe_output("XIYA_PROBE:0:203.0.113.9").expect("解析合法标记");
    assert_eq!(
        output,
        ProbeOutput {
            exit_code: 0,
            ip: "203.0.113.9".to_string()
        }
    );
    assert_eq!(
        evaluate_probe_output(&output),
        (true, Some("203.0.113.9".to_string()), None)
    );

    // ipify 失败时命令回退 icanhazip，最终仍输出同一标记；带杂讯与 CRLF 也可解析。
    let fallback = parse_probe_output("warning: ipify failed\r\nXIYA_PROBE:0:198.51.100.7  \r\n")
        .expect("解析 icanhazip 回退标记");
    assert_eq!(fallback.exit_code, 0);
    assert_eq!(fallback.ip, "198.51.100.7");
    assert_eq!(
        evaluate_probe_output(&fallback),
        (true, Some("198.51.100.7".to_string()), None)
    );

    let v6 = parse_probe_output("XIYA_PROBE:0:2001:db8::1").expect("解析 IPv6");
    assert_eq!(v6.ip, "2001:db8::1");
    assert_eq!(
        evaluate_probe_output(&v6),
        (true, Some("2001:db8::1".to_string()), None)
    );

    for malformed in [
        "",
        "   ",
        "no marker here",
        "XIYA_PROBE:0",
        "XIYA_PROBE:abc:203.0.113.9",
        "XIYA_PROBE::203.0.113.9",
    ] {
        assert_eq!(
            parse_probe_output(malformed).expect_err("应返回 SHELL_OUTPUT_UNAVAILABLE"),
            "SHELL_OUTPUT_UNAVAILABLE",
            "input: {malformed:?}"
        );
    }
}

#[test]
fn probe_output_evaluation_maps_exit_code_and_invalid_ip() {
    use super::probe::{evaluate_probe_output, parse_probe_output};

    let curl_exit = parse_probe_output("XIYA_PROBE:28:").expect("解析非零退出码");
    assert_eq!(
        evaluate_probe_output(&curl_exit),
        (false, None, Some("EGRESS_TIMEOUT".to_string()))
    );
    let curl_exit_with_ip = parse_probe_output("XIYA_PROBE:7:203.0.113.9").expect("解析退出码");
    assert_eq!(
        evaluate_probe_output(&curl_exit_with_ip),
        (false, None, Some("CURL_EXIT_7".to_string()))
    );
    for code in [35, 52, 56] {
        let output = parse_probe_output(&format!("XIYA_PROBE:{code}:"))
            .expect("解析 TLS/连接错误退出码");
        assert_eq!(
            evaluate_probe_output(&output),
            (false, None, Some(format!("CURL_EXIT_{code}")))
        );
    }

    for invalid in ["not-an-ip", "", "0.0.0.0", "::"] {
        let message = format!("XIYA_PROBE:0:{invalid}");
        let output = parse_probe_output(&message).expect("解析判定 IP");
        assert_eq!(
            evaluate_probe_output(&output),
            (false, None, Some("INVALID_EXIT_IP".to_string())),
            "input: {message}"
        );
    }
}

#[test]
fn probe_geo_parser_extracts_trimmed_country_region_city() {
    use super::probe::{parse_probe_geo, ProbeGeo};

    let geo = parse_probe_geo(&serde_json::json!({
        "code": 200,
        "data": {
            "ip": "142.11.235.16",
            "country": " US ",
            "region": "California",
            "city": "Los Angeles"
        }
    }));
    assert_eq!(
        geo,
        ProbeGeo {
            country: Some("US".to_string()),
            region: Some("California".to_string()),
            city: Some("Los Angeles".to_string()),
        }
    );
    assert_eq!(
        parse_probe_geo(&serde_json::json!({ "code": 200, "data": { "country": "  " } })),
        ProbeGeo::default()
    );
    assert_eq!(
        parse_probe_geo(&serde_json::json!({ "code": 0, "msg": "ip_geo failed" })),
        ProbeGeo::default()
    );
}

#[test]
fn build_probe_shell_command_uses_sync_marker_and_fallback_without_credentials() {
    use super::probe::{build_probe_shell_command, PROBE_SHELL_COMMAND};

    let cmd = build_probe_shell_command();
    assert_eq!(cmd, PROBE_SHELL_COMMAND);
    assert!(cmd.contains("https://api.ipify.org"));
    assert!(cmd.contains("https://icanhazip.com"));
    assert!(cmd.contains("--max-time 12"));
    assert!(cmd.contains("--connect-timeout 8"));
    assert!(cmd.contains("if [ \"$C\" -ne 0 ] || [ -z \"$V\" ]"));
    assert!(cmd.contains("printf 'XIYA_PROBE:%d:%s\\n'"));
    assert!(cmd.contains("tr -d '\\r\\n '"));
    assert!(
        cmd.ends_with("tr -d '\\r\\n ')\""),
        "命令必须以完整闭合引号结尾: {cmd:?}"
    );
    assert!(!cmd.contains("token="), "同步探测不应包含回调 token");
    assert!(!cmd.contains("http://127.0.0.1"), "同步探测不应包含本机回调地址");
    assert!(!cmd.contains("192.168."), "同步探测不应包含局域网回调地址");
}

#[test]
fn probe_protocol_diagnostics_flag_unsupported_protocols() {
    use super::probe::{
        active_protocol_from_data, protocol_warning_for,
    };

    let anytls = serde_json::json!({
        "proxy_config": {
            "name": "2x专线-日本-1",
            "proxyType": "anytls",
            "nodes": [{ "type": "anytls" }],
            "enabled": true
        }
    });
    let protocol = active_protocol_from_data(anytls.as_object().expect("对象"));
    assert_eq!(protocol.as_deref(), Some("anytls"));
    let warning = protocol_warning_for(protocol.as_deref()).expect("anytls 应提示不兼容");
    assert!(warning.contains("ANYTLS"));
    assert!(warning.contains("必断网"));

    let trojan = serde_json::json!({
        "proxy_config": { "nodes": [{ "type": "trojan" }] }
    });
    let protocol = active_protocol_from_data(trojan.as_object().expect("对象"));
    assert_eq!(protocol.as_deref(), Some("trojan"));
    assert!(
        protocol_warning_for(protocol.as_deref())
            .expect("trojan 应提示不兼容")
            .contains("必断网")
    );

    let hy2 = serde_json::json!({
        "proxy_config": { "sni": "api.push.apple.com", "nodes": [{ "type": "hysteria2" }] }
    });
    let protocol = active_protocol_from_data(hy2.as_object().expect("对象"));
    assert_eq!(protocol.as_deref(), Some("hysteria2"));
    assert!(protocol_warning_for(protocol.as_deref()).is_none());
}

#[test]
fn parse_probe_control_plane_supports_snake_and_camel_case() {
    use super::probe::{has_active_proxy_binding, parse_probe_control_plane};

    let data = serde_json::json!({
        "engineType": 1,
        "applied_rev": 0,
        "healthy": true,
        "host_ip": "192.168.1.106",
        "proxy_config": {
            "name": "us-exit",
            "proxyType": "socks5",
            "server": "203.0.113.1",
            "port": 1080,
            "enabled": true
        }
    });
    let state = parse_probe_control_plane(data.as_object().expect("data 对象"));
    assert!(state.healthy);
    assert_eq!(state.engine_type, 1);
    assert_eq!(state.applied_rev, 0);
    assert!(state.has_active_proxy);

    let snake = serde_json::json!({
        "engine_type": "2",
        "appliedRev": 3,
        "healthy": false,
        "proxyConfig": { "server": "203.0.113.2", "port": 1080 }
    });
    let state2 = parse_probe_control_plane(snake.as_object().expect("data 对象"));
    assert!(!state2.healthy);
    assert_eq!(state2.engine_type, 2);
    assert_eq!(state2.applied_rev, 3);
    assert!(state2.has_active_proxy);

    // 缺失字段：healthy=false, engineType/appliedRev 默认 0
    let missing = serde_json::json!({});
    let state3 = parse_probe_control_plane(missing.as_object().expect("data 对象"));
    assert!(!state3.healthy);
    assert_eq!(state3.engine_type, 0);
    assert_eq!(state3.applied_rev, 0);
    assert!(!state3.has_active_proxy);

    // 不依赖响应包级 healthy（仅 data.healthy 生效）
    let response = serde_json::json!({
        "code": 200,
        "healthy": true,
        "data": { "healthy": false, "proxy_config": { "server": "203.0.113.1" } }
    });
    let data_only = response["data"].as_object().expect("data 对象");
    assert!(!parse_probe_control_plane(data_only).healthy);

    assert!(!has_active_proxy_binding(serde_json::json!({}).as_object().expect("obj")));
    assert!(!has_active_proxy_binding(
        serde_json::json!({ "proxy_config": null, "enabled": false })
            .as_object()
            .expect("obj")
    ));
    assert!(!has_active_proxy_binding(
        serde_json::json!({ "proxy_config": { "enabled": false, "name": "x" } })
            .as_object()
            .expect("obj")
    ));
    assert!(!has_active_proxy_binding(
        serde_json::json!({ "proxy_config": {} }).as_object().expect("obj")
    ));
    assert!(has_active_proxy_binding(
        serde_json::json!({ "spec": { "nodes": [{ "name": "n" }] } })
            .as_object()
            .expect("obj")
    ));
    assert!(has_active_proxy_binding(
        serde_json::json!({ "proxy_config": { "proxyUrl": "socks5://u:p@1.2.3.4:1080" } })
            .as_object()
            .expect("obj")
    ));
    assert!(has_active_proxy_binding(
        serde_json::json!({ "proxy_config": { "transit": { "server": "203.0.113.3" } } })
            .as_object()
            .expect("obj")
    ));
}

// ------------------------- 21. 出口探测：端到端 mock -------------------------

async fn spawn_probe_mock(
    proxy_get_body: serde_json::Value,
    shell_message: Option<&'static str>,
) -> (
    String,
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<Mutex<Option<String>>>,
) {
    use axum::routing::{get, post};
    let shell_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let shell_calls_for_handler = shell_calls.clone();
    let shell_cmd: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let shell_cmd_for_handler = shell_cmd.clone();
    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(move || {
                let body = proxy_get_body.clone();
                async move { Json(body) }
            }),
        )
        .route(
            "/android_api/v1/shell/{db_id}",
            post(move |Json(body): Json<serde_json::Value>| {
                let calls = shell_calls_for_handler.clone();
                let shell_cmd = shell_cmd_for_handler.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let cmd = body
                        .get("cmd")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    *shell_cmd.lock().expect("shell cmd mutex") = Some(cmd);
                    let data = match shell_message {
                        Some(message) => serde_json::json!({ "message": message }),
                        None => serde_json::json!({}),
                    };
                    Json(serde_json::json!({ "code": 200, "msg": "ok", "data": data }))
                }
            }),
        );
    let base_url = spawn_mock(router).await;
    (base_url, shell_calls, shell_cmd)
}

fn active_proxy_get_body(healthy: bool) -> serde_json::Value {
    serde_json::json!({
        "code": 200,
        "msg": "ok",
        "data": {
            "healthy": healthy,
            "engineType": 1,
            "applied_rev": 0,
            "proxy_config": {
                "name": "us-exit",
                "proxyType": "socks5",
                "server": "203.0.113.1",
                "port": 1080,
                "enabled": true
            }
        }
    })
}

#[tokio::test]
async fn proxy_probe_egress_succeeds_with_sync_shell_message() {
    let (base_url, shell_calls, shell_cmd) = spawn_probe_mock(
        active_proxy_get_body(true),
        Some("XIYA_PROBE:0:198.51.100.42"),
    )
    .await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(shell_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(result["egressOk"], true);
    assert_eq!(result["exitIp"], "198.51.100.42");
    assert_eq!(result["error"], serde_json::Value::Null);
    assert_eq!(result["status"], "egress_verified");
    assert_eq!(result["egressIp"], "198.51.100.42");
    assert_eq!(result["errorCode"], serde_json::Value::Null);
    assert_eq!(result["controlPlane"]["healthy"], true);
    assert_eq!(result["controlPlaneHealthy"], true);
    assert_eq!(result["engineType"], 1);
    assert_eq!(result["appliedRev"], 0);
    assert!(
        result["latencyMs"].is_u64() || result["latencyMs"].is_i64(),
        "latencyMs 应为数字: {result}"
    );

    let cmd = shell_cmd
        .lock()
        .expect("shell cmd mutex")
        .clone()
        .expect("应捕获 shell 命令");
    assert_eq!(cmd, super::probe::PROBE_SHELL_COMMAND);
    assert!(cmd.contains("https://api.ipify.org"));
    assert!(cmd.contains("https://icanhazip.com"));
    assert!(!cmd.contains("token="), "同步探测不应生成本机回调 token");
}

#[tokio::test]
async fn proxy_probe_egress_egress_wins_when_control_plane_healthy_false() {
    let (base_url, _, _) = spawn_probe_mock(
        active_proxy_get_body(false),
        Some("XIYA_PROBE:0:198.51.100.42"),
    )
    .await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(result["controlPlaneHealthy"], false);
    assert_eq!(result["egressOk"], true, "真实出口成功时 egressOk 必须为 true");
    assert_eq!(result["exitIp"], "198.51.100.42");
    assert_eq!(result["error"], serde_json::Value::Null);
    // 固件上报的 engineType=1 / applied_rev=0 原样返回
    assert_eq!(result["engineType"], 1);
    assert_eq!(result["appliedRev"], 0);
}

#[tokio::test]
async fn proxy_probe_egress_maps_curl_exit_and_invalid_exit_ip() {
    let (base_url, _, _) =
        spawn_probe_mock(active_proxy_get_body(true), Some("XIYA_PROBE:28:")).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["exitIp"], serde_json::Value::Null);
    assert_eq!(result["error"], "EGRESS_TIMEOUT");
    assert_eq!(result["status"], "egress_failed");
    assert_eq!(result["errorCode"], "EGRESS_TIMEOUT");

    let (base_url, _, _) =
        spawn_probe_mock(active_proxy_get_body(true), Some("XIYA_PROBE:0:not-an-ip")).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["exitIp"], serde_json::Value::Null);
    assert_eq!(result["error"], "INVALID_EXIT_IP");
}

#[tokio::test]
async fn proxy_probe_egress_maps_shell_output_unavailable() {
    for message in [Some(""), Some("garbage output"), None] {
        let (base_url, shell_calls, _) =
            spawn_probe_mock(active_proxy_get_body(true), message).await;
        let client = K30Client::new(&base_url).expect("构建 client");

        let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
        assert_eq!(shell_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(result["egressOk"], false);
        assert_eq!(result["exitIp"], serde_json::Value::Null);
        assert_eq!(result["error"], "SHELL_OUTPUT_UNAVAILABLE");
        assert_eq!(result["status"], "control_plane_only");
        assert_eq!(result["errorCode"], "SHELL_OUTPUT_UNAVAILABLE");
        assert_eq!(result["controlPlaneHealthy"], true);
    }
}

#[tokio::test]
async fn proxy_probe_egress_shell_submit_failure_is_structured() {
    use axum::routing::{get, post};

    let shell_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let shell_calls_for_handler = shell_calls.clone();
    let router = Router::new()
        .route(
            "/android_api/v1/cbs_proxy_get/{db_id}",
            get(|| async { Json(active_proxy_get_body(true)) }),
        )
        .route(
            "/android_api/v1/shell/{db_id}",
            post(move || {
                let calls = shell_calls_for_handler.clone();
                async move {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({ "code": 500, "msg": "shell failed" })),
                    )
                }
            }),
        );
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(shell_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["exitIp"], serde_json::Value::Null);
    assert_eq!(result["error"], "SHELL_SUBMIT_FAILED");
}

#[tokio::test]
async fn proxy_probe_egress_without_active_binding_skips_shell() {
    let (base_url, shell_calls, _) = spawn_probe_mock(
        serde_json::json!({
            "code": 200,
            "msg": "ok",
            "data": {
                "healthy": true,
                "engineType": 1,
                "applied_rev": 0,
                "proxy_config": null
            }
        }),
        Some("XIYA_PROBE:0:198.51.100.42"),
    )
    .await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let result = client.proxy_probe_egress("EDGE_1").await.expect("探测结果");
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["error"], "NO_ACTIVE_PROXY");
    assert_eq!(result["exitIp"], serde_json::Value::Null);
    assert_eq!(result["controlPlaneHealthy"], true);
    assert_eq!(result["engineType"], 1);
    assert_eq!(result["appliedRev"], 0);
    assert_eq!(
        shell_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "无绑定不应执行 curl 探测"
    );
}

#[tokio::test]
async fn proxy_probe_egress_control_plane_failure_is_structured() {
    let router = Router::new().fallback(|| async {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "code": 500, "msg": "boom" })),
        )
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");

    let result = client.proxy_probe_egress("EDGE_1").await.expect("结构化结果");
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["error"], "CONTROL_PLANE_UNAVAILABLE");
    assert_eq!(result["controlPlaneHealthy"], false);
    assert_eq!(result["engineType"], 0);
    assert_eq!(result["appliedRev"], 0);
    assert_eq!(result["exitIp"], serde_json::Value::Null);

    // 业务 code=0（配置测试失败等）同样视为控制面不可用
    let router = Router::new().fallback(|| async {
        Json(serde_json::json!({ "code": 0, "msg": "config test failed" }))
    });
    let base_url = spawn_mock(router).await;
    let client = K30Client::new(&base_url).expect("构建 client");
    let result = client.proxy_probe_egress("EDGE_1").await.expect("结构化结果");
    assert_eq!(result["egressOk"], false);
    assert_eq!(result["error"], "CONTROL_PLANE_UNAVAILABLE");
}

#[tokio::test]
async fn proxy_probe_egress_rejects_invalid_db_id() {
    let client = K30Client::new("http://127.0.0.1:1").expect("构建 client");
    let err = client
        .proxy_probe_egress("../bad")
        .await
        .expect_err("非法 db_id 应返回错误");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
}

#[tokio::test]
async fn create_instance_rejects_out_of_range_count_before_network() {
    let client = K30Client::new("http://127.0.0.1:1").expect("构建 client");
    let base = K30CreateInstanceInput {
        user_name: "user".to_string(),
        image_repository: "repo".to_string(),
        adi_id: None,
        count: 0,
        bool_start: false,
        bool_macvlan: false,
        country: None,
        locale: None,
        timezone: None,
        resolution: None,
        user_prop: None,
    };
    let err = client.create_instance(&base).await.expect_err("count=0 应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    let too_many = K30CreateInstanceInput {
        count: 13,
        ..base.clone()
    };
    let err = client
        .create_instance(&too_many)
        .await
        .expect_err("count=13 应被拒绝");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);

    // count=12 通过本地校验，进入网络层后因不可达返回 Network
    let boundary = K30CreateInstanceInput {
        count: 12,
        ..base
    };
    let err = client
        .create_instance(&boundary)
        .await
        .expect_err("不可达主机应返回 Network");
    assert_eq!(err.code, K30ErrorCode::Network);
}

/// 真机端到端验证（不随普通单测运行）：
/// 必需：`XIYA_K30_E2E_BASE_URL`、`XIYA_K30_E2E_DB_ID`
/// 可选：`XIYA_K30_E2E_PROXY_JSON`（存在时先执行 `proxy_replace`，不存在时直接探测当前绑定）
/// 通过同步 shell `data.message` 标记直接验证容器真实出口 IP；
/// 环境变量仅在本机进程内传递，测试不打印代理凭据、请求 JSON、宿主机地址或 db_id。
#[tokio::test]
#[ignore = "requires a live K30 host and XIYA_K30_E2E_BASE_URL/XIYA_K30_E2E_DB_ID"]
async fn live_k30_proxy_replace_and_egress_probe() {
    use serde_json::Value;
    use super::models::validate_k30_proxy_request;

    let required = |name: &str| {
        std::env::var(name).unwrap_or_else(|_| panic!("missing required environment variable {name}"))
    };
    let base_url = required("XIYA_K30_E2E_BASE_URL");
    let db_id = required("XIYA_K30_E2E_DB_ID");
    let client = K30Client::new(&base_url).expect("build K30 client");
    if let Ok(proxy_json) = std::env::var("XIYA_K30_E2E_PROXY_JSON") {
        let request: K30ProxyRequest = serde_json::from_str(&proxy_json)
            .expect("XIYA_K30_E2E_PROXY_JSON must be a valid K30ProxyRequest JSON object");
        validate_k30_proxy_request(&request)
            .expect("the E2E proxy request must pass local validation");
        let applied = client
            .proxy_replace(&db_id, &request)
            .await
            .expect("proxy_replace must succeed");
        assert_eq!(applied.get("code").and_then(Value::as_i64), Some(200));
    }
    // Invalid requests must be rejected before any old binding is cleared.
    let binding_before = client
        .proxy_get(&db_id)
        .await
        .expect("proxy_get before invalid request");
    let config_before = binding_before
        .pointer("/data/proxy_config")
        .cloned()
        .unwrap_or(Value::Null);
    assert!(
        !config_before.is_null(),
        "live test requires an existing active binding before checking invalid-request safety"
    );
    let invalid = K30ProxyRequest {
        name: Some("invalid-probe".to_string()),
        proxy_type: Some("http".to_string()),
        server: Some(String::new()),
        port: Some(0),
        ..Default::default()
    };
    let err = client
        .proxy_replace(&db_id, &invalid)
        .await
        .expect_err("invalid proxy request must be rejected locally");
    assert_eq!(err.code, K30ErrorCode::InvalidInput);
    let binding_after = client
        .proxy_get(&db_id)
        .await
        .expect("proxy_get after invalid request");
    assert_eq!(
        binding_after.pointer("/data/proxy_config"),
        Some(&config_before),
        "invalid request must not clear the existing binding"
    );
    let probe = client
        .proxy_probe_egress(&db_id)
        .await
        .expect("proxy_probe_egress must return a structured result");
    let egress_ok = probe.get("egressOk").and_then(Value::as_bool).unwrap_or(false);
    let exit_ip = probe
        .get("exitIp")
        .and_then(Value::as_str)
        .map(str::to_string);
    let error = probe
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_string);
    let status = probe
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let egress_ip = probe
        .get("egressIp")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let latency_ms = probe
        .get("latencyMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let active_protocol = probe
        .get("activeProtocol")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let diagnostic = probe
        .get("diagnostic")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let exit_country = probe
        .get("exitCountry")
        .and_then(Value::as_str)
        .map(str::to_string);
    let exit_region = probe
        .get("exitRegion")
        .and_then(Value::as_str)
        .map(str::to_string);
    let exit_city = probe
        .get("exitCity")
        .and_then(Value::as_str)
        .map(str::to_string);
    println!(
        "k30 egress probe: status={status} egressOk={egress_ok} egressIp={egress_ip} exitIp={} latencyMs={latency_ms} protocol={active_protocol} country={} region={} city={} diagnostic={diagnostic:?} error={error:?}",
        exit_ip.as_deref().unwrap_or("-"),
        exit_country.as_deref().unwrap_or("-"),
        exit_region.as_deref().unwrap_or("-"),
        exit_city.as_deref().unwrap_or("-"),
    );
    assert_eq!(status, "egress_verified");
    assert_eq!(egress_ip, exit_ip.as_deref().unwrap_or("-"));
    assert!(egress_ok, "real container egress must succeed: {error:?}");
    assert!(exit_ip
        .as_deref()
        .is_some_and(|ip| ip.parse::<std::net::IpAddr>().is_ok()));
    if let Some(expected_ip) = std::env::var("XIYA_K30_E2E_EXPECT_EXIT_IP")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        assert_eq!(
            exit_ip.as_deref(),
            Some(expected_ip.as_str()),
            "probe exitIp must match XIYA_K30_E2E_EXPECT_EXIT_IP"
        );
    }
    assert!(
        exit_country
            .as_deref()
            .is_some_and(|country| !country.trim().is_empty()),
        "live probe must include exitCountry from ip_geo"
    );
    assert!(
        exit_city
            .as_deref()
            .is_some_and(|city| !city.trim().is_empty()),
        "live probe must include exitCity from ip_geo"
    );
}

#[tokio::test]
async fn host_overview_in_strips_adi_pass_and_s5_text_everywhere() {
    use axum::routing::{get, post};

    let router = Router::new()
        .route("/v1/heartbeat", get(|| async { Json(ok_envelope()) }))
        .route(
            "/v1/get_adi_list",
            get(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": {
                        "list": [{ "id": 1, "name": "adi-1", "adi_pass": "secret-adi", "adiPass": "secret-adi2" }]
                    }
                }))
            }),
        )
        .route(
            "/container_api/v1/list_names",
            get(|| async {
                Json(serde_json::json!({ "code": 200, "data": ["EDGE_1"] }))
            }),
        )
        .route(
            "/container_api/v1/get_db",
            post(|| async {
                Json(serde_json::json!({
                    "code": 200,
                    "data": [{
                        "db_id": "EDGE_1",
                        "user_name": "phone-01",
                        "adi_pass": "secret-inst-1",
                        "adiPass": "secret-inst-2",
                        "s5_text": "socks5://u:p@198.51.100.10:1080"
                    }]
                }))
            }),
        )
        .fallback(|| async { Json(ok_envelope()) });
    let base_url = spawn_mock(router).await;
    let data_dir = std::env::temp_dir().join(format!("xiya-k30-ov-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&data_dir).expect("create temp data_dir");
    let ctx = crate::AppContext {
        data_dir: data_dir.clone(),
        persisted: std::sync::Arc::new(std::sync::Mutex::new(Ok(crate::storage::default_state()))),
        sessions: Default::default(),
        profile_lifecycle: Default::default(),
        local_api: Default::default(),
        remote_console: Default::default(),
        relay: Default::default(),
        local_team_server: Default::default(),
        team: Default::default(),
    };
    super::commands::save_host_in(
        &ctx,
        K30HostConfig {
            id: "mock-k30".to_string(),
            name: "Mock K30".to_string(),
            base_url,
            is_default: true,
            ..Default::default()
        },
    )
    .expect("save host");

    let ov = super::commands::host_overview_in(&ctx, Some("mock-k30"))
        .await
        .expect("host_overview_in");
    let serialized = serde_json::to_string(&ov).expect("serialize overview");
    for needle in [
        "adi_pass",
        "adiPass",
        "s5_text",
        "secret-adi",
        "secret-inst-1",
        "secret-inst-2",
    ] {
        assert!(
            !serialized.contains(needle),
            "overview leaked {needle}: {serialized}"
        );
    }

    let nested = sanitize_overview_json(serde_json::json!({
        "data": {
            "instances": [{ "db_id": "EDGE_2", "adi_pass": "leak-nested", "s5Text": "leak-s5" }],
            "adiList": [{ "id": 2, "adiPass": "leak-adi-nested" }]
        }
    }));
    let nested_str = serde_json::to_string(&nested).expect("serialize nested");
    assert!(!nested_str.contains("leak-nested"));
    assert!(!nested_str.contains("leak-s5"));
    assert!(!nested_str.contains("leak-adi-nested"));
    let _ = std::fs::remove_dir_all(&data_dir);
}
