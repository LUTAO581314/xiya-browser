pub mod cdp;
pub mod consistency;
pub mod cookie_bot;
pub mod egress;
pub mod extensions;
mod folder_picker;
pub mod guardrails;
pub mod humanizer;
pub mod hygiene;
pub mod k30;
pub mod kernel;
pub mod launcher;
mod logging;
pub mod local_api;
pub mod local_team_server;
pub mod models;
pub mod proxy_bridge;
pub mod proxy_relay;
pub mod relay;
pub mod relay_sidecar;
pub mod remote_console;
mod session_lifecycle;
mod sync_contract;
mod session_tabs;
mod inspection;
pub mod storage;
mod team_extension_archive;
pub mod team_hub;
pub mod team_sync;
mod updates;
pub mod webhook;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Deserialize;
use tauri::{Emitter, Manager, RunEvent, State};

use crate::extensions::{
    ensure_internal_canvas_extension, inspect_extension_dir, kernel_may_have_scaled_canvas_metrics,
    resolve_profile_extension_paths, scan_data_extensions,
};
use crate::kernel::{list_kernels as kernel_list, resolve_kernel_executable, resolve_kernel_root};
use crate::launcher::{
    format_cli_preview, launch_profile_session, list_running_sessions,
    resolve_effective_profile_with_proxy, shutdown_all_sessions_blocking, SessionManager,
};
use crate::models::{
    AppSettings, AppStateResponse, ExtensionItem, IpCheckResult, KernelInfo, PersistedState,
    Profile, ProxyConfig, ProxyView, RunningSessionView,
};
use crate::proxy_bridge::check_proxy_ip;
use crate::storage::{load_state, resolve_data_dir, save_state};

/// 桌面端全局状态。所有字段都通过 `Arc`/`SessionManager` 共享，`Clone` 只复制句柄，
/// 远程监工服务与投屏任务可以各自持有，不复制任何持久化数据。
#[derive(Clone)]
pub struct AppContext {
    pub data_dir: PathBuf,
    persisted: Arc<Mutex<Result<PersistedState, String>>>,
    pub sessions: SessionManager,
    profile_lifecycle: Arc<tokio::sync::Mutex<()>>,
    local_api: local_api::Controller,
    pub(crate) remote_console: remote_console::Controller,
    pub(crate) relay: relay::Controller,
    pub(crate) local_team_server: local_team_server::Controller,
    pub(crate) team: Arc<team_sync::TeamRuntime>,
}

impl AppContext {
    pub(crate) fn lock_state(
        &self,
    ) -> Result<MutexGuard<'_, Result<PersistedState, String>>, String> {
        self.persisted.lock().map_err(|_| "状态锁异常".to_string())
    }

    pub(crate) fn read<T>(
        &self,
        read: impl FnOnce(&PersistedState) -> Result<T, String>,
    ) -> Result<T, String> {
        read(self.lock_state()?.as_ref().map_err(String::clone)?)
    }

    pub(crate) fn change<T>(
        &self,
        change: impl FnOnce(&mut PersistedState) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut guard = self.lock_state()?;
        let mut next = guard.as_ref().map_err(String::clone)?.clone();
        let output = change(&mut next)?;
        save_state(&self.data_dir, &next)?;
        *guard = Ok(next);
        Ok(output)
    }
}

mod profile_store;
use profile_store::{
    align_profile_with_proxy, bind_proxy_in, check_profile_consistency_in, clone_profile_config,
    create_profile_in, delete_profiles_in, fresh_profile_seed, heal_unaligned_proxy_profiles,
    recover_pending_profile_dirs, update_profile_in, update_profile_tags_in,
};

fn local_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}


#[tauri::command]
async fn get_app_state(ctx: State<'_, AppContext>) -> Result<AppStateResponse, String> {
    let running_sessions = list_running_sessions(&ctx.sessions).await;
    let mut guard = ctx.lock_state()?;
    let mut next = guard.as_ref().map_err(String::clone)?.clone();
    let before = next.extensions.len();
    scan_data_extensions(&ctx.data_dir, &mut next.extensions);
    let labels_upgraded = upgrade_default_proxy_labels(&mut next.proxies);
    let profiles_healed = heal_unaligned_proxy_profiles(&mut next.profiles, &next.proxies);
    if next.extensions.len() != before || labels_upgraded || profiles_healed {
        save_state(&ctx.data_dir, &next)?;
        *guard = Ok(next.clone());
    }
    let dpapi_protected = crate::storage::uses_dpapi();
    for profile in &mut next.profiles {
        profile.disk_encrypted = dpapi_protected;
    }
    next.settings.local_encryption = dpapi_protected;
    Ok(AppStateResponse {
        groups: next.groups,
        profiles: next.profiles,
        proxies: next.proxies.iter().map(ProxyView::from).collect(),
        extensions: next.extensions,
        settings: next.settings,
        running_sessions,
        kernels: kernel_list(),
        data_dir: ctx.data_dir.to_string_lossy().into_owned(),
        dpapi_protected,
        mcp_tool_count: local_api::mcp_tool_count(),
    })
}

#[tauri::command]
async fn save_settings(
    ctx: State<'_, AppContext>,
    mut settings: AppSettings,
) -> Result<AppSettings, String> {
    settings.local_encryption = crate::storage::uses_dpapi();
    let level = settings.debug_log_level.clone();
    let saved = ctx.change(|state| {
        state.settings = settings.clone();
        Ok(settings)
    })?;
    logging::set_level(&level);
    logging::info(
        "settings",
        "settings_saved",
        serde_json::json!({"logLevel": level}),
    );
    Ok(saved)
}

#[tauri::command]
async fn create_group(ctx: State<'_, AppContext>, name: String) -> Result<Vec<String>, String> {
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        return Err("分组名称不能为空".to_string());
    }
    ctx.change(|state| {
        if !state.groups.contains(&trimmed) {
            state.groups.push(trimmed);
        }
        Ok(state.groups.clone())
    })
}

#[tauri::command]
async fn delete_group(ctx: State<'_, AppContext>, name: String) -> Result<Vec<String>, String> {
    ctx.change(|state| {
        state.groups.retain(|g| g != &name);
        for profile in &mut state.profiles {
            if profile.group == name {
                profile.group.clear();
            }
        }
        Ok(state.groups.clone())
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProfileInput {
    pub name: String,
    pub group: Option<String>,
    pub platform: Option<String>,
    pub window_color: Option<String>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub account_username: Option<String>,
    pub account_password: Option<String>,
    pub cookies: Option<String>,
    pub totp_secret: Option<String>,
    pub seed: Option<u32>,
    pub os: Option<String>,
    pub os_version: Option<String>,
    pub brand: Option<String>,
    pub brand_version: Option<String>,
    pub user_agent: Option<String>,
    pub cpu_cores: Option<u8>,
    pub device_memory: Option<u8>,
    pub lang: Option<String>,
    pub accept_lang: Option<String>,
    pub timezone: Option<String>,
    pub auto_timezone_by_ip: Option<bool>,
    pub auto_lang_by_ip: Option<bool>,
    pub geolocation_mode: Option<String>,
    pub screen_width: Option<u32>,
    pub screen_height: Option<u32>,
    pub hardware_acceleration: Option<bool>,
    pub proxy_id: Option<String>,
    pub extension_ids: Option<Vec<String>>,
    pub start_url: Option<String>,
    pub default_mode: Option<String>,
    pub clear_on_close: Option<bool>,
    pub disable_canvas_spoof: Option<bool>,
    pub disable_webgl_spoof: Option<bool>,
    pub disable_audio_spoof: Option<bool>,
    pub disable_client_rects_spoof: Option<bool>,
    pub disable_font_spoof: Option<bool>,
    pub webgpu_policy: Option<String>,
    pub device_scale_factor: Option<f64>,
    pub webrtc_policy: Option<String>,
    pub do_not_track: Option<String>,
    pub port_scan_protection: Option<bool>,
    #[serde(default)]
    pub spoof_focus_visibility: Option<bool>,
    #[serde(default)]
    pub custom_args: Option<String>,
}

#[tauri::command]
async fn create_profile(
    ctx: State<'_, AppContext>,
    input: CreateProfileInput,
) -> Result<Profile, String> {
    create_profile_in(&ctx, input)
}


#[tauri::command]
async fn update_profile(
    ctx: State<'_, AppContext>,
    profile_id: String,
    updates: serde_json::Map<String, serde_json::Value>,
) -> Result<Profile, String> {
    update_profile_in(&ctx, profile_id, updates)
}


#[tauri::command]
async fn check_profile_consistency(
    ctx: State<'_, AppContext>,
    profile_id: String,
) -> Result<consistency::ConsistencyReport, String> {
    check_profile_consistency_in(&ctx, &profile_id)
}

#[tauri::command]
async fn get_profile_guardrails(
    ctx: State<'_, AppContext>,
    profile_id: String,
) -> Result<serde_json::Value, String> {
    guardrails::get_profile_guardrails_in(&ctx, &profile_id)
}

#[tauri::command]
async fn save_profile_guardrails(
    ctx: State<'_, AppContext>,
    profile_id: String,
    guardrails: models::ProfileGuardrails,
) -> Result<models::ProfileGuardrails, String> {
    crate::guardrails::save_profile_guardrails_in(&ctx, &profile_id, guardrails)
}

#[tauri::command]
async fn reset_profile_cooldown(
    ctx: State<'_, AppContext>,
    profile_id: String,
) -> Result<models::ProfileGuardrails, String> {
    guardrails::reset_profile_cooldown_in(&ctx, &profile_id)
}


#[tauri::command]
async fn clone_profile(ctx: State<'_, AppContext>, profile_id: String) -> Result<Profile, String> {
    ctx.change(|state| {
        let profile = clone_profile_config(&state.profiles, &profile_id)?;
        state.profiles.insert(0, profile.clone());
        Ok(profile)
    })
}

#[tauri::command]
async fn delete_profile(ctx: State<'_, AppContext>, profile_id: String) -> Result<(), String> {
    delete_profiles(ctx, vec![profile_id]).await
}

#[tauri::command]
async fn delete_profiles(
    ctx: State<'_, AppContext>,
    profile_ids: Vec<String>,
) -> Result<(), String> {
    delete_profiles_in(&ctx, profile_ids).await
}


#[tauri::command]
async fn launch_profile(
    ctx: State<'_, AppContext>,
    profile_id: String,
    mode: Option<String>,
    restart_if_running: Option<bool>,
) -> Result<RunningSessionView, String> {
    launch_profile_with_options(&ctx, profile_id, mode, restart_if_running.unwrap_or(false))
        .await
        .map_err(Into::into)
}

#[allow(dead_code)]
pub(crate) async fn launch_profile_in(
    ctx: &AppContext,
    profile_id: String,
    mode: Option<String>,
) -> Result<RunningSessionView, String> {
    launch_profile_inner(ctx, profile_id, mode, None, true).await.map_err(Into::into)
}

pub(crate) enum LaunchError {
    Conflict(String),
    Other(String),
}

impl From<String> for LaunchError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<LaunchError> for String {
    fn from(error: LaunchError) -> Self {
        match error {
            LaunchError::Conflict(message) | LaunchError::Other(message) => message,
        }
    }
}

pub(crate) async fn launch_profile_with_options(
    ctx: &AppContext,
    profile_id: String,
    mode: Option<String>,
    restart_if_running: bool,
) -> Result<RunningSessionView, LaunchError> {
    launch_profile_inner(ctx, profile_id, mode, Some(restart_if_running), true).await
}

/// 与 `launch_profile_in` 相同，但允许显式控制是否自动重启切换已打开的冲突会话，以及是否跳过后台「默认搜索引擎初始化」标签页：
/// Cookie Bot 依赖启动后的页面目标，额外的 `chrome://settings` 标签会与其争用首屏页。
pub(crate) async fn launch_profile_in_with_search(
    ctx: &AppContext,
    profile_id: String,
    mode: Option<String>,
    restart_if_running: bool,
    initialize_search: bool,
) -> Result<RunningSessionView, String> {
    launch_profile_inner(
        ctx,
        profile_id,
        mode,
        Some(restart_if_running),
        initialize_search,
    )
    .await
    .map_err(Into::into)
}

fn record_mode_switch(
    ctx: &AppContext,
    profile_id: &str,
    reaped: &launcher::ReapedSession,
    requested_mode: &str,
) {
    let duration_secs = reaped.duration_secs;
    let added_min = ((duration_secs + 30) / 60).max(if duration_secs > 0 { 1 } else { 0 });
    let old_mode = mode_label(&reaped.mode);
    let new_mode = mode_label(requested_mode);
    let profile_id = profile_id.to_string();
    let _ = ctx.change(move |state| {
        if let Some(profile) = state.profiles.iter_mut().find(|profile| profile.id == profile_id) {
            profile.runtime_min = profile.runtime_min.saturating_add(added_min);
            profile.recent_events.insert(
                0,
                format!(
                    "{} 已从「{old_mode}」无缝切换至「{new_mode}」",
                    local_timestamp()
                ),
            );
            profile.recent_events.truncate(20);
        }
        Ok(())
    });
}

fn mode_label(mode: &str) -> &'static str {
    if mode.eq_ignore_ascii_case("agent") {
        "自动化 CDP 模式"
    } else {
        "人工纯净模式"
    }
}

enum RunningReuse {
    Return(RunningSessionView),
    Continue { switched: bool },
}

async fn reuse_or_switch_running(
    ctx: &AppContext,
    profile: &mut Profile,
    profile_id: &str,
    mode: &Option<String>,
    reuse_running: Option<bool>,
    settings: &AppSettings,
    proxy: &Option<ProxyConfig>,
) -> Result<RunningReuse, LaunchError> {
    if let Some(active) = list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .find(|session| session.profile_id == profile_id)
    {
        let requested_mode = mode.as_deref().unwrap_or(&profile.default_mode);
        match reuse_running {
            Some(_) if active.mode.eq_ignore_ascii_case(requested_mode) => {
                return Ok(RunningReuse::Return(active));
            }
            Some(true) => {
                let viewer = ctx.read(|state| {
                    Ok(state.team.enabled
                        && !state.team.session_token.is_empty()
                        && state.team.role == "viewer")
                })?;
                if viewer {
                    return Err(LaunchError::Conflict(
                        "当前团队角色为 viewer，不能切换启动模式".into(),
                    ));
                }
                if settings.launch_require_proxy && proxy.is_none() {
                    return Err(LaunchError::Conflict(
                        "请先为环境绑定代理再切换启动模式".into(),
                    ));
                }
                let reaped =
                    launcher::close_profile_for_switch_with_info(&ctx.sessions, profile_id)
                        .await
                        .map_err(LaunchError::Conflict)?;
                if let Some(reaped) = reaped {
                    // 切换模式不释放团队租约，但要把旧窗口的运行时长与切换记录落到环境上。
                    record_mode_switch(ctx, profile_id, &reaped, requested_mode);
                }
                // Keep the active browser's persisted cookies when reopening the same directory.
                profile.cookies.clear();
                return Ok(RunningReuse::Continue { switched: true });
            }
            _ => {
                return Err(LaunchError::Conflict(format!(
                    "环境「{}」已在运行。如需切换模式，请明确允许重启。",
                    profile.name
                )));
            }
        }
    }
    Ok(RunningReuse::Continue { switched: false })
}

fn persist_launch_record(
    ctx: &AppContext,
    profile_id: &str,
    profile: &Profile,
    proxy: &Option<ProxyConfig>,
    proxy_check: Option<IpCheckResult>,
    launch: &Result<(RunningSessionView, Vec<String>), String>,
) -> Result<(), LaunchError> {
    if launch.is_ok() || proxy_check.is_some() {
        let effective_after_launch = launch.as_ref().ok().map(|_| {
            let check_ref = proxy_check
                .as_ref()
                .or_else(|| proxy.as_ref().and_then(|p| p.last_check.as_ref()));
            resolve_effective_profile_with_proxy(profile, proxy.as_ref(), check_ref)
        });
        let saved = ctx.change(|state| {
            if let (Some(proxy), Some(check)) = (proxy, proxy_check) {
                update_cached_check(&mut state.proxies, proxy, check);
            }
            if let Ok((view, notes)) = launch {
                if let Some(p) = state.profiles.iter_mut().find(|p| p.id == profile_id) {
                    if let Some(ref eff) = effective_after_launch {
                        p.timezone = eff.timezone.clone();
                        p.lang = eff.lang.clone();
                        p.accept_lang = eff.accept_lang.clone();
                    }
                    let now = local_timestamp();
                    p.last_launch = Some(now.clone());
                    p.sessions += 1;
                    p.recent_events.insert(
                        0,
                        format!(
                            "{now} 启动（{}模式 · PID {}{}）",
                            view.mode,
                            view.pid,
                            view.cdp_port
                                .map(|c| format!(" · CDP :{c}"))
                                .unwrap_or_default()
                        ),
                    );
                    for note in notes {
                        p.recent_events.insert(0, format!("{now} {note}"));
                    }
                    p.recent_events.truncate(20);
                }
            }
            Ok(())
        });
        if let Err(error) = saved {
            return Err(LaunchError::Other(match launch {
                Ok(_) => format!("环境已启动，保存启动记录失败：{error}"),
                Err(launch_error) => format!("{launch_error}。保存代理测活结果失败：{error}"),
            }));
        }
    }
    Ok(())
}

async fn launch_profile_inner(
    ctx: &AppContext,
    profile_id: String,
    mode: Option<String>,
    reuse_running: Option<bool>,
    initialize_search: bool,
) -> Result<RunningSessionView, LaunchError> {
    if let Some(mode) = &mode {
        if !mode.eq_ignore_ascii_case("manual") && !mode.eq_ignore_ascii_case("agent") {
            return Err(LaunchError::Other("启动模式仅支持 manual 或 agent".into()));
        }
    }
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    reap_and_finalize_sessions_locked(ctx).await;
    let (mut profile, proxy, extensions, settings, consistency_notes) = ctx.read(|state| {
        let mut prof = state
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        team_sync::resources::check_launch_dependencies(state, &prof)?;
        let report =
            consistency::validate_and_align_profile(&mut prof, &state.settings.kernel_version)?;
        if !report.ok {
            return Err(format!("启动前一致性校验失败：{}", report.errors.join("；")));
        }
        let px = prof
            .proxy_id
            .as_ref()
            .and_then(|pid| state.proxies.iter().find(|x| &x.id == pid).cloned());
        Ok((
            prof,
            px,
            state.extensions.clone(),
            state.settings.clone(),
            report.auto_fixed,
        ))
    })?;
    if !consistency_notes.is_empty() {
        let aligned = profile.clone();
        let _ = ctx.change(|state| {
            if let Some(slot) = state.profiles.iter_mut().find(|p| p.id == profile_id) {
                slot.os = aligned.os;
                slot.os_version = aligned.os_version;
                slot.brand = aligned.brand;
                slot.brand_version = aligned.brand_version;
                slot.user_agent = aligned.user_agent;
                slot.disable_webgl_spoof = aligned.disable_webgl_spoof;
                slot.disable_font_spoof = aligned.disable_font_spoof;
                slot.webgpu_policy = aligned.webgpu_policy;
                slot.device_scale_factor = aligned.device_scale_factor;
                slot.custom_args = aligned.custom_args;
            }
            Ok(())
        });
    }

    let switched = match reuse_or_switch_running(
        ctx,
        &mut profile,
        &profile_id,
        &mode,
        reuse_running,
        &settings,
        &proxy,
    )
    .await?
    {
        RunningReuse::Return(active) => return Ok(active),
        RunningReuse::Continue { switched } => switched,
    };

    if !switched {
        guardrails::check_and_record(ctx, &profile_id, "launch", 1)
            .await
            .map_err(LaunchError::Other)?;
    }

    #[cfg(target_os = "linux")]
    team_sync::ensure_secure_store_available().map_err(LaunchError::Other)?;

    let mut proxy_check = None;
    // Switching a running profile stays within its existing team lease and local data.
    let team_lease = if switched { None } else { team_sync::prepare_launch(ctx, &profile).await? };
    let launch = launch_profile_session(
        &ctx.sessions,
        &ctx.data_dir,
        &profile,
        proxy.as_ref(),
        &extensions,
        &settings,
        mode,
        &mut proxy_check,
    )
    .await;

    if launch.is_err() {
        // 只有本次 prepare_launch 新拿到的租约才回滚。模式切换沿用旧租约，失败时必须留下。
        session_lifecycle::rollback_failed_launch(ctx, &profile.id, team_lease.is_some()).await;
    } else if let Some(lease) = &team_lease {
        team_sync::spawn_heartbeat_for(ctx, &profile.id, &lease.lease_id);
    }

    let (exit_ip, exit_country) = proxy_check
        .as_ref()
        .filter(|c| c.ok)
        .or_else(|| {
            proxy
                .as_ref()
                .and_then(|p| p.last_check.as_ref())
                .filter(|c| c.ok)
        })
        .map(|c| (c.exit_ip.clone(), c.country.clone()))
        .unwrap_or((None, None));

    persist_launch_record(ctx, &profile_id, &profile, &proxy, proxy_check, &launch)?;

    let (view, _) = launch?;
    drop(_lifecycle);
    team_sync::report_audit_event(
        ctx,
        "session_opened",
        Some(&profile.id),
        serde_json::json!({
            "profileName": profile.name,
            "mode": view.mode,
            "proxyLabel": proxy.as_ref().map(|p| p.label.as_str()).unwrap_or(""),
            "exitIp": exit_ip,
            "exitCountry": exit_country,
        }),
    );
    if initialize_search {
        start_search_initialization(ctx, &view);
    }
    Ok(view)
}

const SEARCH_INITIALIZED_MARKER: &str = ".xiya-search-engine-v2";

fn search_initialization_endpoint(view: &RunningSessionView) -> Option<(u16, &str)> {
    if !view.mode.eq_ignore_ascii_case("agent") {
        return None;
    }
    view.cdp_port.zip(view.ws_endpoint.as_deref())
}

fn start_search_initialization(ctx: &AppContext, view: &RunningSessionView) {
    let Some((port, endpoint)) = search_initialization_endpoint(view) else {
        return;
    };
    let ctx = ctx.clone();
    let view = view.clone();
    let endpoint = endpoint.to_owned();
    tauri::async_runtime::spawn(async move {
        initialize_search_in_session(&ctx, &view, port, &endpoint).await;
    });
}

async fn current_search_profile_dir(
    ctx: &AppContext,
    view: &RunningSessionView,
) -> Option<PathBuf> {
    let mut sessions = ctx.sessions.sessions.lock().await;
    let session = sessions.get_mut(&view.profile_id).filter(|session| {
        session.pid == view.pid
            && session.started_at == view.started_at
            && session.ws_endpoint == view.ws_endpoint
    })?;
    if !matches!(session.child.try_wait(), Ok(None)) {
        return None;
    }
    Some(session.user_data_dir.clone())
}

async fn initialize_search_in_session(
    ctx: &AppContext,
    view: &RunningSessionView,
    port: u16,
    endpoint: &str,
) {
    let Some(dir) = current_search_profile_dir(ctx, view).await else {
        return;
    };
    if tokio::fs::read_to_string(dir.join(SEARCH_INITIALIZED_MARKER))
        .await
        .is_ok_and(|marker| matches!(marker.trim(), "google" | "initialized"))
    {
        return;
    }

    let result = async {
        if cdp::default_search_engine_is_configured(&dir)? {
            return Ok(None);
        }
        match cdp::configure_default_search_engine(port, endpoint).await? {
            cdp::SearchInitialization::Preserved(name) => {
                return Ok(Some(format!("保留现有默认搜索引擎「{name}」")));
            }
            cdp::SearchInitialization::Configured => {}
        }
        // Chromium writes Preferences asynchronously. Keep the launch result independent
        // of this wait and only record completion when the choice is durable.
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                // Chromium 写入 Preferences 的瞬间可能读到半截文件，轮询期间按“未完成”重试，
                // 只有超时才判定失败；文件真正损坏会在上面的首次读取时报错。
                if matches!(cdp::default_search_engine_is_configured(&dir), Ok(true)) {
                    return Ok::<(), String>(());
                }
                if current_search_profile_dir(ctx, view).await.is_none() {
                    return Err("环境会话已关闭".to_string());
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        })
        .await
        .map_err(|_| "浏览器尚未将默认搜索引擎保存到磁盘".to_string())??;
        Ok::<_, String>(Some("已将默认搜索引擎设为 Google".to_string()))
    }
    .await;

    // Closing or replacing the session while setup was in flight invalidates the result.
    if current_search_profile_dir(ctx, view).await.as_ref() != Some(&dir) {
        return;
    }
    let note = match result {
        Ok(note) => {
            match tokio::fs::write(dir.join(SEARCH_INITIALIZED_MARKER), b"initialized").await {
                Ok(()) => note,
                Err(error) => Some(format!("搜索引擎初始化标记写入失败：{error}")),
            }
        }
        Err(error) => Some(format!("默认搜索引擎初始化失败：{error}")),
    };
    if let Some(note) = note {
        record_profile_event(ctx, &view.profile_id, note);
    }
}

#[tauri::command]
async fn close_profile(ctx: State<'_, AppContext>, profile_id: String) -> Result<bool, String> {
    close_profile_in(&ctx, profile_id).await
}

pub(crate) async fn close_profile_in(ctx: &AppContext, profile_id: String) -> Result<bool, String> {
    close_profile_if_current(ctx, profile_id, None).await
}

pub(crate) async fn reap_and_finalize_sessions_locked(ctx: &AppContext) {
    let reaped_list = launcher::reap_exited_sessions(&ctx.sessions).await;
    for reaped in reaped_list {
        let _ = session_lifecycle::finalize_reaped_session(
            ctx,
            &reaped,
            session_lifecycle::SessionEndReason::Close,
            "检测到浏览器窗口已关闭，已释放进程与代理桥",
            true,
        )
        .await;
    }
}

pub(crate) async fn reap_and_finalize_sessions(ctx: &AppContext) {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    reap_and_finalize_sessions_locked(ctx).await;
}

pub(crate) async fn close_profile_if_current(
    ctx: &AppContext,
    profile_id: String,
    pid: Option<u32>,
) -> Result<bool, String> {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    if let Some(pid) = pid {
        if !list_running_sessions(&ctx.sessions).await.into_iter()
            .any(|view| view.profile_id == profile_id && view.pid == pid)
        {
            return Ok(false);
        }
    }
    let report = session_lifecycle::end_profile_session_locked(
        ctx,
        &profile_id,
        pid,
        session_lifecycle::SessionEndReason::Close,
        "已关闭并释放进程与代理桥",
    )
    .await?;
    if let Some(error) = report.error {
        return Err(format!("环境已关闭，但会话处理失败：{error}"));
    }
    Ok(report.closed)
}

#[tauri::command]
async fn list_running(ctx: State<'_, AppContext>) -> Result<Vec<RunningSessionView>, String> {
    reap_and_finalize_sessions(&ctx).await;
    Ok(list_running_sessions(&ctx.sessions).await)
}

#[tauri::command]
async fn list_session_tabs(
    ctx: State<'_, AppContext>,
    profile_id: String,
    pid: u32,
) -> Result<Vec<session_tabs::TabSummary>, String> {
    session_tabs::list(&ctx.sessions, &profile_id, pid).await
}

#[tauri::command]
async fn set_session_takeover(
    app: tauri::AppHandle,
    ctx: State<'_, AppContext>,
    profile_id: String,
    pid: u32,
    needs_human: bool,
) -> Result<(), String> {
    set_session_takeover_in(&app, &ctx, &profile_id, pid, needs_human).await
}

/// 切换运行中 CDP 会话的人工接管状态；远程监工台与桌面端共用，标记告警时触发 Webhook。
pub(crate) async fn set_session_takeover_in(
    app: &tauri::AppHandle,
    ctx: &AppContext,
    profile_id: &str,
    pid: u32,
    needs_human: bool,
) -> Result<(), String> {
    let mut sessions = ctx.sessions.sessions.lock().await;
    let session = sessions
        .get_mut(profile_id)
        .filter(|s| s.pid == pid && s.cdp_port.is_some())
        .ok_or_else(|| "会话已结束或已重新启动".to_string())?;
    if !matches!(session.child.try_wait(), Ok(None)) {
        return Err("会话已结束".to_string());
    }
    session.needs_human = needs_human;
    drop(sessions);
    record_profile_event(
        ctx,
        profile_id,
        if needs_human {
            "已标记为待人工接管".to_string()
        } else {
            "已解除人工接管".to_string()
        },
    );
    let _ = app.emit("local-api-state-changed", ());
    let profile_name = ctx
        .read(|state| {
            Ok(state
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .map(|profile| profile.name.clone())
                .unwrap_or_else(|| profile_id.to_string()))
        })
        .unwrap_or_else(|_| profile_id.to_string());
    team_sync::report_audit_event(
        ctx,
        "remote_takeover_toggled",
        Some(profile_id),
        serde_json::json!({
            "profileName": profile_name,
            "needsHuman": needs_human,
        }),
    );
    if needs_human {
        let alert = ctx
            .read(|state| {
                if !state.webhook.enabled {
                    return Ok(None);
                }
                let name = state
                    .profiles
                    .iter()
                    .find(|profile| profile.id == profile_id)
                    .map(|profile| profile.name.clone())
                    .unwrap_or_else(|| profile_id.to_string());
                let link = remote_console::alert_link(state, profile_id);
                Ok(Some((name, link, state.webhook.clone())))
            })
            .ok()
            .flatten();
        if let Some((name, link, _config)) = alert {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = webhook::send_alert(
                    &handle,
                    "需要人工接管",
                    &format!("环境「{name}」被标记为需要人工接管，请尽快登录远程监工台处理。"),
                    &link,
                )
                .await;
            });
        }
    }
    Ok(())
}

fn record_profile_event(ctx: &AppContext, profile_id: &str, message: String) {
    let _ = ctx.change(|state| {
        if let Some(profile) = state.profiles.iter_mut().find(|p| p.id == profile_id) {
            profile
                .recent_events
                .insert(0, format!("{} {message}", local_timestamp()));
            profile.recent_events.truncate(20);
        }
        Ok(())
    });
}

/// 向运行中的 `agent` 会话注入 Cookie；未显式传入时使用档案已存 Cookie 与起始网址。
pub(crate) async fn inject_profile_cookies_in(
    ctx: &AppContext,
    profile_id: &str,
    cookies: Option<&str>,
    url: Option<&str>,
) -> Result<usize, String> {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    let (raw, default_url, profile_name) = ctx.read(|state| {
        let profile = state
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        let raw = cookies
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| profile.cookies.clone());
        if raw.trim().is_empty() {
            return Err("该环境尚未保存 Cookie，请先粘贴 Cookie 后再注入".to_string());
        }
        let default_url = url
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| profile.start_url.clone());
        Ok((raw, default_url, profile.name.clone()))
    })?;
    let port = launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    let count = cdp::inject_cookies_text(port, &raw, &default_url).await?;
    record_profile_event(
        ctx,
        profile_id,
        format!("已向运行中窗口注入 {count} 条 Cookie"),
    );
    team_sync::report_audit_event(
        ctx,
        "cookie_injected",
        Some(profile_id),
        serde_json::json!({
            "profileName": profile_name,
            "count": count,
        }),
    );
    Ok(count)
}

/// 导出运行中 `agent` 会话的 Cookie；`save=true` 时同步写回档案并持久化。
pub(crate) async fn export_profile_cookies_in(
    ctx: &AppContext,
    profile_id: &str,
    save: bool,
) -> Result<serde_json::Value, String> {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    team_sync::ensure_cookie_export_allowed_async(ctx).await?;
    let profile_name = ctx.read(|state| {
        state
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .map(|p| p.name.clone())
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })?;
    let port = launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    let profile_dir = ctx.data_dir.join("profiles").join(profile_id);
    let expect_persisted = [
        profile_dir.join("Default/Network/Cookies"),
        profile_dir.join("Default/Cookies"),
    ]
    .iter()
    .any(|path| std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0));
    let json_text = cdp::export_cookies_with_readiness(port, expect_persisted).await?;
    let count = cdp::count_exported_cookies(&json_text);
    let parsed: serde_json::Value =
        serde_json::from_str(&json_text).unwrap_or_else(|_| serde_json::Value::Array(Vec::new()));
    let mut saved = false;
    if save {
        let text = json_text.clone();
        ctx.change(|state| {
            let profile = state
                .profiles
                .iter_mut()
                .find(|p| p.id == profile_id)
                .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
            profile.cookies = text;
            Ok(())
        })?;
        saved = true;
        record_profile_event(
            ctx,
            profile_id,
            format!("已从运行中窗口导出并保存 {count} 条 Cookie"),
        );
    }
    team_sync::report_audit_event(
        ctx,
        "cookie_exported",
        Some(profile_id),
        serde_json::json!({
            "profileName": profile_name,
            "savedToProfile": saved,
            "count": count,
        }),
    );
    Ok(serde_json::json!({
        "profileId": profile_id,
        "count": count,
        "cookiesJson": json_text,
        "cookies": parsed,
        "saved": saved,
    }))
}

#[tauri::command]
async fn inject_profile_cookies(
    ctx: State<'_, AppContext>,
    profile_id: String,
    cookies: Option<String>,
    url: Option<String>,
) -> Result<usize, String> {
    inject_profile_cookies_in(&ctx, &profile_id, cookies.as_deref(), url.as_deref()).await
}

#[tauri::command]
async fn export_profile_cookies(
    ctx: State<'_, AppContext>,
    profile_id: String,
    save: bool,
) -> Result<serde_json::Value, String> {
    export_profile_cookies_in(&ctx, &profile_id, save).await
}

#[tauri::command]
async fn get_profile_cli_preview(
    ctx: State<'_, AppContext>,
    profile_id: String,
) -> Result<String, String> {
    ctx.read(|guard| {
        let prof = guard
            .profiles
            .iter()
            .find(|p| p.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        let exe = resolve_kernel_executable(&guard.settings.kernel_version).unwrap_or_else(|_| {
            resolve_kernel_root()
                .join(&guard.settings.kernel_version)
                .join(if cfg!(target_os = "windows") {
                    "chrome.exe"
                } else if cfg!(target_os = "macos") {
                    "Chromium.app/Contents/MacOS/Chromium"
                } else {
                    "chrome"
                })
        });
        let proxy_opt = prof
            .proxy_id
            .as_ref()
            .and_then(|pid| guard.proxies.iter().find(|x| &x.id == pid));
        let last_check = proxy_opt.and_then(|px| px.last_check.as_ref());
        let effective_prof = resolve_effective_profile_with_proxy(prof, proxy_opt, last_check);
        let user_data_dir = ctx.data_dir.join("profiles").join(&effective_prof.id);
        let mut ext_paths = resolve_profile_extension_paths(
            &effective_prof.platform,
            &effective_prof.group,
            &effective_prof.extension_ids,
            &guard.extensions,
        );
        if cfg!(any(target_os = "linux", target_os = "macos"))
            && kernel_may_have_scaled_canvas_metrics(&guard.settings.kernel_version)
        {
            let canvas_fix = ensure_internal_canvas_extension(&ctx.data_dir)
                .map_err(|e| format!("准备内置扩展失败: {e}"))?;
            ext_paths.push(canvas_fix.to_string_lossy().into_owned());
        }
        let bridge_hint = effective_prof.proxy_id.as_ref().map(|_| 18100);
        let cdp_hint = if effective_prof.default_mode == "agent" {
            Some(19200)
        } else {
            None
        };
        Ok(format_cli_preview(
            &exe,
            &effective_prof,
            &guard.settings,
            &user_data_dir,
            bridge_hint,
            cdp_hint,
            &ext_paths,
        ))
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProxyInput {
    pub label: String,
    pub proxy_type: String,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
    pub expected_country: Option<String>,
    #[serde(default)]
    pub relay: Option<crate::proxy_relay::RelayInput>,
    #[serde(default)]
    pub remove_relay: Option<bool>,
}

#[tauri::command]
async fn create_proxy(
    ctx: State<'_, AppContext>,
    input: CreateProxyInput,
) -> Result<ProxyView, String> {
    team_sync::ensure_proxy_manage_allowed_async(&ctx).await?;
    let proxy = proxy_from_input(format!("px-{}", uuid::Uuid::new_v4()), input, None)?;
    ctx.change(|state| {
        let view = ProxyView::from(&proxy);
        state.proxies.push(proxy);
        Ok(view)
    })
}

fn valid_country_code(code: Option<&str>) -> Option<String> {
    let trimmed = code?.trim();
    if trimmed.len() == 2 && trimmed.bytes().all(|c| c.is_ascii_alphabetic()) {
        Some(trimmed.to_ascii_uppercase())
    } else {
        None
    }
}

fn default_proxy_label(proxy_type: &str, host: &str, country: Option<&str>) -> String {
    let base = format!("{} {}", proxy_type.trim().to_ascii_uppercase(), host.trim());
    match valid_country_code(country) {
        Some(cc) => format!("{cc} {base}"),
        None => base,
    }
}

fn is_bare_default_proxy_label(label: &str, proxy_type: &str, host: &str) -> bool {
    let trimmed = label.trim();
    let bare = default_proxy_label(proxy_type, host, None);
    trimmed.eq_ignore_ascii_case(&bare)
}

fn is_any_default_proxy_label(label: &str, proxy_type: &str, host: &str) -> bool {
    let trimmed = label.trim();
    if is_bare_default_proxy_label(trimmed, proxy_type, host) {
        return true;
    }
    let Some((prefix, rest)) = trimmed.split_once(char::is_whitespace) else {
        return false;
    };
    valid_country_code(Some(prefix)).is_some()
        && is_bare_default_proxy_label(rest.trim_start(), proxy_type, host)
}

fn upgrade_default_proxy_labels(proxies: &mut [ProxyConfig]) -> bool {
    let mut changed = false;
    for px in proxies.iter_mut() {
        if is_bare_default_proxy_label(&px.label, &px.proxy_type, &px.host) {
            if let Some(cc) = px
                .last_check
                .as_ref()
                .and_then(|c| valid_country_code(c.country.as_deref()))
            {
                let upgraded = default_proxy_label(&px.proxy_type, &px.host, Some(&cc));
                if px.label != upgraded {
                    px.label = upgraded;
                    changed = true;
                }
            }
        }
    }
    changed
}

fn proxy_from_input(
    id: String,
    input: CreateProxyInput,
    previous: Option<&ProxyConfig>,
) -> Result<ProxyConfig, String> {
    let proxy_type = input.proxy_type.to_ascii_lowercase();
    let host = input.host.trim();
    let previous_relay = previous.and_then(|p| p.relay.clone());
    let mut relay_cfg = previous_relay.clone();
    if input.remove_relay == Some(true) {
        relay_cfg = None;
    }
    if let Some(relay_input) = input.relay {
        let exit_mode = relay_input
            .exit_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| previous_relay.as_ref().map(|r| r.exit_mode.clone()))
            .unwrap_or_else(crate::proxy_relay::default_exit_mode);
        if !matches!(exit_mode.as_str(), "relay" | "chain") {
            return Err("Relay 出口模式仅支持 relay 或 chain".to_string());
        }
        let existing_primary = relay_cfg.as_ref().map(|r| r.primary.clone());
        let existing_backup = relay_cfg.as_ref().and_then(|r| r.backup.clone());
        let primary = match relay_input
            .primary_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(uri) => crate::proxy_relay::normalize_relay_node(
                relay_input.primary_name.as_deref(),
                uri,
            )?,
            None => existing_primary
                .ok_or_else(|| "启用 Relay 时需要填写主 Relay 的 VLESS + Reality URI".to_string())?,
        };
        let backup = match relay_input.backup_uri.as_deref().map(str::trim) {
            Some("") => None,
            Some(uri) => Some(crate::proxy_relay::normalize_relay_node(
                relay_input.backup_name.as_deref(),
                uri,
            )?),
            None => existing_backup,
        };
        relay_cfg = Some(crate::proxy_relay::ProxyRelayConfig {
            primary,
            backup,
            exit_mode,
        });
    }

    if let Some(relay) = relay_cfg.as_ref() {
        crate::proxy_relay::validate_relay_config(
            relay,
            &relay.exit_mode,
            &proxy_type,
            host,
            input.port,
        )?;
    } else {
        if host.is_empty() || input.port == 0 {
            return Err("代理主机和端口不能为空".to_string());
        }
        if !matches!(proxy_type.as_str(), "http" | "socks5") {
            return Err("代理协议须为 HTTP 或 SOCKS5".to_string());
        }
    }
    if !host.is_empty()
        && host
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "/\\@?#".contains(c))
    {
        return Err("代理主机只需填写域名或 IP 地址".to_string());
    }
    let country = input
        .expected_country
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if !country.is_empty()
        && (country.len() != 2 || !country.bytes().all(|c| c.is_ascii_alphabetic()))
    {
        return Err("期望国家请填写两位字母代码".to_string());
    }
    let mut proxy = ProxyConfig {
        id,
        label: String::new(),
        proxy_type,
        host: host.to_string(),
        port: input.port,
        username: input.username.unwrap_or_default().trim().to_string(),
        password: input.password.unwrap_or_else(|| {
            previous
                .map(|proxy| proxy.password.clone())
                .unwrap_or_default()
        }),
        expected_country: country,
        last_check: None,
        relay: relay_cfg,
    };
    if let Some(old) = previous.filter(|old| same_probe_target(old, &proxy)) {
        proxy.last_check = old.last_check.clone();
    }
    let trimmed_label = input.label.trim();
    proxy.label = if trimmed_label.is_empty() {
        let cached_country = proxy
            .last_check
            .as_ref()
            .and_then(|c| valid_country_code(c.country.as_deref()));
        let label_country = valid_country_code(Some(&proxy.expected_country)).or(cached_country);
        if let Some(relay) = proxy.relay.as_ref() {
            if proxy.proxy_type == "direct" {
                let name = if relay.primary.name.trim().is_empty() {
                    "RELAY DIRECT".to_string()
                } else {
                    format!("RELAY {}", relay.primary.name.trim())
                };
                format!("{name} {}", relay.primary.server)
                    .trim()
                    .to_string()
            } else {
                default_proxy_label(&proxy.proxy_type, &proxy.host, label_country.as_deref())
            }
        } else {
            default_proxy_label(&proxy.proxy_type, &proxy.host, label_country.as_deref())
        }
    } else {
        trimmed_label.to_string()
    };
    Ok(proxy)
}

fn same_probe_target(a: &ProxyConfig, b: &ProxyConfig) -> bool {
    a.id == b.id
        && a.proxy_type == b.proxy_type
        && a.host == b.host
        && a.port == b.port
        && a.username == b.username
        && a.password == b.password
        && a.expected_country == b.expected_country
        && a.relay == b.relay
}

fn update_cached_check(
    proxies: &mut [ProxyConfig],
    tested: &ProxyConfig,
    result: IpCheckResult,
) -> bool {
    let Some(current) = proxies
        .iter_mut()
        .find(|proxy| same_probe_target(proxy, tested))
    else {
        return false;
    };
    let started =
        |check: &IpCheckResult| chrono::DateTime::parse_from_rfc3339(&check.checked_at).ok();
    if current
        .last_check
        .as_ref()
        .is_none_or(|check| started(check) <= started(&result))
    {
        if let Some(cc) = valid_country_code(result.country.as_deref()) {
            if is_any_default_proxy_label(&current.label, &current.proxy_type, &current.host) {
                current.label =
                    default_proxy_label(&current.proxy_type, &current.host, Some(&cc));
            }
        }
        current.last_check = Some(result);
    }
    true
}

#[tauri::command]
async fn update_proxy(
    ctx: State<'_, AppContext>,
    proxy_id: String,
    input: CreateProxyInput,
) -> Result<ProxyView, String> {
    team_sync::ensure_proxy_manage_allowed_async(&ctx).await?;
    ctx.change(|state| {
        let slot = state
            .proxies
            .iter_mut()
            .find(|p| p.id == proxy_id)
            .ok_or_else(|| format!("找不到代理: {proxy_id}"))?;
        *slot = proxy_from_input(proxy_id.clone(), input, Some(slot))?;
        if slot.relay.is_some()
            && state
                .k30_default_edge_proxy
                .as_ref()
                .is_some_and(|default| default.source == "proxy" && default.id == proxy_id)
        {
            state.k30_default_edge_proxy = None;
        }
        Ok(ProxyView::from(&*slot))
    })
}

#[tauri::command]
async fn delete_proxy(ctx: State<'_, AppContext>, proxy_id: String) -> Result<(), String> {
    team_sync::ensure_proxy_manage_allowed_async(&ctx).await?;
    ctx.change(|state| {
        state.proxies.retain(|p| p.id != proxy_id);
        for profile in &mut state.profiles {
            if profile.proxy_id.as_deref() == Some(&proxy_id) {
                profile.proxy_id = None;
            }
        }
        if state
            .k30_default_edge_proxy
            .as_ref()
            .is_some_and(|default| default.source == "proxy" && default.id == proxy_id)
        {
            state.k30_default_edge_proxy = None;
        }
        Ok(())
    })
}

#[tauri::command]
async fn test_proxy(ctx: State<'_, AppContext>, proxy_id: String) -> Result<IpCheckResult, String> {
    test_proxy_in(&ctx, proxy_id).await
}

async fn test_proxy_in(ctx: &AppContext, proxy_id: String) -> Result<IpCheckResult, String> {
    let proxy = ctx.read(|state| {
        state
            .proxies
            .iter()
            .find(|p| p.id == proxy_id)
            .cloned()
            .ok_or_else(|| format!("找不到代理: {proxy_id}"))
    })?;

    let mut result = check_proxy_ip(&proxy).await;

    ctx.change(|state| {
        if result.ok {
            result.conflicts = crate::k30::probe_store::detect_browser_conflicts(
                state,
                &proxy_id,
                result.exit_ip.as_deref(),
            );
        }
        if !update_cached_check(&mut state.proxies, &proxy, result.clone()) {
            return Err("代理配置已变更，请重新测活".to_string());
        }
        if result.ok {
            if let Some(updated_proxy) = state.proxies.iter().find(|p| p.id == proxy_id).cloned() {
                for profile in &mut state.profiles {
                    if profile.proxy_id.as_deref() == Some(proxy_id.as_str()) {
                        align_profile_with_proxy(profile, &updated_proxy, false, false);
                    }
                }
            }
        }
        Ok(result)
    })
}

#[tauri::command]
async fn list_extensions(ctx: State<'_, AppContext>) -> Result<Vec<ExtensionItem>, String> {
    ctx.change(|state| {
        scan_data_extensions(&ctx.data_dir, &mut state.extensions);
        Ok(state.extensions.clone())
    })
}

#[tauri::command]
async fn import_extension_dir(
    ctx: State<'_, AppContext>,
    dir_path: String,
    scope: Option<String>,
) -> Result<ExtensionItem, String> {
    let trimmed = dir_path.trim().trim_matches('"').to_string();
    let path = PathBuf::from(&trimmed);
    let (name, version, description) = inspect_extension_dir(&path)?;
    let item = ExtensionItem {
        id: format!("ext-{}", &uuid::Uuid::new_v4().to_string()[..8]),
        name,
        version,
        description,
        path: trimmed,
        scope: scope.unwrap_or_else(|| "ALL".to_string()),
        enabled: true,
    };
    ctx.change(|state| {
        state.extensions.push(item.clone());
        Ok(item)
    })
}

#[tauri::command]
async fn update_extension_scope(
    ctx: State<'_, AppContext>,
    ext_id: String,
    scope: String,
    enabled: bool,
) -> Result<ExtensionItem, String> {
    ctx.change(|state| {
        let ext = state
            .extensions
            .iter_mut()
            .find(|e| e.id == ext_id)
            .ok_or_else(|| format!("找不到扩展: {ext_id}"))?;
        ext.scope = scope;
        ext.enabled = enabled;
        Ok(ext.clone())
    })
}

#[tauri::command]
async fn delete_extension(ctx: State<'_, AppContext>, ext_id: String) -> Result<(), String> {
    ctx.change(|state| {
        state.extensions.retain(|e| e.id != ext_id);
        for profile in &mut state.profiles {
            profile.extension_ids.retain(|id| id != &ext_id);
        }
        Ok(())
    })
}

#[tauri::command]
async fn list_kernels() -> Result<Vec<KernelInfo>, String> {
    Ok(kernel_list())
}

#[tauri::command]
async fn open_data_dir(ctx: State<'_, AppContext>) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&ctx.data_dir)
            .spawn()
            .map_err(|e| format!("打开目录失败: {e}"))?;
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(opener)
            .arg(&ctx.data_dir)
            .spawn()
            .map_err(|e| format!("打开目录失败: {e}"))?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    return Err("当前平台不支持打开数据目录".to_string());
    #[allow(unreachable_code)]
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = resolve_data_dir();
    logging::install_panic_hook();
    logging::init(&data_dir, "info");
    logging::info(
        "app",
        "startup",
        serde_json::json!({"version": env!("CARGO_PKG_VERSION")}),
    );
    let persisted = load_state(&data_dir)
        .and_then(|state| {
            recover_pending_profile_dirs(&data_dir, &state)?;
            Ok(state)
        })
        .map_err(|error| format!("读取本地数据失败：{error}"));
    match &persisted {
        Ok(state) => logging::info(
            "app",
            "state_loaded",
            serde_json::json!({
                "profiles": state.profiles.len(),
                "proxies": state.proxies.len(),
                "k30Hosts": state.k30_hosts.len(),
            }),
        ),
        Err(error) => logging::error(
            "app",
            "state_load_failed",
            serde_json::json!({"error": logging::redact_text(error)}),
        ),
    }
    let team = Arc::new(team_sync::TeamRuntime::default());
    if let Ok(state) = persisted.as_ref() {
        team.hydrate_dirty_profiles(&state.team.dirty_profile_ids);
        team.hydrate_applied_metadata(&state.team.applied_profile_metadata);
    }
    let context = AppContext {
        data_dir,
        persisted: Arc::new(Mutex::new(persisted)),
        sessions: SessionManager::default(),
        profile_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
        local_api: local_api::Controller::default(),
        remote_console: remote_console::Controller::default(),
        relay: relay::Controller::default(),
        local_team_server: local_team_server::Controller::default(),
        team,
    };

    let app = tauri::Builder::default()
        .manage(context)
        .manage(cookie_bot::CookieBotManager::default())
        .setup(|app| {
            logging::info("app", "setup", serde_json::json!({}));
            updates::cleanup_stale_temp_installers();
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move { local_api::start(&handle) });
            let remote_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                remote_console::start_if_enabled(remote_handle).await
            });
            let relay_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move { relay::start_if_enabled(relay_handle).await });
            let local_team_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                local_team_server::start_if_enabled(local_team_handle).await
            });
            let reap_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let ctx = reap_handle.state::<AppContext>();
                    reap_and_finalize_sessions(&ctx).await;
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_app_state,
            save_settings,
            create_group,
            delete_group,
            create_profile,
            update_profile,
            clone_profile,
            delete_profile,
            delete_profiles,
            launch_profile,
            close_profile,
            list_running,
            list_session_tabs,
            get_profile_cli_preview,
            create_proxy,
            update_proxy,
            delete_proxy,
            test_proxy,
            list_extensions,
            folder_picker::choose_extension_folder,
            folder_picker::choose_media_files,
            import_extension_dir,
            update_extension_scope,
            delete_extension,
            list_kernels,
            open_data_dir,
            updates::get_app_version,
            updates::check_app_update,
            updates::install_app_update,
            updates::open_app_release,
            local_api::get_local_api,
            local_api::configure_local_api,
            local_api::rotate_local_api_token,
            local_api::check_local_api,
            set_session_takeover,
            inject_profile_cookies,
            export_profile_cookies,
            cookie_bot::start_cookie_bot,
            cookie_bot::get_cookie_bot_status,
            cookie_bot::stop_cookie_bot,
            team_sync::commands::get_team_status,
            team_sync::commands::team_probe_server,
            team_sync::commands::team_bootstrap,
            team_sync::commands::team_login,
            team_sync::commands::team_logout,
            team_sync::commands::team_generate_vault_key,
            team_sync::commands::team_set_vault_key,
            team_sync::commands::team_sync_pull,
            team_sync::commands::team_sync_all,
            team_sync::commands::team_create_invite_code,
            team_sync::commands::team_accept_invite_code,
            team_sync::commands::team_share_profiles,
            team_sync::commands::team_unshare_resource,
            team_sync::commands::team_push_profile,
            team_sync::resources::team_list_resources,
            team_sync::resources::team_publish_resource,
            team_sync::resources::team_sync_resources,
            team_sync::resources::team_preview_batch,
            team_sync::resources::team_republish_group,
            team_sync::devices::team_get_own_device,
            team_sync::devices::team_request_device,
            team_sync::devices::team_list_devices,
            team_sync::devices::team_approve_device,
            team_sync::commands::team_list_members,
            team_sync::commands::team_create_member,
            team_sync::commands::team_update_member,
            team_sync::commands::team_list_locks,
            team_sync::commands::team_force_unlock,
        team_sync::commands::team_snapshot_conflicts,
        team_sync::commands::team_resolve_snapshot_conflict,
            team_sync::commands::team_list_audit_logs,
            team_hub::team_hub_overview,
            team_hub::team_send_hub_message,
            team_hub::team_upload_hub_media,
            team_hub::team_create_hub_post,
            team_hub::team_update_hub_post_status,
            team_hub::team_delete_hub_post,
            team_hub::team_download_hub_media,
            team_hub::team_purge_published_media,
            remote_console::get_remote_console,
            remote_console::save_remote_console,
            remote_console::rotate_remote_console_token,
            remote_console::list_network_addresses,
            remote_console::get_webhook_config,
            remote_console::save_webhook_config,
            remote_console::test_webhook,
            relay::get_relay_status,
            relay::save_relay_config,
            local_team_server::get_local_team_server,
            local_team_server::save_local_team_server,
            hygiene::inspect_environment_health,
            hygiene::clean_environment_hygiene,
            check_profile_consistency,
            get_profile_guardrails,
            save_profile_guardrails,
            reset_profile_cooldown,
            k30::commands::k30_list_hosts,
            k30::commands::k30_list_relay_hosts,
            k30::commands::k30_save_host,
            k30::commands::k30_delete_host,
            k30::commands::k30_host_overview,
            k30::commands::k30_list_images,
            k30::commands::k30_list_adi,
            k30::commands::k30_list_instances,
            k30::commands::k30_create_instance,
            k30::commands::k30_clone_instance,
            k30::commands::k30_instance_action,
            k30::commands::k30_adb_info,
            k30::commands::k30_screenshot,
            k30::commands::k30_proxy_get,
            k30::commands::k30_proxy_set,
            k30::commands::k30_proxy_set_from_xiya,
            k30::commands::k30_proxy_probe_egress,
            k30::commands::k30_proxy_stop,
            k30::commands::k30_proxy_switch_from_legacy,
            k30::commands::k30_control_forward,
            k30::commands::k30_exec_shell,
            k30::commands::k30_relay_input,
            k30::commands::k30_gps_inject,
            k30::commands::k30_install_apk_batch,
            k30::commands::k30_upload_file_batch,
            k30::commands::k30_update_user_prop,
            k30::commands::k30_open_stream_session,
            k30::commands::k30_close_stream_session,
            k30::commands::k30_list_stream_sessions,
            k30::commands::k30_stream_relay_rtt,
            k30::vpn::k30_fetch_subscription,
            k30::vpn::k30_fetch_subscription_meta,
            k30::vpn::k30_list_vpn_nodes,
            k30::vpn::k30_save_vpn_nodes,
            k30::vpn::k30_delete_vpn_node,
            k30::vpn::k30_list_vpn_subscriptions,
            k30::vpn::k30_save_vpn_subscription,
            k30::vpn::k30_delete_vpn_subscription,
            k30::vpn::k30_test_vpn_nodes,
            k30::vpn::k30_get_global_default_proxy,
            k30::vpn::k30_set_global_default_proxy,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Xiya Browser tauri application");

    let exit_sync_started = AtomicBool::new(false);
    app.run(move |app_handle, event| match event {
        RunEvent::ExitRequested { api, .. } => {
            let ctx = app_handle.state::<AppContext>();
            let auto_close = ctx
                .read(|state| Ok(state.settings.auto_close_idle))
                .unwrap_or(true);
            if auto_close && !exit_sync_started.swap(true, Ordering::SeqCst) {
                api.prevent_exit();
                let handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    let ctx = handle.state::<AppContext>();
                    session_lifecycle::upload_and_close_all_sessions(&ctx).await;
                    handle.exit(0);
                });
            }
        }
        RunEvent::Exit => {
            let ctx = app_handle.state::<AppContext>();
            logging::info("app", "exit", serde_json::json!({}));
            ctx.local_api.stop();
            ctx.remote_console.stop();
            ctx.relay.stop();
            ctx.local_team_server.stop();
            if !exit_sync_started.load(Ordering::SeqCst) {
                let auto_close = ctx
                    .read(|state| Ok(state.settings.auto_close_idle))
                    .unwrap_or(true);
                if auto_close {
                    shutdown_all_sessions_blocking(&ctx.sessions);
                }
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_initialization_requires_an_agent_session_with_a_ready_endpoint() {
        let endpoint = "ws://127.0.0.1:9222/devtools/browser/test";
        let mut view = RunningSessionView {
            profile_id: "profile-test".into(),
            mode: "manual".into(),
            pid: 1,
            cdp_port: Some(9222),
            ws_endpoint: Some(endpoint.into()),
            bridge_port: None,
            started_at: String::new(),
            needs_human: false,
        };
        assert_eq!(search_initialization_endpoint(&view), None);

        view.mode = "agent".into();
        assert_eq!(
            search_initialization_endpoint(&view),
            Some((9222, endpoint))
        );
        view.ws_endpoint = None;
        assert_eq!(search_initialization_endpoint(&view), None);

        view.ws_endpoint = Some(endpoint.into());
        view.cdp_port = None;
        assert_eq!(search_initialization_endpoint(&view), None);
    }

    fn proxy_input(label: &str, host: &str, password: Option<&str>) -> CreateProxyInput {
        CreateProxyInput {
            label: label.into(),
            proxy_type: "http".into(),
            host: host.into(),
            port: 8080,
            username: Some("operator".into()),
            password: password.map(String::from),
            expected_country: Some("JP".into()),
            relay: None,
            remove_relay: None,
        }
    }

    fn check_at(checked_at: &str) -> IpCheckResult {
        IpCheckResult {
            ok: true,
            exit_ip: Some("192.0.2.1".into()),
            country: Some("JP".into()),
            timezone: Some("Asia/Tokyo".into()),
            latitude: None,
            longitude: None,
            latency_ms: 10,
            checked_at: checked_at.into(),
            error: None,
            ..Default::default()
        }
    }

    #[test]
    fn proxy_relabel_retains_password_and_cache_while_endpoint_edit_invalidates_cache() {
        let mut original = proxy_from_input(
            "px-test".into(),
            proxy_input("原节点", "example.test", Some("test-only")),
            None,
        )
        .unwrap();
        original.last_check = Some(check_at("2026-12-09T06:01:00Z"));
        let relabeled = proxy_from_input(
            original.id.clone(),
            proxy_input("新名称", "example.test", None),
            Some(&original),
        )
        .unwrap();
        assert_eq!(relabeled.password, original.password);
        assert!(relabeled.last_check.is_some());

        let edited = proxy_from_input(
            original.id.clone(),
            proxy_input("新名称", "new.example.test", Some("")),
            Some(&relabeled),
        )
        .unwrap();
        assert!(edited.password.is_empty());
        assert!(edited.last_check.is_none());
        let mut proxies = [edited];
        assert!(!update_cached_check(
            &mut proxies,
            &original,
            check_at("2026-12-09T06:02:00Z")
        ));
        assert!(proxies[0].last_check.is_none());
    }

    #[test]
    fn late_older_probe_leaves_newer_cached_result_intact() {
        let tested = proxy_from_input(
            "px-test".into(),
            proxy_input("节点", "example.test", None),
            None,
        )
        .unwrap();
        let mut proxies = [tested.clone()];
        let newest = "2026-12-09T06:01:00Z";
        assert!(update_cached_check(&mut proxies, &tested, check_at(newest)));
        assert!(update_cached_check(
            &mut proxies,
            &tested,
            check_at("2026-12-09T06:00:59Z")
        ));
        assert_eq!(proxies[0].last_check.as_ref().unwrap().checked_at, newest);
    }

    fn check_with_country(checked_at: &str, country: Option<&str>) -> IpCheckResult {
        IpCheckResult {
            ok: true,
            exit_ip: Some("192.0.2.1".into()),
            country: country.map(String::from),
            timezone: Some("Asia/Tokyo".into()),
            latitude: None,
            longitude: None,
            latency_ms: 12,
            checked_at: checked_at.into(),
            error: None,
            ..Default::default()
        }
    }

    #[test]
    fn proxy_from_input_applies_country_prefix_for_blank_label_and_keeps_custom_label() {
        let mut with_expected = proxy_input("", "example.test", None);
        with_expected.proxy_type = "socks5".into();
        with_expected.expected_country = Some("jp".into());
        let created = proxy_from_input("px-1".into(), with_expected, None).unwrap();
        assert_eq!(created.label, "JP SOCKS5 example.test");

        let mut bare_input = proxy_input("  ", "198.51.100.12", None);
        bare_input.proxy_type = "socks5".into();
        bare_input.expected_country = None;
        let mut bare = proxy_from_input("px-2".into(), bare_input, None).unwrap();
        assert_eq!(bare.label, "SOCKS5 198.51.100.12");

        bare.last_check = Some(check_with_country("2026-12-12T01:00:00Z", Some("vn")));
        let mut blank_reedit = proxy_input("", "198.51.100.12", None);
        blank_reedit.proxy_type = "socks5".into();
        blank_reedit.expected_country = None;
        let reedited = proxy_from_input("px-2".into(), blank_reedit, Some(&bare)).unwrap();
        assert_eq!(reedited.label, "VN SOCKS5 198.51.100.12");

        let mut custom_input = proxy_input("日本主号", "198.51.100.12", None);
        custom_input.proxy_type = "socks5".into();
        let custom = proxy_from_input("px-2".into(), custom_input, Some(&bare)).unwrap();
        assert_eq!(custom.label, "日本主号");
    }

    #[test]
    fn update_cached_check_updates_default_labels_and_preserves_custom_labels() {
        let mut bare_input = proxy_input("", "198.51.100.12", None);
        bare_input.proxy_type = "socks5".into();
        bare_input.expected_country = None;
        let bare = proxy_from_input("px-bare".into(), bare_input, None).unwrap();

        let mut custom_input = proxy_input("原节点", "203.0.113.45", None);
        custom_input.proxy_type = "socks5".into();
        custom_input.expected_country = None;
        let custom = proxy_from_input("px-custom".into(), custom_input, None).unwrap();

        let mut custom_prefixed_input = proxy_input("JP 住宅01", "192.0.2.88", None);
        custom_prefixed_input.proxy_type = "http".into();
        custom_prefixed_input.expected_country = None;
        let custom_prefixed =
            proxy_from_input("px-custom-prefixed".into(), custom_prefixed_input, None).unwrap();

        let mut proxies = [bare.clone(), custom.clone(), custom_prefixed.clone()];

        assert!(update_cached_check(
            &mut proxies,
            &bare,
            check_with_country("2026-12-12T01:00:00Z", Some("jp"))
        ));
        assert_eq!(proxies[0].label, "JP SOCKS5 198.51.100.12");

        assert!(update_cached_check(
            &mut proxies,
            &bare,
            check_with_country("2026-12-12T02:00:00Z", Some("us"))
        ));
        assert_eq!(proxies[0].label, "US SOCKS5 198.51.100.12");

        // Late older probe must not revert label or newer check result
        assert!(update_cached_check(
            &mut proxies,
            &bare,
            check_with_country("2026-12-12T01:30:00Z", Some("de"))
        ));
        assert_eq!(proxies[0].label, "US SOCKS5 198.51.100.12");

        assert!(update_cached_check(
            &mut proxies,
            &custom,
            check_with_country("2026-12-12T02:00:00Z", Some("vn"))
        ));
        assert_eq!(proxies[1].label, "原节点");

        assert!(update_cached_check(
            &mut proxies,
            &custom_prefixed,
            check_with_country("2026-12-12T02:00:00Z", Some("vn"))
        ));
        assert_eq!(proxies[2].label, "JP 住宅01");
    }

    #[test]
    fn upgrade_default_proxy_labels_upgrades_bare_default_only() {
        let mut bare_input = proxy_input("", "198.51.100.12", None);
        bare_input.proxy_type = "socks5".into();
        bare_input.expected_country = None;
        let mut bare = proxy_from_input("px-1".into(), bare_input, None).unwrap();
        bare.last_check = Some(check_with_country("2026-12-12T01:00:00Z", Some("jp")));

        let mut already_prefixed_input = proxy_input("US SOCKS5 203.0.113.45", "203.0.113.45", None);
        already_prefixed_input.proxy_type = "socks5".into();
        already_prefixed_input.expected_country = None;
        let mut already_prefixed =
            proxy_from_input("px-2".into(), already_prefixed_input, None).unwrap();
        already_prefixed.last_check = Some(check_with_country("2026-12-12T01:00:00Z", Some("jp")));

        let mut custom_input = proxy_input("日本主号", "192.0.2.88", None);
        custom_input.expected_country = None;
        let mut custom = proxy_from_input("px-3".into(), custom_input, None).unwrap();
        custom.last_check = Some(check_with_country("2026-12-12T01:00:00Z", Some("jp")));

        let mut proxies = [bare, already_prefixed, custom];
        assert!(upgrade_default_proxy_labels(&mut proxies));
        assert_eq!(proxies[0].label, "JP SOCKS5 198.51.100.12");
        assert_eq!(proxies[1].label, "US SOCKS5 203.0.113.45");
        assert_eq!(proxies[2].label, "日本主号");
        assert!(!upgrade_default_proxy_labels(&mut proxies));
    }

    #[test]
    fn create_update_bind_and_self_heal_align_proxy_tz_locale() {
        let dir = std::env::temp_dir().join(format!("xiya-lib-tz-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let proxies = vec![
            ProxyConfig {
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
            },
            ProxyConfig {
                id: "px-vn".into(),
                label: "vn SOCKS5 14.1.2.3".into(),
                proxy_type: "socks5".into(),
                host: "14.1.2.3".into(),
                port: 1080,
                username: String::new(),
                password: String::new(),
                expected_country: String::new(),
                last_check: None,
                relay: None,
            },
            ProxyConfig {
                id: "px-th".into(),
                label: "th SOCKS5 49.1.2.3".into(),
                proxy_type: "socks5".into(),
                host: "49.1.2.3".into(),
                port: 1080,
                username: String::new(),
                password: String::new(),
                expected_country: String::new(),
                last_check: None,
                relay: None,
            },
        ];
        let ctx = AppContext {
            data_dir: dir.clone(),
            persisted: Arc::new(Mutex::new(Ok(PersistedState {
                groups: vec!["default".into()],
                proxies: proxies.clone(),
                ..Default::default()
            }))),
            sessions: SessionManager::default(),
            profile_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        };

        let make_input = |name: &str, proxy_id: &str| CreateProfileInput {
            name: name.into(),
            group: None,
            platform: None,
            window_color: None,
            tags: None,
            note: None,
            account_username: None,
            account_password: None,
            cookies: None,
            totp_secret: None,
            seed: None,
            os: None,
            os_version: None,
            brand: None,
            brand_version: None,
            user_agent: None,
            cpu_cores: None,
            device_memory: None,
            lang: Some("en-US".into()),
            accept_lang: Some("en-US,en".into()),
            timezone: Some("America/New_York".into()),
            auto_timezone_by_ip: Some(true),
            auto_lang_by_ip: Some(true),
            geolocation_mode: None,
            screen_width: None,
            screen_height: None,
            hardware_acceleration: None,
            proxy_id: Some(proxy_id.into()),
            extension_ids: None,
            start_url: None,
            default_mode: None,
            clear_on_close: None,
            disable_canvas_spoof: None,
            disable_webgl_spoof: None,
            disable_audio_spoof: None,
            disable_client_rects_spoof: None,
            disable_font_spoof: None,
            webgpu_policy: None,
            device_scale_factor: None,
            webrtc_policy: None,
            do_not_track: None,
            port_scan_protection: None,
            spoof_focus_visibility: None,
            custom_args: None,
        };

        let p_in = create_profile_in(&ctx, make_input("IN-1", "px-in")).unwrap();
        assert_eq!(p_in.timezone, "Asia/Kolkata");
        assert_eq!(p_in.lang, "en-IN");

        let p_vn = create_profile_in(&ctx, make_input("VN-1", "px-vn")).unwrap();
        assert_eq!(p_vn.timezone, "Asia/Ho_Chi_Minh");
        assert_eq!(p_vn.lang, "vi-VN");

        let p_th = create_profile_in(&ctx, make_input("TH-1", "px-th")).unwrap();
        assert_eq!(p_th.timezone, "Asia/Bangkok");
        assert_eq!(p_th.lang, "th-TH");

        // Explicit non-default timezone is preserved.
        let mut custom_input = make_input("IN-Custom", "px-in");
        custom_input.timezone = Some("Asia/Tokyo".into());
        let p_custom = create_profile_in(&ctx, custom_input).unwrap();
        assert_eq!(p_custom.timezone, "Asia/Tokyo");

        // bind_proxy_in re-aligns timezone & lang.
        let rebound = bind_proxy_in(&ctx, &p_in.id, Some("px-vn".into())).unwrap();
        assert_eq!(rebound.timezone, "Asia/Ho_Chi_Minh");
        assert_eq!(rebound.lang, "vi-VN");

        // update_profile_in changing proxyId re-aligns timezone & lang.
        let mut updates = serde_json::Map::new();
        updates.insert("proxyId".into(), serde_json::json!("px-th"));
        let updated = update_profile_in(&ctx, p_in.id.clone(), updates).unwrap();
        assert_eq!(updated.timezone, "Asia/Bangkok");
        assert_eq!(updated.lang, "th-TH");

        // heal_unaligned_proxy_profiles fixes stale America/New_York & en-US on disk.
        let mut stale = p_in.clone();
        stale.proxy_id = Some("px-in".into());
        stale.timezone = "America/New_York".into();
        stale.lang = "en-US".into();
        stale.accept_lang = "en-US,en".into();
        let mut profiles = vec![stale];
        assert!(heal_unaligned_proxy_profiles(&mut profiles, &proxies));
        assert_eq!(profiles[0].timezone, "Asia/Kolkata");
        assert_eq!(profiles[0].lang, "en-IN");
        assert!(!heal_unaligned_proxy_profiles(&mut profiles, &proxies));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn launch_profile_in_with_search_reuses_agent_and_switches_manual_without_double_launch() {
        let dir = std::env::temp_dir().join(format!("xiya-mode-switch-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ctx = AppContext {
            data_dir: dir.clone(),
            persisted: Arc::new(Mutex::new(Ok(PersistedState::default()))),
            sessions: SessionManager::default(),
            profile_lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        };

        let p1 = create_profile_in(
            &ctx,
            CreateProfileInput {
                name: "Agent-Reuse".into(),
                group: None,
                platform: None,
                window_color: None,
                tags: None,
                note: None,
                account_username: None,
                account_password: None,
                cookies: None,
                totp_secret: None,
                seed: Some(210001),
                os: Some("windows".into()),
                os_version: None,
                brand: Some("Chrome".into()),
                brand_version: None,
                user_agent: None,
                cpu_cores: Some(8),
                device_memory: None,
                lang: Some("en-US".into()),
                accept_lang: Some("en-US,en".into()),
                timezone: Some("America/New_York".into()),
                auto_timezone_by_ip: Some(false),
                auto_lang_by_ip: Some(false),
                geolocation_mode: None,
                screen_width: None,
                screen_height: None,
                hardware_acceleration: None,
                proxy_id: None,
                extension_ids: None,
                start_url: None,
                default_mode: Some("agent".into()),
                clear_on_close: Some(false),
                disable_canvas_spoof: None,
                disable_webgl_spoof: None,
                disable_audio_spoof: None,
                disable_client_rects_spoof: None,
                disable_font_spoof: None,
                webgpu_policy: None,
                device_scale_factor: None,
                webrtc_policy: None,
                do_not_track: None,
                port_scan_protection: None,
                spoof_focus_visibility: None,
                custom_args: None,
            },
        )
        .unwrap();

        // Seed existing daily_launches = 1 and simulate an active "agent" session.
        ctx.change(|s| {
            let prof = s.profiles.iter_mut().find(|p| p.id == p1.id).unwrap();
            prof.action_ledger.daily_launches = 1;
            Ok(())
        })
        .unwrap();

        #[cfg(windows)]
        let child = {
            use std::os::windows::process::CommandExt;
            let mut cmd = std::process::Command::new("cmd");
            cmd.args(["/C", "ping 127.0.0.1 -n 15 >nul"]);
            cmd.creation_flags(0x0800_0000);
            cmd.spawn().expect("spawn mock agent session")
        };
        #[cfg(not(windows))]
        let child = std::process::Command::new("sleep")
            .arg("15")
            .spawn()
            .expect("spawn mock agent session");

        let mock_pid = child.id();
        {
            let mut guard = ctx.sessions.sessions.lock().await;
            guard.insert(
                p1.id.clone(),
                launcher::RunningSession {
                    profile_id: p1.id.clone(),
                    mode: "agent".to_string(),
                    pid: mock_pid,
                    cdp_port: Some(19222),
                    ws_endpoint: Some("ws://127.0.0.1:19222/devtools/browser/mock".to_string()),
                    bridge_port: None,
                    started_at: "2026-12-13T00:00:00Z".to_string(),
                    started_instant: std::time::Instant::now(),
                    needs_human: false,
                    clear_on_close: false,
                    user_data_dir: dir.join("mock-p1"),
                    child,
                    bridge: None,
                    emulation_guard: None,
                    resolved_geo: None,
                    cursor_pos: (0.0, 0.0),
                    spoof_focus: true,
                },
            );
        }

        let strict_err = launch_profile_in(&ctx, p1.id.clone(), Some("agent".into()))
            .await
            .expect_err("strict launch_profile_in without restart flag should reject active session");
        assert!(strict_err.contains("已在运行"), "{strict_err}");

        let reused = launch_profile_in_with_search(&ctx, p1.id.clone(), Some("agent".into()), true, false)
            .await
            .expect("already-running agent session should be reused when restart_if_running=true");
        assert_eq!(reused.pid, mock_pid);
        assert_eq!(reused.cdp_port, Some(19222));
        let launches_after_reuse = ctx
            .read(|s| Ok(s.profiles.iter().find(|p| p.id == p1.id).unwrap().action_ledger.daily_launches))
            .unwrap();
        assert_eq!(launches_after_reuse, 1, "reusing active session must not double-charge daily_launches");
        let _ = close_profile_in(&ctx, p1.id.clone()).await;

        // If bundled Chromium 148 exists, verify seamless switch from an active manual session -> agent
        // keeps daily_launches = 1 without double-charging guardrails.
        if crate::kernel::resolve_kernel_executable("148.0.7778.215").is_ok() {
            let p2 = create_profile_in(
                &ctx,
                CreateProfileInput {
                    name: "Manual-To-Agent".into(),
                    group: None,
                    platform: None,
                    window_color: None,
                    tags: None,
                    note: None,
                    account_username: None,
                    account_password: None,
                    cookies: None,
                    totp_secret: None,
                    seed: Some(210002),
                    os: Some("windows".into()),
                    os_version: None,
                    brand: Some("Chrome".into()),
                    brand_version: None,
                    user_agent: None,
                    cpu_cores: Some(8),
                    device_memory: None,
                    lang: Some("en-US".into()),
                    accept_lang: Some("en-US,en".into()),
                    timezone: Some("America/New_York".into()),
                    auto_timezone_by_ip: Some(false),
                    auto_lang_by_ip: Some(false),
                    geolocation_mode: None,
                    screen_width: None,
                    screen_height: None,
                    hardware_acceleration: None,
                    proxy_id: None,
                    extension_ids: None,
                    start_url: Some("about:blank".into()),
                    default_mode: Some("manual".into()),
                    clear_on_close: Some(false),
                    disable_canvas_spoof: None,
                    disable_webgl_spoof: None,
                    disable_audio_spoof: None,
                    disable_client_rects_spoof: None,
                    disable_font_spoof: None,
                    webgpu_policy: None,
                    device_scale_factor: None,
                    webrtc_policy: None,
                    do_not_track: None,
                    port_scan_protection: None,
                    spoof_focus_visibility: None,
                    custom_args: Some("--headless=new".into()),
                },
            )
            .unwrap();

            ctx.change(|s| {
                let prof = s.profiles.iter_mut().find(|p| p.id == p2.id).unwrap();
                prof.action_ledger.daily_launches = 1;
                Ok(())
            })
            .unwrap();

            #[cfg(windows)]
            let manual_child = {
                use std::os::windows::process::CommandExt;
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/C", "ping 127.0.0.1 -n 2 >nul"]);
                cmd.creation_flags(0x0800_0000);
                cmd.spawn().expect("spawn mock manual session")
            };
            #[cfg(not(windows))]
            let manual_child = std::process::Command::new("sleep")
                .arg("1")
                .spawn()
                .expect("spawn mock manual session");

            let manual_pid = manual_child.id();
            {
                let mut guard = ctx.sessions.sessions.lock().await;
                guard.insert(
                    p2.id.clone(),
                    launcher::RunningSession {
                        profile_id: p2.id.clone(),
                        mode: "manual".to_string(),
                        pid: manual_pid,
                        cdp_port: None,
                        ws_endpoint: None,
                        bridge_port: None,
                        started_at: "2026-12-13T00:00:00Z".to_string(),
                        started_instant: std::time::Instant::now(),
                        needs_human: false,
                        clear_on_close: false,
                        user_data_dir: dir.join("mock-p2"),
                        child: manual_child,
                        bridge: None,
                        emulation_guard: None,
                        resolved_geo: None,
                        cursor_pos: (0.0, 0.0),
                        spoof_focus: true,
                    },
                );
            }

            let switched_view = launch_profile_in_with_search(&ctx, p2.id.clone(), Some("agent".into()), true, false)
                .await
                .expect("should switch running manual session to agent seamlessly");
            assert_eq!(switched_view.mode, "agent");
            assert_ne!(switched_view.pid, manual_pid);
            assert!(switched_view.cdp_port.is_some());

            let launches_after_switch = ctx
                .read(|s| Ok(s.profiles.iter().find(|p| p.id == p2.id).unwrap().action_ledger.daily_launches))
                .unwrap();
            assert_eq!(launches_after_switch, 1, "mode switch must not double-charge daily_launches");
            let _ = close_profile_in(&ctx, p2.id.clone()).await;
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
