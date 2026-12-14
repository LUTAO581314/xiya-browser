//! Profile create, update, clone, and delete. Tauri command wrappers stay in lib.rs.

use std::path::PathBuf;

use super::{
    consistency, launcher, local_timestamp, session_lifecycle, team_sync, AppContext,
    CreateProfileInput,
};
use crate::models::{PersistedState, Profile, ProxyConfig};

pub(super) fn fresh_profile_seed(profiles: &[Profile]) -> Result<u32, String> {
    let used: std::collections::HashSet<u32> = profiles.iter().map(|p| p.seed).collect();
    let start = (uuid::Uuid::new_v4().as_u128() % 900_000) as u32;
    (0..900_000)
        .map(|offset| 100_000 + (start + offset) % 900_000)
        .find(|seed| !used.contains(seed))
        .ok_or_else(|| "可用环境种子已用完".to_string())
}


pub(super) fn align_profile_with_proxy(
    profile: &mut Profile,
    proxy: &ProxyConfig,
    explicit_tz: bool,
    explicit_lang: bool,
) {
    let target_cc = launcher::infer_proxy_country(proxy);
    if profile.auto_timezone_by_ip && !explicit_tz {
        let resolved_tz = proxy
            .last_check
            .as_ref()
            .filter(|c| c.ok)
            .and_then(|c| {
                c.timezone
                    .as_deref()
                    .map(launcher::canonicalize_iana_timezone)
                    .filter(|t| !t.is_empty())
                    .or_else(|| {
                        c.country
                            .as_deref()
                            .and_then(launcher::country_to_timezone)
                            .map(str::to_string)
                    })
            })
            .or_else(|| {
                target_cc
                    .as_deref()
                    .and_then(launcher::country_to_timezone)
                    .map(str::to_string)
            });
        if let Some(tz) = resolved_tz {
            profile.timezone = tz;
        }
    }
    if profile.auto_lang_by_ip && !explicit_lang {
        if let Some((lang, accept_lang)) =
            target_cc.as_deref().and_then(launcher::country_to_locale)
        {
            profile.lang = lang.to_string();
            profile.accept_lang = accept_lang.to_string();
        }
    }
}

pub(super) fn heal_unaligned_proxy_profiles(profiles: &mut [Profile], proxies: &[ProxyConfig]) -> bool {
    let mut changed = false;
    for profile in profiles.iter_mut() {
        let Some(proxy) = profile
            .proxy_id
            .as_ref()
            .and_then(|pid| proxies.iter().find(|p| &p.id == pid))
        else {
            continue;
        };
        let target_cc = launcher::infer_proxy_country(proxy);
        if profile.auto_timezone_by_ip {
            let current_tz = profile.timezone.trim();
            let canon_current = launcher::canonicalize_iana_timezone(current_tz);
            if !current_tz.is_empty() && canon_current != current_tz {
                profile.timezone = canon_current;
                changed = true;
            }
            let resolved_tz = proxy
                .last_check
                .as_ref()
                .filter(|c| c.ok)
                .and_then(|c| {
                    c.timezone
                        .as_deref()
                        .map(launcher::canonicalize_iana_timezone)
                        .filter(|t| !t.is_empty())
                        .or_else(|| {
                            c.country
                                .as_deref()
                                .and_then(launcher::country_to_timezone)
                                .map(str::to_string)
                        })
                })
                .or_else(|| {
                    target_cc
                        .as_deref()
                        .and_then(launcher::country_to_timezone)
                        .map(str::to_string)
                });
            let tz_now = profile.timezone.trim();
            if tz_now.is_empty()
                || (tz_now == "America/New_York" && target_cc.as_deref() != Some("US"))
            {
                if let Some(target_tz) = resolved_tz {
                    if target_tz != tz_now {
                        profile.timezone = target_tz;
                        changed = true;
                    }
                }
            }
        }
        if profile.auto_lang_by_ip {
            if let Some((target_lang, target_accept)) =
                target_cc.as_deref().and_then(launcher::country_to_locale)
            {
                let lang_now = profile.lang.trim();
                let accept_now = profile.accept_lang.trim();
                if (lang_now.is_empty()
                    || (lang_now == "en-US"
                        && (accept_now.is_empty()
                            || accept_now == "en-US,en"
                            || accept_now == "en-US")
                        && target_lang != "en-US"))
                    && (profile.lang != target_lang || profile.accept_lang != target_accept)
                {
                    profile.lang = target_lang.to_string();
                    profile.accept_lang = target_accept.to_string();
                    changed = true;
                }
            }
        }
    }
    changed
}

pub(super) fn create_profile_in(ctx: &AppContext, input: CreateProfileInput) -> Result<Profile, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("环境名称不能为空".to_string());
    }
    let id = format!("prof-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let uuid = uuid::Uuid::new_v4().to_string();
    let now = local_timestamp();
    let input_tz = input.timezone.clone();
    let input_lang = input.lang.clone();
    let input_accept_lang = input.accept_lang.clone();
    let lang = input
        .lang
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "en-US".to_string());
    let accept_lang = input
        .accept_lang
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{},en", lang.split('-').next().unwrap_or("en")));

    let group = input.group.unwrap_or_default().trim().to_string();
    let platform = input.platform.unwrap_or_default().trim().to_string();
    let window_color = input
        .window_color
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "#4F46E5".to_string());

    ctx.change(|state| {
        if !group.is_empty() && !state.groups.contains(&group) {
            state.groups.push(group.clone());
        }
        let seed = match input.seed {
            Some(seed) => seed,
            None => fresh_profile_seed(&state.profiles)?,
        };
        let os = input.os.unwrap_or_else(|| "windows".to_string());
        let is_macos = os.trim().eq_ignore_ascii_case("macos");
        let mut profile = Profile {
            id,
            uuid,
            name,
            group,
            platform,
            window_color,
            tags: input.tags.unwrap_or_default(),
            note: input.note.unwrap_or_default(),
            account_username: input
                .account_username
                .unwrap_or_default()
                .trim()
                .to_string(),
            account_password: input.account_password.unwrap_or_default(),
            cookies: input.cookies.unwrap_or_default().trim().to_string(),
            seed,
            os,
            os_version: input.os_version.unwrap_or_default().trim().to_string(),
            brand: input.brand.unwrap_or_else(|| "Chrome".to_string()),
            brand_version: input.brand_version.unwrap_or_default().trim().to_string(),
            user_agent: input.user_agent.unwrap_or_default().trim().to_string(),
            cpu_cores: input.cpu_cores.unwrap_or(8),
            device_memory: input.device_memory.unwrap_or(16),
            lang,
            accept_lang,
            timezone: input
                .timezone
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "America/New_York".to_string()),
            auto_timezone_by_ip: input.auto_timezone_by_ip.unwrap_or(true),
            auto_lang_by_ip: input.auto_lang_by_ip.unwrap_or(true),
            geolocation_mode: input
                .geolocation_mode
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "prompt".to_string()),
            screen_width: input.screen_width.unwrap_or(0),
            screen_height: input.screen_height.unwrap_or(0),
            hardware_acceleration: input.hardware_acceleration.unwrap_or(true),
            proxy_id: input.proxy_id,
            extension_ids: input.extension_ids.unwrap_or_default(),
            start_url: input.start_url.unwrap_or_default(),
            default_mode: input.default_mode.unwrap_or_else(|| "manual".to_string()),
            clear_on_close: input
                .clear_on_close
                .unwrap_or(state.settings.ephemeral_default),
            disable_canvas_spoof: input.disable_canvas_spoof.unwrap_or(false),
            disable_webgl_spoof: input.disable_webgl_spoof.unwrap_or(false),
            disable_audio_spoof: input.disable_audio_spoof.unwrap_or(false),
            disable_client_rects_spoof: input.disable_client_rects_spoof.unwrap_or(false),
            disable_font_spoof: input.disable_font_spoof.unwrap_or(false),
            webgpu_policy: input
                .webgpu_policy
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "disabled".to_string()),
            device_scale_factor: input
                .device_scale_factor
                .unwrap_or(if is_macos { 2.0 } else { 1.0 }),
            webrtc_policy: input
                .webrtc_policy
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "disable_non_proxied_udp".to_string()),
            do_not_track: input
                .do_not_track
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "default".to_string()),
            port_scan_protection: input.port_scan_protection.unwrap_or(true),
            disk_encrypted: crate::storage::uses_dpapi(),
            totp_secret: input.totp_secret.filter(|s| !s.trim().is_empty()),
            custom_args: input.custom_args.unwrap_or_default(),
            spoof_focus_visibility: input.spoof_focus_visibility.unwrap_or(true),
            guardrails: crate::models::ProfileGuardrails::default(),
            action_ledger: crate::models::ProfileActionLedger::default(),
            created_at: now.clone(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![format!("{now} 创建环境档案")],
        };
        if let Some(ref pid) = profile.proxy_id {
            if !pid.trim().is_empty() && !state.proxies.iter().any(|p| &p.id == pid) {
                return Err("所选代理不存在，请重新选择".to_string());
            }
        }
        if let Some(proxy) = profile
            .proxy_id
            .as_ref()
            .and_then(|pid| state.proxies.iter().find(|p| &p.id == pid))
            .cloned()
        {
            let target_cc = launcher::infer_proxy_country(&proxy);
            let raw_tz = input_tz.as_deref().map(str::trim).unwrap_or("");
            let explicit_tz = !raw_tz.is_empty()
                && !(raw_tz == "America/New_York" && target_cc.as_deref() != Some("US"));
            let target_primary_lang = target_cc
                .as_deref()
                .and_then(launcher::country_to_locale)
                .map(|(l, _)| l);
            let raw_lang = input_lang.as_deref().map(str::trim).unwrap_or("");
            let raw_accept = input_accept_lang.as_deref().map(str::trim).unwrap_or("");
            let explicit_lang = (!raw_lang.is_empty()
                && !(raw_lang == "en-US" && target_primary_lang != Some("en-US")))
                || (!raw_accept.is_empty()
                    && !(raw_accept == "en-US,en" && target_primary_lang != Some("en-US")));
            align_profile_with_proxy(&mut profile, &proxy, explicit_tz, explicit_lang);
        }
        let report = consistency::validate_and_align_profile(
            &mut profile,
            &state.settings.kernel_version,
        )?;
        if !report.ok {
            return Err(report.errors.join("；"));
        }

        state.profiles.insert(0, profile.clone());
        Ok(profile)
    })
}


pub(super) fn update_profile_in(
    ctx: &AppContext,
    profile_id: String,
    updates: serde_json::Map<String, serde_json::Value>,
) -> Result<Profile, String> {
    let explicit_tz = updates
        .get("timezone")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let explicit_lang = updates
        .get("lang")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
        || updates
            .get("acceptLang")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
    let (updated, changed_fields) = ctx.change(|state| {
        let proxies_snapshot = state.proxies.clone();
        let slot = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        let mut value = serde_json::to_value(&*slot).map_err(|_| "读取环境字段失败".to_string())?;
        let fields = value
            .as_object_mut()
            .expect("Profile serializes as an object");
        for (key, value) in updates {
            if fields.contains_key(&key)
                && !matches!(
                    key.as_str(),
                    "id" | "uuid"
                        | "createdAt"
                        | "lastLaunch"
                        | "sessions"
                        | "runtimeMin"
                        | "recentEvents"
                        | "diskEncrypted"
                        | "actionLedger"
                )
            {
                fields.insert(key, value);
            }
        }
        let mut updated: Profile =
            serde_json::from_value(value).map_err(|_| "环境字段格式无效".to_string())?;
        updated.name = updated.name.trim().to_string();
        if updated.name.is_empty() {
            return Err("环境名称不能为空".to_string());
        }
        if updated.proxy_id != slot.proxy_id {
            if let Some(id) = updated.proxy_id.as_ref() {
                let Some(proxy) = proxies_snapshot.iter().find(|proxy| &proxy.id == id) else {
                    return Err("所选代理已删除，请重新选择".to_string());
                };
                align_profile_with_proxy(&mut updated, proxy, explicit_tz, explicit_lang);
            }
        }
        let report = consistency::validate_and_align_profile(
            &mut updated,
            &state.settings.kernel_version,
        )?;
        if !report.ok {
            return Err(report.errors.join("；"));
        }
        let mut changed_fields: Vec<&'static str> = Vec::new();
        if updated.account_username != slot.account_username {
            changed_fields.push("accountUsername");
        }
        if updated.account_password != slot.account_password {
            changed_fields.push("accountPassword");
        }
        if updated.cookies != slot.cookies {
            changed_fields.push("cookies");
        }
        if updated.totp_secret != slot.totp_secret {
            changed_fields.push("totpSecret");
        }
        updated.disk_encrypted = crate::storage::uses_dpapi();
        *slot = updated.clone();
        Ok((updated, changed_fields))
    })?;
    team_sync::persist_metadata_dirty(ctx, &updated.id);
    if !changed_fields.is_empty() {
        team_sync::report_audit_event(
            ctx,
            "profile_credentials_updated",
            Some(&updated.id),
            serde_json::json!({
                "profileName": updated.name,
                "changedFields": changed_fields,
            }),
        );
    }
    Ok(updated)
}

pub(crate) fn bind_proxy_in(
    ctx: &AppContext,
    profile_id: &str,
    proxy_id: Option<String>,
) -> Result<Profile, String> {
    let cleaned = proxy_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    ctx.change(|state| {
        let matched_proxy = if let Some(ref pid) = cleaned {
            Some(
                state
                    .proxies
                    .iter()
                    .find(|proxy| &proxy.id == pid)
                    .cloned()
                    .ok_or_else(|| format!("找不到代理: {pid}"))?,
            )
        } else {
            None
        };
        let slot = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        slot.proxy_id = cleaned;
        if let Some(proxy) = matched_proxy.as_ref() {
            align_profile_with_proxy(slot, proxy, false, false);
        }
        Ok(slot.clone())
    })?;
    team_sync::persist_metadata_dirty(ctx, profile_id);
    ctx.read(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })
}

pub(crate) fn update_profile_tags_in(
    ctx: &AppContext,
    profile_id: &str,
    tags: Vec<String>,
) -> Result<Profile, String> {
    let mut normalized = Vec::new();
    for tag in tags {
        let trimmed = tag.trim().to_string();
        if !trimmed.is_empty() && !normalized.contains(&trimmed) {
            normalized.push(trimmed);
        }
    }
    ctx.change(|state| {
        let slot = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        slot.tags = normalized;
        Ok(slot.clone())
    })?;
    team_sync::persist_metadata_dirty(ctx, profile_id);
    ctx.read(|state| {
        state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })
}

pub(crate) fn check_profile_consistency_in(
    ctx: &AppContext,
    profile_id: &str,
) -> Result<consistency::ConsistencyReport, String> {
    ctx.change(|state| {
        let kernel_version = state.settings.kernel_version.clone();
        let slot = state
            .profiles
            .iter_mut()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        consistency::validate_and_align_profile(slot, &kernel_version)
    })
}


pub(super) fn clone_profile_config(profiles: &[Profile], profile_id: &str) -> Result<Profile, String> {
    let mut profile = profiles
        .iter()
        .find(|p| p.id == profile_id)
        .cloned()
        .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
    profile.uuid = uuid::Uuid::new_v4().to_string();
    profile.id = format!("prof-{}", profile.uuid);
    let base_name = format!("{} - 副本", profile.name);
    let mut name = base_name.clone();
    let mut copy_number = 2;
    while profiles.iter().any(|p| p.name == name) {
        name = format!("{base_name} {copy_number}");
        copy_number += 1;
    }
    profile.name = name;
    profile.seed = fresh_profile_seed(profiles)?;
    profile.cookies.clear();
    profile.disk_encrypted = crate::storage::uses_dpapi();
    profile.created_at = local_timestamp();
    profile.last_launch = None;
    profile.sessions = 0;
    profile.runtime_min = 0;
    profile.recent_events = vec![format!("{} 克隆环境配置", profile.created_at)];
    Ok(profile)
}


fn valid_profile_id(id: &str) -> bool {
    id.starts_with("prof-") && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn checked_profile_dir(dir: &std::path::Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) => {
            let resolved = dir
                .canonicalize()
                .map_err(|e| format!("无法确认环境目录位置: {e}"))?;
            if resolved != dir || !metadata.is_dir() || metadata.is_symlink() {
                return Err(format!("环境目录指向其他位置：{}", dir.display()));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("读取环境目录失败：{}：{e}", dir.display())),
    }
}

fn restore_profile_dirs(staged: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let errors: Vec<_> = staged
        .iter()
        .filter_map(|(original, temporary)| {
            std::fs::rename(temporary, original)
                .err()
                .map(|error| format!("环境数据保留在 {}：{error}", temporary.display()))
        })
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

pub(super) fn recover_pending_profile_dirs(
    data_dir: &std::path::Path,
    state: &PersistedState,
) -> Result<(), String> {
    let root = data_dir
        .join("profiles")
        .canonicalize()
        .map_err(|e| format!("无法确认环境目录位置：{e}"))?;
    for profile in state
        .profiles
        .iter()
        .filter(|profile| valid_profile_id(&profile.id))
    {
        let temporary = root.join(format!(".deleting-{}", profile.id));
        if checked_profile_dir(&temporary)? {
            let original = root.join(&profile.id);
            if checked_profile_dir(&original)? {
                return Err(format!(
                    "环境目录恢复冲突，已保留目录：{}",
                    temporary.display()
                ));
            }
            restore_profile_dirs(&[(original, temporary)])?;
        }
    }
    Ok(())
}

pub(super) async fn delete_profiles_in(ctx: &AppContext, profile_ids: Vec<String>) -> Result<(), String> {
    let ids: std::collections::BTreeSet<_> = profile_ids.into_iter().collect();
    if ids.is_empty() || ids.iter().any(|id| !valid_profile_id(id)) {
        return Err("环境 ID 无效，无法安全删除目录".to_string());
    }
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    ctx.read(|state| {
        for id in &ids {
            if !state.profiles.iter().any(|profile| &profile.id == id) {
                return Err(format!("找不到环境：{id}"));
            }
        }
        Ok(())
    })?;
    let root = ctx
        .data_dir
        .join("profiles")
        .canonicalize()
        .map_err(|e| format!("无法确认环境目录位置：{e}"))?;
    let mut directories = Vec::new();
    for id in &ids {
        let original = root.join(id);
        let temporary = root.join(format!(".deleting-{id}"));
        if checked_profile_dir(&temporary)? {
            return Err(format!(
                "环境已有待恢复数据，请重新启动应用：{}",
                temporary.display()
            ));
        }
        if checked_profile_dir(&original)? {
            directories.push((original, temporary));
        }
    }
    for id in &ids {
        let report = session_lifecycle::end_profile_session_locked(
            ctx,
            id,
            None,
            session_lifecycle::SessionEndReason::Delete,
            "删除环境前已关闭浏览器",
        )
        .await?;
        if let Some(error) = report.error {
            return Err(format!(
                "环境「{id}」的会话快照未能上传，已保留本地数据与独占锁：{error}"
            ));
        }
    }
    let mut staged = Vec::new();
    let committed = (|| {
        for (original, temporary) in directories {
            std::fs::rename(&original, &temporary)
                .map_err(|e| format!("无法移除环境数据目录 {}：{e}", original.display()))?;
            staged.push((original, temporary));
        }
        ctx.change(|state| {
            state.profiles.retain(|p| !ids.contains(&p.id));
            Ok(())
        })
    })();
    if let Err(error) = committed {
        return match restore_profile_dirs(&staged) {
            Ok(()) => Err(error),
            Err(restore_error) => Err(format!("{error}。恢复目录失败：{restore_error}")),
        };
    }

    let cleanup_errors: Vec<_> = staged
        .iter()
        .filter_map(|(_, temporary)| {
            let cleanup = |dir: &std::path::Path| -> Result<(), String> {
                if checked_profile_dir(dir)? {
                    std::fs::remove_dir_all(dir).map_err(|e| format!("{}：{e}", dir.display()))?;
                }
                Ok(())
            };
            cleanup(temporary).err()
        })
        .collect();
    if cleanup_errors.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "环境档案已移除，有 {} 个数据目录清理失败：{}",
            cleanup_errors.len(),
            cleanup_errors.join("；")
        ))
    }
}

