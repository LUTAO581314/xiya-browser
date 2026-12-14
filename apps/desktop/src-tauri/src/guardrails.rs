use chrono::{DateTime, Duration, FixedOffset, Timelike, Utc};
use serde_json::{json, Value};
use tauri::Emitter;

use crate::models::ProfileGuardrails;
use crate::{local_timestamp, remote_console, team_sync, webhook, AppContext};

/// 内置 60+ 国家常见 IANA 时区标准 UTC 偏移（分钟），未知时区回退 UTC (0)。
pub fn timezone_utc_offset_minutes(tz: &str) -> i32 {
    match tz.trim() {
        "Pacific/Honolulu" => -10 * 60,
        "America/Anchorage" => -9 * 60,
        "America/Los_Angeles" | "America/Vancouver" | "America/Tijuana" => -8 * 60,
        "America/Denver" | "America/Phoenix" => -7 * 60,
        "America/Chicago" | "America/Mexico_City" => -6 * 60,
        "America/New_York" | "America/Toronto" | "America/Bogota" | "America/Lima" => -5 * 60,
        "America/Santiago" | "America/Caracas" => -4 * 60,
        "America/Sao_Paulo" | "America/Argentina/Buenos_Aires" => -3 * 60,
        "UTC" | "Etc/UTC" | "GMT" | "Europe/London" | "Europe/Dublin" | "Europe/Lisbon" => 0,
        "Europe/Paris" | "Europe/Berlin" | "Europe/Amsterdam" | "Europe/Madrid"
        | "Europe/Rome" | "Europe/Warsaw" | "Europe/Zurich" | "Europe/Brussels"
        | "Europe/Vienna" | "Europe/Stockholm" | "Europe/Oslo" | "Europe/Copenhagen"
        | "Europe/Prague" | "Europe/Budapest" | "Africa/Lagos" => 60,
        "Europe/Athens" | "Europe/Bucharest" | "Europe/Helsinki" | "Europe/Kiev"
        | "Europe/Kyiv" | "Africa/Cairo" | "Africa/Johannesburg" | "Asia/Jerusalem" => 2 * 60,
        "Europe/Moscow" | "Europe/Istanbul" | "Asia/Riyadh" | "Asia/Qatar" | "Asia/Kuwait"
        | "Africa/Nairobi" => 3 * 60,
        "Asia/Dubai" | "Asia/Muscat" => 4 * 60,
        "Asia/Karachi" | "Asia/Tashkent" => 5 * 60,
        "Asia/Kolkata" | "Asia/Calcutta" | "Asia/Colombo" => 5 * 60 + 30,
        "Asia/Kathmandu" => 5 * 60 + 45,
        "Asia/Dhaka" | "Asia/Almaty" => 6 * 60,
        "Asia/Yangon" | "Asia/Rangoon" => 6 * 60 + 30,
        "Asia/Ho_Chi_Minh" | "Asia/Saigon" | "Asia/Bangkok" | "Asia/Jakarta"
        | "Asia/Phnom_Penh" | "Asia/Vientiane" => 7 * 60,
        "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Macau" | "Asia/Taipei"
        | "Asia/Singapore" | "Asia/Kuala_Lumpur" | "Asia/Manila" | "Australia/Perth" => 8 * 60,
        "Asia/Tokyo" | "Asia/Seoul" => 9 * 60,
        "Australia/Sydney" | "Australia/Melbourne" | "Australia/Brisbane" => 10 * 60,
        "Pacific/Auckland" => 12 * 60,
        _ => 0,
    }
}

pub fn local_hour_for_timezone(now: DateTime<Utc>, tz: &str) -> u8 {
    let offset_secs = timezone_utc_offset_minutes(tz) * 60;
    let offset = FixedOffset::east_opt(offset_secs).unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    now.with_timezone(&offset).hour() as u8
}

pub fn is_within_active_hours(local_hour: u8, start: u8, end: u8) -> bool {
    let s = start.min(23);
    let e = end.min(24);
    if s == e {
        return true;
    }
    if s < e {
        local_hour >= s && local_hour < e
    } else {
        local_hour >= s || local_hour < e
    }
}

pub async fn check_and_record(
    ctx: &AppContext,
    profile_id: &str,
    action_kind: &str,
    cost: u32,
) -> Result<(), String> {
    check_and_record_at(ctx, profile_id, action_kind, cost, Utc::now()).await
}

pub async fn check_and_record_at(
    ctx: &AppContext,
    profile_id: &str,
    action_kind: &str,
    cost: u32,
    now: DateTime<Utc>,
) -> Result<(), String> {
    {
        let sessions = ctx.sessions.sessions.lock().await;
        if let Some(session) = sessions.get(profile_id) {
            if session.needs_human {
                return Err(
                    "NEEDS_HUMAN_TAKEOVER: 当前环境正等待人工接管处理，已暂停自动化操作"
                        .to_string(),
                );
            }
        }
    }

    let breach_error: Option<String> = ctx.change(|state| {
        let profile = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;

        let cur_hour = now.format("%Y-%m-%dT%H").to_string();
        let cur_day = now.format("%Y-%m-%d").to_string();

        if profile.action_ledger.hour_bucket != cur_hour {
            profile.action_ledger.hour_bucket = cur_hour;
            profile.action_ledger.hourly_actions = 0;
            profile.action_ledger.hourly_by_kind.clear();
        }
        if profile.action_ledger.day_bucket != cur_day {
            profile.action_ledger.day_bucket = cur_day;
            profile.action_ledger.daily_actions = 0;
            profile.action_ledger.daily_launches = 0;
        }

        if profile.guardrails.enabled {
            if let Some(ref until_raw) = profile.guardrails.cooldown_until.clone() {
                if let Ok(until_dt) = DateTime::parse_from_rfc3339(until_raw) {
                    if until_dt.with_timezone(&Utc) > now {
                        return Ok(Some(format!(
                            "RATE_LIMIT_COOLDOWN: 环境「{}」处于风控冷却期，直到 {until_raw}",
                            profile.name
                        )));
                    }
                }
                profile.guardrails.cooldown_until = None;
            }

            if profile.guardrails.quiet_hours_enabled {
                let local_hour = local_hour_for_timezone(now, &profile.timezone);
                if !is_within_active_hours(
                    local_hour,
                    profile.guardrails.active_hour_start,
                    profile.guardrails.active_hour_end,
                ) {
                    return Ok(Some(format!(
                        "RATE_LIMIT_COOLDOWN: 当前环境本地时间（{} {:02}:00）处于静默时段，允许时段为 {:02}:00-{:02}:00",
                        profile.timezone,
                        local_hour,
                        profile.guardrails.active_hour_start,
                        profile.guardrails.active_hour_end
                    )));
                }
            }

            let cooldown_mins = profile.guardrails.cooldown_minutes_on_limit.max(1) as i64;
            let set_cooldown = |g: &mut ProfileGuardrails| -> String {
                let until = (now + Duration::minutes(cooldown_mins)).to_rfc3339();
                g.cooldown_until = Some(until.clone());
                until
            };

            if action_kind == "launch"
                && profile.action_ledger.daily_launches.saturating_add(1)
                    > profile.guardrails.max_launches_per_day
            {
                let until = set_cooldown(&mut profile.guardrails);
                return Ok(Some(format!(
                    "RATE_LIMIT_COOLDOWN: 今日启动次数已达上限 ({})，已进入冷却直到 {until}",
                    profile.guardrails.max_launches_per_day
                )));
            }

            if profile.action_ledger.hourly_actions.saturating_add(cost)
                > profile.guardrails.max_actions_per_hour
            {
                let until = set_cooldown(&mut profile.guardrails);
                return Ok(Some(format!(
                    "RATE_LIMIT_COOLDOWN: 本小时操作预算已达上限 ({})，已进入冷却直到 {until}",
                    profile.guardrails.max_actions_per_hour
                )));
            }

            if profile.action_ledger.daily_actions.saturating_add(cost)
                > profile.guardrails.max_actions_per_day
            {
                let until = set_cooldown(&mut profile.guardrails);
                return Ok(Some(format!(
                    "RATE_LIMIT_COOLDOWN: 今日操作预算已达上限 ({})，已进入冷却直到 {until}",
                    profile.guardrails.max_actions_per_day
                )));
            }
        }

        profile.action_ledger.hourly_actions =
            profile.action_ledger.hourly_actions.saturating_add(cost);
        *profile
            .action_ledger
            .hourly_by_kind
            .entry(action_kind.to_string())
            .or_insert(0) += cost;
        profile.action_ledger.daily_actions =
            profile.action_ledger.daily_actions.saturating_add(cost);
        if action_kind == "launch" {
            profile.action_ledger.daily_launches =
                profile.action_ledger.daily_launches.saturating_add(1);
        }
        profile.action_ledger.last_action_at = Some(now.to_rfc3339());

        Ok(None)
    })?;

    if let Some(err) = breach_error {
        return Err(err);
    }
    Ok(())
}

pub async fn trigger_human_takeover(
    app_opt: Option<&tauri::AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
    reason: &str,
) -> Result<String, String> {
    let clean_reason = if reason.trim().is_empty() {
        "触发高风险安全校验，需要人工介入处理"
    } else {
        reason.trim()
    };

    {
        let mut sessions = ctx.sessions.sessions.lock().await;
        if let Some(session) = sessions.get_mut(profile_id) {
            session.needs_human = true;
        }
    }

    let (profile_name, alert_link, webhook_enabled) = ctx.change(|state| {
        let profile = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        profile.recent_events.insert(
            0,
            format!("{} 触发人工接管：{clean_reason}", local_timestamp()),
        );
        profile.recent_events.truncate(20);
        let name = profile.name.clone();
        let link = remote_console::alert_link(state, profile_id);
        let wh_enabled = state.webhook.enabled;
        Ok((name, link, wh_enabled))
    })?;

    if let Some(app) = app_opt {
        let _ = app.emit("local-api-state-changed", ());
        if webhook_enabled {
            let handle = app.clone();
            let title = "需要人工接管";
            let body = format!("环境「{profile_name}」触发风控：{clean_reason}，请尽快介入处理。");
            tauri::async_runtime::spawn(async move {
                let _ = webhook::send_alert(&handle, title, &body, &alert_link).await;
            });
        }
    }

    team_sync::report_audit_event(
        ctx,
        "remote_takeover_toggled",
        Some(profile_id),
        json!({
            "profileName": profile_name,
            "needsHuman": true,
            "reason": clean_reason,
        }),
    );

    Ok(format!("NEEDS_HUMAN_TAKEOVER: {clean_reason}"))
}

pub async fn clear_human_takeover(
    app_opt: Option<&tauri::AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
) -> Result<Value, String> {
    {
        let mut sessions = ctx.sessions.sessions.lock().await;
        if let Some(session) = sessions.get_mut(profile_id) {
            session.needs_human = false;
        }
    }

    let profile_name = ctx.change(|state| {
        let profile = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        profile
            .recent_events
            .insert(0, format!("{} 已解除人工接管", local_timestamp()));
        profile.recent_events.truncate(20);
        Ok(profile.name.clone())
    })?;

    if let Some(app) = app_opt {
        let _ = app.emit("local-api-state-changed", ());
    }

    team_sync::report_audit_event(
        ctx,
        "remote_takeover_toggled",
        Some(profile_id),
        json!({
            "profileName": profile_name,
            "needsHuman": false,
        }),
    );

    Ok(json!({ "profileId": profile_id, "needsHuman": false }))
}

pub fn get_profile_guardrails_in(ctx: &AppContext, profile_id: &str) -> Result<Value, String> {
    ctx.read(|state| {
        let profile = state
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        Ok(json!({
            "profileId": profile.id,
            "guardrails": profile.guardrails,
            "actionLedger": profile.action_ledger,
        }))
    })
}

pub fn save_profile_guardrails_in(
    ctx: &AppContext,
    profile_id: &str,
    mut guardrails: ProfileGuardrails,
) -> Result<ProfileGuardrails, String> {
    guardrails.active_hour_start = guardrails.active_hour_start.min(23);
    guardrails.active_hour_end = guardrails.active_hour_end.min(24);
    ctx.change(|state| {
        let profile = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        profile.guardrails = guardrails.clone();
        Ok(guardrails)
    })?;
    crate::team_sync::persist_metadata_dirty(ctx, profile_id);
    ctx.read(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| profile.guardrails.clone())
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })
}

pub fn reset_profile_cooldown_in(
    ctx: &AppContext,
    profile_id: &str,
) -> Result<ProfileGuardrails, String> {
    ctx.change(|state| {
        let profile = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        profile.guardrails.cooldown_until = None;
        profile.action_ledger.hourly_actions = 0;
        profile.action_ledger.hourly_by_kind.clear();
        profile.action_ledger.daily_actions = 0;
        profile.action_ledger.daily_launches = 0;
        Ok(profile.guardrails.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::SessionManager;
    use crate::models::{Profile, ProfileActionLedger};
    use std::sync::{Arc, Mutex};

    fn test_ctx_with_profile(guardrails: ProfileGuardrails) -> (AppContext, String) {
        let mut state = crate::storage::default_state();
        let profile = Profile {
            id: "prof-guard".into(),
            uuid: "uuid-guard".into(),
            name: "Guard Test".into(),
            group: String::new(),
            platform: String::new(),
            window_color: "#4F46E5".into(),
            tags: vec![],
            note: String::new(),
            account_username: String::new(),
            account_password: String::new(),
            cookies: String::new(),
            seed: 200001,
            os: "windows".into(),
            os_version: String::new(),
            brand: "Chrome".into(),
            brand_version: String::new(),
            user_agent: String::new(),
            cpu_cores: 8,
            device_memory: 16,
            lang: "ja-JP".into(),
            accept_lang: "ja-JP,ja".into(),
            timezone: "Asia/Tokyo".into(),
            auto_timezone_by_ip: true,
            auto_lang_by_ip: true,
            geolocation_mode: "prompt".into(),
            screen_width: 0,
            screen_height: 0,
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
            guardrails,
            action_ledger: ProfileActionLedger::default(),
            created_at: "2026-12-12T00:00:00Z".into(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![],
        };
        let pid = profile.id.clone();
        state.profiles.push(profile);
        let data_dir = std::env::temp_dir().join(format!("xiya-guard-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&data_dir).unwrap();
        let ctx = AppContext {
            data_dir,
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: SessionManager::default(),
            profile_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        };
        (ctx, pid)
    }

    #[tokio::test]
    async fn rate_limit_triggers_cooldown_and_reset_clears_it() {
        let g = ProfileGuardrails {
            max_actions_per_hour: 2,
            cooldown_minutes_on_limit: 30,
            ..Default::default()
        };
        let (ctx, pid) = test_ctx_with_profile(g);
        let now = DateTime::parse_from_rfc3339("2026-12-12T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        assert!(check_and_record_at(&ctx, &pid, "click", 1, now).await.is_ok());
        assert!(check_and_record_at(&ctx, &pid, "click", 1, now).await.is_ok());

        let err = check_and_record_at(&ctx, &pid, "click", 1, now)
            .await
            .unwrap_err();
        assert!(err.starts_with("RATE_LIMIT_COOLDOWN:"), "{err}");

        // Subsequent call during cooldown must also fail.
        let err2 = check_and_record_at(&ctx, &pid, "click", 1, now + Duration::minutes(5))
            .await
            .unwrap_err();
        assert!(err2.starts_with("RATE_LIMIT_COOLDOWN:"), "{err2}");

        reset_profile_cooldown_in(&ctx, &pid).unwrap();
        assert!(check_and_record_at(&ctx, &pid, "click", 1, now + Duration::minutes(6))
            .await
            .is_ok());

        let _ = std::fs::remove_dir_all(&ctx.data_dir);
    }

    #[tokio::test]
    async fn quiet_hours_respects_iana_timezone() {
        let g = ProfileGuardrails {
            quiet_hours_enabled: true,
            active_hour_start: 8,
            active_hour_end: 23,
            ..Default::default()
        };
        let (ctx, pid) = test_ctx_with_profile(g);

        // Asia/Tokyo is UTC+9: 18:00 UTC => 03:00 JST (quiet hours!)
        let tokyo_night = DateTime::parse_from_rfc3339("2026-12-12T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let err = check_and_record_at(&ctx, &pid, "click", 1, tokyo_night)
            .await
            .unwrap_err();
        assert!(err.contains("静默时段"), "{err}");

        // 01:00 UTC => 10:00 JST (active hours!)
        let tokyo_day = DateTime::parse_from_rfc3339("2026-12-12T01:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert!(check_and_record_at(&ctx, &pid, "click", 1, tokyo_day).await.is_ok());

        let _ = std::fs::remove_dir_all(&ctx.data_dir);
    }
}
