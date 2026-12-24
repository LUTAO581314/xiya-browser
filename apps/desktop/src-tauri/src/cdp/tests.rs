    use super::*;

    #[test]
    fn parses_edit_this_cookie_json_array() {
        let raw = r#"[
            {
                "domain": ".example.com",
                "expirationDate": 1893456000.5,
                "hostOnly": false,
                "httpOnly": true,
                "name": "session",
                "path": "/",
                "sameSite": "no_restriction",
                "secure": true,
                "value": "abc123"
            },
            {
                "name": "csrf",
                "value": "xyz",
                "url": "https://www.example.com/login",
                "sameSite": "lax",
                "secure": false,
                "httpOnly": false,
                "session": true
            }
        ]"#;
        let cookies = parse_cookies_input(raw, "").expect("JSON Cookie 应解析成功");
        assert_eq!(cookies.len(), 2);
        let first = &cookies[0];
        assert_eq!(first.name, "session");
        assert_eq!(first.domain.as_deref(), Some(".example.com"));
        assert_eq!(first.path.as_deref(), Some("/"));
        assert_eq!(first.url, None);
        assert_eq!(first.http_only, Some(true));
        assert_eq!(
            first.same_site.as_deref(),
            Some("None"),
            "no_restriction 等价于 SameSite=None"
        );
        assert_eq!(first.secure, Some(true));
        assert_eq!(first.expires, Some(1893456000.5));
        let second = &cookies[1];
        assert_eq!(second.url.as_deref(), Some("https://www.example.com/login"));
        assert_eq!(second.domain, None);
        assert_eq!(second.same_site.as_deref(), Some("Lax"));
        assert_eq!(second.expires, None, "session Cookie 不写过期时间");
    }

    #[test]
    fn parses_header_cookie_string_with_default_url() {
        let cookies = parse_cookies_input(
            "SID=1a2b3c; HSID=zzz; $Path=/; theme=dark",
            "https://www.example.com/home",
        )
        .expect("Header Cookie 应解析成功");
        assert_eq!(cookies.len(), 3, "$Path 不应作为 Cookie 注入");
        assert_eq!(cookies[0].name, "SID");
        assert_eq!(cookies[0].value, "1a2b3c");
        assert_eq!(cookies[0].url.as_deref(), Some("https://www.example.com/home"));
        assert_eq!(cookies[0].secure, Some(true));
        assert_eq!(cookies[2].name, "theme");
        assert_eq!(cookies[2].value, "dark");
    }

    #[test]
    fn header_cookie_without_url_is_rejected() {
        let error = parse_cookies_input("a=1; b=2", "   ").expect_err("缺少目标 URL 应报错");
        assert!(error.contains("缺少可用的目标 URL"), "{error}");
        let error = parse_cookies_input("a=1", "example.com/login").expect_err("非 http URL 应报错");
        assert!(error.contains("https://"), "{error}");
    }

    #[test]
    fn cookie_without_domain_or_url_is_rejected() {
        let error = parse_cookies_input(r#"[{"name":"sid","value":"1"}]"#, "")
            .expect_err("缺少 domain/url 应报错");
        assert!(error.contains("domain 或 url"), "{error}");
    }

    #[test]
    fn normalizes_same_site_and_expiry_variants() {
        assert_eq!(normalize_same_site(Some("Strict")), Some("Strict"));
        assert_eq!(normalize_same_site(Some("LAX")), Some("Lax"));
        assert_eq!(normalize_same_site(Some("no_restriction")), Some("None"));
        assert_eq!(normalize_same_site(Some("unspecified")), None);
        assert_eq!(normalize_same_site(Some("garbage")), None);

        let cookies = parse_cookies_input(
            r#"[{"name":"a","value":"1","domain":"example.com","sameSite":"none","secure":false,"expires":-1},
                {"name":"b","value":"2","domain":"example.com","expires":1893456000000}]"#,
            "",
        )
        .expect("Cookie 应解析成功");
        assert_eq!(cookies[0].same_site.as_deref(), Some("None"));
        assert_eq!(cookies[0].secure, Some(true), "SameSite=None 必须强制 Secure");
        assert_eq!(cookies[0].expires, None);
        assert_eq!(cookies[1].expires, Some(1893456000.0), "毫秒时间戳应归一化为秒");
    }

    #[test]
    fn rejects_invalid_cookie_json_and_empty_input() {
        assert!(parse_cookies_input("", "").is_err());
        let error = parse_cookies_input("[{\"name\":]", "").expect_err("非法 JSON 应报错");
        assert!(error.contains("Cookie JSON 解析失败"), "{error}");
        let error = parse_cookies_input("[{\"value\":\"1\",\"domain\":\"example.com\"}]", "")
            .expect_err("缺少 name 应报错");
        assert!(error.contains("缺少 name"), "{error}");
        assert!(parse_cookies_input(r#"[{"name":"a","value":"1"}]"#, "not-a-url").is_err());
    }

    #[test]
    fn counts_exported_cookie_json() {
        assert_eq!(count_exported_cookies(r#"[{"name":"a"},{"name":"b"}]"#), 2);
        assert_eq!(count_exported_cookies("not json"), 0);
        assert_eq!(count_exported_cookies(r#"{"cookies":[]}"#), 0);
    }

    #[test]
    fn json_cookie_falls_back_to_default_url() {
        // 单条 JSON Cookie 缺 domain/url 时，用合法 http(s) 的 default_url 兜底。
        let cookies = parse_cookies_input(
            r#"[{"name":"sid","value":"1"}]"#,
            "https://www.example.com/app",
        )
        .expect("default_url 兜底应解析成功");
        assert_eq!(cookies.len(), 1);
        assert_eq!(
            cookies[0].url.as_deref(),
            Some("https://www.example.com/app")
        );
        assert_eq!(cookies[0].domain, None);

        // default_url 非法时仍必须报缺 domain/url。
        let error = parse_cookies_input(r#"[{"name":"sid","value":"1"}]"#, "example.com/app")
            .expect_err("非法 default_url 不应兜底");
        assert!(error.contains("domain 或 url"), "{error}");
    }

    #[test]
    fn picks_page_target_from_json_list() {
        let body = json!([
            {"type": "browser", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/browser/abc"},
            {"type": "page", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/1"},
            {"type": "page", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/2"}
        ]);
        assert_eq!(
            page_ws_from_list(&body).as_deref(),
            Some("ws://127.0.0.1:9333/devtools/page/1"),
            "应选中首个 type=page 的地址"
        );

        let no_ws = json!([{"type": "page", "url": "about:blank"}]);
        assert_eq!(page_ws_from_list(&no_ws), None);

        // 后台的 chrome:// 设置页必须跳过，避免脚本/远控附着到内部页。
        let with_settings = json!([
            {"type": "page", "url": "chrome://settings/searchEngines", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/9"},
            {"type": "page", "url": "https://example.com/", "webSocketDebuggerUrl": "ws://127.0.0.1:9333/devtools/page/1"}
        ]);
        assert_eq!(
            page_ws_from_list(&with_settings).as_deref(),
            Some("ws://127.0.0.1:9333/devtools/page/1"),
            "应跳过 chrome:// 内部页"
        );
        assert_eq!(
            page_ws_from_list(&json!({"type": "page", "webSocketDebuggerUrl": "ws://x/devtools/page/1"})),
            None,
            "对象形态不是 /json/list，应由 target_ws 处理"
        );
        assert_eq!(
            target_ws(&json!({"webSocketDebuggerUrl": "ws://127.0.0.1:1/devtools/page/9"})).as_deref(),
            Some("ws://127.0.0.1:1/devtools/page/9")
        );
        assert_eq!(target_ws(&json!({"webSocketDebuggerUrl": "http://bad"})), None);
    }

    /// 真实 Chromium 的 CDP 目标层级验证（默认忽略，需要外部启动带调试端口的浏览器）：
    ///
    /// ```text
    /// $env:XIYA_CDP_E2E_PORT = "9333"
    /// cargo test --lib e2e_real_chromium -- --ignored --nocapture
    /// ```
    #[tokio::test]
    #[ignore = "需要真实 Chromium 的 --remote-debugging-port"]
    async fn e2e_real_chromium_cdp_layers() {
        let Ok(raw_port) = std::env::var("XIYA_CDP_E2E_PORT") else {
            eprintln!("未设置 XIYA_CDP_E2E_PORT，跳过真实 CDP 验证");
            return;
        };
        let port: u16 = raw_port.parse().expect("XIYA_CDP_E2E_PORT 必须是 u16");
        let timeout = Duration::from_secs(10);

        let browser_ws = wait_cdp_ready(port, timeout)
            .await
            .expect("等待浏览器级 CDP 就绪");
        println!("browser ws = {browser_ws}");
        assert!(
            browser_ws.contains("/devtools/browser/"),
            "浏览器级地址异常: {browser_ws}"
        );

        // 浏览器级目标不支持 Network.setCookies —— 正是需要页面级回退的原因。
        let mut browser = CdpClient::connect(&browser_ws)
            .await
            .expect("连接浏览器级 CDP");
        let network_on_browser = browser
            .call("Network.setCookies", json!({ "cookies": [] }))
            .await;
        println!("browser-level Network.setCookies => {network_on_browser:?}");
        assert!(
            network_on_browser.is_err(),
            "浏览器级 Network.setCookies 不应成功"
        );

        // 浏览器级 Storage.setCookies / Storage.getCookies。
        let cookies = vec![CookieSpec {
            name: "xiya_e2e".to_string(),
            value: "ok".to_string(),
            url: Some("https://example.com/".to_string()),
            ..Default::default()
        }];
        let injected = inject_cookies_ws(&browser_ws, &cookies)
            .await
            .expect("Storage.setCookies 应成功");
        assert_eq!(injected, 1);
        let exported = export_cookies_ws(&browser_ws)
            .await
            .expect("Storage.getCookies 应成功");
        println!("exported cookies = {exported}");
        assert!(
            exported.contains("xiya_e2e"),
            "导出结果应包含刚写入的 Cookie"
        );

        // 页面级目标：Page.enable / Page.navigate / Runtime.evaluate。
        let page_ws = wait_page_ws(port, timeout).await.expect("等待页面级 CDP");
        println!("page ws = {page_ws}");
        assert!(
            page_ws.contains("/devtools/page/"),
            "页面级地址异常: {page_ws}"
        );
        let mut page = CdpClient::connect(&page_ws)
            .await
            .expect("连接页面级 CDP");
        page.call("Page.enable", json!({}))
            .await
            .expect("Page.enable 应成功");
        page.call("Page.navigate", json!({ "url": "about:blank" }))
            .await
            .expect("Page.navigate 应成功");
        tokio::time::sleep(Duration::from_millis(400)).await;
        let info = evaluate_json(
            &mut page,
            "(() => { document.title = 'xiya-e2e'; return JSON.stringify({ url: location.href, title: document.title }); })()",
        )
        .await
        .expect("Runtime.evaluate 应成功");
        println!("page info = {info}");
        let parsed: Value =
            serde_json::from_str(info.as_str().expect("evaluate 应返回字符串"))
                .expect("页面信息应为 JSON");
        assert_eq!(parsed.get("title").and_then(Value::as_str), Some("xiya-e2e"));

        // 页面级 Network.setCookies（回退路径）也应成功。
        let page_injected = inject_cookies_via_page(&page_ws, &cookies)
            .await
            .expect("页面级 Network.setCookies 应成功");
        assert_eq!(page_injected, 1);

        println!(
            "E2E OK：Storage.setCookies / Storage.getCookies / Page.navigate / Runtime.evaluate / Network.setCookies 全部成功"
        );
    }

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("xiya-{label}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn detects_explicit_search_engine_choices_without_touching_invalid_preferences() {
        let dir = unique_temp_dir("dse-test");
        let prefs = dir.join("Default").join("Preferences");
        assert!(!default_search_engine_is_configured(&dir).unwrap());
        std::fs::create_dir_all(prefs.parent().unwrap()).unwrap();

        for content in [
            r#"{}"#,
            r#"{"default_search_provider":{},"default_search_provider_data":{}}"#,
        ] {
            std::fs::write(&prefs, content).unwrap();
            assert!(!default_search_engine_is_configured(&dir).unwrap());
        }
        for content in [
            r#"{"default_search_provider":{"guid":"485bf7d3-0215-45af-87dc-538868000003"}}"#,
            r#"{"default_search_provider_data":{"template_url_data":{"short_name":"Bing"}}}"#,
            r#"{"default_search_provider_data":{"mirrored_template_url_data":{"short_name":"No Search"}}}"#,
        ] {
            std::fs::write(&prefs, content).unwrap();
            assert!(default_search_engine_is_configured(&dir).unwrap());
        }
        for content in ["not-json", "[]", r#"{"default_search_provider_data":null}"#] {
            std::fs::write(&prefs, content).unwrap();
            assert!(default_search_engine_is_configured(&dir).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opt-in test of the fixed settings workflow against a disposable Chromium.
    #[tokio::test]
    #[ignore = "requires XIYA_E2E_KERNEL pointing to the bundled Chromium"]
    async fn e2e_configure_default_search_engine() {
        let Some(raw_kernel) = std::env::var_os("XIYA_E2E_KERNEL") else {
            eprintln!("未设置 XIYA_E2E_KERNEL，跳过默认搜索引擎验证");
            return;
        };
        let dir = unique_temp_dir("dse-e2e");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut child = tokio::process::Command::new(raw_kernel)
            .args([
                "--headless=new",
                "--no-sandbox",
                "--disable-background-networking",
                "--disable-gpu",
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost",
                "--lang=en-US",
                "--no-proxy-server",
                "--no-first-run",
                "--no-default-browser-check",
                &format!("--remote-debugging-port={port}"),
                &format!("--user-data-dir={}", dir.display()),
                "about:blank",
            ])
            .kill_on_drop(true)
            .spawn()
            .expect("启动用于搜索设置测试的浏览器");

        let result: Result<(), String> = async {
            let ws = wait_cdp_ready(port, DEFAULT_CDP_TIMEOUT).await?;
            let mut browser = CdpClient::connect(&ws).await?;
            let initial_tabs = browser.call("Target.getTargets", json!({})).await?;
            let first_result = configure_default_search_engine(port, &ws).await;
            // 运行期间的持久化时序：生产逻辑要等到 Preferences 落盘才判定初始化完成。
            let flushed = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if default_search_engine_is_configured(&dir).unwrap_or(false) {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            })
            .await
            .unwrap_or(false);
            assert!(flushed, "运行中的浏览器应把默认搜索引擎写入 Preferences");
            let after_seed_tabs = browser.call("Target.getTargets", json!({})).await;
            let second_result = configure_default_search_engine(port, &ws).await;
            let final_tabs = browser.call("Target.getTargets", json!({})).await;
            let _ = tokio::time::timeout(
                SEARCH_SETTINGS_CLOSE_TIMEOUT,
                browser.call("Browser.close", json!({})),
            )
            .await;
            assert_eq!(first_result?, SearchInitialization::Configured);
            assert_eq!(
                second_result?,
                SearchInitialization::Preserved("Google".to_string())
            );
            let after_seed_tabs = after_seed_tabs?;
            let final_tabs = final_tabs?;
            assert_eq!(
                page_tabs(&initial_tabs),
                page_tabs(&after_seed_tabs),
                "after seeding"
            );
            assert_eq!(
                page_tabs(&initial_tabs),
                page_tabs(&final_tabs),
                "after preserving"
            );
            Ok(())
        }
        .await;
        if tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let persisted = default_search_engine_is_configured(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        result.expect("搜索引擎应设置成功，且原始标签页应保留");
        assert!(persisted.unwrap(), "搜索引擎选择应保存到 Preferences");
    }

    fn page_tabs(result: &Value) -> std::collections::BTreeMap<&str, &str> {
        result["targetInfos"]
            .as_array()
            .expect("浏览器应返回目标列表")
            .iter()
            .filter(|item| item["type"] == "page")
            .filter_map(|item| Some((item["targetId"].as_str()?, item["url"].as_str()?)))
            .collect()
    }

    #[test]
    fn validate_upload_files_checks_existence_and_regular_files() {
        assert!(validate_upload_files(&[]).is_err());
        assert!(validate_upload_files(&["   ".into()]).is_err());

        let dir = unique_temp_dir("upload-files-test");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(validate_upload_files(&[dir.to_string_lossy().into_owned()]).is_err());

        let missing = dir.join("missing.mp4");
        assert!(validate_upload_files(&[missing.to_string_lossy().into_owned()]).is_err());

        let file_path = dir.join("clip.mp4");
        std::fs::write(&file_path, b"video-bytes").unwrap();
        let ok = validate_upload_files(&[file_path.to_string_lossy().into_owned()]).unwrap();
        assert_eq!(ok.len(), 1);
        assert!(Path::new(&ok[0]).is_absolute());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_cdp_exception_unmasks_v8_description() {
        let ex = json!({
            "text": "Uncaught",
            "exception": {
                "type": "object",
                "subtype": "error",
                "description": "SyntaxError: Unexpected token '}'\n    at <anonymous>:1:1"
            }
        });
        assert_eq!(
            extract_cdp_exception_message(&ex),
            "SyntaxError: Unexpected token '}'"
        );

        let val_only = json!({
            "text": "Uncaught",
            "exception": { "value": "EvalError: Refused under CSP" }
        });
        assert_eq!(
            extract_cdp_exception_message(&val_only),
            "EvalError: Refused under CSP"
        );
    
}


    #[tokio::test]
    async fn smooth_scroll_and_isolated_eval_succeed_under_strict_csp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let kernel = std::env::var_os("XIYA_E2E_KERNEL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| crate::kernel::resolve_kernel_executable("148.0.7778.215").ok());
        let Some(kernel_path) = kernel else {
            eprintln!("未找到本地 Chromium 内核，跳过严格 CSP 真实内核滚动验证");
            return;
        };

        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定测试 HTTP 端口失败");
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let mut read_len = 0usize;
                    while read_len < req_buf.len() {
                        match tokio::time::timeout(
                            Duration::from_millis(1000),
                            socket.read(&mut req_buf[read_len..]),
                        )
                        .await
                        {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                read_len += n;
                                if req_buf[..read_len].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let body = "<!doctype html><html><body style=\"margin:0;height:4000px\"><h1>CSP Strict Test</h1></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.shutdown().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(250),
                        socket.read(&mut req_buf),
                    )
                    .await;
                });
            }
        });

        let dir = unique_temp_dir("csp-scroll-e2e");
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--no-sandbox",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut page = CdpClient::connect(&page_ws).await?;
            let _ = page.call("Page.enable", json!({})).await;
            let _ = page
                .call(
                    "Emulation.setDeviceMetricsOverride",
                    json!({ "width": 1280, "height": 800, "deviceScaleFactor": 1.0, "mobile": false }),
                )
                .await;
            page.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/") }),
            )
            .await?;

            let mut ready = false;
            for _ in 0..80 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut page,
                    "(() => ({ href: location.href, ready: document.readyState }))()",
                    false,
                )
                .await
                {
                    if val["href"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("127.0.0.1")
                        && val["ready"] == "complete"
                    {
                        ready = true;
                        break;
                    }
                }
            }
            if !ready {
                return Err("严格 CSP 测试页未能加载完成".to_string());
            }

            smooth_scroll(&mut page, 2).await?;
            let mut cursor = (460.0_f64, 320.0_f64);
            human_warmup_browse_step(&mut page, &mut cursor, 420.0).await?;
            tokio::time::sleep(Duration::from_millis(200)).await;

            let y = eval_in_isolated_world_client(
                &mut page,
                "Math.round(window.scrollY || 0)",
                false,
            )
            .await?
            .as_i64()
            .unwrap_or(0);
            if y <= 0 {
                return Err(format!("物理滚轮未产生纵向滚动位移: scrollY={y}"));
            }

            drop(page);
            let mut browser = CdpClient::connect(&browser_ws).await?;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("严格 CSP 页面下的物理滚动与隔离世界求值应全部成功");
    }

    #[tokio::test]
    async fn e2e_isolated_tab_create_and_close_preserves_existing_tabs() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let Ok(kernel_path) = crate::kernel::resolve_kernel_executable("148.0.7778.215") else {
            eprintln!("未找到本地 Chromium 内核，跳过隔离标签页生命周期验证");
            return;
        };

        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("绑定测试 HTTP 端口失败");
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req_buf = [0u8; 4096];
                    let mut read_len = 0usize;
                    while read_len < req_buf.len() {
                        match tokio::time::timeout(
                            Duration::from_millis(1000),
                            socket.read(&mut req_buf[read_len..]),
                        )
                        .await
                        {
                            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                            Ok(Ok(n)) => {
                                read_len += n;
                                if req_buf[..read_len].windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req_line = String::from_utf8_lossy(&req_buf[..read_len]);
                    let tag = if req_line.contains("GET /warmup") {
                        "warmup-tab"
                    } else {
                        "keep-tab"
                    };
                    let body = format!("<!doctype html><html><body>{tag}</body></html>");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    let _ = socket.shutdown().await;
                    let _ = tokio::time::timeout(
                        Duration::from_millis(250),
                        socket.read(&mut req_buf),
                    )
                    .await;
                });
            }
        });

        let dir = unique_temp_dir("isolated-tab-e2e");
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--no-sandbox",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let orig_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut orig_page = CdpClient::connect(&orig_ws).await?;
            let _ = orig_page.call("Page.enable", json!({})).await;
            let keep_url = format!("http://127.0.0.1:{http_port}/keep");
            orig_page
                .call("Page.navigate", json!({ "url": keep_url }))
                .await?;
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut orig_page,
                    "(() => ({ href: location.href, ready: document.readyState }))()",
                    false,
                )
                .await
                {
                    if val["href"].as_str().unwrap_or_default().contains("/keep")
                        && val["ready"] == "complete"
                    {
                        break;
                    }
                }
            }

            // Create isolated tab and navigate it without disturbing /keep tab.
            let (isolated_id, isolated_ws) =
                create_isolated_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut isolated_page = CdpClient::connect(&isolated_ws).await?;
            let _ = isolated_page.call("Page.enable", json!({})).await;
            let warmup_url = format!("http://127.0.0.1:{http_port}/warmup");
            isolated_page
                .call("Page.navigate", json!({ "url": warmup_url }))
                .await?;
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut isolated_page,
                    "(() => ({ href: location.href, text: document.body ? document.body.innerText : '' }))()",
                    false,
                )
                .await
                {
                    if val["href"].as_str().unwrap_or_default().contains("/warmup")
                        && val["text"].as_str().unwrap_or_default().contains("warmup-tab")
                    {
                        break;
                    }
                }
            }
            drop(isolated_page);

            // Original /keep tab must still be intact.
            let orig_text = eval_in_isolated_world_client(
                &mut orig_page,
                "document.body ? document.body.innerText : ''",
                false,
            )
            .await?;
            assert!(
                orig_text.as_str().unwrap_or_default().contains("keep-tab"),
                "原有 /keep 标签页内容应保持不变: {orig_text}"
            );

            // Close only the isolated tab and confirm /keep survives.
            close_isolated_page_target(cdp_port, &isolated_id).await;
            let http = no_proxy_client()?;
            let list_url = format!("http://127.0.0.1:{cdp_port}/json/list");
            let mut closed_isolated = false;
            for _ in 0..20 {
                if let Ok(resp) = http.get(&list_url).send().await {
                    if let Ok(Value::Array(targets)) = resp.json::<Value>().await {
                        let has_isolated = targets
                            .iter()
                            .any(|t| t.get("id").and_then(Value::as_str) == Some(isolated_id.as_str()));
                        let has_keep = targets.iter().any(|t| {
                            t.get("url")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .contains("/keep")
                        });
                        if !has_isolated && has_keep {
                            closed_isolated = true;
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(closed_isolated, "应仅关闭临时隔离标签页并保留原有 /keep 标签页");

            let orig_after = eval_in_isolated_world_client(
                &mut orig_page,
                "document.body ? document.body.innerText : ''",
                false,
            )
            .await?;
            assert!(
                orig_after.as_str().unwrap_or_default().contains("keep-tab"),
                "关闭隔离标签页后 /keep 标签页仍应可读: {orig_after}"
            );

            drop(orig_page);
            let mut browser = CdpClient::connect(&browser_ws).await?;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("隔离标签页创建与关闭不应影响原有标签页");
    }

    /// 真实 Chromium 回归：后台标签页与最小化窗口下的 `page_screenshot` 恢复。
    ///
    /// 需要交互式桌面与本地内核，默认忽略；运行：
    /// `cargo test --lib e2e_screenshot_recovers -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "opens a visible Chromium window; requires an interactive desktop"]
    async fn e2e_screenshot_recovers_hidden_tab_and_minimized_window() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Ok(kernel_path) = crate::kernel::resolve_kernel_executable("148.0.7778.215") else {
            eprintln!("未找到本地 Chromium 内核，跳过截图回归验证");
            return;
        };
        let http_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = http_listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut req = [0u8; 4096];
                    let _ = socket.read(&mut req).await;
                    let body = "<!doctype html><html><head><title>Xiya screenshot e2e</title></head><body><h1>screenshot fixture</h1></body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        let dir = unique_temp_dir("screenshot-recovery-e2e");
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = listener.local_addr().unwrap().port();
        drop(listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--no-sandbox",
            "--window-size=1280,800",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
            &format!("--remote-debugging-port={cdp_port}"),
            &format!("--user-data-dir={}", dir.display()),
            "about:blank",
        ])
        .kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().expect("启动测试 Chromium 失败");

        let outcome: Result<(), String> = async {
            let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
            let mut page = CdpClient::connect(&page_ws).await?;
            let _ = page.call("Page.enable", json!({})).await;
            page.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/") }),
            )
            .await?;
            let mut ready = false;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                if let Ok(val) = eval_in_isolated_world_client(
                    &mut page,
                    "(() => ({ href: location.href, ready: document.readyState }))()",
                    false,
                )
                .await
                {
                    if val["href"].as_str().unwrap_or_default().contains("127.0.0.1")
                        && val["ready"] == "complete"
                    {
                        ready = true;
                        break;
                    }
                }
            }
            if !ready {
                return Err("截图测试页未能加载完成".to_string());
            }

            // 1) 前台正常截图（jpeg 与 png）。
            let jpeg = capture_screenshot(cdp_port, "jpeg", 80).await?;
            if !jpeg.starts_with("/9j/") {
                return Err("jpeg 截图数据无效".to_string());
            }
            let png = capture_screenshot(cdp_port, "png", 85).await?;
            if !png.starts_with("iVBORw0KGgo") {
                return Err("png 截图数据无效".to_string());
            }

            // 2) 打开 chrome://settings 作为活动标签页；原页面变成后台隐藏标签页。
            //    wait_page_ws 会跳过 chrome:// 页面并选中隐藏页面，首次截图必须靠激活重试恢复。
            let client = no_proxy_client()?;
            let new_tab = client
                .request(
                    reqwest::Method::PUT,
                    format!("http://127.0.0.1:{cdp_port}/json/new?chrome://settings/"),
                )
                .send()
                .await
                .map_err(|e| format!("创建 settings 标签页失败: {e}"))?;
            if !new_tab.status().is_success() {
                return Err(format!("创建 settings 标签页返回 HTTP {}", new_tab.status()));
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
            let started = std::time::Instant::now();
            let hidden_jpeg = capture_screenshot(cdp_port, "jpeg", 85).await?;
            let hidden_elapsed = started.elapsed();
            if !hidden_jpeg.starts_with("/9j/") {
                return Err("后台标签页截图数据无效".to_string());
            }
            if hidden_elapsed >= Duration::from_secs(12) {
                return Err(format!("后台标签页截图恢复耗时过长: {hidden_elapsed:?}"));
            }
            println!("hidden-tab screenshot recovered in {hidden_elapsed:?}");

            // 3) 最小化窗口后再次截图，同样必须在 12 秒内恢复。
            let mut browser = CdpClient::connect(&browser_ws).await?;
            let listing: Value = client
                .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
                .send()
                .await
                .map_err(|e| format!("读取 /json/list 失败: {e}"))?
                .json()
                .await
                .map_err(|e| format!("解析 /json/list 失败: {e}"))?;
            let Some(target_id) = listing.as_array().and_then(|arr| {
                arr.iter().find_map(|target| {
                    let url = target["url"].as_str().unwrap_or_default();
                    if url.contains("127.0.0.1") {
                        target["id"].as_str().map(str::to_string)
                    } else {
                        None
                    }
                })
            }) else {
                return Err("未找到测试页面 targetId".to_string());
            };
            let window = browser
                .call(
                    "Browser.getWindowForTarget",
                    json!({ "targetId": target_id }),
                )
                .await?;
            let Some(window_id) = window.get("windowId").and_then(Value::as_i64) else {
                return Err(format!("未返回 windowId: {window}"));
            };
            browser
                .call(
                    "Browser.setWindowBounds",
                    json!({ "windowId": window_id, "bounds": { "windowState": "minimized" } }),
                )
                .await?;
            tokio::time::sleep(Duration::from_millis(800)).await;
            let started = std::time::Instant::now();
            let min_jpeg = capture_screenshot(cdp_port, "jpeg", 85).await?;
            let min_elapsed = started.elapsed();
            if !min_jpeg.starts_with("/9j/") {
                return Err("最小化窗口截图数据无效".to_string());
            }
            if min_elapsed >= Duration::from_secs(12) {
                return Err(format!("最小化窗口截图恢复耗时过长: {min_elapsed:?}"));
            }
            println!("minimized-window screenshot recovered in {min_elapsed:?}");
            let _ = browser
                .call(
                    "Browser.setWindowBounds",
                    json!({ "windowId": window_id, "bounds": { "windowState": "normal" } }),
                )
                .await;
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                browser.call("Browser.close", json!({})),
            )
            .await;
            Ok(())
        }
        .await;

        server_task.abort();
        if tokio::time::timeout(Duration::from_secs(4), child.wait())
            .await
            .is_err()
        {
            let _ = child.kill().await;
        }
        let _ = std::fs::remove_dir_all(&dir);
        outcome.expect("真实 Chromium 后台标签页/最小化窗口截图应通过激活重试恢复");
    }

    #[tokio::test]
    async fn export_cookies_with_readiness_retries_when_persisted_and_returns_array() {
        use axum::extract::ws::Message as WsMsg;
        use axum::extract::WebSocketUpgrade;
        use axum::routing::get;
        use axum::Router;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let calls = Arc::new(AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls_ws = calls.clone();
        let app = Router::new()
            .route(
                "/json/version",
                get(move || async move {
                    axum::Json(json!({
                        "webSocketDebuggerUrl": format!("ws://127.0.0.1:{port}/devtools/browser/mock")
                    }))
                }),
            )
            .route(
                "/json/list",
                get(|| async { axum::Json(json!([])) }),
            )
            .route(
                "/devtools/browser/mock",
                get(move |ws: WebSocketUpgrade| {
                    let calls_ws = calls_ws.clone();
                    async move {
                        ws.on_upgrade(move |mut socket| async move {
                            while let Some(Ok(WsMsg::Text(text))) = socket.recv().await {
                                let req: Value = serde_json::from_str(&text).unwrap();
                                let id = req["id"].as_u64().unwrap_or(1);
                                let attempt = calls_ws.fetch_add(1, Ordering::SeqCst);
                                let cookies = if attempt == 0 {
                                    json!([])
                                } else {
                                    json!([{
                                        "name": "sid",
                                        "value": "restored-123",
                                        "domain": ".example.com",
                                        "path": "/",
                                        "secure": true,
                                        "httpOnly": true,
                                        "session": true
                                    }])
                                };
                                let reply = json!({ "id": id, "result": { "cookies": cookies } });
                                let _ = socket.send(WsMsg::Text(reply.to_string().into())).await;
                            }
                        })
                    }
                }),
            );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let retried = export_cookies_with_readiness(port, true)
            .await
            .expect("export_cookies_with_readiness(true)");
        let parsed: Value = serde_json::from_str(&retried).expect("valid json array");
        assert!(parsed.is_array(), "must always return JSON array, got: {retried}");
        assert_eq!(parsed[0]["name"], "sid");
        assert_eq!(parsed[0]["value"], "restored-123");
        assert!(calls.load(Ordering::SeqCst) >= 2, "expected retry when first read was empty");

        // Reset to 0 -> expect_persisted=false returns [] immediately (never null).
        calls.store(0, Ordering::SeqCst);
        let empty = export_cookies_with_readiness(port, false)
            .await
            .expect("export_cookies_with_readiness(false)");
        let empty_parsed: Value = serde_json::from_str(&empty).expect("valid empty json array");
        assert_eq!(empty_parsed, json!([]));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        server.abort();
    }
