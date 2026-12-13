use serde::{Deserialize, Serialize};

use crate::models::Profile;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConsistencyReport {
    pub ok: bool,
    pub warnings: Vec<String>,
    pub auto_fixed: Vec<String>,
    pub errors: Vec<String>,
}

pub fn extract_major_version(version: &str) -> Option<&str> {
    let trimmed = version.trim();
    let major = trimmed.split('.').next()?.trim();
    if !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()) {
        Some(major)
    } else {
        None
    }
}

fn rewrite_ua_product_major(ua: &str, token: &str, target_major: &str) -> Option<String> {
    let mut out = String::with_capacity(ua.len() + 16);
    let mut rest = ua;
    let mut changed = false;

    while let Some(idx) = rest.find(token) {
        let before = &rest[..idx];
        out.push_str(before);
        out.push_str(token);
        let after = &rest[idx + token.len()..];
        let ver_end = after
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(after.len());
        let ver = &after[..ver_end];
        if let Some(old_major) = extract_major_version(ver) {
            if ver.contains('.') && old_major != target_major {
                out.push_str(target_major);
                out.push_str(".0.0.0");
                changed = true;
            } else {
                out.push_str(ver);
            }
        } else {
            out.push_str(ver);
        }
        rest = &after[ver_end..];
    }
    out.push_str(rest);
    if changed {
        Some(out)
    } else {
        None
    }
}

fn check_ua_contradictions(os: &str, ua: &str, errors: &mut Vec<String>) {
    let trimmed = ua.trim();
    if trimmed.is_empty() {
        return;
    }
    let lower = trimmed.to_ascii_lowercase();
    match os {
        "windows" => {
            if lower.contains("macintosh")
                || lower.contains("mac os x")
                || (lower.contains("linux") && !lower.contains("android"))
            {
                errors.push(
                    "跨平台指纹冲突：os=windows 时 User-Agent 不能包含 Macintosh / Mac OS X / Linux"
                        .to_string(),
                );
            }
        }
        "macos" => {
            if lower.contains("windows nt")
                || lower.contains("win64")
                || lower.contains("wow64")
                || lower.contains("x11; linux")
            {
                errors.push(
                    "跨平台指纹冲突：os=macos 时 User-Agent 不能包含 Windows / Linux 标识"
                        .to_string(),
                );
            }
        }
        "linux"
            if lower.contains("windows nt")
                || lower.contains("macintosh")
                || lower.contains("mac os x") =>
        {
            errors.push(
                "跨平台指纹冲突：os=linux 时 User-Agent 不能包含 Windows / macOS 标识"
                    .to_string(),
            );
        }
        _ => {}
    }
}

fn check_custom_args_contradictions(os: &str, custom_args: &str, errors: &mut Vec<String>) {
    let trimmed = custom_args.trim();
    if trimmed.is_empty() {
        return;
    }
    let lower = trimmed.to_ascii_lowercase();
    match os {
        "windows" => {
            if lower.contains("apple m1")
                || lower.contains("apple m2")
                || lower.contains("apple m3")
                || lower.contains("apple m4")
                || lower.contains("macintosh")
                || lower.contains("mac os x")
            {
                errors.push(
                    "跨平台参数冲突：Windows 环境的 customArgs 不能包含 Apple Silicon / macOS 参数"
                        .to_string(),
                );
            }
        }
        "macos" => {
            if lower.contains("windows nt") || lower.contains("direct3d") {
                errors.push(
                    "跨平台参数冲突：macOS 环境的 customArgs 不能包含 Windows / Direct3D 参数"
                        .to_string(),
                );
            }
        }
        "linux"
            if lower.contains("windows nt")
                || lower.contains("direct3d")
                || lower.contains("apple m1")
                || lower.contains("apple m2")
                || lower.contains("apple m3")
                || lower.contains("apple m4")
                || lower.contains("macintosh")
                || lower.contains("mac os x") =>
        {
            errors.push(
                "跨平台参数冲突：Linux 环境的 customArgs 不能包含 Windows / Apple Silicon / macOS 参数"
                    .to_string(),
            );
        }
        _ => {}
    }

    // Also inspect any `--user-agent=` / `/user-agent=` overrides passed in custom_args.
    for marker in ["--user-agent=", "-user-agent=", "/user-agent="] {
        let mut offset = 0usize;
        while let Some(rel) = lower[offset..].find(marker) {
            let pos = offset + rel;
            let slice = &trimmed[pos + marker.len()..];
            let ua_val = if let Some(stripped) = slice.strip_prefix('"') {
                stripped.split('"').next().unwrap_or_default()
            } else if let Some(stripped) = slice.strip_prefix('\'') {
                stripped.split('\'').next().unwrap_or_default()
            } else {
                slice.split_whitespace().next().unwrap_or_default()
            };
            check_ua_contradictions(os, ua_val, errors);
            offset = pos + marker.len();
        }
    }
}

pub fn validate_and_align_profile_with_host(
    profile: &mut Profile,
    kernel_version: &str,
    is_windows_host: bool,
) -> Result<ConsistencyReport, String> {
    let kernel_version = kernel_version.trim();
    let kernel_major = extract_major_version(kernel_version)
        .ok_or_else(|| format!("无效的内核版本号: {kernel_version}"))?;

    let mut report = ConsistencyReport {
        ok: true,
        warnings: Vec::new(),
        auto_fixed: Vec::new(),
        errors: Vec::new(),
    };

    let os = profile.os.trim().to_ascii_lowercase();
    if !matches!(os.as_str(), "windows" | "macos" | "linux") {
        report
            .errors
            .push(format!("不支持的目标操作系统 os={}", profile.os));
    }

    // 1. Align mismatched brand_version major to kernel_version.
    let current_bv = profile.brand_version.trim().to_string();
    if !current_bv.is_empty() {
        let mismatched = extract_major_version(&current_bv)
            .map(|major| major != kernel_major)
            .unwrap_or(true);
        if mismatched {
            profile.brand_version = kernel_version.to_string();
            report.auto_fixed.push(format!(
                "已将 brandVersion ({current_bv}) 自动对齐至内核版本 {kernel_version}"
            ));
        }
    }

    // 2. Rewrite stale Chrome/<old_major>. inside non-empty user_agent to Chrome/<kernel_major>.0.0.0.
    if !profile.user_agent.trim().is_empty() {
        if let Some(rewritten) = rewrite_ua_product_major(&profile.user_agent, "Chrome/", kernel_major)
        {
            profile.user_agent = rewritten;
            report.auto_fixed.push(format!(
                "已将 User-Agent 中的 Chrome 主版本号自动对齐为 Chrome/{kernel_major}.0.0.0"
            ));
        }
        if let Some(rewritten) = rewrite_ua_product_major(&profile.user_agent, "Edg/", kernel_major) {
            profile.user_agent = rewritten;
            report.auto_fixed.push(format!(
                "已将 User-Agent 中的 Edg 主版本号自动对齐为 Edg/{kernel_major}.0.0.0"
            ));
        }
    }

    // 3. Reject cross-platform contradictions in User-Agent and customArgs.
    check_ua_contradictions(&os, &profile.user_agent, &mut report.errors);
    check_custom_args_contradictions(&os, &profile.custom_args, &mut report.errors);

    // 4. On Windows host, prevent leaking Direct3D renderer when emulating macOS or Linux.
    if is_windows_host && matches!(os.as_str(), "macos" | "linux") && profile.disable_webgl_spoof {
        profile.disable_webgl_spoof = false;
        report.auto_fixed.push(format!(
            "已强制开启 {os} 环境的 WebGL 伪装 (disableWebglSpoof=false)"
        ));
        report
            .warnings
            .push("自动重新启用 WebGL 伪装以防止在 Windows 宿主暴露 Direct3D 渲染器".to_string());
    }

    // 5. Non-Windows OS profiles should not carry Windows Edge brand without Edg/ UA.
    if matches!(os.as_str(), "macos" | "linux")
        && profile.brand.trim().eq_ignore_ascii_case("Edge")
        && !profile.user_agent.to_ascii_lowercase().contains("edg/")
    {
        profile.brand = "Chrome".to_string();
        report
            .auto_fixed
            .push(format!("已将非 Windows 环境 ({os}) 的浏览器品牌对齐为 Chrome"));
    }

    // 6. Normalize Windows Sec-CH-UA-Platform-Version (e.g. "11" -> "15.0.0"/"19.0.0", "10" -> "10.0.0").
    if os == "windows" {
        let ver = profile.os_version.trim().to_string();
        let lower_ver = ver.to_ascii_lowercase();
        if matches!(lower_ver.as_str(), "11" | "win11" | "windows 11") {
            let aligned_ver = if profile.seed.is_multiple_of(2) {
                "15.0.0"
            } else {
                "19.0.0"
            };
            profile.os_version = aligned_ver.to_string();
            report.auto_fixed.push(format!(
                "已将 Windows osVersion ({ver}) 规范化为标准 Client Hints 版本 {aligned_ver}"
            ));
        } else if matches!(lower_ver.as_str(), "10" | "win10" | "windows 10") {
            profile.os_version = "10.0.0".to_string();
            report.auto_fixed.push(format!(
                "已将 Windows osVersion ({ver}) 规范化为标准 Client Hints 版本 10.0.0"
            ));
        } else if (lower_ver.starts_with("14.") || lower_ver.starts_with("26."))
            && lower_ver.matches('.').count() >= 2
        {
            profile.os_version.clear();
            report.auto_fixed.push(format!(
                "已清理与 Windows 不匹配的 macOS osVersion ({ver})"
            ));
        }
    }

    // 7. Brand & custom UA parity: only Chrome / Edge emit full Client Hints brands in Kernel 148.
    let trimmed_brand = profile.brand.trim();
    if trimmed_brand.is_empty()
        || (!trimmed_brand.eq_ignore_ascii_case("Chrome")
            && !trimmed_brand.eq_ignore_ascii_case("Edge"))
    {
        let prev = trimmed_brand.to_string();
        profile.brand = "Chrome".to_string();
        report.auto_fixed.push(format!(
            "已将浏览器品牌 ({prev}) 对齐为支持完整 Client Hints 的 Chrome"
        ));
    } else if trimmed_brand.eq_ignore_ascii_case("Chrome") && profile.brand != "Chrome" {
        profile.brand = "Chrome".to_string();
    } else if trimmed_brand.eq_ignore_ascii_case("Edge") && profile.brand != "Edge" {
        profile.brand = "Edge".to_string();
    }
    if !profile.user_agent.trim().is_empty() {
        let lower_ua = profile.user_agent.to_ascii_lowercase();
        let brand_mismatch = (profile.brand == "Chrome"
            && (lower_ua.contains("edg/")
                || lower_ua.contains("opr/")
                || lower_ua.contains("vivaldi/")))
            || (profile.brand == "Edge" && !lower_ua.contains("edg/"));
        if brand_mismatch {
            profile.user_agent.clear();
            report.auto_fixed.push(format!(
                "已清除与品牌 {} 冲突的自定义 UA，改由内核原生对齐 UA 与 Sec-CH-UA",
                profile.brand
            ));
        }
    }

    // 8. WebGL <-> WebGPU cross-vendor consistency guard.
    let normalized_gpu = match profile.webgpu_policy.trim().to_ascii_lowercase().as_str() {
        "passthrough" => "passthrough",
        _ => "disabled",
    };
    if profile.webgpu_policy != normalized_gpu {
        profile.webgpu_policy = normalized_gpu.to_string();
    }
    if !profile.disable_webgl_spoof && profile.webgpu_policy == "passthrough" {
        profile.webgpu_policy = "disabled".to_string();
        report.auto_fixed.push(
            "WebGL 伪装启用时已自动禁用 WebGPU 物理显卡直通，避免 WebGL 与 WebGPU 显卡厂商矛盾"
                .to_string(),
        );
    }

    // 9. Validate deviceScaleFactor (snap to supported scale steps or reset invalid values).
    let valid_scales = [0.0_f64, 1.0, 1.25, 1.5, 2.0];
    let dsf = profile.device_scale_factor;
    if !dsf.is_finite() || !valid_scales.iter().any(|s| (dsf - s).abs() < 0.001) {
        let fallback = if os == "macos" { 2.0 } else { 1.0 };
        profile.device_scale_factor = fallback;
        report.auto_fixed.push(format!(
            "已将无效的设备像素比 ({dsf}) 规范化为 {fallback}"
        ));
    }

    // 10. Non-blocking warning for Windows hosts emulating non-Windows OS.
    if is_windows_host && !os.is_empty() && os != "windows" {
        report.warnings.push(
            "当前在 Windows 宿主模拟非 Windows 系统：底层字体排版度量与 TLS/TCP 栈仍带宿主特征，高价值外贸老号建议优先选用 Windows 系统平台"
                .to_string(),
        );
    }

    report.ok = report.errors.is_empty();
    Ok(report)
}

pub fn validate_and_align_profile(
    profile: &mut Profile,
    kernel_version: &str,
) -> Result<ConsistencyReport, String> {
    validate_and_align_profile_with_host(profile, kernel_version, cfg!(windows))
}

pub fn check_profile_snapshot(profile: &Profile, kernel_version: &str) -> ConsistencyReport {
    let mut copy = profile.clone();
    match validate_and_align_profile(&mut copy, kernel_version) {
        Ok(report) => report,
        Err(err) => ConsistencyReport {
            ok: false,
            warnings: Vec::new(),
            auto_fixed: Vec::new(),
            errors: vec![err],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ProfileActionLedger, ProfileGuardrails};

    fn base_profile(os: &str) -> Profile {
        Profile {
            id: "prof-test".into(),
            uuid: "uuid-test".into(),
            name: "Consistency Test".into(),
            group: String::new(),
            platform: String::new(),
            window_color: "#4F46E5".into(),
            tags: vec![],
            note: String::new(),
            account_username: String::new(),
            account_password: String::new(),
            cookies: String::new(),
            seed: 123456,
            os: os.into(),
            os_version: String::new(),
            brand: "Chrome".into(),
            brand_version: "130.0.6723.91".into(),
            user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36".into(),
            cpu_cores: 8,
            device_memory: 16,
            lang: "en-US".into(),
            accept_lang: "en-US,en".into(),
            timezone: "America/New_York".into(),
            auto_timezone_by_ip: true,
            auto_lang_by_ip: true,
            geolocation_mode: "prompt".into(),
            screen_width: 1920,
            screen_height: 1080,
            hardware_acceleration: true,
            proxy_id: None,
            extension_ids: vec![],
            start_url: String::new(),
            default_mode: "agent".into(),
            clear_on_close: false,
            disable_canvas_spoof: false,
            disable_webgl_spoof: false,
            disable_audio_spoof: false,
            disable_client_rects_spoof: false,
            disable_font_spoof: true,
            webgpu_policy: "disabled".into(),
            device_scale_factor: 1.0,
            webrtc_policy: "disable_non_proxied_udp".into(),
            do_not_track: "default".into(),
            port_scan_protection: true,
            disk_encrypted: false,
            totp_secret: None,
            custom_args: String::new(),
            spoof_focus_visibility: true,
            guardrails: ProfileGuardrails::default(),
            action_ledger: ProfileActionLedger::default(),
            created_at: "2026-12-12T00:00:00Z".into(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![],
        }
    }

    #[test]
    fn aligns_stale_brand_version_and_chrome_ua_to_kernel_148() {
        let mut profile = base_profile("windows");
        let report = validate_and_align_profile(&mut profile, "148.0.7778.215").unwrap();
        assert!(report.ok);
        assert!(report.errors.is_empty());
        assert_eq!(profile.brand_version, "148.0.7778.215");
        assert!(profile.user_agent.contains("Chrome/148.0.0.0"));
        assert_eq!(report.auto_fixed.len(), 2);
    }

    #[test]
    fn normalizes_win11_os_version_guards_webgpu_and_cleans_mismatched_ua() {
        let mut profile = base_profile("windows");
        profile.brand_version = "148.0.7778.215".into();
        profile.user_agent.clear();
        profile.os_version = "11".into();
        profile.disable_webgl_spoof = false;
        profile.webgpu_policy = "passthrough".into();
        profile.device_scale_factor = 1.75;

        let report = validate_and_align_profile(&mut profile, "148.0.7778.215").unwrap();
        assert!(report.ok);
        assert!(profile.os_version == "15.0.0" || profile.os_version == "19.0.0");
        assert_eq!(profile.webgpu_policy, "disabled");
        assert_eq!(profile.device_scale_factor, 1.0);
        assert_eq!(report.auto_fixed.len(), 3);

        let mut opera = base_profile("windows");
        opera.brand = "Opera".into();
        opera.brand_version = "148.0.7778.215".into();
        opera.user_agent = "Mozilla/5.0 Chrome/148.0.0.0 Edg/148.0.0.0".into();
        let report2 = validate_and_align_profile(&mut opera, "148.0.7778.215").unwrap();
        assert!(report2.ok);
        assert_eq!(opera.brand, "Chrome");
        assert!(opera.user_agent.is_empty());
    }

    #[test]
    fn rejects_cross_platform_ua_and_custom_args_contradictions() {
        let mut win_mac_ua = base_profile("windows");
        win_mac_ua.user_agent =
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/148.0.0.0".into();
        let report = validate_and_align_profile(&mut win_mac_ua, "148.0.7778.215").unwrap();
        assert!(!report.ok);
        assert!(!report.errors.is_empty());

        let mut win_apple_args = base_profile("windows");
        win_apple_args.custom_args = "--use-gl=angle --renderer=\"Apple M2 Pro\"".into();
        let report = validate_and_align_profile(&mut win_apple_args, "148.0.7778.215").unwrap();
        assert!(!report.ok);

        let mut mac_win_ua = base_profile("macos");
        mac_win_ua.user_agent =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/148.0.0.0".into();
        let report = validate_and_align_profile(&mut mac_win_ua, "148.0.7778.215").unwrap();
        assert!(!report.ok);
    }

    #[test]
    fn windows_host_forces_webgl_spoof_enabled_for_macos_profile() {
        let mut profile = base_profile("macos");
        profile.user_agent =
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/148.0.0.0 Safari/537.36"
                .into();
        profile.disable_webgl_spoof = true;

        let report =
            validate_and_align_profile_with_host(&mut profile, "148.0.7778.215", true).unwrap();
        assert!(report.ok);
        assert!(!profile.disable_webgl_spoof);
        assert!(report
            .warnings
            .iter()
            .any(|w| w.contains("Direct3D")));
    }
}
