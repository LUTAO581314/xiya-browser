    use super::*;
    use base64::Engine as _;
    use super::rest::{page_navigate_action, page_screenshot_action};

    fn context() -> AppContext {
        let mut state = crate::storage::default_state();
        state.local_api.api_token = new_token();
        AppContext {
            data_dir: std::env::temp_dir().join(format!("xiya-api-test-{}", uuid::Uuid::new_v4())),
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: Default::default(),
            profile_lifecycle: Default::default(),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        }
    }

    fn request(
        method: Method,
        uri: &str,
        bearer: Option<&str>,
        body: Value,
    ) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HOST, "127.0.0.1:18801");
        if let Some(token) = bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        builder
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    }

    async fn json_body(response: HttpResponse) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn fixed_default_and_discovery_match_active_listener() {
        assert_eq!(serde_json::from_value::<Settings>(json!({})).unwrap().api_port, 18910);
        assert_eq!(serde_json::from_value::<Settings>(json!({"apiPort":0})).unwrap().api_port, 0);
        let ctx = context();
        fs::create_dir_all(&ctx.data_dir).unwrap();
        let (listener, port) = bind(0).unwrap();
        assert_eq!(listener.local_addr().unwrap().ip(), std::net::Ipv4Addr::LOCALHOST);
        assert!(bind(port).is_err());
        let instance_id = uuid::Uuid::new_v4();
        let lock = lock_discovery(&ctx.data_dir).unwrap();
        assert!(lock_discovery(&ctx.data_dir).is_err());
        let mut runtime = Runtime {
            discovery_dir: Some(ctx.data_dir.clone()),
            discovery_lock: Some(lock),
            instance_id: Some(instance_id),
            port: Some(port),
            ..Runtime::default()
        };
        runtime.publish(&ctx.data_dir);
        assert!(runtime.error.is_none());
        assert_eq!(fs::read_to_string(ctx.data_dir.join("api.port")).unwrap().trim(), port.to_string());
        let endpoint: Value = serde_json::from_slice(&fs::read(ctx.data_dir.join("api.endpoint.json")).unwrap()).unwrap();
        assert_eq!(endpoint, json!({"service":SERVICE_NAME,"instanceId":instance_id,"port":port}));
        *ctx.local_api.0.lock().unwrap() = runtime;
        let health = handle(&ctx, Request::builder().uri("/health")
            .header(HOST, format!("127.0.0.1:{port}"))
            .body(Full::new(Bytes::new())).unwrap(), port).await;
        assert_eq!(json_body(health).await["data"]["instanceId"], endpoint["instanceId"]);
        ctx.local_api.stop();
        assert!(!ctx.data_dir.join("api.port").exists());
        assert!(!ctx.data_dir.join("api.endpoint.json").exists());
        // A concurrently spawned child can inherit the lock fd until it execs.
        // Retry briefly so the test checks release, not fork-timing luck.
        let mut reacquired = None;
        for _ in 0..100 {
            if let Ok(lock) = lock_discovery(&ctx.data_dir) {
                reacquired = Some(lock);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(reacquired.is_some(), "discovery lock was not released after stop");
        drop(reacquired);
        fs::remove_dir_all(&ctx.data_dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_allowlist_accepts_exact_loopback_and_preserves_auth() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        {
            let mut guard = ctx.persisted.lock().unwrap();
            let config = &mut guard.as_mut().unwrap().local_api;
            config.allow_proxy_hosts = checked_allowlist(vec!["LOCALHOST:18080".into()], loopback_authority).unwrap();
            config.allow_proxy_origins = checked_allowlist(vec!["http://localhost:18080".into()], loopback_origin).unwrap();
        }
        for (host, origin, credential, expected) in [
            ("localhost:18080", "http://localhost:18080", Some(token.as_str()), StatusCode::OK),
            ("localhost:18080", "http://localhost:18080", None, StatusCode::UNAUTHORIZED),
            ("localhost:18081", "http://localhost:18080", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("localhost:18080", "http://localhost:18081", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("localhost:18080", "null", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("evil.test:18080", "http://localhost:18080", Some(token.as_str()), StatusCode::FORBIDDEN),
        ] {
            let mut req = request(Method::GET, "/api/v1/profiles", credential, Value::Null);
            req.headers_mut().insert(HOST, host.parse().unwrap());
            req.headers_mut().insert(ORIGIN, origin.parse().unwrap());
            assert_eq!(handle(&ctx, req, 18801).await.status(), expected);
        }
        assert!(checked_allowlist(vec!["https://localhost:18080/path".into()], loopback_origin).is_err());
        assert!(checked_allowlist(vec!["*".into()], loopback_authority).is_err());
    }

    #[tokio::test]
    async fn inspection_reports_unknown_for_inactive_profiles() {
        let ctx = context();
        let profile = crate::create_profile_in(&ctx, serde_json::from_value(json!({
            "name":"test-inspection", "startUrl":"https://service.example/"
        })).unwrap()).unwrap();
        let token = settings(&ctx).unwrap().api_token;
        let route = format!("/api/v1/profiles/{}/inspection", profile.id);
        let response = handle(&ctx, request(Method::GET, &route, Some(&token), Value::Null), 18801).await;
        assert_eq!(json_body(response).await["data"]["status"], "unknown");
        fs::remove_dir_all(&ctx.data_dir).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "opens an isolated visible Chromium profile against a loopback fixture"]
    async fn e2e_switch_modes_and_keep_profile_data() {
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let ctx = context();
        let fixture = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = fixture.local_addr().unwrap();
        let visited = Arc::new(AtomicBool::new(false));
        let first_visit = visited.clone();
        let site = tokio::spawn(async move {
            while let Ok((mut stream, _)) = fixture.accept().await {
                let mut request = [0; 2048];
                let Ok(Ok(received)) = timeout(Duration::from_secs(2), stream.read(&mut request)).await else {
                    continue;
                };
                let set_cookie = if request[..received].starts_with(b"GET / HTTP/")
                    && !first_visit.swap(true, Ordering::SeqCst) {
                    "Set-Cookie: xiya_fixture=continuity; Max-Age=600; Path=/\r\n"
                } else {
                    ""
                };
                let body = "<!doctype html><title>Xiya local test</title><p>Fixture</p>";
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n{set_cookie}\r\n{body}", body.len());
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        let profile = crate::create_profile_in(&ctx, serde_json::from_value(json!({
            "name": "Xiya local fixture", "startUrl": format!("http://{address}/"),
            "clearOnClose": true,
        })).unwrap()).unwrap();
        let token = settings(&ctx).unwrap().api_token;
        let prefix = format!("/api/v1/profiles/{}", profile.id);
        let launch = format!("{prefix}/launch");
        let validated = std::panic::AssertUnwindSafe(async {
            let result = |method, route: &str, body| {
                let req = request(method, route, Some(&token), body);
                handle(&ctx, req, 18801)
            };
            let manual = json_body(result(Method::POST, &launch, json!({"mode":"manual"})).await).await;
            assert_eq!(manual["data"]["mode"], "manual", "{manual}");
            assert!(manual["data"]["wsEndpoint"].is_null());
            timeout(Duration::from_secs(10), async {
                while !visited.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(50)).await; }
            }).await.expect("Chromium loaded fixture");
            tokio::time::sleep(Duration::from_millis(700)).await;
            let conflict = result(Method::POST, &launch, json!({"mode":"agent"})).await;
            assert_eq!(conflict.status(), StatusCode::CONFLICT);
            let agent = json_body(result(Method::POST, &launch, json!({
                "mode":"agent", "restartIfRunning":true
            })).await).await;
            assert_eq!(agent["data"]["mode"], "agent", "{agent}");
            assert!(agent["data"]["wsEndpoint"].as_str().is_some());
            assert_ne!(manual["data"]["pid"], agent["data"]["pid"]);
            let reused = json_body(result(Method::POST, &launch, json!({"mode":"agent"})).await).await;
            assert_eq!(agent["data"]["pid"], reused["data"]["pid"]);

            let cookie_route = format!("{prefix}/cookies/export");
            let export = json_body(result(Method::GET, &cookie_route, Value::Null).await).await;
            assert!(export["data"]["cookies"].as_array().is_some_and(|cookies| {
                cookies.iter().any(|cookie| cookie["name"] == "xiya_fixture" && cookie["value"] == "continuity")
            }), "{export}");
            let inject = json_body(result(Method::POST, &format!("{prefix}/cookies/inject"), json!({
                "url":format!("http://{address}/"), "cookies":"xiya_probe=local-demo"
            })).await).await;
            assert_eq!(inject["data"]["injected"], 1, "{inject}");
            let inspection = format!("{prefix}/inspection?successTitle=Xiya%20local%20test");
            timeout(Duration::from_secs(8), async {
                loop {
                    let report = json_body(result(Method::GET, &inspection, Value::Null).await).await;
                    if report["data"]["status"] == "online" { break; }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }).await.expect("inspection confirmed fixture title");
            crate::launcher::mark_session_needs_human(&ctx.sessions, &profile.id, agent["data"]["pid"].as_u64().unwrap() as u32, true).await;
            let takeover = result(Method::POST, &launch, json!({"mode":"manual","restartIfRunning":true})).await;
            assert_eq!(takeover.status(), StatusCode::CONFLICT);
            crate::launcher::mark_session_needs_human(&ctx.sessions, &profile.id, agent["data"]["pid"].as_u64().unwrap() as u32, false).await;
            ctx.change(|state| {
                state.profiles.iter_mut().find(|item| item.id == profile.id).unwrap().clear_on_close = false;
                Ok(())
            }).unwrap();
            let manual_again = json_body(result(Method::POST, &launch, json!({
                "mode":"manual", "restartIfRunning":true
            })).await).await;
            assert_eq!(manual_again["data"]["mode"], "manual", "{manual_again}");
            let close = json_body(result(Method::POST, &format!("{prefix}/close"), Value::Null).await).await;
            assert_eq!(close["data"]["closed"], true);
            let reopened = json_body(result(Method::POST, &launch, json!({"mode":"agent"})).await).await;
            assert_eq!(reopened["data"]["mode"], "agent", "{reopened}");
            let persisted = json_body(result(Method::GET, &cookie_route, Value::Null).await).await;
            assert!(persisted["data"]["cookies"].as_array().is_some_and(|cookies| {
                cookies.iter().any(|cookie| cookie["name"] == "xiya_fixture" && cookie["value"] == "continuity")
            }), "{persisted}");
        }).catch_unwind().await;
        let _ = crate::close_profile_in(&ctx, profile.id).await;
        site.abort();
        let _ = fs::remove_dir_all(&ctx.data_dir);
        if let Err(error) = validated {
            std::panic::resume_unwind(error);
        }
    }

    #[tokio::test]
    async fn public_health_and_protected_requests() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let health = handle(
            &ctx,
            request(Method::GET, "/health", None, Value::Null),
            18801,
        )
        .await;
        assert_eq!(health.status(), StatusCode::OK);
        assert_eq!(json_body(health).await["data"]["version"], VERSION);
        for (credential, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("wrong"), StatusCode::UNAUTHORIZED),
            (Some(token.as_str()), StatusCode::OK),
        ] {
            let response = handle(
                &ctx,
                request(
                    Method::GET,
                    "/api/v1/profiles?includeSecrets=true",
                    credential,
                    Value::Null,
                ),
                18801,
            )
            .await;
            assert_eq!(response.status(), expected);
        }
        let mut cross_origin = request(Method::GET, "/health", None, Value::Null);
        cross_origin
            .headers_mut()
            .insert(ORIGIN, "https://example.test".parse().unwrap());
        assert_eq!(
            handle(&ctx, cross_origin, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
        // agent 模式已放开给本地 API：不存在的环境仍返回 400，但错误信息不再是模式拒绝。
        let agent = request(
            Method::POST,
            "/api/v1/profiles/prof-test/launch",
            Some(&token),
            json!({"mode":"agent"}),
        );
        let response = handle(&ctx, agent, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = json_body(response).await;
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
        let invalid_mode = request(
            Method::POST,
            "/api/v1/profiles/prof-test/launch",
            Some(&token),
            json!({"mode":"headless"}),
        );
        let response = handle(&ctx, invalid_mode, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("manual 或 agent"));
    }

    #[tokio::test]
    async fn mcp_negotiates_and_lists_management_tools() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let initialize = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}
            }),
        );
        let result = json_body(handle(&ctx, initialize, 18801).await).await;
        assert_eq!(result["id"], 1);
        assert_eq!(result["result"]["protocolVersion"], "2025-11-25");
        let list = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        );
        let result = json_body(handle(&ctx, list, 18801).await).await;
        let names: Vec<&str> = result["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "list_profiles",
                "list_proxies",
                "test_proxy",
                "create_profile",
                "bind_proxy",
                "update_profile_tags",
                "check_profile_consistency",
                "launch_profile",
                "close_profile",
                "list_sessions",
                "inject_cookies",
                "export_cookies",
                "export_storage_state",
                "import_storage_state",
                "page_navigate",
                "page_snapshot",
                "page_screenshot",
                "human_click",
                "human_type",
                "human_scroll",
                "manage_guardrails",
                "list_team_posts",
                "download_team_media",
                "update_team_post_status",
                "page_upload_files",
                "edge_list_hosts",
                "edge_host_status",
                "edge_list_instances",
                "edge_create_instance",
                "edge_instance_action",
                "edge_proxy_get",
                "edge_proxy_set",
                "edge_proxy_stop",
                "edge_proxy_probe_egress",
                "edge_screenshot",
                "edge_adb_info",
                "edge_exec_shell",
                "edge_gps_inject",
                "edge_install_apk_batch",
                "edge_upload_file_batch",
                "edge_update_user_prop",
            ]
        );
        assert_eq!(names.len(), 41);
        let definitions = result["result"]["tools"].as_array().unwrap().clone();
        for schema in &definitions {
            assert_eq!(schema["inputSchema"]["additionalProperties"], false);
        }
        let launch = definitions
            .iter()
            .find(|tool| tool["name"] == "launch_profile")
            .unwrap();
        assert_eq!(
            launch["inputSchema"]["properties"]["mode"]["enum"],
            json!(["manual", "agent"])
        );
        assert_eq!(launch["inputSchema"]["required"], json!(["profileId"]));
        let export = definitions
            .iter()
            .find(|tool| tool["name"] == "export_cookies")
            .unwrap();
        assert_eq!(
            export["inputSchema"]["properties"]["save"]["type"],
            "boolean"
        );
        let inject = definitions
            .iter()
            .find(|tool| tool["name"] == "inject_cookies")
            .unwrap();
        assert_eq!(
            inject["inputSchema"]["properties"]["cookies"]["maxLength"],
            COOKIE_REQUEST_LIMIT
        );
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_profiles","arguments":{}}
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["content"][0]["text"], "[]");
    }

    #[tokio::test]
    async fn mcp_validates_management_tool_arguments_and_dispatches_known_ids() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        for (tool, args) in [
            ("close_profile", json!({})),
            ("close_profile", json!({"profileId": 42})),
            (
                "close_profile",
                json!({"profileId":"prof-demo","extra":true}),
            ),
            ("close_profile", json!({"profileId":"prof-../other"})),
            ("test_proxy", json!({"profileId":"prof-demo"})),
            ("test_proxy", json!({"proxyId":"px-"})),
            ("list_profiles", json!(null)),
            ("launch_profile", json!({})),
            ("launch_profile", json!({"profileId":"prof-demo","mode":"headless"})),
            ("launch_profile", json!({"profileId":"prof-demo","mode":42})),
            (
                "launch_profile",
                json!({"profileId":"prof-demo","extra":true}),
            ),
            ("inject_cookies", json!({"profileId":"prof-demo","cookies":42})),
            ("inject_cookies", json!({"profileId":"prof-demo","url":42})),
            ("export_cookies", json!({})),
            (
                "export_cookies",
                json!({"profileId":"prof-demo","save":"yes"}),
            ),
            (
                "export_cookies",
                json!({"profileId":"prof-demo","cookies":"x"}),
            ),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["error"]["code"], -32602, "{tool}");
        }

        let close = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"close_profile","arguments":{"profileId":"prof-demo"}}
            }),
        );
        let closed = json_body(handle(&ctx, close, 18801).await).await;
        assert_eq!(closed["result"]["isError"], false);
        assert_eq!(closed["result"]["content"][0]["text"], "{\"closed\":false}");

        let proxy = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"test_proxy","arguments":{"proxyId":"px-missing"}}
            }),
        );
        let result = json_body(handle(&ctx, proxy, 18801).await).await;
        assert_eq!(result["result"]["isError"], true);
        assert!(result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("px-missing"));

        // 新增的 CDP / Cookie 工具复用既有业务函数：环境不存在时以工具错误返回，而不是参数错误。
        for (id, tool, args) in [
            (
                10,
                "launch_profile",
                json!({"profileId":"prof-demo","mode":"agent"}),
            ),
            (11, "inject_cookies", json!({"profileId":"prof-demo"})),
            (
                12,
                "export_cookies",
                json!({"profileId":"prof-demo","save":true}),
            ),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["result"]["isError"], true, "{tool}");
            assert!(
                result["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("找不到环境"),
                "{tool}"
            );
        }
    }

    #[tokio::test]
    async fn mcp_enforces_original_authority_and_token_checks_before_dispatch() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let payload = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        for credential in [None, Some("incorrect")] {
            let denied = handle(
                &ctx,
                request(Method::POST, "/mcp", credential, payload.clone()),
                18801,
            )
            .await;
            assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        }
        let mut other_host = request(Method::POST, "/mcp", Some(&token), payload.clone());
        other_host
            .headers_mut()
            .insert(HOST, "example.test:18801".parse().unwrap());
        assert_eq!(
            handle(&ctx, other_host, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
        let mut other_origin = request(Method::POST, "/mcp", Some(&token), payload);
        other_origin
            .headers_mut()
            .insert(ORIGIN, "https://example.test".parse().unwrap());
        assert_eq!(
            handle(&ctx, other_origin, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
    }

    fn raw_request(
        method: Method,
        uri: &str,
        bearer: Option<&str>,
        body: Vec<u8>,
    ) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HOST, "127.0.0.1:18801");
        if let Some(token) = bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        builder.body(Full::new(Bytes::from(body))).unwrap()
    }

    #[tokio::test]
    async fn rest_cookie_endpoints_and_body_limits() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        for (body, expected, contains) in [
            (
                json!({"cookies":42}),
                StatusCode::BAD_REQUEST,
                "cookies 必须是字符串",
            ),
            (
                json!({"url":42}),
                StatusCode::BAD_REQUEST,
                "url 必须是字符串",
            ),
            (
                json!({"cookie":"x"}),
                StatusCode::BAD_REQUEST,
                "不支持的字段",
            ),
            (
                json!({"cookies":"a=b"}),
                StatusCode::BAD_REQUEST,
                "找不到环境",
            ),
        ] {
            let response = handle(
                &ctx,
                request(
                    Method::POST,
                    "/api/v1/profiles/prof-missing/cookies/inject",
                    Some(&token),
                    body,
                ),
                18801,
            )
            .await;
            assert_eq!(response.status(), expected);
            assert!(json_body(response).await["error"]
                .as_str()
                .unwrap()
                .contains(contains));
        }
        // 注入端点放宽到 512 KiB：300 KiB 请求体通过限流，随后因环境不存在返回 400。
        let response = handle(
            &ctx,
            request(
                Method::POST,
                "/api/v1/profiles/prof-missing/cookies/inject",
                Some(&token),
                json!({"cookies": "a".repeat(300 * 1024)}),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
        // 超过 512 KiB 仍被限流。
        let response = handle(
            &ctx,
            raw_request(
                Method::POST,
                "/api/v1/profiles/prof-missing/cookies/inject",
                Some(&token),
                format!("{{\"cookies\":\"{}\"}}", "a".repeat(COOKIE_REQUEST_LIMIT)).into_bytes(),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // 其他端点保持 64 KiB 上限。
        let response = handle(
            &ctx,
            raw_request(
                Method::POST,
                "/api/v1/profiles",
                Some(&token),
                format!("{{\"name\":\"{}\"}}", "a".repeat(REQUEST_LIMIT)).into_bytes(),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // 导出 Cookie：save 参数校验与环境不存在。
        let invalid = request(
            Method::GET,
            "/api/v1/profiles/prof-missing/cookies/export?save=yes",
            Some(&token),
            Value::Null,
        );
        assert_eq!(
            handle(&ctx, invalid, 18801).await.status(),
            StatusCode::BAD_REQUEST
        );
        let missing = request(
            Method::GET,
            "/api/v1/profiles/prof-missing/cookies/export?save=true",
            Some(&token),
            Value::Null,
        );
        let response = handle(&ctx, missing, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
    }

    #[test]
    fn tool_arguments_reject_overlong_and_mistyped_strings() {
        let args = json!({"cookies": "x".repeat(COOKIE_REQUEST_LIMIT + 1)});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "cookies", COOKIE_REQUEST_LIMIT),
            Err("字符串参数超过长度上限")
        );
        let args = json!({"url": 42});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "url", 4096),
            Err("字符串参数类型无效")
        );
        let args = json!({"url": "https://example.com/login"});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "url", 4096).unwrap().as_deref(),
            Some("https://example.com/login")
        );
    }

    #[test]
    fn session_summary_exposes_cdp_endpoint() {
        let view = RunningSessionView {
            profile_id: "prof-demo".into(),
            mode: "agent".into(),
            pid: 42,
            cdp_port: Some(9333),
            ws_endpoint: Some("ws://127.0.0.1:9333/devtools/browser/abc".into()),
            bridge_port: Some(18888),
            started_at: "2026-12-09T00:00:00+08:00".into(),
            needs_human: true,
        };
        let summary = session_summary(&view);
        assert_eq!(summary["cdpPort"], 9333);
        assert_eq!(
            summary["wsEndpoint"],
            "ws://127.0.0.1:9333/devtools/browser/abc"
        );
        assert_eq!(summary["bridgePort"], 18888);
        assert_eq!(summary["status"], "needs_human");
    }

    #[tokio::test]
    async fn dynamic_port_binds_only_to_ipv4_loopback() {
        let (listener, port) = bind(0).unwrap();
        assert!(port > 0);
        assert_eq!(
            listener.local_addr().unwrap().ip(),
            std::net::Ipv4Addr::LOCALHOST
        );
    }

    #[tokio::test]
    async fn mcp_and_rest_closed_loop_management_and_guardrail_blocking() {
        let ctx = context();
        fs::create_dir_all(&ctx.data_dir).unwrap();
        let token = settings(&ctx).unwrap().api_token;

        // Seed a proxy in state (with password that must NOT leak in list_proxies).
        ctx.change(|state| {
            state.proxies.push(crate::models::ProxyConfig {
                id: "px-us-1".into(),
                label: "US SOCKS5 1.1.1.1".into(),
                proxy_type: "socks5".into(),
                host: "1.1.1.1".into(),
                port: 1080,
                username: "u".into(),
                password: "secret-password".into(),
                expected_country: "US".into(),
                last_check: None,
                relay: None,
            });
            Ok(())
        })
        .unwrap();

        let call_tool = |id: u64, name: &str, args: Value| {
            let req = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": args }
                }),
            );
            handle(&ctx, req, 18801)
        };

        // 1. list_proxies
        let res = json_body(call_tool(1, "list_proxies", json!({})).await).await;
        assert_eq!(res["result"]["isError"], false);
        let proxies: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(proxies.as_array().unwrap().len(), 1);
        assert_eq!(proxies[0]["id"], "px-us-1");
        assert!(proxies[0].get("password").is_none());

        // 2. create_profile (verifies autoTimezoneByIp + autoLangByIp default true + enriched summary)
        let res = json_body(
            call_tool(
                2,
                "create_profile",
                json!({
                    "name": "AI Agent US",
                    "group": "US",
                    "tags": ["warm"],
                    "platform": "tiktok"
                }),
            )
            .await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");
        let created: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let pid = created["id"].as_str().unwrap().to_string();
        assert!(pid.starts_with("prof-"));
        assert_eq!(created["spoofFocusVisibility"], true);
        assert_eq!(created["guardrails"]["maxActionsPerHour"], 120);
        // Writable alignment fields must also be readable back for AI verification.
        assert_eq!(created["autoTimezoneByIp"], true);
        assert_eq!(created["autoLangByIp"], true);
        assert!(created["acceptLang"].is_string());
        assert_eq!(created["webgpuPolicy"], "disabled");
        assert!(created["deviceScaleFactor"].is_number());
        assert!(created.get("cookies").is_none() && created.get("accountPassword").is_none());

        // Verify create_profile_in defaults both auto_timezone_by_ip & auto_lang_by_ip to true.
        let stored_prof = ctx
            .read(|state| {
                Ok(state
                    .profiles
                    .iter()
                    .find(|p| p.id == pid)
                    .cloned()
                    .unwrap())
            })
            .unwrap();
        assert!(stored_prof.auto_timezone_by_ip);
        assert!(stored_prof.auto_lang_by_ip);

        // 3. bind_proxy (bind then unbind null)
        let res = json_body(
            call_tool(3, "bind_proxy", json!({ "profileId": pid, "proxyId": "px-us-1" })).await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");
        let bound: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(bound["proxyId"], "px-us-1");

        let res = json_body(
            call_tool(4, "bind_proxy", json!({ "profileId": pid, "proxyId": null })).await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");
        let unbound: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(unbound["proxyId"].is_null());

        // 4. update_profile_tags & check_profile_consistency
        let res = json_body(
            call_tool(
                5,
                "update_profile_tags",
                json!({ "profileId": pid, "tags": ["vip", "verified", "vip"] }),
            )
            .await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");
        let tagged: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(tagged["tags"], json!(["vip", "verified"]));

        let res = json_body(
            call_tool(6, "check_profile_consistency", json!({ "profileId": pid })).await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");
        let consistency: Value =
            serde_json::from_str(res["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(consistency["ok"], true);

        // 5. manage_guardrails rate-limit/cooldown blocking + REST 429 propagation
        let res = json_body(
            call_tool(
                7,
                "manage_guardrails",
                json!({
                    "profileId": pid,
                    "action": "configure",
                    "guardrails": {
                        "enabled": true,
                        "maxActionsPerHour": 1,
                        "maxActionsPerDay": 10,
                        "maxLaunchesPerDay": 5,
                        "quietHoursEnabled": false,
                        "activeHourStart": 8,
                        "activeHourEnd": 23,
                        "cooldownMinutesOnLimit": 15
                    }
                }),
            )
            .await,
        )
        .await;
        assert_eq!(res["result"]["isError"], false, "{res}");

        // First action consumes the single allowed hourly budget (even if CDP isn't running, budget recorded first).
        let _ = call_tool(8, "page_snapshot", json!({ "profileId": pid })).await;
        // Second action hits RATE_LIMIT_COOLDOWN.
        let blocked = json_body(
            call_tool(9, "page_navigate", json!({ "profileId": pid, "url": "https://example.com" }))
                .await,
        )
        .await;
        assert_eq!(blocked["result"]["isError"], true);
        assert!(blocked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("RATE_LIMIT_COOLDOWN:"));

        // REST returns 429 during cooldown.
        let rest_blocked = handle(
            &ctx,
            request(
                Method::POST,
                &format!("/api/v1/profiles/{pid}/page/scroll"),
                Some(&token),
                json!({ "deltaY": 200 }),
            ),
            18801,
        )
        .await;
        assert_eq!(rest_blocked.status(), StatusCode::TOO_MANY_REQUESTS);

        // Reset cooldown, then trigger human takeover -> blocks with NEEDS_HUMAN_TAKEOVER (REST 409).
        let reset = json_body(
            call_tool(
                10,
                "manage_guardrails",
                json!({ "profileId": pid, "action": "reset_cooldown" }),
            )
            .await,
        )
        .await;
        assert_eq!(reset["result"]["isError"], false);

        // Insert a dummy running session to verify needs_human blocking on running sessions.
        #[cfg(windows)]
        let child = std::process::Command::new("cmd")
            .args(["/C", "timeout", "/T", "5", "/NOBREAK"])
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        {
            let mut sessions = ctx.sessions.sessions.lock().await;
            sessions.insert(
                pid.clone(),
                crate::launcher::RunningSession {
                    profile_id: pid.clone(),
                    mode: "agent".into(),
                    pid: child.id(),
                    cdp_port: Some(19999),
                    ws_endpoint: None,
                    bridge_port: None,
                    started_at: "2026-12-12T00:00:00Z".into(),
                    started_instant: std::time::Instant::now(),
                    needs_human: false,
                    clear_on_close: false,
                    user_data_dir: ctx.data_dir.join("profiles").join(&pid),
                    child,
                    bridge: None,
                    resolved_geo: None,
                    emulation_guard: None,
                    cursor_pos: (240.0, 180.0),
                    spoof_focus: true,
                },
            );
        }

        let takeover = json_body(
            call_tool(
                11,
                "manage_guardrails",
                json!({ "profileId": pid, "action": "request_takeover", "reason": "Turnstile" }),
            )
            .await,
        )
        .await;
        assert_eq!(takeover["result"]["isError"], false, "{takeover}");

        let blocked_human = json_body(
            call_tool(12, "human_click", json!({ "profileId": pid, "selector": "#btn" })).await,
        )
        .await;
        assert_eq!(blocked_human["result"]["isError"], true);
        assert!(blocked_human["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("NEEDS_HUMAN_TAKEOVER:"));

        let rest_human = handle(
            &ctx,
            request(
                Method::POST,
                &format!("/api/v1/profiles/{pid}/page/navigate"),
                Some(&token),
                json!({ "url": "https://example.com" }),
            ),
            18801,
        )
        .await;
        assert_eq!(rest_human.status(), StatusCode::CONFLICT);

        let cleared = json_body(
            call_tool(
                13,
                "manage_guardrails",
                json!({ "profileId": pid, "action": "clear_takeover" }),
            )
            .await,
        )
        .await;
        assert_eq!(cleared["result"]["isError"], false);

        // Clean up dummy process.
        let _ = crate::launcher::close_profile_session(&ctx.sessions, &pid).await;
        let _ = fs::remove_dir_all(&ctx.data_dir);
    }

    #[tokio::test]
    async fn mcp_and_rest_validate_team_hub_and_upload_arguments_and_dispatch() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;

        for (tool, args) in [
            ("list_team_posts", json!({ "extra": true })),
            ("list_team_posts", json!({ "status": "archived" })),
            ("list_team_posts", json!({ "profileId": "bad-id" })),
            ("list_team_posts", json!({ "limit": 0 })),
            ("download_team_media", json!({})),
            ("download_team_media", json!({ "mediaId": "../escape" })),
            (
                "download_team_media",
                json!({ "mediaId": "med-1", "claimForProfileId": "bad-id" }),
            ),
            ("download_team_media", json!({ "mediaId": "med-1", "saveAsPath": "  " })),
            ("update_team_post_status", json!({})),
            (
                "update_team_post_status",
                json!({ "postId": "../bad", "status": "published" }),
            ),
            (
                "update_team_post_status",
                json!({ "postId": "post-1", "status": "archived" }),
            ),
            (
                "update_team_post_status",
                json!({ "postId": "post-1", "status": "claimed", "profileId": "bad-id" }),
            ),
            ("page_upload_files", json!({ "profileId": "prof-demo", "files": [] })),
            ("page_upload_files", json!({ "profileId": "prof-demo", "files": ["  "] })),
            (
                "page_upload_files",
                json!({ "profileId": "prof-demo", "files": ["a.mp4"], "backendNodeId": 1.5 }),
            ),
            ("page_upload_files", json!({ "profileId": "bad", "files": ["a.mp4"] })),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["error"]["code"], -32602, "{tool} {args}");
        }

        // Valid arguments dispatch to business logic and return tool errors when unauthenticated/missing.
        for (tool, args, expected_substr) in [
            ("list_team_posts", json!({ "status": "pending", "limit": 10 }), "单机模式"),
            (
                "download_team_media",
                json!({ "postId": "post-1", "mediaId": "med-1", "claimForProfileId": "prof-demo" }),
                "单机模式",
            ),
            (
                "update_team_post_status",
                json!({ "postId": "post-1", "status": "published", "publishedUrl": "https://tiktok.com/@a/video/1" }),
                "单机模式",
            ),
            (
                "page_upload_files",
                json!({ "profileId": "prof-missing", "files": ["missing-file.mp4"], "selector": "input[type=\"file\"]" }),
                "找不到环境",
            ),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["result"]["isError"], true, "{tool}");
            let text = result["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains(expected_substr), "{tool}: {text}");
        }

        // REST route wiring & validation checks.
        let posts_bad_limit = handle(
            &ctx,
            request(Method::GET, "/api/v1/team-hub/posts?limit=0", Some(&token), Value::Null),
            18801,
        )
        .await;
        assert_eq!(posts_bad_limit.status(), StatusCode::BAD_REQUEST);

        let posts_unauth = handle(
            &ctx,
            request(Method::GET, "/api/v1/team-hub/posts?group=US&status=pending", Some(&token), Value::Null),
            18801,
        )
        .await;
        assert_eq!(posts_unauth.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(posts_unauth).await["error"]
            .as_str()
            .unwrap()
            .contains("单机模式"));

        let msg_missing_body = handle(
            &ctx,
            request(Method::POST, "/api/v1/team-hub/messages", Some(&token), json!({ "channelGroup": "*" })),
            18801,
        )
        .await;
        assert_eq!(msg_missing_body.status(), StatusCode::BAD_REQUEST);

        let dl_unauth = handle(
            &ctx,
            request(
                Method::POST,
                "/api/v1/team-hub/posts/post-1/download-media",
                Some(&token),
                json!({ "mediaId": "med-1" }),
            ),
            18801,
        )
        .await;
        assert_eq!(dl_unauth.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(dl_unauth).await["error"]
            .as_str()
            .unwrap()
            .contains("单机模式"));

        let status_missing = handle(
            &ctx,
            request(
                Method::PATCH,
                "/api/v1/team-hub/posts/post-1/status",
                Some(&token),
                json!({}),
            ),
            18801,
        )
        .await;
        assert_eq!(status_missing.status(), StatusCode::BAD_REQUEST);

        let upload_missing = handle(
            &ctx,
            request(
                Method::POST,
                "/api/v1/profiles/prof-missing/page/upload",
                Some(&token),
                json!({ "files": ["clip.mp4"] }),
            ),
            18801,
        )
        .await;
        assert_eq!(upload_missing.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(upload_missing).await["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
    }

    /// Minimal PNG header + IHDR (1280x720) used to exercise image dimensions parsing.
    const TEST_PNG_BYTES: [u8; 28] = [
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A,
        0x00, 0x00, 0x00, 0x0D,
        b'I', b'H', b'D', b'R',
        0x00, 0x00, 0x05, 0x00,
        0x00, 0x00, 0x02, 0xD0,
        0x08, 0x06, 0x00, 0x00,
    ];

    /// Minimal JPEG with APP0 + SOF0 (1280x720) + EOI.
    fn test_jpeg_bytes() -> Vec<u8> {
        vec![
            0xFF, 0xD8,
            0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00,
            0xFF, 0xC0, 0x00, 0x11, 0x08, 0x02, 0xD0, 0x05, 0x00, 0x03,
            0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01,
            0xFF, 0xD9,
        ]
    }

    #[test]
    fn mcp_screenshot_image_blocks_normalize_mime_and_strip_data_url_prefix() {
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(TEST_PNG_BYTES);
        let page_png = super::mcp::mcp_screenshot_image_result(
            "page_screenshot",
            &json!({
                "profileId": "prof-demo",
                "format": "png",
                "data": png_b64,
            }),
        )
        .expect("page_screenshot png 应转换为 image content block");
        assert_eq!(page_png["isError"], false);
        let content = page_png["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["mimeType"], "image/png");
        assert_eq!(
            content[0]["data"].as_str(),
            Some(png_b64.as_str()),
            "image data 必须是原始 base64，不带 data URL 前缀"
        );
        assert_eq!(content[1]["type"], "text");
        let text = content[1]["text"].as_str().unwrap();
        assert!(
            !text.contains(png_b64.as_str()),
            "metadata text 不应重复塞入 base64 载荷"
        );
        let meta: Value = serde_json::from_str(text).unwrap();
        assert_eq!(meta["mimeType"], "image/png");
        assert_eq!(meta["bytes"].as_u64(), Some(TEST_PNG_BYTES.len() as u64));
        assert_eq!(meta["width"].as_u64(), Some(1280));
        assert_eq!(meta["height"].as_u64(), Some(720));
        assert_eq!(meta["profileId"], "prof-demo");
        assert_eq!(meta["format"], "png");

        let jpeg_bytes = test_jpeg_bytes();
        let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
        // page_screenshot 即使 data 字段带 data URL 前缀，也必须剥离并输出 image/jpeg。
        let prefixed = format!("data:image/jpeg;base64,{jpeg_b64}");
        let page_jpeg = super::mcp::mcp_screenshot_image_result(
            "page_screenshot",
            &json!({ "profileId": "prof-demo", "format": "jpeg", "data": prefixed }),
        )
        .expect("page_screenshot jpeg 应转换为 image content block");
        assert_eq!(page_jpeg["content"][0]["type"], "image");
        assert_eq!(page_jpeg["content"][0]["mimeType"], "image/jpeg");
        assert_eq!(page_jpeg["content"][0]["data"].as_str(), Some(jpeg_b64.as_str()));
        let meta: Value =
            serde_json::from_str(page_jpeg["content"][1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta["bytes"].as_u64(), Some(jpeg_bytes.len() as u64));
        assert_eq!(meta["width"].as_u64(), Some(1280));
        assert_eq!(meta["height"].as_u64(), Some(720));

        // edge_screenshot: data:image/jpg;base64,... 的 MIME 必须归一化为 image/jpeg。
        let data_url = format!("data:image/jpg;base64,{jpeg_b64}");
        let edge = super::mcp::mcp_screenshot_image_result(
            "edge_screenshot",
            &json!({ "dataUrl": data_url, "contentType": "image/jpg" }),
        )
        .expect("edge_screenshot 应转换为 image content block");
        assert_eq!(edge["isError"], false);
        assert_eq!(edge["content"][0]["type"], "image");
        assert_eq!(edge["content"][0]["mimeType"], "image/jpeg");
        assert_eq!(edge["content"][0]["data"].as_str(), Some(jpeg_b64.as_str()));
        let meta: Value =
            serde_json::from_str(edge["content"][1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta["mimeType"], "image/jpeg");
        assert_eq!(meta["bytes"].as_u64(), Some(jpeg_bytes.len() as u64));
        assert_eq!(meta["width"].as_u64(), Some(1280));
        assert_eq!(meta["height"].as_u64(), Some(720));

        // 非图片结果 / 非法 base64 回退到普通文本 JSON（返回 None）。
        assert!(super::mcp::mcp_screenshot_image_result(
            "edge_screenshot",
            &json!({ "code": 500, "msg": "boom" })
        )
        .is_none());
        assert!(super::mcp::mcp_screenshot_image_result(
            "page_screenshot",
            &json!({ "profileId": "prof-demo" })
        )
        .is_none());
        assert!(super::mcp::mcp_screenshot_image_result(
            "page_screenshot",
            &json!({ "data": "not-base64!!", "format": "png" })
        )
        .is_none());

        for (raw, expected) in [
            ("image/jpg", "image/jpeg"),
            ("IMAGE/JPG; charset=utf-8", "image/jpeg"),
            ("image/pjpeg", "image/jpeg"),
            ("image/jpeg", "image/jpeg"),
            ("image/png", "image/png"),
            ("image/webp", "image/webp"),
        ] {
            assert_eq!(super::mcp::normalize_image_mime(raw), expected, "{raw}");
        }
    }

    #[test]
    fn mcp_export_cookies_drops_duplicate_cookies_json() {
        let payload = json!({
            "profileId": "prof-demo",
            "count": 2,
            "cookiesJson": "[{\"name\":\"sid\"}]",
            "cookies": [{"name": "sid", "value": "v"}],
            "saved": true,
        });
        let trimmed = super::mcp::mcp_export_cookies_payload(payload);
        assert!(trimmed.get("cookiesJson").is_none());
        assert_eq!(trimmed["profileId"], "prof-demo");
        assert_eq!(trimmed["count"], 2);
        assert_eq!(trimmed["saved"], true);
        assert_eq!(trimmed["cookies"][0]["name"], "sid");
    }

    #[tokio::test]
    async fn inject_cookies_empty_archive_error_distinguishes_live_cookies() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let profile = crate::create_profile_in(
            &ctx,
            serde_json::from_value(json!({ "name": "cookie-archive-test" })).unwrap(),
        )
        .unwrap();
        let archive_empty = rest::INJECT_COOKIES_ARCHIVE_EMPTY_ERROR;
        assert!(archive_empty.contains(
            "环境存档中无已保存 Cookie（可先用 export_cookies(save:true) 保存或直接传入 cookies 数组）"
        ));
        assert!(archive_empty.contains("不代表运行中的浏览器没有实时 Cookie"));

        // MCP: 未传 cookies 且环境存档为空 -> 在会话/配额检查前返回清晰的存档为空错误。
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "inject_cookies", "arguments": { "profileId": profile.id } }
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["isError"], true, "{result}");
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains(
                "环境存档中无已保存 Cookie（可先用 export_cookies(save:true) 保存或直接传入 cookies 数组）"
            ),
            "{text}"
        );
        assert!(text.contains("不代表运行中的浏览器没有实时 Cookie"), "{text}");

        // REST: 相同清晰错误文案与 400 状态码。
        let rest_response = handle(
            &ctx,
            request(
                Method::POST,
                &format!("/api/v1/profiles/{}/cookies/inject", profile.id),
                Some(&token),
                json!({}),
            ),
            18801,
        )
        .await;
        assert_eq!(rest_response.status(), StatusCode::BAD_REQUEST);
        let body = json_body(rest_response).await;
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .contains("环境存档中无已保存 Cookie"),
            "{body}"
        );

        // 显式传入 cookies 时绕过存档检查，继续走到“运行中会话”检查。
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "inject_cookies", "arguments": { "profileId": profile.id, "cookies": "a=b" } }
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["isError"], true);
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("当前环境未在运行"), "{text}");
        assert!(!text.contains("环境存档中无已保存 Cookie"), "{text}");

        // 存档已有 Cookie 时通过来源检查，进入实时会话检查。
        ctx.change(|state| {
            state
                .profiles
                .iter_mut()
                .find(|p| p.id == profile.id)
                .unwrap()
                .cookies = r#"[{"name":"sid","value":"1","domain":"example.com"}]"#.to_string();
            Ok(())
        })
        .unwrap();
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": { "name": "inject_cookies", "arguments": { "profileId": profile.id } }
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["isError"], true);
        let text = result["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("当前环境未在运行"), "{text}");
        assert!(!text.contains("环境存档中无已保存 Cookie"), "{text}");
        let _ = fs::remove_dir_all(&ctx.data_dir);
    }

    async fn spawn_image_http_fixture(content_type: &'static str, bytes: Vec<u8>) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let bytes = bytes.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = socket.read(&mut buf).await;
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(&bytes).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn mcp_edge_screenshot_returns_standard_image_content_block() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let jpeg_bytes = test_jpeg_bytes();
        let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
        let port = spawn_image_http_fixture("image/jpg", jpeg_bytes.clone()).await;
        ctx.change(|state| {
            state.k30_hosts.push(crate::k30::models::K30HostConfig {
                id: "k30-test".into(),
                name: "K30 Test".into(),
                base_url: format!("http://127.0.0.1:{port}"),
                note: String::new(),
                is_default: true,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "edge_screenshot", "arguments": { "dbId": "valid_id" } }
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["isError"], false, "{result}");
        let content = result["result"]["content"].as_array().expect("content 数组");
        assert_eq!(content.len(), 2, "{result}");
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["mimeType"], "image/jpeg");
        assert_eq!(content[0]["data"].as_str(), Some(jpeg_b64.as_str()));
        let meta: Value = serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta["mimeType"], "image/jpeg");
        assert_eq!(meta["bytes"].as_u64(), Some(jpeg_bytes.len() as u64));
        assert_eq!(meta["width"].as_u64(), Some(1280));
        assert_eq!(meta["height"].as_u64(), Some(720));
    }

    async fn spawn_fake_cdp_server(
        png_b64: String,
        jpeg_b64: String,
    ) -> (u16, tokio::task::JoinHandle<()>) {
        use futures_util::{SinkExt, StreamExt};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let png_b64 = png_b64.clone();
                let jpeg_b64 = jpeg_b64.clone();
                tokio::spawn(async move {
                    let mut peek = [0u8; 128];
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                    let n = loop {
                        let Ok(Ok(read)) = tokio::time::timeout_at(deadline, stream.peek(&mut peek)).await
                        else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        // A TCP read may return only part of the request line; wait
                        // until the CRLF delimiter is present before classifying it.
                        if peek[..read].windows(2).any(|window| window == b"\r\n") {
                            break read;
                        }
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    };
                    let head = String::from_utf8_lossy(&peek[..n]);
                    if head.starts_with("GET /json/list") {
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf).await;
                        let body = json!([{
                            "id": "fake-1",
                            "type": "page",
                            "title": "Fake Page",
                            "url": "https://example.com/",
                            "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/page/fake-1"),
                        }])
                        .to_string();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                        let _ = stream.shutdown().await;
                    } else {
                        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                            return;
                        };
                        while let Some(Ok(message)) = ws.next().await {
                            let Message::Text(text) = message else {
                                continue;
                            };
                            let Ok(value) = serde_json::from_str::<Value>(&text) else {
                                continue;
                            };
                            let id = value["id"].as_u64().unwrap_or(0);
                            let method = value["method"].as_str().unwrap_or_default();
                            let reply = if method == "Page.captureScreenshot" {
                                let data = if value["params"]["format"].as_str() == Some("jpeg") {
                                    jpeg_b64.clone()
                                } else {
                                    png_b64.clone()
                                };
                                json!({"id": id, "result": {"data": data}})
                            } else {
                                json!({"id": id, "result": {}})
                            };
                            let _ = ws.send(Message::Text(reply.to_string())).await;
                        }
                    }
                });
            }
        });
        (port, task)
    }

    #[tokio::test]
    async fn mcp_page_screenshot_returns_standard_image_content_block() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let profile = crate::create_profile_in(
            &ctx,
            serde_json::from_value(json!({ "name": "mcp-screenshot-test" })).unwrap(),
        )
        .unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD.encode(TEST_PNG_BYTES);
        let jpeg_bytes = test_jpeg_bytes();
        let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
        let (cdp_port, server_task) =
            spawn_fake_cdp_server(png_b64.clone(), jpeg_b64.clone()).await;

        #[cfg(windows)]
        let child = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "Start-Sleep -Seconds 60",
            ])
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        {
            let mut sessions = ctx.sessions.sessions.lock().await;
            sessions.insert(
                profile.id.clone(),
                crate::launcher::RunningSession {
                    profile_id: profile.id.clone(),
                    mode: "agent".into(),
                    pid: child.id(),
                    cdp_port: Some(cdp_port),
                    ws_endpoint: None,
                    bridge_port: None,
                    started_at: "2026-12-19T00:00:00Z".into(),
                    started_instant: std::time::Instant::now(),
                    needs_human: false,
                    clear_on_close: false,
                    user_data_dir: ctx.data_dir.join("profiles").join(&profile.id),
                    child,
                    bridge: None,
                    resolved_geo: None,
                    emulation_guard: None,
                    cursor_pos: (240.0, 180.0),
                    spoof_focus: true,
                },
            );
        }

        for (id, format, expected_mime, expected_b64, expected_len) in [
            (1u64, "png", "image/png", png_b64.clone(), TEST_PNG_BYTES.len()),
            (2u64, "jpeg", "image/jpeg", jpeg_b64.clone(), jpeg_bytes.len()),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": { "name": "page_screenshot", "arguments": { "profileId": profile.id, "format": format } }
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["result"]["isError"], false, "{format}: {result}");
            let content = result["result"]["content"].as_array().expect("content 数组");
            assert_eq!(content.len(), 2, "{format}: {result}");
            assert_eq!(content[0]["type"], "image");
            assert_eq!(content[0]["mimeType"], expected_mime);
            assert_eq!(content[0]["data"].as_str(), Some(expected_b64.as_str()));
            let meta: Value =
                serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
            assert_eq!(meta["mimeType"], expected_mime);
            assert_eq!(meta["bytes"].as_u64(), Some(expected_len as u64));
            assert_eq!(meta["width"].as_u64(), Some(1280));
            assert_eq!(meta["height"].as_u64(), Some(720));
            assert_eq!(meta["profileId"], profile.id.as_str());
            assert_eq!(meta["format"], format);
        }

        // REST 截图响应保持原样（data 字段仍是 base64，不改为 content 数组）。
        let rest_response = handle(
            &ctx,
            request(
                Method::GET,
                &format!("/api/v1/profiles/{}/page/screenshot?format=jpeg", profile.id),
                Some(&token),
                Value::Null,
            ),
            18801,
        )
        .await;
        let rest_status = rest_response.status();
        let body = json_body(rest_response).await;
        assert_eq!(
            rest_status,
            StatusCode::OK,
            "REST screenshot failed: {body}"
        );
        assert_eq!(body["data"]["format"], "jpeg");
        assert_eq!(body["data"]["data"].as_str(), Some(jpeg_b64.as_str()));

        let _ = crate::launcher::close_profile_session(&ctx.sessions, &profile.id).await;
        server_task.abort();
        let _ = fs::remove_dir_all(&ctx.data_dir);
    }

    /// 真实浏览器端到端验证：launch_profile -> page_navigate(example.com) -> page_screenshot(jpeg/png)
    /// -> 最小化窗口后再次截图 -> close_profile。
    ///
    /// 默认忽略；运行：
    /// `cargo test --lib e2e_launch_profile_navigate_example_screenshot -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "launches a real headed Chromium window against https://example.com"]
    async fn e2e_launch_profile_navigate_example_screenshot_and_close() {
        let ctx = context();
        let profile = crate::create_profile_in(
            &ctx,
            serde_json::from_value(json!({
                "name": "e2e-screenshot-example",
                "startUrl": "https://example.com/",
                "customArgs": "--no-sandbox",
                "clearOnClose": true,
            }))
            .unwrap(),
        )
        .unwrap();

        let outcome: Result<(), String> = async {
            let session = crate::launch_profile_with_options(
                &ctx,
                profile.id.clone(),
                Some("agent".into()),
                false,
            )
            .await
            .map_err(String::from)?;
            assert_eq!(session.mode, "agent", "{session:?}");
            let cdp_port = session.cdp_port.ok_or("agent 会话缺少 cdpPort")?;
            let ws_endpoint = session.ws_endpoint.clone().ok_or("agent 会话缺少 wsEndpoint")?;

            let meta = page_navigate_action(
                None,
                &ctx,
                &profile.id,
                "https://example.com/",
                20_000,
            )
            .await?;
            let url = meta["url"].as_str().unwrap_or_default();
            assert!(url.contains("example.com"), "page_navigate 未到 example.com: {meta}");

            // 1) 正常前台截图：jpeg 与 png 都必须返回有效 base64 数据。
            let jpeg = page_screenshot_action(&ctx, &profile.id, "jpeg", 85).await?;
            assert_eq!(jpeg["format"], "jpeg");
            let jpeg_data = jpeg["data"].as_str().unwrap_or_default();
            assert!(jpeg_data.starts_with("/9j/"), "jpeg base64 前缀异常: len={}", jpeg_data.len());
            let png = page_screenshot_action(&ctx, &profile.id, "png", 85).await?;
            assert_eq!(png["format"], "png");
            let png_data = png["data"].as_str().unwrap_or_default();
            assert!(png_data.starts_with("iVBORw0KGgo"), "png base64 前缀异常: len={}", png_data.len());

            // 2) 最小化窗口后再次通过产品路径截图，应在 12 秒内通过激活标签页重试恢复。
            let client = reqwest::Client::builder().no_proxy().build().map_err(|e| e.to_string())?;
            let listing: Value = client
                .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
                .send()
                .await
                .map_err(|e| format!("读取 /json/list 失败: {e}"))?
                .json()
                .await
                .map_err(|e| format!("解析 /json/list 失败: {e}"))?;
            let target_id = listing
                .as_array()
                .and_then(|arr| {
                    arr.iter().find_map(|target| {
                        let url = target["url"].as_str().unwrap_or_default();
                        (url.contains("example.com"))
                            .then(|| target["id"].as_str().map(str::to_string))
                            .flatten()
                    })
                })
                .ok_or("未找到 example.com 页面 targetId")?;
            let mut browser = crate::cdp::CdpClient::connect(&ws_endpoint)
                .await
                .map_err(|e| format!("连接浏览器级 CDP 失败: {e}"))?;
            let window = browser
                .call("Browser.getWindowForTarget", json!({ "targetId": target_id }))
                .await?;
            let window_id = window
                .get("windowId")
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("未返回 windowId: {window}"))?;
            browser
                .call(
                    "Browser.setWindowBounds",
                    json!({ "windowId": window_id, "bounds": { "windowState": "minimized" } }),
                )
                .await?;
            tokio::time::sleep(Duration::from_millis(800)).await;
            let started = std::time::Instant::now();
            let minimized = page_screenshot_action(&ctx, &profile.id, "jpeg", 80).await?;
            let elapsed = started.elapsed();
            let minimized_data = minimized["data"].as_str().unwrap_or_default();
            assert!(minimized_data.starts_with("/9j/"), "最小化窗口 jpeg 数据异常");
            assert!(
                elapsed < Duration::from_secs(12),
                "最小化窗口截图恢复耗时过长: {elapsed:?}"
            );
            println!("e2e minimized-window screenshot recovered in {elapsed:?}");
            let _ = browser
                .call(
                    "Browser.setWindowBounds",
                    json!({ "windowId": window_id, "bounds": { "windowState": "normal" } }),
                )
                .await;
            Ok(())
        }
        .await;

        let close = crate::close_profile_in(&ctx, profile.id.clone()).await;
        let _ = fs::remove_dir_all(&ctx.data_dir);
        outcome.expect("真实浏览器截图端到端验证应成功");
        assert!(close.is_ok(), "close_profile 失败: {close:?}");
    }

    #[tokio::test]
    async fn mcp_ord_001_validates_params_before_standalone_or_host_checks() {
        let ctx = context(); // standalone mode, 0 configured K30 hosts
        let token = settings(&ctx).unwrap().api_token;

        // 1) download_team_media rejects traversal and outside-sandbox absolute paths with -32602 INVALID_INPUT.
        let outside_abs = if cfg!(windows) {
            r"C:\Windows\System32\evil.mp4"
        } else {
            "/etc/evil.mp4"
        };
        for bad_path in ["../escape.mp4", outside_abs] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": {
                        "name": "download_team_media",
                        "arguments": { "mediaId": "med-1", "saveAsPath": bad_path }
                    }
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["error"]["code"], -32602, "bad_path={bad_path}: {result}");
            let msg = result["error"]["message"].as_str().unwrap_or_default();
            assert!(msg.contains("INVALID_INPUT"), "expected INVALID_INPUT for {bad_path}, got: {msg}");
            assert!(!msg.contains("单机模式"), "must validate before standalone check: {msg}");
        }

        // Also verify REST download_hub_media_in rejects before standalone check.
        let rest_err = crate::team_hub::download_hub_media_in(
            &ctx,
            None,
            Some("med-1".to_string()),
            None,
            Some("../escape.mp4".to_string()),
        )
        .await
        .expect_err("download_hub_media_in should reject traversal first");
        assert!(rest_err.contains("INVALID_INPUT"), "got: {rest_err}");
        assert!(!rest_err.contains("单机模式"), "got: {rest_err}");

        // 2) K30 MCP tools reject invalid arguments with INVALID_INPUT even when 0 hosts exist.
        for (tool, args) in [
            (
                "edge_upload_file_batch",
                json!({
                    "dbIds": ["EDGE_1"],
                    "url": "https://example.com/a.bin",
                    "path": "/storage/emulated/0/../evil"
                }),
            ),
            (
                "edge_gps_inject",
                json!({ "dbId": "EDGE_1", "latitude": 95.0, "longitude": 10.0 }),
            ),
            (
                "edge_gps_inject",
                json!({ "dbId": "EDGE_1", "latitude": 10.0, "longitude": 185.0 }),
            ),
            ("edge_proxy_get", json!({ "dbId": "../bad" })),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc": "2.0",
                    "id": 11,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": args }
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            let text = result["result"]["content"][0]["text"].as_str().unwrap_or_default();
            assert_eq!(result["result"]["isError"], true, "{tool} {args}: {result}");
            assert!(text.contains("INVALID_INPUT"), "{tool} {args}: expected INVALID_INPUT, got: {text}");
            assert!(!text.contains("HOST_NOT_FOUND"), "{tool} {args}: must validate before host lookup: {text}");
        }
    }
