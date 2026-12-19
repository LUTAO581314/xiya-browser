    use super::*;
    use axum::http::HeaderValue;

    fn sessions() -> SessionStore {
        SessionStore::new()
    }

    #[test]
    fn auth_requires_bearer_or_valid_session_cookie() {
        let now = Instant::now();
        let sessions = sessions();
        let mut headers = HeaderMap::new();
        assert_eq!(
            authorize_headers(&headers, "token", &sessions, now),
            Err(AuthError::Missing)
        );

        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer wrong"));
        assert_eq!(
            authorize_headers(&headers, "token", &sessions, now),
            Err(AuthError::Invalid)
        );

        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer token"));
        assert_eq!(authorize_headers(&headers, "token", &sessions, now), Ok(()));

        let sid = sessions.create(now);
        let mut cookie_headers = HeaderMap::new();
        cookie_headers.insert(
            COOKIE,
            HeaderValue::from_str(&format!("theme=dark; {SESSION_COOKIE}={sid}")).unwrap(),
        );
        assert_eq!(
            authorize_headers(&cookie_headers, "token", &sessions, now),
            Ok(())
        );
        assert_eq!(
            authorize_headers(
                &cookie_headers,
                "token",
                &sessions,
                now + Duration::from_secs(24 * 60 * 60 + 1)
            ),
            Err(AuthError::Invalid)
        );

        // 重置口令/登出时清空全部会话，旧 Cookie 立即失效。
        let sid = sessions.create(now);
        sessions.clear();
        let cleared = HeaderMap::from_iter([(
            COOKIE,
            HeaderValue::from_str(&format!("{SESSION_COOKIE}={sid}")).unwrap(),
        )]);
        assert_eq!(
            authorize_headers(&cleared, "token", &sessions, now),
            Err(AuthError::Invalid)
        );
    }

    #[test]
    fn login_failure_lockout_triggers_after_eight_attempts_per_ip() {
        let limiter = LoginLimiter::new();
        let now = Instant::now();
        let ip: IpAddr = "100.64.0.9".parse().unwrap();
        for _ in 0..(LOGIN_MAX_FAILS - 1) {
            assert_eq!(limiter.record_failure(ip, now), None);
        }
        assert_eq!(limiter.locked_seconds(ip, now), None);
        assert_eq!(limiter.record_failure(ip, now), Some(60));
        assert_eq!(limiter.locked_seconds(ip, now), Some(60));
        assert!(limiter.record_failure(ip, now + Duration::from_secs(5)).is_some());
        // 其他 IP 不受影响；锁定到期后恢复。
        let other: IpAddr = "192.168.1.5".parse().unwrap();
        assert_eq!(limiter.locked_seconds(other, now), None);
        let later = now + Duration::from_secs(61);
        assert_eq!(limiter.locked_seconds(ip, later), None);
        // 成功登录清理失败计数。
        limiter.record_success(ip);
        for _ in 0..(LOGIN_MAX_FAILS - 1) {
            assert_eq!(limiter.record_failure(ip, later), None);
        }
    }

    #[test]
    fn clamp_point_keeps_coordinates_inside_viewport() {
        assert_eq!(clamp_point(12.5, 30.0, 1280, 800), (12.5, 30.0));
        assert_eq!(clamp_point(-5.0, -1.0, 1280, 800), (0.0, 0.0));
        assert_eq!(clamp_point(5000.0, 5000.0, 1280, 800), (1279.0, 799.0));
        assert_eq!(clamp_point(f64::NAN, f64::NAN, 0, 0), (0.0, 0.0));
    }

    #[test]
    fn mouse_mask_tracks_drag_and_release() {
        // 按下 -> 拖拽（move 必须保持 buttons=1）-> 抬起。
        let mut mask = 0;
        mask = apply_mouse_mask(mask, "down", "left");
        assert_eq!(mask, 1);
        mask = apply_mouse_mask(mask, "move", "left");
        assert_eq!(mask, 1, "拖拽期间 buttons 必须保持 1");
        mask = apply_mouse_mask(mask, "up", "left");
        assert_eq!(mask, 0);
        assert_eq!(mouse_button_mask("right"), 2);
        assert_eq!(mouse_button_mask("middle"), 4);
        assert_eq!(mouse_button_mask("none"), 0);
        // 右键按下 + 左键移动不会互相干扰。
        let mut mask = apply_mouse_mask(0, "down", "right");
        mask = apply_mouse_mask(mask, "down", "left");
        assert_eq!(mask, 3);
        assert_eq!(apply_mouse_mask(mask, "up", "left"), 2);
    }

    #[test]
    fn navigate_url_check_rejects_dangerous_schemes() {
        assert_eq!(
            validate_navigate_url("  https://example.com/path?q=1  ").unwrap(),
            "https://example.com/path?q=1"
        );
        assert!(validate_navigate_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_navigate_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_navigate_url("javascript:alert(1)").is_err());
        assert!(validate_navigate_url("   ").is_err());
        assert!(validate_navigate_url("https://").is_err());
    }

    #[test]
    fn screencast_frame_requires_ack_and_extracts_metadata() {
        let mut state = ScreencastState::default();
        let (ack, frame) = state
            .handle_frame(&json!({
                "data": "AAAA",
                "sessionId": 7,
                "metadata": {
                    "deviceWidth": 1280,
                    "deviceHeight": 800,
                    "pageScaleFactor": 1.5,
                    "offsetTop": 12,
                }
            }))
            .unwrap();
        assert_eq!(ack, json!({ "sessionId": 7 }));
        assert_eq!(frame["type"], "frame");
        assert_eq!(frame["seq"], 1);
        assert_eq!(frame["data"], "AAAA");
        assert_eq!(frame["deviceWidth"], 1280);
        assert_eq!(frame["deviceHeight"], 800);
        assert_eq!(frame["pageScaleFactor"], 1.5);
        assert_eq!(state.frames, 1);
        assert_eq!(state.acks, 1);
        assert_eq!(state.last_session_id, Some(7));
        assert_eq!(state.last_frame, Some((1280, 800)));

        assert!(state.handle_frame(&json!({ "sessionId": 8 })).is_err());
        let (_ack2, frame2) = state.handle_frame(&json!({ "data": "AA", "sessionId": 9 })).unwrap();
        assert_eq!(frame2["seq"], 2);
        assert_eq!(state.frames, 2);
        assert_eq!(state.acks, 2);
    }

    #[test]
    fn screencast_pacer_coalesces_stale_frames_and_enforces_interval() {
        let mut pacer = ScreencastPacer::new(Duration::from_millis(100));
        let t0 = Instant::now();

        pacer.push_frame(json!({ "type": "frame", "data": "f1" }));
        let out1 = pacer.try_flush(t0).expect("first frame flushes immediately");
        assert_eq!(out1["seq"], 1);
        assert_eq!(out1["data"], "f1");

        // Within min_frame_interval, newer frame overwrites older unsent frame.
        pacer.push_frame(json!({ "type": "frame", "data": "f2" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(40)).is_none());
        pacer.push_frame(json!({ "type": "frame", "data": "f3" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(80)).is_none());

        // Once min_frame_interval passes, only latest frame (f3) is flushed with seq 2.
        let out2 = pacer
            .try_flush(t0 + Duration::from_millis(100))
            .expect("coalesced latest frame flushes after interval");
        assert_eq!(out2["seq"], 2);
        assert_eq!(out2["data"], "f3");
        assert!(pacer.pending_frame.is_none());
    }

    #[test]
    fn screencast_pacer_enforces_inflight_backpressure_and_stall_recovery() {
        let mut pacer = ScreencastPacer::new(Duration::from_millis(50));
        let t0 = Instant::now();

        pacer.push_frame(json!({ "type": "frame", "data": "f1" }));
        assert_eq!(pacer.try_flush(t0).unwrap()["seq"], 1);

        pacer.push_frame(json!({ "type": "frame", "data": "f2" }));
        assert_eq!(
            pacer.try_flush(t0 + Duration::from_millis(60)).unwrap()["seq"],
            2
        );

        // 2 frames in flight (seq 1 and 2 unacked): third frame must be held back.
        pacer.push_frame(json!({ "type": "frame", "data": "f3" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(200)).is_none());

        // Client acks seq 1 -> backpressure lifts immediately.
        pacer.ack(1);
        let out3 = pacer
            .try_flush(t0 + Duration::from_millis(200))
            .expect("frameAck lifts backpressure");
        assert_eq!(out3["seq"], 3);
        assert_eq!(out3["data"], "f3");

        // Now seq 2 and 3 are unacked: f4 is blocked until 1.5s stall timeout elapses.
        pacer.push_frame(json!({ "type": "frame", "data": "f4" }));
        assert!(pacer.try_flush(t0 + Duration::from_millis(1000)).is_none());
        let out4 = pacer
            .try_flush(t0 + Duration::from_millis(1700))
            .expect("stall timeout recovers unacked stream");
        assert_eq!(out4["seq"], 4);
        assert_eq!(out4["data"], "f4");
    }

    #[test]
    fn screencast_config_clamps_query_and_configure_updates() {
        let mut cfg = ScreencastConfig::from_query(Some(10), Some(100), Some(60));
        assert_eq!(cfg.quality, 20);
        assert_eq!(cfg.max_width, 320);
        assert_eq!(cfg.max_fps, 30);

        let defaults = ScreencastConfig::from_query(None, None, None);
        assert_eq!(defaults.quality, 65);
        assert_eq!(defaults.max_width, 1280);
        assert_eq!(defaults.max_fps, 12);
        assert_eq!(defaults.min_frame_interval(), Duration::from_millis(83));

        cfg.apply_configure(&json!({
            "type": "configure",
            "quality": 99,
            "maxWidth": 9000,
            "maxFps": 1
        }));
        assert_eq!(cfg.quality, 95);
        assert_eq!(cfg.max_width, 3840);
        assert_eq!(cfg.max_fps, 2);
        assert_eq!(cfg.min_frame_interval(), Duration::from_millis(500));

        // Partial update preserves untouched fields.
        cfg.apply_configure(&json!({ "type": "configure", "maxFps": 15 }));
        assert_eq!(cfg.quality, 95);
        assert_eq!(cfg.max_width, 3840);
        assert_eq!(cfg.max_fps, 15);
    }

    #[test]
    fn screencast_ping_produces_pong_with_matching_timestamp() {
        let pong = pong_for_ping(&json!({ "type": "ping", "ts": 1733980000123.5 }));
        assert_eq!(pong["type"], "pong");
        assert_eq!(pong["ts"], 1733980000123.5);
    }

    #[test]
    fn targets_list_keeps_only_page_targets() {
        let targets = targets_from_list(
            r#"[
              {"id":"A","type":"page","title":"示例","url":"https://example.com/","webSocketDebuggerUrl":"ws://x/a"},
              {"id":"B","type":"service_worker","title":"worker","url":"https://example.com/sw.js","webSocketDebuggerUrl":"ws://x/b"},
              {"id":"C","type":"page","title":"设置","url":"chrome://settings/","webSocketDebuggerUrl":"ws://x/c"},
              {"id":"D","type":"page","title":"小说","url":"https://example.com/novel","webSocketDebuggerUrl":"ws://x/d"}
            ]"#
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0]["id"], "A");
        assert_eq!(targets[1]["id"], "D");
        assert_eq!(targets[0]["title"], "示例");
    }

    #[test]
    fn page_ws_lookup_matches_target_id() {
        let listing = r#"[
          {"id":"page-1","type":"page","title":"T","url":"https://example.com/","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/page-1"},
          {"id":"page-2","type":"page","title":"","url":"about:blank","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/page-2"},
          {"id":"chrome-1","type":"page","title":"Settings","url":"chrome://settings/","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/chrome-1"}
        ]"#
        .as_bytes();
        assert_eq!(
            page_ws_from_targets(listing, "page-1").unwrap(),
            "ws://127.0.0.1/devtools/page/page-1"
        );
        assert_eq!(
            page_ws_from_targets(listing, "page-2").unwrap(),
            "ws://127.0.0.1/devtools/page/page-2"
        );
        assert!(page_ws_from_targets(listing, "chrome-1").is_err());
        assert!(page_ws_from_targets(listing, "missing").is_err());
    }

    #[test]
    fn targets_list_allows_about_blank_and_blocks_internal_schemes() {
        assert!(is_controllable_page_url("about:blank"));
        assert!(is_controllable_page_url(""));
        assert!(is_controllable_page_url("https://pingip.co/"));
        assert!(is_controllable_page_url("http://127.0.0.1:8080/"));
        assert!(!is_controllable_page_url("chrome://settings/"));
        assert!(!is_controllable_page_url("devtools://devtools/bundled/inspector.html"));
        assert!(!is_controllable_page_url("chrome-extension://abc/popup.html"));
        assert!(!is_controllable_page_url("file:///C:/test.html"));

        let targets = targets_from_list(
            r#"[
              {"id":"tab-1","type":"page","title":"IP Check","url":"https://pingip.co/","webSocketDebuggerUrl":"ws://x/1"},
              {"id":"tab-2","type":"page","title":"about:blank","url":"about:blank","webSocketDebuggerUrl":"ws://x/2"},
              {"id":"tab-3","type":"page","title":"","url":"","webSocketDebuggerUrl":"ws://x/3"},
              {"id":"tab-4","type":"page","title":"Settings","url":"chrome://settings/","webSocketDebuggerUrl":"ws://x/4"},
              {"id":"tab-5","type":"page","title":"Local","url":"file:///C:/a.html","webSocketDebuggerUrl":"ws://x/5"}
            ]"#
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(targets.len(), 3);
        assert_eq!(targets[0]["id"], "tab-1");
        assert_eq!(targets[1]["id"], "tab-2");
        assert_eq!(targets[1]["url"], "about:blank");
        assert_eq!(targets[1]["title"], "新标签页");
        assert_eq!(targets[2]["id"], "tab-3");
        assert_eq!(targets[2]["url"], "about:blank");
        assert_eq!(targets[2]["title"], "新标签页");
    }

    #[test]
    fn ip_kind_classification_marks_tailscale_and_lan() {
        assert_eq!(classify_ip("127.0.0.1"), "loopback");
        assert_eq!(classify_ip("100.64.0.12"), "tailscale");
        assert_eq!(classify_ip("100.127.255.1"), "tailscale");
        assert_eq!(classify_ip("100.10.0.1"), "other");
        assert_eq!(classify_ip("192.168.1.104"), "lan");
        assert_eq!(classify_ip("10.64.4.10"), "lan");
        assert_eq!(classify_ip("172.20.3.4"), "lan");
        assert_eq!(classify_ip("8.8.8.8"), "other");
        assert_eq!(classify_ip("not-an-ip"), "other");
    }

    #[test]
    fn access_url_prefers_public_base_or_bind_host() {
        let mut config = RemoteConsoleConfig::default();
        assert_eq!(
            access_url(&config, 18950).unwrap(),
            "http://127.0.0.1:18950/remote"
        );
        config.public_base_url = "http://100.64.0.12:18950/".to_string();
        assert_eq!(
            access_url(&config, 18950).unwrap(),
            "http://100.64.0.12:18950/remote"
        );
        assert_eq!(access_url(&config, 0), None);
    }

    #[test]
    fn alert_link_only_built_when_public_base_url_configured() {
        let mut state = PersistedState::default();
        assert!(alert_link(&state, "p1").is_empty());
        state.remote_console.public_base_url = "http://100.64.0.12:18950".to_string();
        assert_eq!(
            alert_link(&state, "p1"),
            "http://100.64.0.12:18950/remote#/view/p1"
        );
    }

    #[test]
    fn local_target_uses_configured_bind_ip_and_loopback_for_unspecified() {
        assert_eq!(
            target_from_addr("0.0.0.0:18950".parse().unwrap()),
            "127.0.0.1:18950"
        );
        assert_eq!(
            target_from_addr("192.168.1.10:18950".parse().unwrap()),
            "192.168.1.10:18950"
        );
        assert_eq!(
            target_from_addr("127.0.0.1:18950".parse().unwrap()),
            "127.0.0.1:18950"
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_adapter_detection_returns_loopback_quickly_without_powershell() {
        let started = Instant::now();
        let addresses = detect_addresses_uncached();
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(200),
            "detect_addresses_uncached took too long: {elapsed:?}"
        );
        assert!(
            addresses.iter().any(|item| item.address == "127.0.0.1" && item.kind == "loopback"),
            "expected loopback 127.0.0.1 in {addresses:?}"
        );
        for item in &addresses {
            let parsed = item
                .address
                .parse::<Ipv4Addr>()
                .expect("valid IPv4 address");
            assert!(!parsed.is_link_local(), "unexpected link-local IP: {parsed}");
            assert!(!item.label.trim().is_empty());
        }
    }

    #[test]
    fn virtual_adapter_classification_and_access_urls() {
        assert!(is_virtual_adapter("Karing TUN Network Adapter"));
        assert!(is_virtual_adapter("WSL"));
        assert!(is_virtual_adapter("vEthernet (WSL (Hyper-V firewall))"));
        assert!(is_virtual_adapter("Clash Tunnel"));
        assert!(is_virtual_adapter("Mihomo"));
        assert!(is_virtual_adapter("sing-box tun"));
        assert!(is_virtual_adapter("蓝牙网络连接"));
        assert!(!is_virtual_adapter("Tailscale"));
        assert!(!is_virtual_adapter("ZeroTier One [abcd]"));
        assert!(!is_virtual_adapter("WLAN"));
        assert!(!is_virtual_adapter("以太网"));

        let mut found = Vec::new();
        push_detected_address(&mut found, "10.20.0.1", "Karing TUN Network Adapter");
        push_detected_address(&mut found, "172.25.80.1", "vEthernet (WSL)");
        push_detected_address(&mut found, "192.168.1.50", "WLAN");
        push_detected_address(&mut found, "100.64.0.12", "Tailscale");
        found.sort_by_key(|item| kind_priority(&item.kind));

        assert_eq!(found[0].kind, "tailscale");
        assert_eq!(found[1].kind, "lan");
        assert_eq!(found[2].kind, "virtual");
        assert_eq!(
            found[2].label,
            "虚拟网卡 10.20.0.1（Karing TUN Network Adapter）"
        );

        let cfg = RemoteConsoleConfig {
            bind_host: "0.0.0.0".to_string(),
            ..Default::default()
        };
        let urls = build_access_urls(&cfg, 18950, &found);
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].kind, "tailscale");
        assert_eq!(urls[0].url, "http://100.64.0.12:18950/remote");
        assert_eq!(urls[1].kind, "lan");
        assert_eq!(urls[1].url, "http://192.168.1.50:18950/remote");
        assert_eq!(
            access_url_from(&cfg, 18950, &found).as_deref(),
            Some("http://100.64.0.12:18950/remote")
        );

        // Even if only virtual exists, access_url_from does not pick virtual.
        let only_virtual = vec![NetworkAddress {
            address: "10.20.0.1".to_string(),
            label: "虚拟网卡 10.20.0.1（Karing TUN Network Adapter）".to_string(),
            kind: "virtual".to_string(),
        }];
        assert_eq!(
            access_url_from(&cfg, 18950, &only_virtual).as_deref(),
            Some("http://127.0.0.1:18950/remote")
        );
    }

    #[test]
    fn xyf1_encoding_and_binary_screencast_frame_work() {
        let jpeg = [0xffu8, 0xd8, 0xff, 0xd9];
        let encoded = encode_xyf1_frame(true, 1920, 1080, 1_733_980_000_001, &jpeg);
        assert_eq!(encoded.len(), 20 + jpeg.len());
        assert_eq!(&encoded[0..4], b"XYF1");
        assert_eq!(encoded[4], XYF1_FLAG_STILL_HQ);
        assert_eq!(&encoded[5..8], &[0, 0, 0]);
        assert_eq!(u16::from_be_bytes([encoded[8], encoded[9]]), 1920);
        assert_eq!(u16::from_be_bytes([encoded[10], encoded[11]]), 1080);
        assert_eq!(
            u64::from_be_bytes(encoded[12..20].try_into().unwrap()),
            1_733_980_000_001
        );
        assert_eq!(&encoded[20..], &jpeg);

        let mut tracker = ScreencastState::default();
        let raw_b64 = base64::engine::general_purpose::STANDARD.encode(jpeg);
        let (ack, bin, dims) = tracker
            .handle_frame_binary(&json!({
                "data": raw_b64,
                "sessionId": 42,
                "metadata": { "deviceWidth": 1440, "deviceHeight": 1050 }
            }))
            .unwrap();
        assert_eq!(ack, json!({ "sessionId": 42 }));
        assert_eq!(dims, (1440, 1050));
        assert_eq!(&bin[0..4], b"XYF1");
        assert_eq!(bin[4], 0x00);
        assert_eq!(u16::from_be_bytes([bin[8], bin[9]]), 1440);
        assert_eq!(u16::from_be_bytes([bin[10], bin[11]]), 1050);
        assert_eq!(&bin[20..], &jpeg);
    }

    #[test]
    fn dynamic_max_height_and_key_modifiers_work() {
        let mut cfg = ScreencastConfig::from_query_full(None, None, None, None, None);
        assert_eq!(cfg.effective_max_height(500), 800);
        assert_eq!(cfg.effective_max_height(1440), 1440);
        assert_eq!(cfg.effective_max_height(3000), 2200);

        cfg.apply_configure(&json!({
            "maxHeight": 1600,
            "everyNthFrame": 2,
        }));
        assert_eq!(cfg.effective_max_height(900), 1600);
        assert_eq!(cfg.every_nth_frame, 2);

        let start = start_screencast_params(cfg, 900);
        assert_eq!(start["maxHeight"], 1600);
        assert_eq!(start["everyNthFrame"], 2);

        let ctrl_v = build_cdp_key_event(
            "keyDown",
            &json!({
                "key": "v",
                "code": "KeyV",
                "windowsVirtualKeyCode": 86,
                "modifiers": 2,
            }),
        )
        .unwrap();
        assert_eq!(ctrl_v["modifiers"], 2);
        assert_eq!(ctrl_v["text"], "");
        assert_eq!(ctrl_v["windowsVirtualKeyCode"], 86);

        let plain_a = build_cdp_key_event(
            "keyDown",
            &json!({
                "key": "a",
                "code": "KeyA",
                "windowsVirtualKeyCode": 65,
                "modifiers": 0,
            }),
        )
        .unwrap();
        assert_eq!(plain_a["text"], "a");

        assert_eq!(truncate_utf8_bytes("hello你好", 7), "hello");
        assert_eq!(truncate_utf8_bytes("hello你好", 8), "hello你");
    }

    #[test]
    fn viewport_spec_clamping_and_remote_ui_v3_invariants() {
        assert_eq!(clamp_viewport_spec(100, 100, 0.2), (360, 360, 1.0));
        assert_eq!(clamp_viewport_spec(393, 852, 2.0), (393, 852, 2.0));
        assert_eq!(clamp_viewport_spec(9999, 9999, 5.0), (2560, 2400, 2.0));
        assert_eq!(clamp_viewport_spec(1920, 1080, f64::NAN), (1920, 1080, 1.0));

        assert!(REMOTE_UI.contains("id=\"ime-proxy\""));
        assert!(REMOTE_UI.contains("id=\"desktop-edge-pill\""));
        assert!(REMOTE_UI.contains("id=\"desktop-hud\""));
        assert!(REMOTE_UI.contains("id=\"d-tab-new\""));
        assert!(REMOTE_UI.contains("id=\"d-tab-close\""));
        assert!(REMOTE_UI.contains("id=\"d-go-new\""));
        assert!(REMOTE_UI.contains("id=\"mobile-edge-tab\""));
        assert!(REMOTE_UI.contains("id=\"mobile-hud-sheet\""));
        assert!(REMOTE_UI.contains("id=\"m-tab-new\""));
        assert!(REMOTE_UI.contains("id=\"m-tab-close\""));
        assert!(REMOTE_UI.contains("id=\"m-go-new\""));
        assert!(REMOTE_UI.contains("/tabs/new"));
        assert!(REMOTE_UI.contains("/tabs/close"));
        assert!(REMOTE_UI.contains("targetsChanged"));
        assert!(REMOTE_UI.contains("createImageBitmap"));
        assert!(REMOTE_UI.contains("canvasLogicalW"));
        assert!(REMOTE_UI.contains("inputSync"));
        assert!(REMOTE_UI.contains("visualViewport"));
        assert!(!REMOTE_UI.contains("class=\"composer\""));
        assert!(!REMOTE_UI.contains(">滚动模式<"));
    }

    #[tokio::test]
    async fn e2e_remote_viewport_override_and_isolated_input_probe() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let kernel = std::env::var_os("XIYA_E2E_KERNEL")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .or_else(|| crate::kernel::resolve_kernel_executable("148.0.7778.215").ok());
        let Some(kernel_path) = kernel else {
            eprintln!("未找到本地 Chromium 内核，跳过 Remote Console 3.0 真实视口与输入探测验证");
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
                    let body = "<!doctype html><html><body style=\"margin:0;padding:16px\"><input id=\"q\" type=\"search\" style=\"width:240px;height:44px;display:block;margin-bottom:12px\"><button id=\"btn\" style=\"width:120px;height:40px;display:block\">Go</button></body></html>";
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

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "xiya-remote3-e2e-{}-{nanos}",
            std::process::id()
        ));
        let cdp_listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cdp_port = cdp_listener.local_addr().unwrap().port();
        drop(cdp_listener);

        let mut cmd = tokio::process::Command::new(&kernel_path);
        cmd.args([
            "--headless=new",
            "--window-size=1280,800",
            "--disable-gpu",
            "--no-proxy-server",
            "--no-first-run",
            "--no-default-browser-check",
            // The headless test fixture uses an isolated loopback profile. Some
            // CI/job-object environments cannot initialize Chromium's sandbox.
            "--no-sandbox",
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
            let browser_ws = cdp::wait_cdp_ready(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await?;
            let page_ws = cdp::wait_page_ws(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await?;
            let mut page = cdp::CdpClient::connect(&page_ws).await?;
            let _ = page.call("Page.enable", json!({})).await;
            let _ = page
                .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
                .await;
            page.call(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": 393, "height": 852, "deviceScaleFactor": 2.0, "mobile": false }),
            )
            .await?;
            page.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/") }),
            )
            .await?;

            let mut ready = false;
            let mut last_state = String::new();
            for _ in 0..80 {
                tokio::time::sleep(Duration::from_millis(150)).await;
                match cdp::eval_in_isolated_world_client(
                    &mut page,
                    "(() => ({ href: location.href, ready: document.readyState, w: innerWidth, h: innerHeight }))()",
                    false,
                )
                .await
                {
                    Ok(val) => {
                        last_state = val.to_string();
                        if val["href"].as_str().unwrap_or_default().contains("127.0.0.1")
                            && val["ready"] == "complete"
                        {
                            assert_eq!(val["w"], 393);
                            assert_eq!(val["h"], 852);
                            ready = true;
                            break;
                        }
                    }
                    Err(err) => {
                        last_state = format!("err:{err}");
                    }
                }
            }
            if !ready {
                return Err(format!("Remote Console 3.0 测试页未能加载完成: {last_state}"));
            }

            let shot = page
                .call(
                    "Page.captureScreenshot",
                    json!({ "format": "jpeg", "quality": 75, "optimizeForSpeed": true }),
                )
                .await?;
            assert!(shot["data"].as_str().is_some_and(|s| !s.is_empty()));

            let initial = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            let rects = initial["rects"].as_array().ok_or("缺少 rects 数组")?;
            assert!(!rects.is_empty(), "应识别到可见 search 输入框: {initial}");
            let r = rects[0].as_array().unwrap();
            assert_eq!(r[4].as_str(), Some("search"));
            let click_x = r[0].as_f64().unwrap() + r[2].as_f64().unwrap() * 0.5;
            let click_y = r[1].as_f64().unwrap() + r[3].as_f64().unwrap() * 0.5;

            for evt in ["mousePressed", "mouseReleased"] {
                page.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": evt,
                        "x": click_x,
                        "y": click_y,
                        "button": "left",
                        "buttons": if evt == "mousePressed" { 1 } else { 0 },
                        "clickCount": 1
                    }),
                )
                .await?;
            }
            let focused = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            assert_eq!(focused["active"]["editable"], json!(true));
            assert_eq!(focused["active"]["mode"], json!("search"));

            // 点击下方非输入按钮 -> 应失焦为 editable=false
            for evt in ["mousePressed", "mouseReleased"] {
                page.call(
                    "Input.dispatchMouseEvent",
                    json!({
                        "type": evt,
                        "x": 60.0,
                        "y": 90.0,
                        "button": "left",
                        "buttons": if evt == "mousePressed" { 1 } else { 0 },
                        "clickCount": 1
                    }),
                )
                .await?;
            }
            let blurred = cdp::eval_in_isolated_world_client(&mut page, JS_PROBE_INPUTS, false).await?;
            assert_eq!(blurred["active"]["editable"], json!(false));

            // 验证 Page 级 Target.setDiscoverTargets 与多标签页新建/保留/独立导航/关闭闭环
            page.call("Target.setDiscoverTargets", json!({ "discover": true }))
                .await?;
            let mut browser = cdp::CdpClient::connect(&browser_ws).await?;
            let created = browser
                .call("Target.createTarget", json!({ "url": "about:blank" }))
                .await?;
            let tab2_id = created["targetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("Target.createTarget 未返回 targetId")?
                .to_string();

            let mut tab2_ws = String::new();
            for _ in 0..20 {
                let listing = fetch_targets_json(cdp_port).await?;
                let parsed = targets_from_list(&listing)?;
                if parsed.len() >= 2 && page_ws_from_targets(&listing, &tab2_id).is_ok() {
                    tab2_ws = page_ws_from_targets(&listing, &tab2_id)?;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            assert!(!tab2_ws.is_empty(), "新建的 about:blank 标签页必须出现在 targets_from_list 中");

            let mut tab2 = cdp::CdpClient::connect(&tab2_ws).await?;
            tab2.call("Page.enable", json!({})).await?;
            tab2.call(
                "Page.navigate",
                json!({ "url": format!("http://127.0.0.1:{http_port}/?tab=2") }),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(300)).await;

            // 确认第 1 个标签页仍在原 URL，不会被新标签页导航覆盖
            let tab1_href = cdp::eval_in_isolated_world_client(&mut page, "location.href", false).await?;
            assert_eq!(tab1_href, json!(format!("http://127.0.0.1:{http_port}/")));

            drop(tab2);
            browser
                .call("Target.closeTarget", json!({ "targetId": tab2_id }))
                .await?;
            tokio::time::sleep(Duration::from_millis(120)).await;
            let after_close = targets_from_list(&fetch_targets_json(cdp_port).await?)?;
            assert_eq!(after_close.len(), 1, "关闭第 2 个标签页后应保留第 1 个页面");

            drop(page);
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
        outcome.expect("Remote Console 3.0 手机视口覆盖、首帧截图与隔离世界输入聚焦检测应全部通过");
    }

    #[test]
    fn relay_limiter_key_separates_relayed_clients_and_blocks_forged_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-xiya-relay-via", HeaderValue::from_static("1"));
        headers.insert("x-xiya-relay-client-ip", HeaderValue::from_static("203.0.113.9"));
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let lan: IpAddr = "192.168.1.50".parse().unwrap();
        assert_eq!(
            extract_client_limiter_key(loopback, &headers),
            LimiterKey::Relay("203.0.113.9".parse().unwrap())
        );
        assert_eq!(
            extract_client_limiter_key(lan, &headers),
            LimiterKey::Direct(lan)
        );
    }

    #[test]
    fn post_csrf_requires_custom_header_for_cookie_requests() {
        let mut headers = HeaderMap::new();
        assert!(verify_post_csrf(&headers).is_err());
        headers.insert("x-requested-with", HeaderValue::from_static("XiyaRemote"));
        assert!(verify_post_csrf(&headers).is_ok());

        let mut bearer_headers = HeaderMap::new();
        bearer_headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer tok"));
        assert!(verify_post_csrf(&bearer_headers).is_ok());
    }

    #[test]
    fn ws_origin_checks_same_host_and_relayed_forwarded_host() {
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let lan: IpAddr = "192.168.1.25".parse().unwrap();
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::ORIGIN, HeaderValue::from_static("http://192.168.1.10:18950"));
        h.insert(axum::http::header::HOST, HeaderValue::from_static("192.168.1.10:18950"));
        assert!(verify_ws_origin(lan, &h).is_ok());

        h.insert(axum::http::header::ORIGIN, HeaderValue::from_static("http://evil.example"));
        assert!(verify_ws_origin(lan, &h).is_err());

        let mut relayed = HeaderMap::new();
        relayed.insert("x-xiya-relay-via", HeaderValue::from_static("1"));
        relayed.insert("x-xiya-forwarded-host", HeaderValue::from_static("team.example.com"));
        relayed.insert(axum::http::header::HOST, HeaderValue::from_static("127.0.0.1:18950"));
        relayed.insert(axum::http::header::ORIGIN, HeaderValue::from_static("https://team.example.com"));
        assert!(verify_ws_origin(loopback, &relayed).is_ok());
        // Untrusted non-loopback peer cannot spoof x-xiya-forwarded-host.
        assert!(verify_ws_origin(lan, &relayed).is_err());
    }
