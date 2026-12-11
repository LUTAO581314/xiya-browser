use std::collections::HashMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::cdp;
use crate::extensions::resolve_profile_extension_paths;
use crate::kernel::resolve_kernel_executable;
use crate::models::{
    AppSettings, ExtensionItem, IpCheckResult, Profile, ProxyConfig, RunningSessionView,
};
use crate::proxy_bridge::{check_proxy_ip, start_proxy_bridge, ProxyBridgeHandle};

pub fn country_to_locale(country_code: &str) -> Option<(&'static str, &'static str)> {
    match country_code.trim().to_uppercase().as_str() {
        "US" => Some(("en-US", "en-US,en")),
        "GB" => Some(("en-GB", "en-GB,en-US,en")),
        "CA" => Some(("en-CA", "en-CA,en-US,en")),
        "AU" => Some(("en-AU", "en-AU,en-US,en")),
        "JP" => Some(("ja-JP", "ja-JP,ja,en-US,en")),
        "KR" => Some(("ko-KR", "ko-KR,ko,en-US,en")),
        "VN" => Some(("vi-VN", "vi-VN,vi,en-US,en")),
        "TH" => Some(("th-TH", "th-TH,th,en-US,en")),
        "ID" => Some(("id-ID", "id-ID,id,en-US,en")),
        "MY" => Some(("ms-MY", "ms-MY,ms,en-US,en")),
        "SG" => Some(("en-SG", "en-SG,en-US,en,zh-CN")),
        "TW" => Some(("zh-TW", "zh-TW,zh,en-US,en")),
        "HK" => Some(("zh-HK", "zh-HK,zh,en-US,en")),
        "CN" => Some(("zh-CN", "zh-CN,zh,en-US,en")),
        "DE" => Some(("de-DE", "de-DE,de,en-US,en")),
        "FR" => Some(("fr-FR", "fr-FR,fr,en-US,en")),
        "ES" => Some(("es-ES", "es-ES,es,en-US,en")),
        "IT" => Some(("it-IT", "it-IT,it,en-US,en")),
        "NL" => Some(("nl-NL", "nl-NL,nl,en-US,en")),
        "BR" => Some(("pt-BR", "pt-BR,pt,en-US,en")),
        "MX" => Some(("es-MX", "es-MX,es,en-US,en")),
        "CL" => Some(("es-CL", "es-CL,es,en-US,en")),
        "PH" => Some(("en-PH", "en-PH,en-US,en")),
        "IN" => Some(("en-IN", "en-IN,hi-IN,en-US,en")),
        "RU" => Some(("ru-RU", "ru-RU,ru,en-US,en")),
        "TR" => Some(("tr-TR", "tr-TR,tr,en-US,en")),
        "PL" => Some(("pl-PL", "pl-PL,pl,en-US,en")),
        "UA" => Some(("uk-UA", "uk-UA,uk,en-US,en")),
        "AE" => Some(("ar-AE", "ar-AE,ar,en-US,en")),
        "SA" => Some(("ar-SA", "ar-SA,ar,en-US,en")),
        _ => None,
    }
}

pub fn resolve_effective_profile(profile: &Profile, ip_check: Option<&IpCheckResult>) -> Profile {
    let mut effective = profile.clone();
    if let Some(chk) = ip_check {
        if chk.ok {
            if profile.auto_timezone_by_ip {
                if let Some(ref tz) = chk.timezone {
                    if !tz.trim().is_empty() {
                        effective.timezone = tz.trim().to_string();
                    }
                }
            }
            if profile.auto_lang_by_ip {
                if let Some(ref country) = chk.country {
                    if let Some((lang, accept_lang)) = country_to_locale(country) {
                        effective.lang = lang.to_string();
                        effective.accept_lang = accept_lang.to_string();
                    }
                }
            }
        }
    }
    effective
}

pub fn apply_chromium_preferences(user_data_dir: &Path, profile: &Profile) -> Result<(), String> {
    let default_dir = user_data_dir.join("Default");
    fs::create_dir_all(&default_dir)
        .map_err(|e| format!("创建 Default 配置目录失败: {e}"))?;
    let prefs_path = default_dir.join("Preferences");

    let mut root = if prefs_path.is_file() {
        fs::read_to_string(&prefs_path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };

    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| "Chromium Preferences 根节点格式异常".to_string())?;

    // Do Not Track
    match profile.do_not_track.trim().to_lowercase().as_str() {
        "on" => {
            root_obj.insert("enable_do_not_track".to_string(), serde_json::Value::Bool(true));
        }
        "off" => {
            root_obj.insert("enable_do_not_track".to_string(), serde_json::Value::Bool(false));
        }
        _ => {}
    }

    // Geolocation default content setting: 1 = Allow, 2 = Block, 3 = Ask
    let geo_code: u8 = match profile.geolocation_mode.trim().to_lowercase().as_str() {
        "allow" => 1,
        "block" => 2,
        _ => 3,
    };
    let prof_val = root_obj
        .entry("profile".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !prof_val.is_object() {
        *prof_val = serde_json::json!({});
    }
    if let Some(prof_obj) = prof_val.as_object_mut() {
        let dcs_val = prof_obj
            .entry("default_content_setting_values".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !dcs_val.is_object() {
            *dcs_val = serde_json::json!({});
        }
        if let Some(dcs_obj) = dcs_val.as_object_mut() {
            dcs_obj.insert("geolocation".to_string(), serde_json::json!(geo_code));
        }
    }

    // WebRTC policy in Preferences
    let webrtc_mode = profile.webrtc_policy.trim().to_lowercase();
    if webrtc_mode == "disable_non_proxied_udp" || webrtc_mode == "proxy_only" {
        let webrtc_val = root_obj
            .entry("webrtc".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !webrtc_val.is_object() {
            *webrtc_val = serde_json::json!({});
        }
        if let Some(webrtc_obj) = webrtc_val.as_object_mut() {
            if webrtc_mode == "proxy_only" {
                webrtc_obj.insert(
                    "ip_handling_policy".to_string(),
                    serde_json::json!("default_public_interface_only"),
                );
                webrtc_obj.insert(
                    "multiple_routes_enabled".to_string(),
                    serde_json::Value::Bool(false),
                );
            } else {
                webrtc_obj.insert(
                    "ip_handling_policy".to_string(),
                    serde_json::json!("disable_non_proxied_udp"),
                );
            }
            webrtc_obj.insert(
                "nonproxied_udp_enabled".to_string(),
                serde_json::Value::Bool(false),
            );
        }
    }

    let tmp_path = default_dir.join("Preferences.tmp");
    let serialized = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("序列化 Chromium Preferences 失败: {e}"))?;
    fs::write(&tmp_path, serialized)
        .map_err(|e| format!("写入 Chromium Preferences.tmp 失败: {e}"))?;
    if prefs_path.exists() {
        let _ = fs::remove_file(&prefs_path);
    }
    fs::rename(&tmp_path, &prefs_path)
        .map_err(|e| format!("提交 Chromium Preferences 失败: {e}"))?;
    Ok(())
}

pub struct RunningSession {
    pub profile_id: String,
    pub mode: String,
    pub pid: u32,
    pub cdp_port: Option<u16>,
    pub ws_endpoint: Option<String>,
    pub bridge_port: Option<u16>,
    pub started_at: String,
    pub started_instant: Instant,
    pub needs_human: bool,
    pub clear_on_close: bool,
    pub user_data_dir: PathBuf,
    pub child: Child,
    pub bridge: Option<ProxyBridgeHandle>,
    pub resolved_geo: Option<(f64, f64)>,
    pub cursor_pos: (f64, f64),
    pub spoof_focus: bool,
}

pub fn deterministic_geo_offset(seed: u32, salt: u32) -> f64 {
    let mut z = ((seed as u64) << 32) | (salt as u64) ^ 0x9E37_79B9_7F4A_7C15;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let unit = (z >> 11) as f64 / ((1u64 << 53) as f64); // [0.0, 1.0)
    (unit * 2.0 - 1.0) * 0.008
}

pub fn is_fresh_proxy_check(px: &ProxyConfig, now: chrono::DateTime<chrono::Utc>) -> bool {
    let Some(lc) = px.last_check.as_ref() else {
        return false;
    };
    if !lc.ok {
        return false;
    }
    let Ok(checked_at) = chrono::DateTime::parse_from_rfc3339(&lc.checked_at) else {
        return false;
    };
    let age_secs = now
        .signed_duration_since(checked_at.with_timezone(&chrono::Utc))
        .num_seconds();
    if !(-60..=60).contains(&age_secs) {
        return false;
    }
    let expected = px.expected_country.trim();
    if !expected.is_empty()
        && !lc
            .country
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(expected))
    {
        return false;
    }
    true
}

pub fn validate_launch_proxy_check(px: &ProxyConfig, check: &IpCheckResult) -> Result<(), String> {
    if !check.ok {
        let reason = check
            .error
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("代理不可达");
        return Err(format!(
            "代理熔断拦截：上游代理不可达（{reason}），已阻断启动防止真实 IP 泄漏"
        ));
    }
    let expected = px.expected_country.trim();
    if !expected.is_empty() {
        match check.country.as_deref() {
            Some(actual) if actual.eq_ignore_ascii_case(expected) => {}
            Some(actual) => {
                return Err(format!(
                    "出口国家不符：期望 {expected}，实际检测到 {actual}，已拦截启动防止串号"
                ));
            }
            None => {
                return Err(format!(
                    "出口国家不符：期望 {expected}，未能识别出口国家，已拦截启动防止串号"
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct ReapedSession {
    pub profile_id: String,
    pub mode: String,
    pub duration_secs: u64,
}

impl RunningSession {
    fn view(&self) -> RunningSessionView {
        RunningSessionView {
            profile_id: self.profile_id.clone(),
            mode: self.mode.clone(),
            pid: self.pid,
            cdp_port: self.cdp_port,
            ws_endpoint: self.ws_endpoint.clone(),
            bridge_port: self.bridge_port,
            started_at: self.started_at.clone(),
            needs_human: self.needs_human,
        }
    }
}

#[derive(Clone, Default)]
pub struct SessionManager {
    pub sessions: Arc<Mutex<HashMap<String, RunningSession>>>,
}

pub fn allocate_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("分配本地动态端口失败: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("获取本地动态端口失败: {e}"))?
        .port();
    Ok(port)
}

fn custom_launch_args(input: &str) -> (Vec<String>, Option<String>) {
    let mut args = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    for ch in input.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => token.push(ch),
            None if matches!(ch, '\'' | '"') => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !token.is_empty() {
                    args.push(std::mem::take(&mut token));
                }
            }
            None => token.push(ch),
        }
    }
    if !token.is_empty() {
        args.push(token);
    }
    let mut disable_spoofing = None;
    let mut switches_ended = false;
    args.retain(|arg| {
        if arg == "--" {
            switches_ended = true;
            return true;
        }
        let switch = arg
            .strip_prefix("--")
            .or_else(|| arg.strip_prefix(['-', '/']));
        let Some(switch) = switch else {
            return true;
        };
        let (switch_name, value) = switch.split_once('=').unwrap_or((switch, ""));
        let is_disable_spoofing = if cfg!(windows) {
            switch_name.eq_ignore_ascii_case("disable-spoofing")
        } else {
            !arg.starts_with('/') && switch_name == "disable-spoofing"
        };
        if !switches_ended && is_disable_spoofing {
            // Chromium takes the last occurrence of a command-line switch.
            disable_spoofing = Some(value.to_owned());
            return false;
        }
        let name = switch_name.split(':').next().unwrap_or(switch_name);
        !["user-data-dir", "profile-directory", "fingerprint", "remote-debugging-port", "remote-debugging-pipe", "remote-debugging-address"]
            .iter()
            .any(|protected| name.eq_ignore_ascii_case(protected))
    });
    (args, disable_spoofing)
}

pub fn build_launch_args(
    profile: &Profile,
    settings: &AppSettings,
    user_data_dir: &Path,
    bridge_port: Option<u16>,
    cdp_port: Option<u16>,
    extension_paths: &[String],
) -> Vec<String> {
    let mut args = vec![
        format!("--user-data-dir={}", user_data_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        format!("--fingerprint={}", profile.seed),
        format!("--fingerprint-platform={}", profile.os),
    ];

    if !profile.os_version.trim().is_empty() {
        args.push(format!(
            "--fingerprint-platform-version={}",
            profile.os_version.trim()
        ));
    }
    if !profile.brand.trim().is_empty() {
        args.push(format!("--fingerprint-brand={}", profile.brand.trim()));
    }
    if !profile.brand_version.trim().is_empty() {
        args.push(format!(
            "--fingerprint-brand-version={}",
            profile.brand_version.trim()
        ));
    }
    if !profile.user_agent.trim().is_empty() {
        args.push(format!("--user-agent={}", profile.user_agent.trim()));
    }
    if profile.cpu_cores > 0 {
        args.push(format!(
            "--fingerprint-hardware-concurrency={}",
            profile.cpu_cores
        ));
    }
    if profile.screen_width > 0 && profile.screen_height > 0 {
        args.push(format!(
            "--window-size={},{}",
            profile.screen_width, profile.screen_height
        ));
    }
    if !profile.hardware_acceleration {
        args.push("--disable-gpu".to_string());
    }
    if !profile.lang.trim().is_empty() {
        args.push(format!("--lang={}", profile.lang.trim()));
    }
    if !profile.accept_lang.trim().is_empty() {
        args.push(format!("--accept-lang={}", profile.accept_lang.trim()));
    }
    if !profile.timezone.trim().is_empty() {
        args.push(format!("--timezone={}", profile.timezone.trim()));
    }

    match profile.webrtc_policy.trim().to_lowercase().as_str() {
        "proxy_only" => {
            args.push("--disable-non-proxied-udp".to_string());
            args.push("--force-webrtc-ip-handling-policy=default_public_interface_only".to_string());
        }
        "default" => {
            if settings.guard_webrtc {
                args.push("--disable-non-proxied-udp".to_string());
            }
        }
        _ => {
            args.push("--disable-non-proxied-udp".to_string());
            args.push("--force-webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
        }
    }

    if profile.port_scan_protection {
        args.push(
            "--enable-features=BlockInsecurePrivateNetworkRequests,PrivateNetworkAccessRespectPreflightResults"
                .to_string(),
        );
    }

    if let Some(port) = bridge_port {
        args.push(format!("--proxy-server=http://127.0.0.1:{port}"));
        args.push("--proxy-bypass-list=<-loopback>".to_string());
    }

    if profile.spoof_focus_visibility {
        args.push("--disable-background-timer-throttling".to_string());
        args.push("--disable-backgrounding-occluded-windows".to_string());
        args.push("--disable-renderer-backgrounding".to_string());
    }

    if !extension_paths.is_empty() {
        args.push(format!("--load-extension={}", extension_paths.join(",")));
        args.push("--extension-mime-request-handling=always-prompt-for-install".to_string());
    }

    let mut disabled_spoofs: Vec<&str> = Vec::new();
    if profile.disable_canvas_spoof || settings.disable_canvas_spoof {
        disabled_spoofs.push("canvas");
    }
    if profile.disable_webgl_spoof {
        disabled_spoofs.push("gpu");
    }
    if profile.disable_audio_spoof {
        disabled_spoofs.push("audio");
    }
    if profile.disable_client_rects_spoof {
        disabled_spoofs.push("clientrects");
    }
    let (custom_args, custom_disable_spoofing) = custom_launch_args(&profile.custom_args);
    let use_system_fonts = profile.disable_font_spoof || settings.use_system_font_fallback;
    if let Some(ref custom) = custom_disable_spoofing {
        // Keep the user's effective custom list and retain the requested font fallback.
        disabled_spoofs = custom.split(',').map(str::trim).filter(|token| !token.is_empty()).collect();
    }
    if use_system_fonts && !disabled_spoofs.contains(&"font") {
        disabled_spoofs.push("font");
    }
    if custom_disable_spoofing.is_some() || !disabled_spoofs.is_empty() {
        args.push(format!("--disable-spoofing={}", disabled_spoofs.join(",")));
    }

    if let Some(port) = cdp_port {
        args.push(format!("--remote-debugging-port={port}"));
        if settings.sound_mute_auto {
            args.push("--mute-audio".to_string());
        }
    }

    args.extend(custom_args);

    let profile_url = profile.start_url.trim();
    let start_url = if profile_url.is_empty() {
        settings.default_start_url.trim()
    } else {
        profile_url
    };
    if start_url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) && reqwest::Url::parse(start_url).is_ok_and(|url| url.has_host()) {
        args.push("--".to_string());
        args.push(start_url.to_string());
    }

    args
}

pub fn format_cli_preview(
    kernel_exe: &Path,
    profile: &Profile,
    settings: &AppSettings,
    user_data_dir: &Path,
    bridge_port: Option<u16>,
    cdp_port: Option<u16>,
    extension_paths: &[String],
) -> String {
    let args = build_launch_args(
        profile,
        settings,
        user_data_dir,
        bridge_port,
        cdp_port,
        extension_paths,
    );
    let mut lines = vec![format!("\"{}\"", kernel_exe.display())];
    for a in args {
        if a.contains(' ') || a.contains(',') {
            lines.push(format!("  \"{a}\""));
        } else {
            lines.push(format!("  {a}"));
        }
    }
    lines.join(" \\\n")
}

pub async fn launch_profile_session(
    manager: &SessionManager,
    data_dir: &Path,
    profile: &Profile,
    proxy: Option<&ProxyConfig>,
    all_extensions: &[ExtensionItem],
    settings: &AppSettings,
    mode_override: Option<String>,
    proxy_check: &mut Option<IpCheckResult>,
) -> Result<(RunningSessionView, Vec<String>), String> {
    let mode = mode_override.unwrap_or_else(|| profile.default_mode.clone());
    let mut sessions = manager.sessions.lock().await;

    // Clean out any process that already exited on its own
    let mut dead_ids = Vec::new();
    for (id, sess) in sessions.iter_mut() {
        if let Ok(Some(_)) = sess.child.try_wait() {
            dead_ids.push(id.clone());
        }
    }
    for id in dead_ids {
        if let Some(mut sess) = sessions.remove(&id) {
            if let Some(ref mut br) = sess.bridge {
                br.stop();
            }
        }
    }

    if sessions.contains_key(&profile.id) {
        return Err(format!("环境「{}」已在运行中，单实例锁禁止重复打开", profile.name));
    }

    if settings.launch_require_proxy && proxy.is_none() {
        return Err(format!(
            "已启用「无有效代理禁止启动」门禁，请先为「{}」绑定代理",
            profile.name
        ));
    }

    // Hard Proxy Kill-Switch: NEVER allow unverified launch when a proxy is bound.
    let mut resolved_check: Option<IpCheckResult> = None;
    if let Some(px) = proxy {
        let check = if is_fresh_proxy_check(px, chrono::Utc::now()) {
            px.last_check.clone().expect("is_fresh_proxy_check ensured Some")
        } else {
            let fresh = check_proxy_ip(px).await;
            *proxy_check = Some(fresh.clone());
            fresh
        };
        validate_launch_proxy_check(px, &check)?;
        resolved_check = Some(check);
    }

    let resolved_geo = resolved_check
        .as_ref()
        .and_then(|chk| chk.latitude.zip(chk.longitude))
        .map(|(lat, lon)| {
            (
                lat + deterministic_geo_offset(profile.seed, 1),
                lon + deterministic_geo_offset(profile.seed, 2),
            )
        });

    let effective_profile = resolve_effective_profile(profile, resolved_check.as_ref());
    let kernel_exe = resolve_kernel_executable(&settings.kernel_version)?;
    let user_data_dir = data_dir.join("profiles").join(&profile.id);
    fs::create_dir_all(&user_data_dir)
        .map_err(|e| format!("创建环境数据目录失败: {e}"))?;
    apply_chromium_preferences(&user_data_dir, &effective_profile)?;

    let bridge = match proxy {
        Some(px) => Some(start_proxy_bridge(px.clone()).await?),
        None => None,
    };
    let bridge_port = bridge.as_ref().map(|b| b.local_port);

    let cdp_port = if mode.eq_ignore_ascii_case("agent") {
        Some(allocate_free_port()?)
    } else {
        None
    };

    let ext_paths = resolve_profile_extension_paths(
        &effective_profile.platform,
        &effective_profile.group,
        &effective_profile.extension_ids,
        all_extensions,
    );
    let args = build_launch_args(
        &effective_profile,
        settings,
        &user_data_dir,
        bridge_port,
        cdp_port,
        &ext_paths,
    );

    let child = Command::new(&kernel_exe)
        .args(&args)
        .spawn()
        .map_err(|e| format!("启动浏览器内核失败 ({}): {e}", kernel_exe.display()))?;
    let pid = child.id();
    let started_at = chrono::Local::now().to_rfc3339();

    let mut view = RunningSessionView {
        profile_id: profile.id.clone(),
        mode: mode.clone(),
        pid,
        cdp_port,
        ws_endpoint: None,
        bridge_port,
        started_at: started_at.clone(),
        needs_human: false,
    };

    sessions.insert(
        profile.id.clone(),
        RunningSession {
            profile_id: profile.id.clone(),
            mode,
            pid,
            cdp_port,
            ws_endpoint: None,
            bridge_port,
            started_at,
            started_instant: Instant::now(),
            needs_human: false,
            clear_on_close: profile.clear_on_close,
            user_data_dir,
            child,
            bridge,
            resolved_geo,
            cursor_pos: (240.0, 180.0),
            spoof_focus: effective_profile.spoof_focus_visibility,
        },
    );
    // 启动检查与单实例锁已完成：释放会话表，避免 CDP 就绪等待阻塞会话列表/关闭操作。
    drop(sessions);

    let mut notes: Vec<String> = Vec::new();
    if let Some(port) = cdp_port {
        match cdp::wait_cdp_ready(port, cdp::DEFAULT_CDP_TIMEOUT).await {
            Ok(ws_endpoint) => {
                view.ws_endpoint = Some(ws_endpoint.clone());
                {
                    let mut guard = manager.sessions.lock().await;
                    if let Some(session) = guard.get_mut(&profile.id) {
                        session.ws_endpoint = Some(ws_endpoint.clone());
                    }
                }
                if effective_profile.spoof_focus_visibility || resolved_geo.is_some() {
                    if let Ok(page_ws) = cdp::wait_page_ws(port, cdp::DEFAULT_CDP_TIMEOUT).await {
                        if let Err(err) = cdp::apply_emulation_overrides(
                            &page_ws,
                            effective_profile.spoof_focus_visibility,
                            resolved_geo,
                        )
                        .await
                        {
                            notes.push(format!("仿真/焦点保活注入提示：{err}"));
                        }
                    }
                }
                if !profile.cookies.trim().is_empty() {
                    match cdp::parse_cookies_input(&profile.cookies, &profile.start_url) {
                        Ok(cookies) => {
                            // 浏览器级 ws 优先 Storage.setCookies，失败自动降级页面级 Network.setCookies。
                            match cdp::inject_browser_then_page(&ws_endpoint, port, &cookies).await
                            {
                                Ok(count) => notes.push(format!("已自动注入 {count} 条 Cookie")),
                                Err(error) => notes.push(format!("Cookie 自动注入失败：{error}")),
                            }
                        }
                        Err(error) => notes.push(format!("Cookie 自动注入跳过：{error}")),
                    }
                }
            }
            Err(error) => notes.push(format!("CDP 就绪检测失败，wsEndpoint 不可用：{error}")),
        }
    }

    Ok((view, notes))
}

fn kill_pid_tree(pid: u32) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .output();
    }
}

const NORMAL_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[cfg(windows)]
fn request_normal_close(pid: u32) {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, GW_OWNER,
        WM_CLOSE,
    };

    unsafe extern "system" fn close_window(window: HWND, browser_pid: LPARAM) -> BOOL {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            if pid == browser_pid as u32
                && IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
            {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    // Only top-level windows that belong to this Chromium process are asked to close.
    unsafe { EnumWindows(Some(close_window), pid as LPARAM) };
}

#[cfg(not(windows))]
fn request_normal_close(pid: u32) {
    kill_pid_tree(pid);
}

fn cleanup_profile_on_close(user_data_dir: &Path) {
    // Clear cookies, history, cache while preserving Extensions and Bookmarks
    let default_dir = user_data_dir.join("Default");
    let targets = [
        default_dir.join("Network").join("Cookies"),
        default_dir.join("Network").join("Cookies-journal"),
        default_dir.join("Cookies"),
        default_dir.join("History"),
        default_dir.join("History-journal"),
        default_dir.join("Cache"),
        default_dir.join("Code Cache"),
        default_dir.join("GPUCache"),
    ];
    for t in targets {
        if t.is_dir() {
            let _ = fs::remove_dir_all(&t);
        } else if t.is_file() {
            let _ = fs::remove_file(&t);
        }
    }
}

pub async fn close_profile_session(manager: &SessionManager, profile_id: &str) -> Result<bool, String> {
    close_session(manager, profile_id, false)
        .await
        .map(|reaped| reaped.is_some())
}

pub async fn close_profile_session_with_info(
    manager: &SessionManager,
    profile_id: &str,
) -> Result<Option<ReapedSession>, String> {
    close_session(manager, profile_id, false).await
}

pub async fn close_profile_for_switch(manager: &SessionManager, profile_id: &str) -> Result<bool, String> {
    close_session(manager, profile_id, true)
        .await
        .map(|reaped| reaped.is_some())
}

async fn close_session(
    manager: &SessionManager,
    profile_id: &str,
    switching: bool,
) -> Result<Option<ReapedSession>, String> {
    let mut sessions = manager.sessions.lock().await;
    let Some(session) = sessions.get_mut(profile_id) else {
        return Ok(None);
    };
    if switching && session.needs_human {
        return Err("会话正在等待人工接管，请先解除接管状态".into());
    }
    let has_exited = |child: &mut Child| {
        child.try_wait().map(|status| status.is_some())
            .map_err(|error| format!("读取浏览器进程状态失败：{error}"))
    };
    if !has_exited(&mut session.child)? {
        request_normal_close(session.pid);
        let deadline = Instant::now() + NORMAL_CLOSE_TIMEOUT;
        while !has_exited(&mut session.child)? {
            if Instant::now() >= deadline {
                if switching {
                    return Err("浏览器未确认退出，请处理窗口提示后重试切换".into());
                }
                kill_pid_tree(session.pid);
                break;
            }
            tokio::time::sleep(CLOSE_POLL_INTERVAL).await;
        }
        // Keep the tracked session and profile directory intact if termination fails.
        if !has_exited(&mut session.child)? {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !has_exited(&mut session.child)? {
                if Instant::now() >= deadline {
                    return Err("浏览器进程仍在运行".into());
                }
                tokio::time::sleep(CLOSE_POLL_INTERVAL).await;
            }
        }
    }
    if let Some(mut session) = sessions.remove(profile_id) {
        if let Some(ref mut bridge) = session.bridge {
            bridge.stop();
        }
        if session.clear_on_close && !switching {
            cleanup_profile_on_close(&session.user_data_dir);
        }
        return Ok(Some(ReapedSession {
            profile_id: session.profile_id,
            mode: session.mode,
            duration_secs: session.started_instant.elapsed().as_secs(),
        }));
    }
    Ok(None)
}

/// 返回正在运行的 `agent` 会话 CDP 端口；`manual` 会话与已退出进程一律报错。
pub async fn active_agent_port(manager: &SessionManager, profile_id: &str) -> Result<u16, String> {
    let mut sessions = manager.sessions.lock().await;
    let session = sessions
        .get_mut(profile_id)
        .ok_or_else(|| "当前环境未在运行".to_string())?;
    if !session.mode.eq_ignore_ascii_case("agent") {
        return Err("当前环境未以自动化 CDP 模式运行".to_string());
    }
    if !matches!(session.child.try_wait(), Ok(None)) {
        return Err("当前环境进程已退出".to_string());
    }
    session
        .cdp_port
        .ok_or_else(|| "当前会话未分配 CDP 端口".to_string())
}

/// 标记/取消某个运行中会话的人工接管状态，返回是否命中该会话。
pub async fn mark_session_needs_human(
    manager: &SessionManager,
    profile_id: &str,
    pid: u32,
    needs_human: bool,
) -> bool {
    let mut sessions = manager.sessions.lock().await;
    match sessions.get_mut(profile_id) {
        Some(session) if session.pid == pid => {
            session.needs_human = needs_human;
            true
        }
        _ => false,
    }
}

pub async fn reap_exited_sessions(manager: &SessionManager) -> Vec<ReapedSession> {
    let mut sessions = manager.sessions.lock().await;
    let mut dead_ids = Vec::new();
    for (id, sess) in sessions.iter_mut() {
        if matches!(sess.child.try_wait(), Ok(Some(_))) {
            dead_ids.push(id.clone());
        }
    }
    let mut reaped = Vec::with_capacity(dead_ids.len());
    for id in dead_ids {
        if let Some(mut sess) = sessions.remove(&id) {
            if let Some(ref mut br) = sess.bridge {
                br.stop();
            }
            if sess.clear_on_close {
                cleanup_profile_on_close(&sess.user_data_dir);
            }
            reaped.push(ReapedSession {
                profile_id: sess.profile_id,
                mode: sess.mode,
                duration_secs: sess.started_instant.elapsed().as_secs(),
            });
        }
    }
    reaped
}

pub async fn list_running_sessions(manager: &SessionManager) -> Vec<RunningSessionView> {
    let mut sessions = manager.sessions.lock().await;
    sessions
        .values_mut()
        .filter_map(|sess| {
            if matches!(sess.child.try_wait(), Ok(None)) {
                Some(sess.view())
            } else {
                None
            }
        })
        .collect()
}

pub fn shutdown_all_sessions_blocking(manager: &SessionManager) {
    let mut sessions = std::mem::take(&mut *manager.sessions.blocking_lock());
    for session in sessions.values_mut() {
        if matches!(session.child.try_wait(), Ok(None)) {
            request_normal_close(session.pid);
        }
    }
    let deadline = Instant::now() + NORMAL_CLOSE_TIMEOUT;
    while Instant::now() < deadline
        && sessions.values_mut().any(|session| matches!(session.child.try_wait(), Ok(None)))
    {
        std::thread::sleep(CLOSE_POLL_INTERVAL);
    }
    for (_, mut sess) in sessions {
        if matches!(sess.child.try_wait(), Ok(None)) {
            kill_pid_tree(sess.pid);
            let _ = sess.child.wait();
        }
        if let Some(ref mut br) = sess.bridge {
            br.stop();
        }
        if sess.clear_on_close {
            cleanup_profile_on_close(&sess.user_data_dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_profile() -> Profile {
        Profile {
            id: "tk-jp".to_string(),
            uuid: "80e43090-860f-4487-8525-35a2fb9fa7b0".to_string(),
            name: "TK-JP".to_string(),
            group: "TK-日本组".to_string(),
            platform: "TK".to_string(),
            window_color: "#EC4899".to_string(),
            tags: vec![],
            note: "".to_string(),
            account_username: String::new(),
            account_password: String::new(),
            cookies: String::new(),
            seed: 100001,
            os: "windows".to_string(),
            os_version: "".to_string(),
            brand: "Chrome".to_string(),
            brand_version: String::new(),
            user_agent: String::new(),
            cpu_cores: 16,
            device_memory: 32,
            lang: "ja-JP".to_string(),
            accept_lang: "ja-JP,ja".to_string(),
            timezone: "Asia/Tokyo".to_string(),
            auto_timezone_by_ip: true,
            auto_lang_by_ip: false,
            geolocation_mode: "prompt".to_string(),
            screen_width: 0,
            screen_height: 0,
            hardware_acceleration: true,
            proxy_id: None,
            extension_ids: vec![],
            start_url: "https://www.tiktok.com/tiktokstudio".to_string(),
            default_mode: "manual".to_string(),
            clear_on_close: false,
            disable_canvas_spoof: false,
            disable_webgl_spoof: false,
            disable_audio_spoof: false,
            disable_client_rects_spoof: false,
            disable_font_spoof: false,
            webrtc_policy: "disable_non_proxied_udp".to_string(),
            do_not_track: "default".to_string(),
            port_scan_protection: true,
            disk_encrypted: false,
            totp_secret: None,
            custom_args: "".to_string(),
            spoof_focus_visibility: true,
            guardrails: crate::models::ProfileGuardrails::default(),
            action_ledger: crate::models::ProfileActionLedger::default(),
            created_at: "2026-12-09T00:00:00Z".to_string(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![],
        }
    }

    #[test]
    fn manual_mode_omits_cdp_while_agent_mode_includes_cdp_and_extensions() {
        let prof = sample_profile();
        let mut settings = AppSettings {
            sound_mute_auto: true,
            ..AppSettings::default()
        };
        let dir = PathBuf::from("C:\\Data\\profiles\\tk-jp");
        let exts = vec!["C:\\Ext\\cws".to_string(), "C:\\Ext\\imm".to_string()];

        let manual_args = build_launch_args(&prof, &settings, &dir, Some(18101), None, &exts);
        assert!(manual_args.contains(&"--fingerprint=100001".to_string()));
        assert!(manual_args.contains(&"--proxy-server=http://127.0.0.1:18101".to_string()));
        assert!(manual_args.contains(&"--load-extension=C:\\Ext\\cws,C:\\Ext\\imm".to_string()));
        assert!(manual_args.contains(&"--disable-non-proxied-udp".to_string()));
        assert!(!manual_args.iter().any(|a| a.starts_with("--remote-debugging-port")));
        assert!(!manual_args.iter().any(|a| a == "--mute-audio"));

        let agent_args = build_launch_args(&prof, &settings, &dir, Some(18101), Some(19201), &exts);
        assert!(agent_args.contains(&"--remote-debugging-port=19201".to_string()));
        assert!(agent_args.iter().any(|a| a == "--mute-audio"));
        settings.sound_mute_auto = false;
        let audible_args = build_launch_args(&prof, &settings, &dir, None, Some(19201), &[]);
        assert!(!audible_args.iter().any(|a| a == "--mute-audio"));
    }

    #[test]
    fn custom_args_support_quoted_values_and_keep_profile_identity() {
        let mut profile = sample_profile();
        profile.custom_args = r#"--user-agent="Desktop Test" --fingerprint=123 /USER-DATA-DIR="C:\Other Profile" --profile-directory=Default --disable-gpu"#.to_string();
        let args = build_launch_args(
            &profile,
            &AppSettings::default(),
            Path::new(r"C:\Local Profile"),
            None,
            None,
            &[],
        );
        assert!(args.iter().any(|arg| arg == "--user-agent=Desktop Test"));
        assert!(args.iter().any(|arg| arg == "--disable-gpu"));
        assert!(!args.iter().any(|arg| arg == "--fingerprint=123"
            || arg.starts_with("/USER-DATA-DIR")
            || arg.starts_with("--profile-directory")));
        assert!(args.iter().any(|arg| arg == r"--user-data-dir=C:\Local Profile"));
    }

    #[test]
    fn granular_spoofing_resolution_gpu_webrtc_and_ip_sync_flags() {
        let mut prof = sample_profile();
        prof.brand_version = "148.0.7778.215".to_string();
        prof.user_agent = "CustomUA/1.0".to_string();
        prof.screen_width = 1920;
        prof.screen_height = 1080;
        prof.hardware_acceleration = false;
        prof.disable_canvas_spoof = true;
        prof.disable_webgl_spoof = true;
        prof.disable_audio_spoof = true;
        prof.disable_client_rects_spoof = true;
        prof.disable_font_spoof = true;
        prof.webrtc_policy = "proxy_only".to_string();
        prof.auto_lang_by_ip = true;

        let check = IpCheckResult {
            ok: true,
            exit_ip: Some("1.2.3.4".to_string()),
            country: Some("VN".to_string()),
            timezone: Some("Asia/Ho_Chi_Minh".to_string()),
            latitude: Some(10.8231),
            longitude: Some(106.6297),
            latency_ms: 120,
            checked_at: "2026-12-09T00:00:00Z".to_string(),
            error: None,
        };
        let eff = resolve_effective_profile(&prof, Some(&check));
        assert_eq!(eff.timezone, "Asia/Ho_Chi_Minh");
        assert_eq!(eff.lang, "vi-VN");
        assert_eq!(eff.accept_lang, "vi-VN,vi,en-US,en");

        let args = build_launch_args(&eff, &AppSettings::default(), Path::new("C:\\Data\\p"), None, None, &[]);
        assert!(args.contains(&"--fingerprint-brand-version=148.0.7778.215".to_string()));
        assert!(args.contains(&"--user-agent=CustomUA/1.0".to_string()));
        assert!(args.contains(&"--window-size=1920,1080".to_string()));
        assert!(args.contains(&"--disable-gpu".to_string()));
        assert!(args.contains(&"--disable-spoofing=canvas,gpu,audio,clientrects,font".to_string()));
        assert!(args.contains(&"--force-webrtc-ip-handling-policy=default_public_interface_only".to_string()));
        assert!(args.iter().any(|a| a.contains("BlockInsecurePrivateNetworkRequests")));
    }

    #[test]
    fn global_font_fallback_disables_font_spoofing_for_all_profiles() {
        let mut legacy_settings = serde_json::to_value(AppSettings::default()).unwrap();
        legacy_settings.as_object_mut().unwrap().remove("useSystemFontFallback");
        let settings: AppSettings = serde_json::from_value(legacy_settings).unwrap();
        assert!(settings.use_system_font_fallback);

        let mut legacy_profile = serde_json::to_value(sample_profile()).unwrap();
        legacy_profile.as_object_mut().unwrap().remove("disableFontSpoof");
        let profile: Profile = serde_json::from_value(legacy_profile).unwrap();
        assert!(profile.disable_font_spoof);

        for (global, individual, expected) in [
            (true, false, true),
            (false, true, true),
            (false, false, false),
        ] {
            let mut profile = sample_profile();
            profile.os = "macos".into();
            profile.disable_font_spoof = individual;
            let settings = AppSettings {
                use_system_font_fallback: global,
                ..AppSettings::default()
            };
            for cdp_port in [None, Some(9222)] {
                let args = build_launch_args(&profile, &settings, Path::new("data"), None, cdp_port, &[]);
                assert_eq!(args.iter().any(|arg| arg == "--disable-spoofing=font"), expected);
            }
        }
    }

    #[test]
    fn custom_spoofing_modules_keep_the_effective_value_and_font_fallback() {
        let mut profile = sample_profile();
        let last_arg = if cfg!(windows) {
            "/Disable-Spoofing=audio,font"
        } else {
            "-disable-spoofing=audio,font"
        };
        profile.custom_args = format!("--disable-spoofing=gpu --disable-gpu {last_arg}");
        let settings = AppSettings::default();
        let build = |profile: &Profile| {
            build_launch_args(profile, &settings, Path::new("data"), None, None, &[])
        };

        let args = build(&profile);
        let modules: Vec<&str> = args.iter().filter_map(|arg| arg.strip_prefix("--disable-spoofing=")).collect();
        assert_eq!(modules, ["audio,font"]);
        assert!(args.iter().any(|arg| arg == "--disable-gpu"));

        profile.custom_args = "--disable-spoofing=audio".into();
        assert!(build(&profile).iter().any(|arg| arg == "--disable-spoofing=audio,font"));

        profile.custom_args = "--disable-spoofing=audio --disable-spoofing=".into();
        assert!(build(&profile).iter().any(|arg| arg == "--disable-spoofing=font"));
    }

    #[test]
    fn startup_page_prefers_profile_then_global_and_validates_scheme() {
        let cases = [
            (" https://profile.example.test/start ", "https://global.example.test/", Some("https://profile.example.test/start")),
            ("  ", " http://global.example.test/ ", Some("http://global.example.test/")),
            ("", "  ", None),
            ("file:///profile.html", "https://global.example.test/", None),
            ("", "https://", None),
            ("", "javascript:alert(1)", None),
        ];
        for (profile_url, default_url, expected) in cases {
            let mut profile = sample_profile();
            profile.start_url = profile_url.into();
            let settings = AppSettings { default_start_url: default_url.into(), ..Default::default() };
            let args = build_launch_args(&profile, &settings, Path::new("data"), None, None, &[]);
            let positional = args.iter().position(|arg| arg == "--").map(|index| &args[index + 1..]);
            match expected {
                Some(expected) => assert_eq!(positional.unwrap(), [expected]),
                None => assert!(positional.is_none(), "invalid or empty URL was forwarded: {args:?}"),
            }
        }
    }

    #[test]
    fn startup_page_defaults_when_loading_older_settings() {
        let mut stored = serde_json::to_value(AppSettings::default()).unwrap();
        stored.as_object_mut().unwrap().remove("defaultStartUrl");
        let settings: AppSettings = serde_json::from_value(stored).unwrap();
        assert_eq!(settings.default_start_url, "https://pingip.co/");
    }

    #[test]
    fn preferences_merge_preserves_existing_keys() {
        let temp_dir = std::env::temp_dir().join(format!("xiya-pref-test-{}", uuid::Uuid::new_v4()));
        let default_dir = temp_dir.join("Default");
        fs::create_dir_all(&default_dir).unwrap();
        let existing_prefs = serde_json::json!({
            "bookmark_bar": { "show_on_all_tabs": true },
            "profile": {
                "name": "Existing User",
                "default_content_setting_values": { "notifications": 2 }
            }
        });
        fs::write(
            default_dir.join("Preferences"),
            serde_json::to_string_pretty(&existing_prefs).unwrap(),
        )
        .unwrap();

        let mut prof = sample_profile();
        prof.do_not_track = "on".to_string();
        prof.geolocation_mode = "block".to_string();
        prof.webrtc_policy = "proxy_only".to_string();

        apply_chromium_preferences(&temp_dir, &prof).expect("apply preferences");
        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(default_dir.join("Preferences")).unwrap()).unwrap();

        assert_eq!(saved["bookmark_bar"]["show_on_all_tabs"], true);
        assert_eq!(saved["profile"]["name"], "Existing User");
        assert_eq!(saved["profile"]["default_content_setting_values"]["notifications"], 2);
        assert_eq!(saved["profile"]["default_content_setting_values"]["geolocation"], 2);
        assert_eq!(saved["enable_do_not_track"], true);
        assert_eq!(saved["webrtc"]["ip_handling_policy"], "default_public_interface_only");

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn close_profile_for_switch_returns_false_when_not_running() {
        let manager = SessionManager::default();
        assert_eq!(close_profile_for_switch(&manager, "missing").await.unwrap(), false);
    }

    #[tokio::test]
    async fn list_running_sessions_preserves_exited_until_reap_exited_sessions() {
        let manager = SessionManager::default();
        #[cfg(windows)]
        let mut child = Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .expect("spawn short-lived process");
        #[cfg(not(windows))]
        let mut child = Command::new("true")
            .spawn()
            .expect("spawn short-lived process");
        let pid = child.id();
        let _ = child.wait();

        let temp_dir = std::env::temp_dir().join(format!("xiya-reap-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&temp_dir).unwrap();
        {
            let mut guard = manager.sessions.lock().await;
            guard.insert(
                "p-reap".to_string(),
                RunningSession {
                    profile_id: "p-reap".to_string(),
                    mode: "manual".to_string(),
                    pid,
                    cdp_port: None,
                    ws_endpoint: None,
                    bridge_port: None,
                    started_at: "2026-01-01T00:00:00Z".to_string(),
                    started_instant: Instant::now(),
                    needs_human: false,
                    clear_on_close: false,
                    user_data_dir: temp_dir.clone(),
                    child,
                    bridge: None,
                    resolved_geo: None,
                    cursor_pos: (240.0, 180.0),
                    spoof_focus: true,
                },
            );
        }

        // list_running_sessions must hide exited processes without deleting them from the map.
        assert!(list_running_sessions(&manager).await.is_empty());
        assert_eq!(manager.sessions.lock().await.len(), 1);

        let reaped = reap_exited_sessions(&manager).await;
        assert_eq!(reaped.len(), 1);
        assert_eq!(reaped[0].profile_id, "p-reap");
        assert_eq!(reaped[0].mode, "manual");
        assert!(manager.sessions.lock().await.is_empty());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn launch_args_include_proxy_bypass_and_focus_spoof_flags() {
        let mut prof = sample_profile();
        prof.spoof_focus_visibility = true;
        let args = build_launch_args(&prof, &AppSettings::default(), Path::new("data"), Some(18101), None, &[]);
        assert!(args.contains(&"--proxy-server=http://127.0.0.1:18101".to_string()));
        assert!(args.contains(&"--proxy-bypass-list=<-loopback>".to_string()));
        assert!(args.contains(&"--disable-background-timer-throttling".to_string()));
        assert!(args.contains(&"--disable-backgrounding-occluded-windows".to_string()));
        assert!(args.contains(&"--disable-renderer-backgrounding".to_string()));

        prof.spoof_focus_visibility = false;
        let no_spoof = build_launch_args(&prof, &AppSettings::default(), Path::new("data"), None, None, &[]);
        assert!(!no_spoof.contains(&"--disable-background-timer-throttling".to_string()));
    }

    #[test]
    fn kill_switch_validates_proxy_cache_freshness_and_country_mismatch() {
        let now = chrono::Utc::now();
        let mut px = ProxyConfig {
            id: "px-1".into(),
            label: "US Proxy".into(),
            proxy_type: "socks5".into(),
            host: "127.0.0.1".into(),
            port: 1080,
            username: String::new(),
            password: String::new(),
            expected_country: "US".into(),
            last_check: None,
        };
        assert!(!is_fresh_proxy_check(&px, now));

        px.last_check = Some(IpCheckResult {
            ok: true,
            exit_ip: Some("1.2.3.4".into()),
            country: Some("US".into()),
            timezone: Some("America/New_York".into()),
            latitude: Some(40.7),
            longitude: Some(-74.0),
            latency_ms: 40,
            checked_at: (now - chrono::Duration::seconds(30)).to_rfc3339(),
            error: None,
        });
        assert!(is_fresh_proxy_check(&px, now));
        assert!(validate_launch_proxy_check(&px, px.last_check.as_ref().unwrap()).is_ok());

        // Stale cache (>60s) must not be reused.
        px.last_check.as_mut().unwrap().checked_at = (now - chrono::Duration::seconds(90)).to_rfc3339();
        assert!(!is_fresh_proxy_check(&px, now));

        // Country mismatch rejected regardless of cache.
        px.last_check.as_mut().unwrap().checked_at = now.to_rfc3339();
        px.last_check.as_mut().unwrap().country = Some("JP".into());
        assert!(!is_fresh_proxy_check(&px, now));
        let err = validate_launch_proxy_check(&px, px.last_check.as_ref().unwrap()).unwrap_err();
        assert!(err.contains("出口国家不符"), "{err}");

        // Failed check triggers kill-switch message.
        let dead = IpCheckResult {
            ok: false,
            error: Some("connection refused".into()),
            ..Default::default()
        };
        let err = validate_launch_proxy_check(&px, &dead).unwrap_err();
        assert!(err.contains("代理熔断拦截"), "{err}");

        // Deterministic geo offset stays within +-0.008 degrees.
        for seed in [100001u32, 555555u32, 999999u32] {
            let dlat = deterministic_geo_offset(seed, 1);
            let dlon = deterministic_geo_offset(seed, 2);
            assert!(dlat.abs() <= 0.008);
            assert!(dlon.abs() <= 0.008);
        }
    }
}
