use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

use crate::cdp;
use crate::extensions::{
    ensure_internal_canvas_extension, kernel_may_have_scaled_canvas_metrics,
    resolve_profile_extension_paths,
};
use crate::kernel::{
    kernel_exe_path_units, prepare_kernel_for_launch, resolve_kernel_executable,
    WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS,
};
use crate::models::{
    AppSettings, ExtensionItem, IpCheckResult, Profile, ProxyConfig, RunningSessionView,
};
use crate::proxy_bridge::{check_proxy_ip, start_proxy_bridge, ProxyBridgeHandle};

pub fn canonicalize_iana_timezone(tz: &str) -> String {
    let trimmed = tz.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "asia/saigon" => "Asia/Ho_Chi_Minh".to_string(),
        "asia/calcutta" => "Asia/Kolkata".to_string(),
        "asia/katmandu" => "Asia/Kathmandu".to_string(),
        "asia/rangoon" => "Asia/Yangon".to_string(),
        "europe/kiev" => "Europe/Kyiv".to_string(),
        _ => trimmed.to_string(),
    }
}

pub fn country_to_locale(country_code: &str) -> Option<(&'static str, &'static str)> {
    match country_code.trim().to_uppercase().as_str() {
        "US" => Some(("en-US", "en-US,en")),
        "GB" => Some(("en-GB", "en-GB,en-US,en")),
        "CA" => Some(("en-CA", "en-CA,en-US,en")),
        "AU" => Some(("en-AU", "en-AU,en-US,en")),
        "NZ" => Some(("en-NZ", "en-NZ,en-US,en")),
        "JP" => Some(("ja-JP", "ja-JP,ja,en-US,en")),
        "KR" => Some(("ko-KR", "ko-KR,ko,en-US,en")),
        "VN" => Some(("vi-VN", "vi-VN,vi,en-US,en")),
        "TH" => Some(("th-TH", "th-TH,th,en-US,en")),
        "ID" => Some(("id-ID", "id-ID,id,en-US,en")),
        "MY" => Some(("ms-MY", "ms-MY,ms,en-US,en")),
        "SG" => Some(("en-SG", "en-SG,en-US,en,zh-CN")),
        "PH" => Some(("en-PH", "en-PH,en-US,en")),
        "KH" => Some(("km-KH", "km-KH,km,en-US,en")),
        "MM" => Some(("my-MM", "my-MM,my,en-US,en")),
        "LA" => Some(("lo-LA", "lo-LA,lo,en-US,en")),
        "IN" => Some(("en-IN", "en-IN,hi-IN,en-US,en")),
        "PK" => Some(("en-PK", "en-PK,ur-PK,en-US,en")),
        "BD" => Some(("bn-BD", "bn-BD,bn,en-US,en")),
        "LK" => Some(("si-LK", "si-LK,ta-LK,en-US,en")),
        "NP" => Some(("ne-NP", "ne-NP,ne,en-US,en")),
        "TW" => Some(("zh-TW", "zh-TW,zh,en-US,en")),
        "HK" => Some(("zh-HK", "zh-HK,zh,en-US,en")),
        "MO" => Some(("zh-MO", "zh-MO,zh-HK,zh,en-US,en")),
        "CN" => Some(("zh-CN", "zh-CN,zh,en-US,en")),
        "DE" => Some(("de-DE", "de-DE,de,en-US,en")),
        "FR" => Some(("fr-FR", "fr-FR,fr,en-US,en")),
        "ES" => Some(("es-ES", "es-ES,es,en-US,en")),
        "IT" => Some(("it-IT", "it-IT,it,en-US,en")),
        "NL" => Some(("nl-NL", "nl-NL,nl,en-US,en")),
        "BE" => Some(("nl-BE", "nl-BE,fr-BE,en-US,en")),
        "CH" => Some(("de-CH", "de-CH,fr-CH,en-US,en")),
        "AT" => Some(("de-AT", "de-AT,de,en-US,en")),
        "SE" => Some(("sv-SE", "sv-SE,sv,en-US,en")),
        "NO" => Some(("nb-NO", "nb-NO,no,en-US,en")),
        "DK" => Some(("da-DK", "da-DK,da,en-US,en")),
        "FI" => Some(("fi-FI", "fi-FI,fi,en-US,en")),
        "IE" => Some(("en-IE", "en-IE,en-GB,en-US,en")),
        "PT" => Some(("pt-PT", "pt-PT,pt,en-US,en")),
        "GR" => Some(("el-GR", "el-GR,el,en-US,en")),
        "CZ" => Some(("cs-CZ", "cs-CZ,cs,en-US,en")),
        "HU" => Some(("hu-HU", "hu-HU,hu,en-US,en")),
        "RO" => Some(("ro-RO", "ro-RO,ro,en-US,en")),
        "PL" => Some(("pl-PL", "pl-PL,pl,en-US,en")),
        "UA" => Some(("uk-UA", "uk-UA,uk,en-US,en")),
        "RU" => Some(("ru-RU", "ru-RU,ru,en-US,en")),
        "TR" => Some(("tr-TR", "tr-TR,tr,en-US,en")),
        "IL" => Some(("he-IL", "he-IL,he,en-US,en")),
        "AE" => Some(("ar-AE", "ar-AE,ar,en-US,en")),
        "SA" => Some(("ar-SA", "ar-SA,ar,en-US,en")),
        "QA" => Some(("ar-QA", "ar-QA,ar,en-US,en")),
        "KW" => Some(("ar-KW", "ar-KW,ar,en-US,en")),
        "EG" => Some(("ar-EG", "ar-EG,ar,en-US,en")),
        "ZA" => Some(("en-ZA", "en-ZA,en-US,en")),
        "NG" => Some(("en-NG", "en-NG,en-US,en")),
        "KE" => Some(("en-KE", "en-KE,sw-KE,en-US,en")),
        "BR" => Some(("pt-BR", "pt-BR,pt,en-US,en")),
        "MX" => Some(("es-MX", "es-MX,es,en-US,en")),
        "AR" => Some(("es-AR", "es-AR,es,en-US,en")),
        "CL" => Some(("es-CL", "es-CL,es,en-US,en")),
        "CO" => Some(("es-CO", "es-CO,es,en-US,en")),
        "PE" => Some(("es-PE", "es-PE,es,en-US,en")),
        _ => None,
    }
}

pub fn country_to_timezone(country_code: &str) -> Option<&'static str> {
    match country_code.trim().to_uppercase().as_str() {
        "US" => Some("America/New_York"),
        "GB" => Some("Europe/London"),
        "CA" => Some("America/Toronto"),
        "AU" => Some("Australia/Sydney"),
        "NZ" => Some("Pacific/Auckland"),
        "JP" => Some("Asia/Tokyo"),
        "KR" => Some("Asia/Seoul"),
        "VN" => Some("Asia/Ho_Chi_Minh"),
        "TH" => Some("Asia/Bangkok"),
        "ID" => Some("Asia/Jakarta"),
        "MY" => Some("Asia/Kuala_Lumpur"),
        "SG" => Some("Asia/Singapore"),
        "PH" => Some("Asia/Manila"),
        "KH" => Some("Asia/Phnom_Penh"),
        "MM" => Some("Asia/Yangon"),
        "LA" => Some("Asia/Vientiane"),
        "IN" => Some("Asia/Kolkata"),
        "PK" => Some("Asia/Karachi"),
        "BD" => Some("Asia/Dhaka"),
        "LK" => Some("Asia/Colombo"),
        "NP" => Some("Asia/Kathmandu"),
        "TW" => Some("Asia/Taipei"),
        "HK" => Some("Asia/Hong_Kong"),
        "MO" => Some("Asia/Macau"),
        "CN" => Some("Asia/Shanghai"),
        "DE" => Some("Europe/Berlin"),
        "FR" => Some("Europe/Paris"),
        "ES" => Some("Europe/Madrid"),
        "IT" => Some("Europe/Rome"),
        "NL" => Some("Europe/Amsterdam"),
        "BE" => Some("Europe/Brussels"),
        "CH" => Some("Europe/Zurich"),
        "AT" => Some("Europe/Vienna"),
        "SE" => Some("Europe/Stockholm"),
        "NO" => Some("Europe/Oslo"),
        "DK" => Some("Europe/Copenhagen"),
        "FI" => Some("Europe/Helsinki"),
        "IE" => Some("Europe/Dublin"),
        "PT" => Some("Europe/Lisbon"),
        "GR" => Some("Europe/Athens"),
        "CZ" => Some("Europe/Prague"),
        "HU" => Some("Europe/Budapest"),
        "RO" => Some("Europe/Bucharest"),
        "PL" => Some("Europe/Warsaw"),
        "UA" => Some("Europe/Kyiv"),
        "RU" => Some("Europe/Moscow"),
        "TR" => Some("Europe/Istanbul"),
        "IL" => Some("Asia/Jerusalem"),
        "AE" => Some("Asia/Dubai"),
        "SA" => Some("Asia/Riyadh"),
        "QA" => Some("Asia/Qatar"),
        "KW" => Some("Asia/Kuwait"),
        "EG" => Some("Africa/Cairo"),
        "ZA" => Some("Africa/Johannesburg"),
        "NG" => Some("Africa/Lagos"),
        "KE" => Some("Africa/Nairobi"),
        "BR" => Some("America/Sao_Paulo"),
        "MX" => Some("America/Mexico_City"),
        "AR" => Some("America/Argentina/Buenos_Aires"),
        "CL" => Some("America/Santiago"),
        "CO" => Some("America/Bogota"),
        "PE" => Some("America/Lima"),
        _ => None,
    }
}

fn valid_two_letter_country(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.len() == 2 && trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

fn strip_host_tld(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('[')
        || trimmed.parse::<std::net::Ipv4Addr>().is_ok()
    {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split('.').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 {
        parts[..parts.len() - 1].join(".")
    } else {
        trimmed.to_string()
    }
}

fn is_ambiguous_country_token(cc: &str) -> bool {
    matches!(
        cc,
        "AM" | "AS" | "AT" | "BE" | "BY" | "DO" | "ID" | "IN" | "IS" | "IT" | "ME" | "MY" | "NO"
            | "SO" | "TO" | "US"
    )
}

fn is_safe_leading_country_token(cc: &str) -> bool {
    matches!(
        cc,
        "AE" | "BR" | "DE" | "FR" | "GB" | "HK" | "JP" | "KR" | "MX" | "NL" | "PH" | "PL" | "RU"
            | "SG" | "TH" | "TR" | "TW" | "VN" | "ZA"
    )
}

fn infer_country_from_delimited_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = trimmed
        .split(['-', '_', '.', ':', '=', '@', '/', '|'])
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    for pair in tokens.windows(2) {
        let key = pair[0].to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "country" | "region" | "geo" | "loc" | "cc" | "zone"
        ) {
            let val = pair[1];
            let bytes = val.as_bytes();
            if bytes.len() >= 2
                && bytes[0].is_ascii_alphabetic()
                && bytes[1].is_ascii_alphabetic()
                && (bytes.len() == 2 || bytes[2..].iter().all(|b| b.is_ascii_digit()))
            {
                let cc = val[..2].to_ascii_uppercase();
                if country_to_timezone(&cc).is_some() {
                    return Some(cc);
                }
            }
        }
    }
    for (idx, tok) in tokens.iter().enumerate() {
        if tok.len() != 2 || !tok.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let cc = tok.to_ascii_uppercase();
        if country_to_timezone(&cc).is_none() {
            continue;
        }
        if idx > 0 && idx + 1 < tokens.len() {
            if !is_ambiguous_country_token(&cc) || cc == "US" {
                return Some(cc);
            }
        } else if idx == tokens.len() - 1 && tokens.len() >= 2 {
            if !is_ambiguous_country_token(&cc) {
                return Some(cc);
            }
        } else if idx == 0 && tokens.len() >= 2 {
            if is_safe_leading_country_token(&cc) {
                return Some(cc);
            }
            if cc == "US" {
                let next = tokens[1].to_ascii_lowercase();
                if next.bytes().all(|b| b.is_ascii_digit())
                    || matches!(
                        next.as_str(),
                        "east" | "west" | "central" | "north" | "south" | "proxy" | "node" | "res"
                            | "dc"
                    )
                {
                    return Some("US".to_string());
                }
            }
        }
    }
    None
}

pub fn infer_proxy_country(proxy: &ProxyConfig) -> Option<String> {
    if let Some(chk) = proxy.last_check.as_ref().filter(|c| c.ok) {
        if let Some(cc) = valid_two_letter_country(chk.country.as_deref()) {
            return Some(cc);
        }
    }
    if let Some(cc) = valid_two_letter_country(Some(&proxy.expected_country)) {
        return Some(cc);
    }
    let label = proxy.label.trim();
    if !label.is_empty() {
        let bytes = label.as_bytes();
        if bytes.len() >= 4
            && bytes[0] == b'['
            && bytes[3] == b']'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2].is_ascii_alphabetic()
        {
            let cc = label[1..3].to_ascii_uppercase();
            if country_to_timezone(&cc).is_some() {
                return Some(cc);
            }
        }
        if bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1].is_ascii_alphabetic()
            && (bytes.len() == 2
                || matches!(
                    bytes[2],
                    b' ' | b'\t' | b'_' | b'-' | b'.' | b'|' | b':' | b'/'
                ))
        {
            let cc = label[..2].to_ascii_uppercase();
            if country_to_timezone(&cc).is_some() {
                return Some(cc);
            }
        }
    }
    if let Some(cc) = infer_country_from_delimited_text(&proxy.username) {
        return Some(cc);
    }
    let host_body = strip_host_tld(&proxy.host);
    if let Some(cc) = infer_country_from_delimited_text(&host_body) {
        return Some(cc);
    }
    for (kw, cc) in [
        ("印度尼西亚", "ID"),
        ("泰国", "TH"),
        ("越南", "VN"),
        ("印度", "IN"),
        ("日本", "JP"),
        ("韩国", "KR"),
        ("美国", "US"),
        ("英国", "GB"),
        ("德国", "DE"),
        ("法国", "FR"),
        ("新加坡", "SG"),
        ("马来西亚", "MY"),
        ("印尼", "ID"),
        ("菲律宾", "PH"),
        ("台湾", "TW"),
        ("香港", "HK"),
        ("巴西", "BR"),
        ("墨西哥", "MX"),
    ] {
        if label.contains(kw) {
            return Some(cc.to_string());
        }
    }
    None
}

pub fn resolve_effective_profile_with_proxy(
    profile: &Profile,
    proxy: Option<&ProxyConfig>,
    ip_check: Option<&IpCheckResult>,
) -> Profile {
    let mut effective = profile.clone();
    if !effective.timezone.trim().is_empty() {
        effective.timezone = canonicalize_iana_timezone(&effective.timezone);
    }
    let ok_check = ip_check.filter(|chk| chk.ok);
    let inferred_country = || proxy.and_then(infer_proxy_country);

    if profile.auto_timezone_by_ip {
        let mut resolved_tz: Option<String> = None;
        if let Some(chk) = ok_check {
            if let Some(ref tz) = chk.timezone {
                let canon = canonicalize_iana_timezone(tz);
                if !canon.is_empty() {
                    resolved_tz = Some(canon);
                }
            }
            if resolved_tz.is_none() {
                if let Some(ref cc) = chk.country {
                    resolved_tz = country_to_timezone(cc).map(str::to_string);
                }
            }
        }
        if resolved_tz.is_none() {
            if let Some(cc) = inferred_country() {
                resolved_tz = country_to_timezone(&cc).map(str::to_string);
            }
        }
        if let Some(tz) = resolved_tz {
            effective.timezone = tz;
        }
    }

    if profile.auto_lang_by_ip {
        let mut resolved_locale: Option<(&'static str, &'static str)> = None;
        if let Some(chk) = ok_check {
            if let Some(ref cc) = chk.country {
                resolved_locale = country_to_locale(cc);
            }
        }
        if resolved_locale.is_none() {
            if let Some(cc) = inferred_country() {
                resolved_locale = country_to_locale(&cc);
            }
        }
        if let Some((lang, accept_lang)) = resolved_locale {
            effective.lang = lang.to_string();
            effective.accept_lang = accept_lang.to_string();
        }
    }

    effective
}

pub fn resolve_effective_profile(profile: &Profile, ip_check: Option<&IpCheckResult>) -> Profile {
    resolve_effective_profile_with_proxy(profile, None, ip_check)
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

    match profile.do_not_track.trim().to_lowercase().as_str() {
        "on" => {
            root_obj.insert("enable_do_not_track".to_string(), serde_json::Value::Bool(true));
        }
        "off" => {
            root_obj.insert("enable_do_not_track".to_string(), serde_json::Value::Bool(false));
        }
        _ => {
            root_obj.remove("enable_do_not_track");
        }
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

    // WebRTC policy in Preferences (Kernel 148: `webrtc.ip_handling_policy`).
    // Proxy bridge is TCP-only, so both `disable_non_proxied_udp` and `proxy_only`
    // enforce `disable_non_proxied_udp` to prevent host UDP STUN leaks.
    let webrtc_mode = profile.webrtc_policy.trim().to_lowercase();
    if webrtc_mode == "disable_non_proxied_udp" || webrtc_mode == "proxy_only" {
        let webrtc_val = root_obj
            .entry("webrtc".to_string())
            .or_insert_with(|| serde_json::json!({}));
        if !webrtc_val.is_object() {
            *webrtc_val = serde_json::json!({});
        }
        if let Some(webrtc_obj) = webrtc_val.as_object_mut() {
            webrtc_obj.insert(
                "ip_handling_policy".to_string(),
                serde_json::json!("disable_non_proxied_udp"),
            );
            webrtc_obj.remove("nonproxied_udp_enabled");
            webrtc_obj.remove("multiple_routes_enabled");
        }
    } else if let Some(webrtc_obj) = root_obj.get_mut("webrtc").and_then(|v| v.as_object_mut()) {
        webrtc_obj.remove("ip_handling_policy");
        webrtc_obj.remove("nonproxied_udp_enabled");
        webrtc_obj.remove("multiple_routes_enabled");
    }

    let tmp_path = default_dir.join("Preferences.tmp");
    let serialized = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("序列化 Chromium Preferences 失败: {e}"))?;
    fs::write(&tmp_path, serialized)
        .map_err(|e| format!("写入 Chromium Preferences.tmp 失败: {e}"))?;
    // Rust std::fs::rename on Windows calls MoveFileExW(MOVEFILE_REPLACE_EXISTING) atomically.
    let mut rename_err = None;
    for attempt in 0..4 {
        match fs::rename(&tmp_path, &prefs_path) {
            Ok(()) => {
                rename_err = None;
                break;
            }
            Err(err) => {
                rename_err = Some(err);
                if attempt < 3 {
                    std::thread::sleep(Duration::from_millis(60));
                }
            }
        }
    }
    if let Some(err) = rename_err {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("提交 Chromium Preferences 失败: {err}"));
    }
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
    pub emulation_guard: Option<tokio::sync::watch::Sender<bool>>,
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
    expected.is_empty()
        || lc
            .country
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(expected))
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
    pub user_data_dir: PathBuf,
    /// 关闭后是否清除 Cookie / 历史 / 缓存。团队会话须等快照上传成功后再清。
    pub clear_on_close: bool,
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
    launching: Arc<std::sync::Mutex<HashSet<String>>>,
}

struct LaunchReservation {
    launching: Arc<std::sync::Mutex<HashSet<String>>>,
    profile_id: String,
}

impl Drop for LaunchReservation {
    fn drop(&mut self) {
        let mut launching = self
            .launching
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        launching.remove(&self.profile_id);
    }
}

impl SessionManager {
    fn reserve_launch(&self, profile_id: &str, profile_name: &str) -> Result<LaunchReservation, String> {
        let mut launching = self
            .launching
            .lock()
            .map_err(|_| "启动锁状态异常，请重试".to_string())?;
        if !launching.insert(profile_id.to_string()) {
            return Err(format!("环境「{profile_name}」正在启动中，请稍候"));
        }
        Ok(LaunchReservation {
            launching: Arc::clone(&self.launching),
            profile_id: profile_id.to_string(),
        })
    }
}

struct ChildKillGuard {
    pid: Option<u32>,
}

impl ChildKillGuard {
    fn new(pid: u32) -> Self {
        Self { pid: Some(pid) }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.pid.take() {
            kill_pid_tree(pid);
        }
    }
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
        ![
            "user-data-dir",
            "profile-directory",
            "fingerprint",
            "remote-debugging-port",
            "remote-debugging-pipe",
            "remote-debugging-address",
            "remote-allow-origins",
            "no-proxy-server",
            "proxy-server",
            "proxy-bypass-list",
            "proxy-pac-url",
            "host-resolver-rules",
            "webrtc-ip-handling-policy",
            "force-webrtc-ip-handling-policy",
            "load-extension",
            "disable-extensions-except",
            "force-device-scale-factor",
            "enable-unsafe-webgpu",
            "enable-webgpu-developer-features",
            "use-webgpu-adapter",
            "disable-features",
            "enable-features",
            "disable-blink-features",
            "enable-blink-features",
        ]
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
    build_launch_args_with_geo(
        profile,
        settings,
        user_data_dir,
        bridge_port,
        cdp_port,
        extension_paths,
        None,
    )
}

pub fn build_launch_args_with_geo(
    profile: &Profile,
    settings: &AppSettings,
    user_data_dir: &Path,
    bridge_port: Option<u16>,
    cdp_port: Option<u16>,
    extension_paths: &[String],
    resolved_geo: Option<(f64, f64)>,
) -> Vec<String> {
    let _ = resolved_geo;
    let mut args = vec![
        format!("--user-data-dir={}", user_data_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        format!("--fingerprint={}", profile.seed),
        format!("--fingerprint-platform={}", profile.os),
    ];

    // macOS Chromium stores the os_crypt key in the login Keychain. That key is
    // generated on each Mac and cannot travel in a team snapshot, so members
    // opening a synced session on another Mac would be asked to log in again.
    // The mock keychain makes Chromium derive the same deterministic key on every
    // Mac, keeping synced cookies and Login Data decryptable across devices.
    #[cfg(target_os = "macos")]
    args.push("--use-mock-keychain".to_string());

    // Keep Chromium's os_crypt key in the desktop Secret Service keyring.
    #[cfg(target_os = "linux")]
    args.push("--password-store=gnome-libsecret".to_string());

    if !profile.os_version.trim().is_empty() {
        args.push(format!(
            "--fingerprint-platform-version={}",
            profile.os_version.trim()
        ));
    } else if profile.os.trim().eq_ignore_ascii_case("windows") {
        // Diversify default Windows Sec-CH-UA-Platform-Version across Win10/Win11 releases.
        let win_ver = ["10.0.0", "15.0.0", "19.0.0"][(profile.seed as usize) % 3];
        args.push(format!("--fingerprint-platform-version={win_ver}"));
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
    if profile.device_scale_factor.is_finite() && profile.device_scale_factor > 0.0 {
        let dsf_str = if (profile.device_scale_factor.fract()).abs() < 0.001 {
            format!("{}", profile.device_scale_factor.round() as u32)
        } else {
            format!("{:.2}", profile.device_scale_factor)
                .trim_end_matches('0')
                .trim_end_matches('.')
                .to_string()
        };
        args.push(format!("--force-device-scale-factor={dsf_str}"));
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

    let webrtc_policy = profile.webrtc_policy.trim().to_lowercase();
    if webrtc_policy != "default" || settings.guard_webrtc {
        args.push("--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string());
    }

    if profile.port_scan_protection {
        args.push(
            "--enable-features=BlockInsecurePrivateNetworkRequests,PrivateNetworkAccessRespectPreflightResults"
                .to_string(),
        );
    }

    let mut disabled_features = vec!["MediaRouter", "DialMediaRouteProvider"];
    let allow_webgpu_passthrough = profile.disable_webgl_spoof
        && profile
            .webgpu_policy
            .trim()
            .eq_ignore_ascii_case("passthrough");
    if !allow_webgpu_passthrough {
        disabled_features.insert(0, "WebGPUService");
    }
    args.push(format!(
        "--disable-features={}",
        disabled_features.join(",")
    ));

    if let Some(port) = bridge_port {
        args.push(format!("--proxy-server=http://127.0.0.1:{port}"));
        args.push("--proxy-bypass-list=<-loopback>".to_string());
        args.push("--disable-quic".to_string());
        args.push(
            "--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1 , EXCLUDE localhost"
                .to_string(),
        );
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
    let same_host_os = profile.os.trim().eq_ignore_ascii_case(std::env::consts::OS);
    let use_system_fonts =
        profile.disable_font_spoof || (same_host_os && settings.use_system_font_fallback);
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

fn forget_already_exited_sessions(sessions: &mut HashMap<String, RunningSession>) {
    // Clean out any process that already exited on its own
    let mut dead_ids = Vec::new();
    for (id, sess) in sessions.iter_mut() {
        if let Ok(Some(_)) = sess.child.try_wait() {
            dead_ids.push(id.clone());
        }
    }
    for id in dead_ids {
        if let Some(mut sess) = sessions.remove(&id) {
            if let Some(guard) = sess.emulation_guard.take() {
                let _ = guard.send(true);
            }
            if let Some(ref mut br) = sess.bridge {
                br.stop();
            }
        }
    }
}

const KERNEL_STARTUP_HANDSHAKE_WINDOW: Duration = Duration::from_secs(3);
const KERNEL_STARTUP_POLL_INTERVAL: Duration = Duration::from_millis(75);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KernelStartupFailure {
    pub exit_code: Option<i32>,
    pub hint: &'static str,
}

impl KernelStartupFailure {
    pub(crate) fn message(&self, kernel_exe: &Path) -> String {
        let path_units = kernel_exe_path_units(kernel_exe);
        match self.exit_code {
            Some(code) => format!(
                "浏览器内核启动失败：{}（退出码 {} / 0x{:08X}，内核路径长度 {}）",
                self.hint,
                code,
                code as u32,
                path_units
            ),
            None => format!(
                "浏览器内核启动失败：{}（无退出码，内核路径长度 {}）",
                self.hint, path_units
            ),
        }
    }
}

pub(crate) fn diagnose_kernel_startup_exit(
    kernel_exe: &Path,
    exit_code: Option<i32>,
) -> KernelStartupFailure {
    let path_units = kernel_exe_path_units(kernel_exe);
    let hint = match exit_code {
        Some(code) if code == -2147483645 || (code as u32) == 0x8000_0003 => {
            if path_units > WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS {
                "浏览器内核异常退出（STATUS_BREAKPOINT），当前内核路径过长，请将内核移动到较短目录后重试"
            } else {
                "浏览器内核异常退出（STATUS_BREAKPOINT），可能是内核文件异常、路径过长或运行环境被拦截"
            }
        }
        Some(code) if (code as u32) == 0xC000_0005 => {
            "浏览器内核访问冲突（STATUS_ACCESS_VIOLATION），请检查内核完整性与运行环境"
        }
        Some(code) if (code as u32) == 0xC000_0135 => {
            "缺少内核依赖 DLL 或内核文件不完整，请重新安装内核"
        }
        Some(code) if (code as u32) == 0xC000_0142 => {
            "内核 DLL 初始化失败，请检查内核完整性与目录权限"
        }
        Some(code) if code == 5 || (code as u32) == 0xC000_0022 => {
            "目录权限不足，请检查内核目录与环境数据目录的访问权限"
        }
        Some(0) => "进程启动后立即退出，请检查启动参数、内核路径或窗口是否被关闭",
        Some(_) => "浏览器内核启动后提前退出，请检查内核完整性、路径长度与目录权限",
        None => "浏览器进程被系统或信号提前终止",
    };
    KernelStartupFailure { exit_code, hint }
}

fn kernel_startup_exit_error(
    kernel_exe: &Path,
    status: std::process::ExitStatus,
) -> String {
    diagnose_kernel_startup_exit(kernel_exe, status.code()).message(kernel_exe)
}

async fn wait_for_kernel_startup(
    child: &mut Child,
    kernel_exe: &Path,
    cdp_port: Option<u16>,
    handshake_window: Duration,
) -> Result<(Option<String>, Option<String>), String> {
    let mut cdp_note = None;
    if let Some(port) = cdp_port {
        let cdp_ready = cdp::wait_cdp_ready(port, cdp::DEFAULT_CDP_TIMEOUT);
        tokio::pin!(cdp_ready);
        loop {
            tokio::select! {
                result = &mut cdp_ready => {
                    if let Some(status) = child
                        .try_wait()
                        .map_err(|e| format!("读取浏览器进程状态失败：{e}"))?
                    {
                        return Err(kernel_startup_exit_error(kernel_exe, status));
                    }
                    return match result {
                        Ok(ws_endpoint) => Ok((Some(ws_endpoint), None)),
                        Err(error) => {
                            cdp_note = Some(error);
                            Ok((None, cdp_note))
                        }
                    };
                }
                _ = tokio::time::sleep(KERNEL_STARTUP_POLL_INTERVAL) => {
                    if let Some(status) = child
                        .try_wait()
                        .map_err(|e| format!("读取浏览器进程状态失败：{e}"))?
                    {
                        return Err(kernel_startup_exit_error(kernel_exe, status));
                    }
                }
            }
        }
    }

    let deadline = Instant::now() + handshake_window;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("读取浏览器进程状态失败：{e}"))?
        {
            return Err(kernel_startup_exit_error(kernel_exe, status));
        }
        if Instant::now() >= deadline {
            return Ok((None, cdp_note));
        }
        tokio::time::sleep(KERNEL_STARTUP_POLL_INTERVAL).await;
    }
}

async fn resolve_launch_proxy(
    proxy: Option<&ProxyConfig>,
    proxy_check: &mut Option<IpCheckResult>,
) -> Result<Option<IpCheckResult>, String> {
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
    Ok(resolved_check)
}

#[allow(clippy::too_many_arguments)]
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
    {
        let mut sessions = manager.sessions.lock().await;
        forget_already_exited_sessions(&mut sessions);
        if sessions.contains_key(&profile.id) {
            return Err(format!("环境「{}」已在运行中，单实例锁禁止重复打开", profile.name));
        }
    }
    let _launch_reservation = manager.reserve_launch(&profile.id, &profile.name)?;
    {
        let mut sessions = manager.sessions.lock().await;
        forget_already_exited_sessions(&mut sessions);
        if sessions.contains_key(&profile.id) {
            return Err(format!("环境「{}」已在运行中，单实例锁禁止重复打开", profile.name));
        }
    }

    if settings.launch_require_proxy && proxy.is_none() {
        return Err(format!(
            "已启用「无有效代理禁止启动」门禁，请先为「{}」绑定代理",
            profile.name
        ));
    }

    // Hard Proxy Kill-Switch: NEVER allow unverified launch when a proxy is bound.
    // The sessions lock is not held across this await.
    let resolved_check = resolve_launch_proxy(proxy, proxy_check).await?;

    let resolved_geo = resolved_check
        .as_ref()
        .and_then(|chk| chk.latitude.zip(chk.longitude))
        .map(|(lat, lon)| {
            (
                lat + deterministic_geo_offset(profile.seed, 1),
                lon + deterministic_geo_offset(profile.seed, 2),
            )
        });

    let effective_profile =
        resolve_effective_profile_with_proxy(profile, proxy, resolved_check.as_ref());
    let kernel_exe = prepare_kernel_for_launch(&resolve_kernel_executable(&settings.kernel_version)?)?;
    let user_data_dir = data_dir.join("profiles").join(&profile.id);
    fs::create_dir_all(&user_data_dir).map_err(|e| format!("创建环境数据目录失败: {e}"))?;
    #[cfg(target_os = "linux")]
    crate::team_sync::migrate_legacy_linux_cookie_store(&user_data_dir)?;
    apply_chromium_preferences(&user_data_dir, &effective_profile)?;

    let mut bridge = match proxy {
        Some(px) => Some(start_proxy_bridge(px.clone()).await?),
        None => None,
    };
    let bridge_port = bridge.as_ref().map(|b| b.local_port);

    let cdp_port = if mode.eq_ignore_ascii_case("agent") {
        Some(allocate_free_port()?)
    } else {
        None
    };

    let mut ext_paths = resolve_profile_extension_paths(
        &effective_profile.platform,
        &effective_profile.group,
        &effective_profile.extension_ids,
        all_extensions,
    );
    if cfg!(any(target_os = "linux", target_os = "macos"))
        && kernel_may_have_scaled_canvas_metrics(&settings.kernel_version)
    {
        let canvas_fix = ensure_internal_canvas_extension(data_dir)?;
        ext_paths.push(canvas_fix.to_string_lossy().into_owned());
    }
    let args = build_launch_args_with_geo(
        &effective_profile,
        settings,
        &user_data_dir,
        bridge_port,
        cdp_port,
        &ext_paths,
        resolved_geo,
    );

    let mut cmd = Command::new(&kernel_exe);
    cmd.args(&args);
    #[cfg(unix)]
    {
        // Own process group so closing the profile also terminates renderer,
        // GPU and utility child processes instead of orphaning them.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let tz_env = effective_profile.timezone.trim();
    if !tz_env.is_empty() {
        cmd.env("TZ", tz_env);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动浏览器内核失败 ({}): {e}", kernel_exe.display()))?;
    let pid = child.id();
    let mut child_cleanup = ChildKillGuard::new(pid);
    let started_at = chrono::Local::now().to_rfc3339();

    // Wait through the startup handshake before reporting success. Chromium can
    // stay alive briefly and then exit (for example on a path/sandbox failure),
    // which previously produced a false "环境已启动" followed by a silent stop.
    let (prefetched_ws, cdp_error_note) = match wait_for_kernel_startup(
        &mut child,
        &kernel_exe,
        cdp_port,
        KERNEL_STARTUP_HANDSHAKE_WINDOW,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            if let Some(ref mut bridge) = bridge {
                bridge.stop();
            }
            match child.try_wait() {
                Ok(Some(_)) => {
                    let _ = child.wait();
                }
                _ => {
                    kill_pid_tree(pid);
                    let _ = child.wait();
                }
            }
            child_cleanup.disarm();
            return Err(error);
        }
    };

    let mut view = RunningSessionView {
        profile_id: profile.id.clone(),
        mode: mode.clone(),
        pid,
        cdp_port,
        ws_endpoint: prefetched_ws.clone(),
        bridge_port,
        started_at: started_at.clone(),
        needs_human: false,
    };

    let mut sessions = manager.sessions.lock().await;
    forget_already_exited_sessions(&mut sessions);
    if sessions.contains_key(&profile.id) {
        if let Some(ref mut bridge) = bridge {
            bridge.stop();
        }
        kill_pid_tree(pid);
        let _ = child.wait();
        child_cleanup.disarm();
        return Err(format!("环境「{}」已在运行中，单实例锁禁止重复打开", profile.name));
    }
    sessions.insert(
        profile.id.clone(),
        RunningSession {
            profile_id: profile.id.clone(),
            mode,
            pid,
            cdp_port,
            ws_endpoint: prefetched_ws.clone(),
            bridge_port,
            started_at,
            started_instant: Instant::now(),
            needs_human: false,
            clear_on_close: profile.clear_on_close,
            user_data_dir,
            child,
            bridge,
            emulation_guard: None,
            resolved_geo,
            cursor_pos: (240.0, 180.0),
            spoof_focus: effective_profile.spoof_focus_visibility,
        },
    );
    child_cleanup.disarm();
    // 启动检查与单实例锁已完成：释放会话表，避免 CDP 就绪等待阻塞会话列表/关闭操作。
    drop(sessions);

    let mut notes: Vec<String> = Vec::new();
    if let Some(note) = resolved_check
        .as_ref()
        .filter(|chk| chk.geo_conflict)
        .and_then(|chk| chk.geo_note.as_ref())
    {
        notes.push(note.clone());
    }
    if let Some(port) = cdp_port {
        let ready = match prefetched_ws {
            Some(ws_endpoint) => Ok(ws_endpoint),
            None => Err(cdp_error_note
                .clone()
                .unwrap_or_else(|| "CDP 未就绪".to_string())),
        };
        match ready {
            Ok(ws_endpoint) => {
                view.ws_endpoint = Some(ws_endpoint.clone());
                {
                    let mut guard = manager.sessions.lock().await;
                    if let Some(session) = guard.get_mut(&profile.id) {
                        session.ws_endpoint = Some(ws_endpoint.clone());
                    }
                }
                let tz_override = {
                    let tz = effective_profile.timezone.trim();
                    if tz.is_empty() {
                        None
                    } else {
                        Some(tz)
                    }
                };
                if effective_profile.spoof_focus_visibility
                    || resolved_geo.is_some()
                    || tz_override.is_some()
                {
                    if let Ok(page_ws) = cdp::wait_page_ws(port, cdp::DEFAULT_CDP_TIMEOUT).await {
                        if let Err(err) = cdp::apply_emulation_overrides_full(
                            &page_ws,
                            effective_profile.spoof_focus_visibility,
                            resolved_geo,
                            tz_override,
                        )
                        .await
                        {
                            notes.push(format!("仿真/焦点保活注入提示：{err}"));
                        }
                    }
                    let guard_tx = cdp::spawn_emulation_guardian(
                        port,
                        effective_profile.spoof_focus_visibility,
                        resolved_geo,
                        tz_override.map(str::to_string),
                    );
                    let mut sessions_guard = manager.sessions.lock().await;
                    if let Some(session) = sessions_guard.get_mut(&profile.id) {
                        session.emulation_guard = Some(guard_tx);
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
        signal_pid(pid, "-KILL");
    }
}

#[cfg(not(target_os = "windows"))]
fn signal_pid(pid: u32, signal: &str) {
    // The browser is launched as its own process-group leader. Signaling the
    // group first prevents orphaned renderer/GPU helpers; fall back to the
    // single process for sessions started before process groups were used.
    let group = format!("-{pid}");
    let group_ok = Command::new("/bin/kill")
        .args([signal, "--", &group])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !group_ok {
        let _ = Command::new("/bin/kill")
            .args([signal, "--", &pid.to_string()])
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
    signal_pid(pid, "-TERM");
}

pub(crate) fn cleanup_profile_on_close(user_data_dir: &Path) -> Result<(), String> {
    if crate::team_sync::has_pending_snapshot(user_data_dir) {
        return Err("会话快照尚未上传，本地数据已保留".to_string());
    }
    // Preserve the applied cloud revision while marking that this device's local
    // session files are now intentionally empty and must be pulled again on launch.
    crate::team_sync::mark_snapshot_cleared(user_data_dir).map_err(|error| {
        format!("标记本地会话已清除失败，未删除任何会话文件：{error}")
    })?;
    // Clear all session state & caches while preserving Extensions and Bookmarks
    let default_dir = user_data_dir.join("Default");
    let targets = [
        default_dir.join("Network").join("Cookies"),
        default_dir.join("Network").join("Cookies-journal"),
        default_dir.join("Network").join("Cookies-wal"),
        default_dir.join("Network").join("TransportSecurity"),
        default_dir.join("Network").join("Network Persistent State"),
        default_dir.join("Cookies"),
        default_dir.join("Cookies-journal"),
        default_dir.join("Cookies-wal"),
        default_dir.join("History"),
        default_dir.join("History-journal"),
        default_dir.join("History-wal"),
        default_dir.join("Local Storage"),
        default_dir.join("Session Storage"),
        default_dir.join("IndexedDB"),
        default_dir.join("Service Worker"),
        default_dir.join("SharedStorage"),
        default_dir.join("Cache"),
        default_dir.join("Code Cache"),
        default_dir.join("GPUCache"),
    ];
    for t in targets {
        let result = match fs::symlink_metadata(&t) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&t),
            Ok(_) => fs::remove_file(&t),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => Err(error),
        };
        result.map_err(|error| format!("清理 {} 失败：{error}", t.display()))?;
    }
    Ok(())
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

/// 与 `close_profile_for_switch` 相同，但返回旧会话信息，便于切换模式时保留运行时长与事件记录。
pub async fn close_profile_for_switch_with_info(
    manager: &SessionManager,
    profile_id: &str,
) -> Result<Option<ReapedSession>, String> {
    close_session(manager, profile_id, true).await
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
        if let Some(guard) = session.emulation_guard.take() {
            let _ = guard.send(true);
        }
        if let Some(ref mut bridge) = session.bridge {
            bridge.stop();
        }
        // 不在这里删除 Cookie。团队同步要先打包快照，clearOnClose 由会话结束流程在上传之后执行。
        return Ok(Some(ReapedSession {
            profile_id: session.profile_id,
            mode: session.mode,
            duration_secs: session.started_instant.elapsed().as_secs(),
            user_data_dir: session.user_data_dir.clone(),
            clear_on_close: session.clear_on_close && !switching,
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
            if let Some(guard) = sess.emulation_guard.take() {
                let _ = guard.send(true);
            }
            if let Some(ref mut br) = sess.bridge {
                br.stop();
            }
            reaped.push(ReapedSession {
                profile_id: sess.profile_id,
                mode: sess.mode,
                duration_secs: sess.started_instant.elapsed().as_secs(),
                user_data_dir: sess.user_data_dir.clone(),
                clear_on_close: sess.clear_on_close,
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
        if let Some(guard) = sess.emulation_guard.take() {
            let _ = guard.send(true);
        }
        if matches!(sess.child.try_wait(), Ok(None)) {
            kill_pid_tree(sess.pid);
            let _ = sess.child.wait();
        }
        if let Some(ref mut br) = sess.bridge {
            br.stop();
        }
    }
}

/// 关闭全部正在运行的会话，返回会话目录信息。不删除 Cookie。
pub async fn close_all_sessions_with_info(manager: &SessionManager) -> Vec<ReapedSession> {
    let ids: Vec<String> = {
        let sessions = manager.sessions.lock().await;
        sessions.keys().cloned().collect()
    };
    let mut reaped = Vec::new();
    for id in ids {
        if let Ok(Some(item)) = close_session(manager, &id, false).await {
            reaped.push(item);
        }
    }
    reaped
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
            webgpu_policy: "disabled".to_string(),
            device_scale_factor: 1.0,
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
        assert!(manual_args.contains(&"--disable-quic".to_string()));
        assert!(manual_args.iter().any(|a| a.starts_with("--host-resolver-rules=MAP * ~NOTFOUND")));
        assert!(manual_args.contains(&"--load-extension=C:\\Ext\\cws,C:\\Ext\\imm".to_string()));
        assert!(manual_args.contains(&"--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()));
        assert!(!manual_args.iter().any(|a| a.starts_with("--remote-debugging-port")));
        assert!(!manual_args.iter().any(|a| a == "--mute-audio"));

        let agent_args = build_launch_args_with_geo(
            &prof,
            &settings,
            &dir,
            Some(18101),
            Some(19201),
            &exts,
            Some((35.6762, 139.6503)),
        );
        assert!(agent_args.contains(&"--remote-debugging-port=19201".to_string()));
        assert!(agent_args.contains(&"--force-device-scale-factor=1".to_string()));
        assert!(agent_args.iter().any(|a| a.starts_with("--fingerprint-platform-version=")));
        assert!(agent_args.iter().any(|a| a.starts_with("--disable-features=") && a.contains("WebGPUService")));
        assert!(agent_args.iter().any(|a| a == "--mute-audio"));
        settings.sound_mute_auto = false;
        let audible_args = build_launch_args(&prof, &settings, &dir, None, Some(19201), &[]);
        assert!(!audible_args.iter().any(|a| a == "--mute-audio"));
    }

    #[test]
    fn macos_uses_mock_keychain_so_team_sessions_survive_machine_changes() {
        let args = build_launch_args(
            &sample_profile(),
            &AppSettings::default(),
            Path::new("data"),
            None,
            None,
            &[],
        );
        assert_eq!(
            args.iter().any(|arg| arg == "--use-mock-keychain"),
            cfg!(target_os = "macos"),
            "mock keychain must only be forced on macOS"
        );
    }

    #[test]
    fn custom_args_support_quoted_values_and_keep_profile_identity() {
        let mut profile = sample_profile();
        profile.custom_args = r#"--user-agent="Desktop Test" --fingerprint=123 /USER-DATA-DIR="C:\Other Profile" --profile-directory=Default --no-proxy-server --remote-allow-origins=* --disable-gpu"#.to_string();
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
            || arg.starts_with("--profile-directory")
            || arg == "--no-proxy-server"
            || arg.starts_with("--remote-allow-origins")));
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
            ..Default::default()
        };
        let mut eff = resolve_effective_profile(&prof, Some(&check));
        assert_eq!(eff.timezone, "Asia/Ho_Chi_Minh");
        assert_eq!(eff.lang, "vi-VN");
        assert_eq!(eff.accept_lang, "vi-VN,vi,en-US,en");

        let args = build_launch_args_with_geo(
            &eff,
            &AppSettings::default(),
            Path::new("C:\\Data\\p"),
            None,
            None,
            &[],
            Some((10.8231, 106.6297)),
        );
        assert!(args.contains(&"--fingerprint-brand-version=148.0.7778.215".to_string()));
        assert!(args.contains(&"--user-agent=CustomUA/1.0".to_string()));
        assert!(args.contains(&"--window-size=1920,1080".to_string()));
        assert!(args.contains(&"--force-device-scale-factor=1".to_string()));
        assert!(args.contains(&"--disable-gpu".to_string()));
        assert!(args.contains(&"--disable-spoofing=canvas,gpu,audio,clientrects,font".to_string()));
        assert!(args.contains(&"--webrtc-ip-handling-policy=disable_non_proxied_udp".to_string()));
        assert!(args.iter().any(|a| a.contains("BlockInsecurePrivateNetworkRequests")));
        // Still disables WebGPU when webgpu_policy is "disabled" even if disable_webgl_spoof is true.
        assert!(args.iter().any(|a| a.starts_with("--disable-features=") && a.contains("WebGPUService")));
        // Enables WebGPU passthrough only when both disable_webgl_spoof and webgpu_policy="passthrough" are set.
        eff.webgpu_policy = "passthrough".to_string();
        let passthrough_args = build_launch_args(&eff, &AppSettings::default(), Path::new("C:\\Data\\p"), None, None, &[]);
        assert!(passthrough_args.iter().any(|a| a == "--disable-features=MediaRouter,DialMediaRouteProvider"));
    }

    #[test]
    fn global_font_fallback_applies_only_to_matching_host_os() {
        let mut legacy_settings = serde_json::to_value(AppSettings::default()).unwrap();
        legacy_settings.as_object_mut().unwrap().remove("useSystemFontFallback");
        let settings: AppSettings = serde_json::from_value(legacy_settings).unwrap();
        assert!(!settings.use_system_font_fallback);

        let mut legacy_profile = serde_json::to_value(sample_profile()).unwrap();
        legacy_profile.as_object_mut().unwrap().remove("disableFontSpoof");
        let profile: Profile = serde_json::from_value(legacy_profile).unwrap();
        assert!(!profile.disable_font_spoof);
        assert_eq!(profile.webgpu_policy, "disabled");
        assert_eq!(profile.device_scale_factor, 1.0);

        let same_os_expect = [
            (std::env::consts::OS, true, false, true),
            ("macos", true, false, cfg!(target_os = "macos")),
            ("macos", false, true, true),
            ("macos", false, false, false),
        ];
        for (os, global, individual, expected) in same_os_expect {
            let mut profile = sample_profile();
            profile.os = os.into();
            profile.disable_font_spoof = individual;
            let settings = AppSettings {
                use_system_font_fallback: global,
                ..AppSettings::default()
            };
            for cdp_port in [None, Some(9222)] {
                let args = build_launch_args(&profile, &settings, Path::new("data"), None, cdp_port, &[]);
                let modules = args.iter().find_map(|arg| arg.strip_prefix("--disable-spoofing="));
                assert_eq!(modules.map_or(false, |value| value.split(',').any(|item| item == "font")), expected);
            }
        }
    }

    #[test]
    fn custom_spoofing_modules_keep_the_effective_value_and_font_fallback() {
        let mut profile = sample_profile();
        profile.os = std::env::consts::OS.into();
        let last_arg = if cfg!(windows) {
            "/Disable-Spoofing=audio,font"
        } else {
            "-disable-spoofing=audio,font"
        };
        profile.custom_args = format!("--disable-spoofing=gpu --disable-gpu {last_arg}");
        let settings = AppSettings {
            use_system_font_fallback: true,
            ..AppSettings::default()
        };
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

        // Canvas spoofing stays enabled; the bundled extension repairs text metrics on 148+.
        let default_args = build_launch_args(&sample_profile(), &AppSettings::default(), Path::new("data"), None, None, &[]);
        assert!(!default_args.iter().any(|arg| arg == "--disable-spoofing=canvas"));
        assert!(!default_args.iter().any(|arg| arg.split('=').next() == Some("--disable-spoofing") && arg.contains("font")));
    }

    #[test]
    fn unix_cookie_stores_use_the_platform_keyring() {
        let args = build_launch_args(
            &sample_profile(),
            &AppSettings::default(),
            Path::new("data"),
            None,
            None,
            &[],
        );
        assert_eq!(
            args.iter()
                .any(|arg| arg == "--password-store=gnome-libsecret"),
            cfg!(target_os = "linux"),
            "Linux must use the Secret Service password store"
        );
        assert_eq!(
            args.iter().any(|arg| arg == "--use-mock-keychain"),
            cfg!(target_os = "macos"),
            "macOS must use the deterministic mock keychain"
        );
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
        assert_eq!(saved["webrtc"]["ip_handling_policy"], "disable_non_proxied_udp");
        assert!(saved["webrtc"].get("nonproxied_udp_enabled").is_none());

        // Reverting to default clears prior DoNotTrack and WebRTC overrides cleanly.
        prof.do_not_track = "default".to_string();
        prof.webrtc_policy = "default".to_string();
        apply_chromium_preferences(&temp_dir, &prof).expect("revert defaults");
        let reverted: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(default_dir.join("Preferences")).unwrap()).unwrap();
        assert!(reverted.get("enable_do_not_track").is_none());
        assert!(reverted["webrtc"].get("ip_handling_policy").is_none());

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn close_profile_for_switch_returns_false_when_not_running() {
        let manager = SessionManager::default();
        assert!(!close_profile_for_switch(&manager, "missing").await.unwrap());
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
                    emulation_guard: None,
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
            relay: None,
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
            ..Default::default()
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

    #[test]
    fn canonicalize_iana_timezone_maps_deprecated_aliases() {
        assert_eq!(canonicalize_iana_timezone("Asia/Saigon"), "Asia/Ho_Chi_Minh");
        assert_eq!(canonicalize_iana_timezone("Asia/Calcutta"), "Asia/Kolkata");
        assert_eq!(canonicalize_iana_timezone("Asia/Katmandu"), "Asia/Kathmandu");
        assert_eq!(canonicalize_iana_timezone("Asia/Rangoon"), "Asia/Yangon");
        assert_eq!(canonicalize_iana_timezone("Europe/Kiev"), "Europe/Kyiv");
        assert_eq!(canonicalize_iana_timezone("Asia/Bangkok"), "Asia/Bangkok");
    }

    #[test]
    fn country_maps_cover_60_plus_countries() {
        let codes = [
            "US", "GB", "CA", "AU", "NZ", "JP", "KR", "VN", "TH", "ID", "MY", "SG", "PH", "KH",
            "MM", "LA", "IN", "PK", "BD", "LK", "NP", "TW", "HK", "MO", "CN", "DE", "FR", "ES",
            "IT", "NL", "BE", "CH", "AT", "SE", "NO", "DK", "FI", "IE", "PT", "GR", "CZ", "HU",
            "RO", "PL", "UA", "RU", "TR", "IL", "AE", "SA", "QA", "KW", "EG", "ZA", "NG", "KE",
            "BR", "MX", "AR", "CL", "CO", "PE",
        ];
        assert!(codes.len() >= 60);
        for cc in codes {
            assert!(country_to_timezone(cc).is_some(), "missing tz for {cc}");
            assert!(country_to_locale(cc).is_some(), "missing locale for {cc}");
        }
    }

    #[test]
    fn infer_proxy_country_supports_labels_tokens_and_chinese_names() {
        let base = ProxyConfig {
            id: "px".into(),
            label: String::new(),
            proxy_type: "socks5".into(),
            host: "1.2.3.4".into(),
            port: 1080,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };

        let mut p = base.clone();
        p.label = "in SOCKS5 103.1.2.3".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("IN"));

        p.label = "vn SOCKS5 14.1.2.3".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("VN"));

        p.label = "th SOCKS5 49.1.2.3".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("TH"));

        p.label = "[TH] 曼谷家宽".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("TH"));

        p.label = "印度尼西亚专线".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("ID"));

        p.label = "泰国节点".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("TH"));

        p.label = "未命名节点".into();
        p.username = "acct-country-vn-sess1".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("VN"));

        p.username.clear();
        p.host = "jp-res.proxy.example.com".into();
        assert_eq!(infer_proxy_country(&p).as_deref(), Some("JP"));
    }

    #[test]
    fn resolve_effective_profile_with_proxy_falls_back_when_check_missing_or_failed() {
        let mut prof = sample_profile();
        prof.timezone = "America/New_York".into();
        prof.lang = "en-US".into();
        prof.accept_lang = "en-US,en".into();
        prof.auto_timezone_by_ip = true;
        prof.auto_lang_by_ip = true;

        let in_proxy = ProxyConfig {
            id: "px-in".into(),
            label: "in SOCKS5 103.1.2.3".into(),
            proxy_type: "socks5".into(),
            host: "103.1.2.3".into(),
            port: 1080,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };

        // No check yet -> falls back to proxy inferred country IN
        let eff = resolve_effective_profile_with_proxy(&prof, Some(&in_proxy), None);
        assert_eq!(eff.timezone, "Asia/Kolkata");
        assert_eq!(eff.lang, "en-IN");
        assert_eq!(eff.accept_lang, "en-IN,hi-IN,en-US,en");

        // Deprecated alias in ip_check -> canonicalized
        let vn_check = IpCheckResult {
            ok: true,
            exit_ip: Some("14.1.2.3".into()),
            country: Some("VN".into()),
            timezone: Some("Asia/Saigon".into()),
            latitude: None,
            longitude: None,
            latency_ms: 50,
            checked_at: "2026-12-12T00:00:00Z".into(),
            error: None,
            ..Default::default()
        };
        let eff_vn = resolve_effective_profile(&prof, Some(&vn_check));
        assert_eq!(eff_vn.timezone, "Asia/Ho_Chi_Minh");
        assert_eq!(eff_vn.lang, "vi-VN");

        // Check with country only -> falls back to country_to_timezone
        let th_check = IpCheckResult {
            ok: true,
            exit_ip: Some("49.1.2.3".into()),
            country: Some("TH".into()),
            timezone: None,
            latitude: None,
            longitude: None,
            latency_ms: 50,
            checked_at: "2026-12-12T00:00:00Z".into(),
            error: None,
            ..Default::default()
        };
        let eff_th = resolve_effective_profile(&prof, Some(&th_check));
        assert_eq!(eff_th.timezone, "Asia/Bangkok");
        assert_eq!(eff_th.lang, "th-TH");
    }

    fn json_metric(value: &serde_json::Value) -> i64 {
        value
            .as_i64()
            .or_else(|| value.as_u64().map(|number| number as i64))
            .or_else(|| {
                value
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .map(|number| number.round() as i64)
            })
            .unwrap_or(0)
    }

    #[test]
    fn json_metric_reads_whole_numbers_and_treats_missing_geometry_as_unset() {
        assert_eq!(json_metric(&serde_json::json!(1280)), 1280);
        assert_eq!(json_metric(&serde_json::json!(800.0)), 800);
        assert_eq!(json_metric(&serde_json::json!(0)), 0);
        assert_eq!(json_metric(&serde_json::Value::Null), 0);
    }

    /// macOS Chromium reports outerWidth/outerHeight as 0 until the window is key
    /// (crbug.com/719296), including a headed window the runner leaves in the background.
    /// Headless mode never leaves 0, so the probe stays headed and this orders that same
    /// window front. It does not invent a size.
    #[cfg(target_os = "macos")]
    fn activate_macos_chromium(pid: u32) -> String {
        let script = r#"
ObjC.import('AppKit');
function run(argv) {
  var pid = parseInt(argv[0], 10);
  var app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
  if (app === null || app.isNil()) return 'missing-pid';
  var ok = app.activateWithOptions(3);
  return 'activate=' + String(ok);
}
"#;
        let mut command = Command::new("osascript");
        command
            .args(["-l", "JavaScript", "-e", script, &pid.to_string()])
            .stdin(std::process::Stdio::null());
        match bounded_command_output(command, Duration::from_secs(5)) {
            Ok(output) => {
                let text = if output.status.success() {
                    String::from_utf8_lossy(&output.stdout).trim().to_string()
                } else {
                    String::from_utf8_lossy(&output.stderr).trim().to_string()
                };
                let mut text = text.replace('\n', " ");
                if text.is_empty() {
                    format!("osascript exit {}", output.status)
                } else {
                    if text.len() > 180 {
                        text.truncate(text.floor_char_boundary(180));
                    }
                    text
                }
            }
            Err(err) => err,
        }
    }

    #[cfg(target_os = "macos")]
    fn bounded_command_output(
        mut command: Command,
        timeout: Duration,
    ) -> Result<std::process::Output, String> {
        let mut child = command
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|err| format!("osascript spawn failed: {err}"))?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    return child
                        .wait_with_output()
                        .map_err(|err| format!("osascript output failed: {err}"));
                }
                Ok(None) if started.elapsed() >= timeout => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("osascript timed out".to_string());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(err) => return Err(format!("osascript wait failed: {err}")),
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn clear_macos_quarantine(chrome_exe: &std::path::Path) {
        let Some(app) = chrome_exe.ancestors().find(|path| {
            path.extension().and_then(|ext| ext.to_str()) == Some("app")
        }) else {
            return;
        };
        let _ = Command::new("xattr")
            .args(["-dr", "com.apple.quarantine"])
            .arg(app)
            .output();
    }

    #[cfg(target_os = "macos")]
    async fn reveal_macos_window_if_minimized(
        browser_ws: &str,
        page: &mut crate::cdp::CdpClient,
    ) -> String {
        let mut browser = match crate::cdp::CdpClient::connect(browser_ws).await {
            Ok(browser) => browser,
            Err(err) => return format!("browser cdp: {err}"),
        };
        let info = match page.call("Target.getTargetInfo", serde_json::json!({})).await {
            Ok(info) => info,
            Err(err) => return format!("target info: {err}"),
        };
        let Some(target_id) = info["targetInfo"]["targetId"].as_str() else {
            return "target info missing id".to_string();
        };
        let window = match browser
            .call(
                "Browser.getWindowForTarget",
                serde_json::json!({ "targetId": target_id }),
            )
            .await
        {
            Ok(window) => window,
            Err(err) => return format!("window bounds: {err}"),
        };
        let state = window["bounds"]["windowState"].as_str().unwrap_or("");
        if state == "minimized" {
            if let Some(window_id) = window["windowId"].as_i64() {
                let restored = browser
                    .call(
                        "Browser.setWindowBounds",
                        serde_json::json!({
                            "windowId": window_id,
                            "bounds": { "windowState": "normal" }
                        }),
                    )
                    .await;
                if let Err(err) = restored {
                    return format!("restore minimized: {err}; bounds={}", window["bounds"]);
                }
            }
        }
        format!("bounds={}", window["bounds"])
    }

    #[cfg(target_os = "macos")]
    async fn wait_for_macos_window_geometry(
        browser_ws: &str,
        client: &mut crate::cdp::CdpClient,
        pid: u32,
    ) -> Result<(i64, i64), String> {
        let mut previous = None;
        let mut stable_samples = 0i32;
        let mut seen_positive = false;
        let mut last = "no sample".to_string();
        let mut activation = String::new();
        let mut bounds = String::new();
        for attempt in 0..300 {
            if !seen_positive {
                let _ = client.call("Page.bringToFront", serde_json::json!({})).await;
                if attempt % 25 == 0 {
                    activation = activate_macos_chromium(pid);
                    bounds = reveal_macos_window_if_minimized(browser_ws, client).await;
                }
            }
            let geometry = client
                .call(
                    "Runtime.evaluate",
                    serde_json::json!({
                        "expression": "({outerWidth: window.outerWidth, outerHeight: window.outerHeight, innerWidth: window.innerWidth, innerHeight: window.innerHeight, hasFocus: document.hasFocus(), visibility: document.visibilityState})",
                        "returnByValue": true
                    }),
                )
                .await?;
            let value = &geometry["result"]["value"];
            let width = value.get("outerWidth").map(json_metric).unwrap_or(0);
            let height = value.get("outerHeight").map(json_metric).unwrap_or(0);
            let inner_width = value.get("innerWidth").map(json_metric).unwrap_or(0);
            let inner_height = value.get("innerHeight").map(json_metric).unwrap_or(0);
            let focused = value.get("hasFocus").and_then(|item| item.as_bool()).unwrap_or(false);
            let visibility = value.get("visibility").and_then(|item| item.as_str()).unwrap_or("");
            if value.is_null() {
                let raw = geometry.to_string();
                let raw = if raw.len() > 240 { &raw[..240] } else { &raw };
                last = format!("missing geometry value {raw}");
            } else {
                last = format!(
                    "outer={width}x{height} inner={inner_width}x{inner_height} focus={focused} visibility={visibility}"
                );
            }
            let current = (width, height);
            if width > 0 && height > 0 {
                seen_positive = true;
                if previous == Some(current) {
                    stable_samples += 1;
                    if stable_samples >= 3 {
                        return Ok(current);
                    }
                } else {
                    stable_samples = 0;
                }
            } else {
                // A zero reading means the window is still not key. Try again.
                seen_positive = false;
                stable_samples = 0;
            }
            previous = Some(current);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err(format!(
            "Chromium window geometry did not settle ({last}; {activation}; {bounds})"
        ))
    }

    async fn probe_profile_static_fingerprint(
        chrome_exe: &std::path::Path,
        prof: &Profile,
        test_url: &str,
    ) -> serde_json::Value {
        let user_data_dir =
            std::env::temp_dir().join(format!("xiya-e2e-fp-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&user_data_dir).expect("create temp user data dir");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind cdp port");
        let cdp_port = listener.local_addr().unwrap().port();
        drop(listener);

        let settings = AppSettings::default();
        let mut extension_paths: Vec<String> = Vec::new();
        if cfg!(any(target_os = "linux", target_os = "macos"))
            && crate::extensions::kernel_may_have_scaled_canvas_metrics(&settings.kernel_version)
        {
            extension_paths.push(
                crate::extensions::ensure_internal_canvas_extension(&user_data_dir)
                    .expect("prepare internal canvas extension")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        let mut args = build_launch_args(
            prof,
            &settings,
            &user_data_dir,
            None,
            Some(cdp_port),
            &extension_paths,
        );
        #[cfg(not(target_os = "macos"))]
        args.push("--headless=new".to_string());
        // build_launch_args already passes --use-mock-keychain on macOS so no
        // keychain panel can sit over the real window and keep it from becoming key.
        #[cfg(target_os = "macos")]
        {
            clear_macos_quarantine(chrome_exe);
            args.push("--window-position=40,40".to_string());
        }
        args.push("--no-first-run".to_string());
        args.push(test_url.to_string());

        let mut cmd = Command::new(chrome_exe);
        cmd.args(&args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().expect("spawn chromium for e2e fingerprint test");
        let pid = child.id();

        let probe_res: Result<serde_json::Value, String> = async {
            let browser_ws = crate::cdp::wait_cdp_ready(cdp_port, Duration::from_secs(12)).await?;
            let page_ws = crate::cdp::wait_page_ws(cdp_port, Duration::from_secs(12)).await?;
            let mut client = crate::cdp::CdpClient::connect(&page_ws).await?;
            let _ = client.call("Page.enable", serde_json::json!({})).await;
            let _ = client
                .call("Page.navigate", serde_json::json!({ "url": test_url }))
                .await?;
            // Wait for navigation + DOM ready in SecureContext
            for _ in 0..50 {
                let ready_eval = client
                    .call(
                        "Runtime.evaluate",
                        serde_json::json!({
                            "expression": "window.location.href.startsWith('http://127.0.0.1') && document.readyState === 'complete'",
                            "returnByValue": true
                        }),
                    )
                    .await?;
                if ready_eval["result"]["value"].as_bool().unwrap_or(false) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }

            // Headless Chromium on macOS reports zero outerWidth. This probe is
            // headed; make that real window key before the fingerprint reads.
            #[cfg(target_os = "macos")]
            {
                let _ = wait_for_macos_window_geometry(&browser_ws, &mut client, pid).await?;
            }
            #[cfg(not(target_os = "macos"))]
            drop(browser_ws);

            let expr = r#"(async () => {
                const canvas = document.createElement('canvas');
                const ctx = canvas.getContext('2d');
                ctx.font = '16px sans-serif';
                const mt = ctx.measureText('Hello World 123');

                const glCanvas = document.createElement('canvas');
                const gl = glCanvas.getContext('webgl2') || glCanvas.getContext('webgl');
                let glRenderer = null;
                let glVendor = null;
                if (gl) {
                    const ext = gl.getExtension('WEBGL_debug_renderer_info');
                    if (ext) {
                        glRenderer = gl.getParameter(ext.UNMASKED_RENDERER_WEBGL);
                        glVendor = gl.getParameter(ext.UNMASKED_VENDOR_WEBGL);
                    }
                }

                const hasGpu = 'gpu' in navigator;
                let gpuAdapter = 'no-api';
                if (hasGpu && navigator.gpu && typeof navigator.gpu.requestAdapter === 'function') {
                    try {
                        const ad = await navigator.gpu.requestAdapter();
                        gpuAdapter = ad ? 'adapter-present' : null;
                    } catch (e) {
                        gpuAdapter = 'err:' + String(e);
                    }
                }

                const uadHigh = navigator.userAgentData
                    ? await navigator.userAgentData.getHighEntropyValues(['platform', 'platformVersion'])
                    : null;

                const workerSrc = `self.onmessage = async () => {
                    let wGpuAdapter = 'no-api';
                    if ('gpu' in navigator && navigator.gpu && typeof navigator.gpu.requestAdapter === 'function') {
                        try {
                            const ad = await navigator.gpu.requestAdapter();
                            wGpuAdapter = ad ? 'adapter-present' : null;
                        } catch (e) {
                            wGpuAdapter = 'err:' + String(e);
                        }
                    }
                    let wGlRenderer = null;
                    if (typeof OffscreenCanvas !== 'undefined') {
                        const oc = new OffscreenCanvas(64, 64);
                        const wgl = oc.getContext('webgl2') || oc.getContext('webgl');
                        if (wgl) {
                            const ext = wgl.getExtension('WEBGL_debug_renderer_info');
                            if (ext) wGlRenderer = wgl.getParameter(ext.UNMASKED_RENDERER_WEBGL);
                        }
                    }
                    self.postMessage({
                        ua: navigator.userAgent,
                        hc: navigator.hardwareConcurrency,
                        dm: navigator.deviceMemory,
                        gpuAdapter: wGpuAdapter,
                        glRenderer: wGlRenderer
                    });
                };`;
                const blobUrl = URL.createObjectURL(new Blob([workerSrc], { type: 'application/javascript' }));
                const workerData = await new Promise((resolve) => {
                    const w = new Worker(blobUrl);
                    w.onmessage = (ev) => { w.terminate(); URL.revokeObjectURL(blobUrl); resolve(ev.data); };
                    w.onerror = (err) => { w.terminate(); URL.revokeObjectURL(blobUrl); resolve({ error: String(err.message || err) }); };
                    w.postMessage('go');
                });

                return {
                    isSecureContext: window.isSecureContext,
                    measureTextWidth: mt.width,
                    hasGpu,
                    gpuAdapter,
                    dpr: window.devicePixelRatio,
                    outerWidth: window.outerWidth,
                    screenWidth: screen.width,
                    screenHeight: screen.height,
                    availHeight: screen.availHeight,
                    ua: navigator.userAgent,
                    hc: navigator.hardwareConcurrency,
                    dm: navigator.deviceMemory,
                    glRenderer,
                    glVendor,
                    platformVersion: uadHigh ? uadHigh.platformVersion : null,
                    worker: workerData
                };
            })()"#;

            let eval_res = client
                .call(
                    "Runtime.evaluate",
                    serde_json::json!({
                        "expression": expr,
                        "awaitPromise": true,
                        "returnByValue": true
                    }),
                )
                .await?;
            let value = eval_res["result"]["value"].clone();
            // Assert the frame size from a fresh settle after the probe. Do not
            // reuse an earlier sample when a later outerWidth read is 0.
            #[cfg(target_os = "macos")]
            let value = {
                let mut value = value;
                let settled_outer =
                    wait_for_macos_window_geometry(&browser_ws, &mut client, pid).await?;
                value["outerWidth"] = serde_json::json!(settled_outer.0);
                value
            };
            Ok(value)
        }
        .await;

        kill_pid_tree(pid);
        let _ = child.wait();
        let _ = fs::remove_dir_all(&user_data_dir);

        probe_res.expect("CDP static fingerprint probe failed")
    }

    #[tokio::test]
    async fn e2e_static_fingerprint_anti_detect_148() {
        let Ok(resolved_exe) = crate::kernel::resolve_kernel_executable("148.0.7778.215") else {
            return;
        };
        let chrome_exe = crate::kernel::prepare_kernel_for_launch(&resolved_exe)
            .expect("prepare_kernel_for_launch must stage and hotfix readonly kernel 148");

        // Start minimal local HTTP server so Window/Worker run in SecureContext
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test html server");
        let port = listener.local_addr().unwrap().port();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        tokio::spawn(async move {
                            let mut req_buf = [0u8; 4096];
                            let mut read_len = 0usize;
                            while read_len < req_buf.len() {
                                match tokio::time::timeout(
                                    Duration::from_millis(1000),
                                    stream.read(&mut req_buf[read_len..]),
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
                            let body = "<!doctype html><html><body>xiya-e2e</body></html>";
                            let resp = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(resp.as_bytes()).await;
                            let _ = stream.flush().await;
                            let _ = stream.shutdown().await;
                            let _ = tokio::time::timeout(
                                Duration::from_millis(250),
                                stream.read(&mut req_buf),
                            )
                            .await;
                        });
                    }
                }
            }
        });
        let test_url = format!("http://127.0.0.1:{port}/");

        let mut p1 = sample_profile();
        p1.seed = 100001;
        p1.brand = "Chrome".to_string();
        p1.device_scale_factor = 1.0;
        p1.webgpu_policy = "disabled".to_string();
        p1.disable_font_spoof = false;

        let mut p2 = sample_profile();
        p2.id = "prof-2".to_string();
        p2.seed = 400004;
        p2.brand = "Edge".to_string();
        p2.device_scale_factor = 1.0;
        p2.webgpu_policy = "disabled".to_string();
        p2.disable_font_spoof = false;

        let r1 = probe_profile_static_fingerprint(&chrome_exe, &p1, &test_url).await;
        let r2 = probe_profile_static_fingerprint(&chrome_exe, &p2, &test_url).await;
        let _ = stop_tx.send(());

        for (label, r) in [("seed-100001", &r1), ("seed-400004", &r2)] {
            assert_eq!(r["isSecureContext"], true, "{label}: expected SecureContext");
            let width = r["measureTextWidth"].as_f64().expect("measureTextWidth f64");
            assert!(
                (90.0..=140.0).contains(&width),
                "{label}: measureText width {width} out of expected 90..=140 px range"
            );
            assert_eq!(r["hasGpu"], true, "{label}: 'gpu' in navigator should stay true");
            assert!(r["gpuAdapter"].is_null(), "{label}: Window navigator.gpu.requestAdapter() should be null, got {}", r["gpuAdapter"]);
            assert!(r["worker"]["gpuAdapter"].is_null(), "{label}: Worker navigator.gpu.requestAdapter() should be null, got {}", r["worker"]["gpuAdapter"]);
            assert_eq!(r["dpr"].as_f64().unwrap_or(0.0), 1.0, "{label}: expected devicePixelRatio 1.0");
            assert!(r["outerWidth"].as_i64().unwrap_or(0) > 0, "{label}: expected window.outerWidth > 0");
            assert!(
                r["availHeight"].as_i64().unwrap_or(0) <= r["screenHeight"].as_i64().unwrap_or(0),
                "{label}: availHeight should not exceed screen.height"
            );
            let pv = r["platformVersion"].as_str().unwrap_or("");
            assert!(
                matches!(pv, "10.0.0" | "15.0.0" | "19.0.0"),
                "{label}: unexpected platformVersion {pv}"
            );
            assert_eq!(r["worker"]["ua"], r["ua"], "{label}: Worker UA mismatch");
            assert_eq!(r["worker"]["hc"], r["hc"], "{label}: Worker hardwareConcurrency mismatch");
            assert_eq!(r["worker"]["dm"], r["dm"], "{label}: Worker deviceMemory mismatch");
            assert_eq!(
                r["worker"]["glRenderer"], r["glRenderer"],
                "{label}: Worker UNMASKED_RENDERER_WEBGL mismatch"
            );
        }

        let w1 = r1["measureTextWidth"].as_f64().unwrap();
        let w2 = r2["measureTextWidth"].as_f64().unwrap();
        assert!(
            (w1 - w2).abs() > 1e-7,
            "different seeds should produce distinct measureText widths: w1={w1}, w2={w2}"
        );
    }

    #[test]
    fn kernel_startup_failure_includes_exit_code_and_actionable_hint() {
        let exe = Path::new(r"C:\very\long\path\chrome.exe");
        let breakpoint = diagnose_kernel_startup_exit(exe, Some(-2147483645));
        assert_eq!(breakpoint.exit_code, Some(-2147483645));
        assert!(breakpoint.hint.contains("STATUS_BREAKPOINT"));
        let message = breakpoint.message(exe);
        assert!(message.contains("0x80000003"));
        assert!(message.contains("内核路径长度"));

        let zero = diagnose_kernel_startup_exit(exe, Some(0));
        assert!(zero.hint.contains("立即退出"));
        let denied = diagnose_kernel_startup_exit(exe, Some(5));
        assert!(denied.hint.contains("权限"));
    }

    #[tokio::test]
    async fn kernel_startup_handshake_reports_immediate_child_exit() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "exit", "7"]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "exit 7"]);
            command
        };
        command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = command.spawn().expect("spawn early-exit helper");
        let error = wait_for_kernel_startup(
            &mut child,
            Path::new("chrome.exe"),
            None,
            Duration::from_millis(800),
        )
        .await
        .expect_err("immediate child exit must fail the handshake");
        assert!(error.contains("退出码 7"), "unexpected error: {error}");
        assert!(error.contains("内核路径长度"), "unexpected error: {error}");
    }

    #[tokio::test]
    async fn kernel_startup_handshake_accepts_surviving_child() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping", "-n", "2", "127.0.0.1"]);
            command
        } else {
            let mut command = Command::new("sh");
            command.args(["-c", "sleep 1"]);
            command
        };
        command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = command.spawn().expect("spawn surviving helper");
        let outcome = wait_for_kernel_startup(
            &mut child,
            Path::new("chrome.exe"),
            None,
            Duration::from_millis(120),
        )
        .await
        .expect("surviving child should pass the handshake");
        assert_eq!(outcome, (None, None));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[tokio::test]
    async fn launch_reservation_blocks_concurrent_launch_until_released() {
        let manager = SessionManager::default();
        let reservation = manager
            .reserve_launch("prof-same", "同名环境")
            .expect("first launch reservation");
        let second = manager
            .reserve_launch("prof-same", "同名环境")
            .err()
            .expect("concurrent launch must be rejected");
        assert!(second.contains("正在启动中"), "unexpected error: {second}");
        drop(reservation);
        let next = manager
            .reserve_launch("prof-same", "同名环境")
            .expect("reservation released on drop");
        drop(next);
    }
}
