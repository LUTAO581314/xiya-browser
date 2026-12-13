//! Cookie Bot：本地「站点预热」与「登录态保活巡检」任务。
//!
//! 所有窗口均以 `agent`（CDP）模式**有头**启动，逐站导航并模拟浏览；
//! 巡检命中异常关键词时立即停止自动关闭并标记 `needs_human`，保留窗口供人工接管。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cdp::{self, CdpClient};
use crate::launcher::mark_session_needs_human;
use crate::inspection::{self, Status as InspectionStatus};
use crate::models::Profile;
use crate::AppContext;

pub const DEFAULT_SITES: [&str; 3] = [
    "https://www.wikipedia.org",
    "https://www.bbc.com",
    "https://www.amazon.com",
];
pub const DEFAULT_KEYWORDS: [&str; 5] =
    ["login", "signin", "captcha", "checkpoint", "verify"];

const MAX_PROFILES: usize = 20;
const MAX_SITES: usize = 10;
const MAX_KEYWORDS: usize = 20;
const MAX_LOG_LINES: usize = 200;
const MIN_DWELL_SECS: u64 = 3;
const MAX_DWELL_SECS: u64 = 300;
const MAX_HOLD_SECS: u64 = 300;
const DEFAULT_MIN_DWELL: u64 = 8;
const DEFAULT_MAX_DWELL: u64 = 20;
const DEFAULT_HOLD_SECS: u64 = 5;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieBotConfig {
    /// "warmup"（站点预热）| "keepalive"（登录态保活巡检）
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub profile_ids: Vec<String>,
    #[serde(default)]
    pub sites: Vec<String>,
    #[serde(default)]
    pub min_dwell_secs: Option<u64>,
    #[serde(default)]
    pub max_dwell_secs: Option<u64>,
    #[serde(default)]
    pub inspect_url: String,
    #[serde(default)]
    pub success_title: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub hold_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct ProfileSnapshot {
    pub id: String,
    pub name: String,
    pub start_url: String,
    pub custom_args: String,
}

#[derive(Debug, Clone)]
pub struct PlanProfile {
    pub id: String,
    pub name: String,
    pub start_url: String,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub mode: String,
    pub profiles: Vec<PlanProfile>,
    pub sites: Vec<String>,
    pub min_dwell: u64,
    pub max_dwell: u64,
    pub inspect_url: String,
    pub success_title: String,
    pub keywords: Vec<String>,
    pub hold_secs: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CookieBotTarget {
    pub profile_id: String,
    pub profile_name: String,
    /// pending | launching | visiting | waiting | done | needs_human | failed | cancelled
    pub state: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CookieBotStatus {
    pub running: bool,
    pub mode: String,
    pub started_at: Option<String>,
    pub current: Option<String>,
    pub cancel_requested: bool,
    pub targets: Vec<CookieBotTarget>,
    pub logs: Vec<String>,
}

#[derive(Default)]
pub struct CookieBotManager {
    inner: Mutex<Runtime>,
}

#[derive(Default)]
struct Runtime {
    status: CookieBotStatus,
    cancel: Option<Arc<AtomicBool>>,
}

impl CookieBotManager {
    fn snapshot(&self) -> CookieBotStatus {
        self.inner
            .lock()
            .map(|guard| guard.status.clone())
            .unwrap_or_default()
    }

    fn mutate(&self, change: impl FnOnce(&mut CookieBotStatus)) {
        if let Ok(mut guard) = self.inner.lock() {
            change(&mut guard.status);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProfileOutcome {
    Done {
        summary: String,
        kept_window: bool,
    },
    Inspected {
        status: InspectionStatus,
        kept_window: bool,
    },
    NeedsHuman,
    Cancelled,
}

fn push_log(status: &mut CookieBotStatus, message: impl AsRef<str>) {
    let line = format!(
        "{} {}",
        chrono::Local::now().format("%H:%M:%S"),
        message.as_ref()
    );
    status.logs.push(line);
    if status.logs.len() > MAX_LOG_LINES {
        let overflow = status.logs.len() - MAX_LOG_LINES;
        status.logs.drain(0..overflow);
    }
}

fn set_target(
    status: &mut CookieBotStatus,
    profile_id: &str,
    state: &str,
    detail: impl Into<String>,
) {
    if let Some(target) = status
        .targets
        .iter_mut()
        .find(|target| target.profile_id == profile_id)
    {
        target.state = state.to_string();
        target.detail = detail.into();
    }
}

/// 安全取消：运行中的目标统一落到 `cancelled`，已完成/待接管目标保持原状。
pub fn apply_cancel(status: &mut CookieBotStatus) {
    status.cancel_requested = true;
    status.running = false;
    status.current = None;
    for target in &mut status.targets {
        if matches!(
            target.state.as_str(),
            "pending" | "launching" | "visiting" | "waiting"
        ) {
            target.state = "cancelled".to_string();
            target.detail = "已安全取消并回收窗口".to_string();
        }
    }
    push_log(status, "任务已停止，运行中窗口已回收");
}

/// Cookie Bot 必须有头运行：自定义参数里出现 `--headless` 时直接拒绝该环境。
pub fn contains_headless(custom_args: &str) -> bool {
    custom_args.split_whitespace().any(|token| {
        let token = token.trim_matches(['"', '\'']);
        let lowered = token.to_ascii_lowercase();
        lowered == "--headless" || lowered.starts_with("--headless=")
    })
}

fn normalize_site(raw: &str) -> Result<String, String> {
    let site = raw.trim();
    if site.is_empty() {
        return Err("站点地址不能为空".to_string());
    }
    if !cdp::is_http_url(site) {
        return Err(format!(
            "站点「{site}」格式非法：必须是以 http:// 或 https:// 开头的完整地址"
        ));
    }
    Ok(site.to_string())
}

/// 校验并归一化前端提交的任务配置；所有错误信息均为中文，可直接回显。
pub fn validate_config(config: &CookieBotConfig, profiles: &[ProfileSnapshot]) -> Result<Plan, String> {
    let mode = config.mode.trim().to_lowercase();
    if mode != "warmup" && mode != "keepalive" {
        return Err("Cookie Bot 模式仅支持 warmup 或 keepalive".to_string());
    }

    let mut ids: Vec<String> = Vec::new();
    for raw in &config.profile_ids {
        let id = raw.trim();
        if id.is_empty() || ids.iter().any(|existing| existing == id) {
            continue;
        }
        ids.push(id.to_string());
    }
    if ids.is_empty() {
        return Err("请至少选择一个环境".to_string());
    }
    if ids.len() > MAX_PROFILES {
        return Err(format!("一次最多选择 {MAX_PROFILES} 个环境"));
    }

    let mut selected = Vec::new();
    for id in &ids {
        let snapshot = profiles
            .iter()
            .find(|profile| &profile.id == id)
            .ok_or_else(|| format!("找不到环境: {id}"))?;
        if contains_headless(&snapshot.custom_args) {
            return Err(format!(
                "环境「{}」包含 --headless 自定义参数：Cookie Bot 必须有头运行，请先移除该参数",
                snapshot.name
            ));
        }
        selected.push(PlanProfile {
            id: snapshot.id.clone(),
            name: snapshot.name.clone(),
            start_url: snapshot.start_url.trim().to_string(),
        });
    }

    let min_dwell = config.min_dwell_secs.unwrap_or(DEFAULT_MIN_DWELL);
    let max_dwell = config.max_dwell_secs.unwrap_or(DEFAULT_MAX_DWELL);
    if !(MIN_DWELL_SECS..=MAX_DWELL_SECS).contains(&min_dwell)
        || !(MIN_DWELL_SECS..=MAX_DWELL_SECS).contains(&max_dwell)
        || min_dwell > max_dwell
    {
        return Err(format!(
            "每站停留秒数必须在 {MIN_DWELL_SECS}–{MAX_DWELL_SECS} 秒之间，且最小值不能大于最大值"
        ));
    }

    let hold_secs = config.hold_secs.unwrap_or(DEFAULT_HOLD_SECS);
    if hold_secs > MAX_HOLD_SECS {
        return Err(format!("正常巡检停留秒数不能超过 {MAX_HOLD_SECS} 秒"));
    }

    let mut keywords: Vec<String> = Vec::new();
    for raw in &config.keywords {
        let keyword = raw.trim().to_lowercase();
        if keyword.is_empty() || keywords.contains(&keyword) {
            continue;
        }
        if keyword.chars().count() > 64 || keyword.chars().any(char::is_control) {
            return Err(format!("异常关键词「{keyword}」过长或包含控制字符"));
        }
        keywords.push(keyword);
    }
    if keywords.len() > MAX_KEYWORDS {
        return Err(format!("异常关键词最多 {MAX_KEYWORDS} 个"));
    }
    if keywords.is_empty() {
        keywords = DEFAULT_KEYWORDS.iter().map(|k| k.to_string()).collect();
    }

    let inspect_url = config.inspect_url.trim().to_string();
    let success_title = inspection::check_success_title(&config.success_title)?.to_owned();
    if !inspect_url.is_empty() && !cdp::is_http_url(&inspect_url) {
        return Err("巡检 URL 必须是以 http:// 或 https:// 开头的完整地址".to_string());
    }

    let mut sites: Vec<String> = Vec::new();
    if mode == "warmup" {
        let raw_sites: Vec<&str> = config
            .sites
            .iter()
            .map(|site| site.trim())
            .filter(|site| !site.is_empty())
            .collect();
        let candidates: Vec<&str> = if raw_sites.is_empty() {
            DEFAULT_SITES.to_vec()
        } else {
            raw_sites
        };
        for raw in candidates {
            let site = normalize_site(raw)?;
            if !sites.contains(&site) {
                sites.push(site);
            }
        }
        if sites.len() > MAX_SITES {
            return Err(format!("站点列表最多 {MAX_SITES} 个"));
        }
    } else if keepalive_missing_url(&selected, &inspect_url) {
        return Err("巡检 URL 为空时，所选环境必须已设置环境起始网址".to_string());
    }

    Ok(Plan {
        mode,
        profiles: selected,
        sites,
        min_dwell,
        max_dwell,
        inspect_url,
        success_title,
        keywords,
        hold_secs,
    })
}

fn keepalive_missing_url(profiles: &[PlanProfile], inspect_url: &str) -> bool {
    inspect_url.is_empty() && profiles.iter().any(|profile| profile.start_url.is_empty())
}

/// 基于单调时钟的低成本伪随机数，用于每站随机停留时长。
pub fn pseudo_random_between(min: u64, max: u64) -> u64 {
    if max <= min {
        return min;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    let mut x = nanos.wrapping_mul(6364136223846793005).wrapping_add(1);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    min + (x % (max - min + 1))
}

async fn sleep_chunked(total_ms: u64, cancel: &AtomicBool) -> bool {
    let mut remaining = total_ms;
    while remaining > 0 {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        let chunk = remaining.min(200);
        tokio::time::sleep(Duration::from_millis(chunk)).await;
        remaining -= chunk;
    }
    !cancel.load(Ordering::SeqCst)
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::SeqCst)
}

#[tauri::command]
pub async fn start_cookie_bot(
    app: AppHandle,
    manager: State<'_, CookieBotManager>,
    config: CookieBotConfig,
) -> Result<CookieBotStatus, String> {
    {
        let guard = manager
            .inner
            .lock()
            .map_err(|_| "Cookie Bot 状态锁异常".to_string())?;
        if guard.status.running {
            return Err("Cookie Bot 任务正在运行，请先停止当前任务".to_string());
        }
    }

    let ctx = app.state::<AppContext>();
    let snapshots: Vec<ProfileSnapshot> = ctx.read(|state| {
        Ok(state
            .profiles
            .iter()
            .map(|profile: &Profile| ProfileSnapshot {
                id: profile.id.clone(),
                name: profile.name.clone(),
                start_url: profile.start_url.clone(),
                custom_args: profile.custom_args.clone(),
            })
            .collect::<Vec<_>>())
    })?;
    let plan = validate_config(&config, &snapshots)?;

    let cancel = Arc::new(AtomicBool::new(false));
    let status = CookieBotStatus {
        running: true,
        mode: plan.mode.clone(),
        started_at: Some(chrono::Local::now().to_rfc3339()),
        current: None,
        cancel_requested: false,
        targets: plan
            .profiles
            .iter()
            .map(|profile| CookieBotTarget {
                profile_id: profile.id.clone(),
                profile_name: profile.name.clone(),
                state: "pending".to_string(),
                detail: "等待调度".to_string(),
            })
            .collect(),
        logs: vec![format!(
            "{} 任务已启动（{} 模式 · {} 个环境）",
            chrono::Local::now().format("%H:%M:%S"),
            plan.mode,
            plan.profiles.len()
        )],
    };
    {
        let mut guard = manager
            .inner
            .lock()
            .map_err(|_| "Cookie Bot 状态锁异常".to_string())?;
        guard.status = status.clone();
        guard.cancel = Some(cancel.clone());
    }

    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        run_cookie_bot(handle, plan, cancel).await;
    });
    Ok(status)
}

#[tauri::command]
pub async fn get_cookie_bot_status(
    manager: State<'_, CookieBotManager>,
) -> Result<CookieBotStatus, String> {
    Ok(manager.snapshot())
}

#[tauri::command]
pub async fn stop_cookie_bot(
    manager: State<'_, CookieBotManager>,
) -> Result<CookieBotStatus, String> {
    request_stop_shared(&manager)
}

/// 供 Tauri 命令与远程监工服务共用的状态快照（不持有 `State` 句柄）。
pub(crate) fn snapshot_shared(manager: &CookieBotManager) -> CookieBotStatus {
    manager.snapshot()
}

/// 供 Tauri 命令与远程监工服务共用的安全停止请求。
pub(crate) fn request_stop_shared(manager: &CookieBotManager) -> Result<CookieBotStatus, String> {
    let mut guard = manager
        .inner
        .lock()
        .map_err(|_| "Cookie Bot 状态锁异常".to_string())?;
    if !guard.status.running {
        return Ok(guard.status.clone());
    }
    if let Some(cancel) = &guard.cancel {
        cancel.store(true, Ordering::SeqCst);
    }
    guard.status.cancel_requested = true;
    push_log(&mut guard.status, "已请求停止任务，正在安全回收当前窗口…");
    Ok(guard.status.clone())
}

async fn run_cookie_bot(app: AppHandle, plan: Plan, cancel: Arc<AtomicBool>) {
    let manager = app.state::<CookieBotManager>();
    let total = plan.profiles.len();

    for (index, profile) in plan.profiles.clone().into_iter().enumerate() {
        if cancelled(&cancel) {
            manager.mutate(apply_cancel);
            break;
        }
        manager.mutate(|status| {
            status.current = Some(profile.name.clone());
            set_target(
                status,
                &profile.id,
                "launching",
                "正在以 CDP 模式启动有头窗口",
            );
            push_log(
                status,
                format!(
                    "开始处理环境「{}」（{}/{}）",
                    profile.name,
                    index + 1,
                    total
                ),
            );
        });

        match process_profile(&app, &plan, &profile, &cancel).await {
            Ok(ProfileOutcome::Done {
                summary,
                kept_window,
            }) => manager.mutate(|status| {
                set_target(status, &profile.id, "done", summary.clone());
                let tail = if kept_window {
                    "已关闭预热标签页并保留原窗口"
                } else {
                    "窗口已关闭"
                };
                push_log(status, format!("环境「{}」：{summary}，{tail}", profile.name));
            }),
            Ok(ProfileOutcome::Inspected {
                status: result,
                kept_window,
            }) => manager.mutate(|status| {
                set_target(status, &profile.id, "done", result.reason());
                let suffix = if kept_window { "（已保留原窗口）" } else { "" };
                push_log(
                    status,
                    format!("环境「{}」：{}{}", profile.name, result.reason(), suffix),
                );
            }),
            Ok(ProfileOutcome::NeedsHuman) => {
                // 窗口被保留，状态已在巡检流程内标记为 needs_human。
            }
            Ok(ProfileOutcome::Cancelled) => {
                manager.mutate(|status| {
                    set_target(status, &profile.id, "cancelled", "已安全取消并回收窗口");
                    apply_cancel(status);
                });
                break;
            }
            Err(error) => manager.mutate(|status| {
                set_target(status, &profile.id, "failed", error.clone());
                push_log(
                    status,
                    format!("环境「{}」执行失败：{error}", profile.name),
                );
            }),
        }
    }

    manager.mutate(|status| {
        status.running = false;
        status.current = None;
        push_log(status, "任务结束");
    });
    let locked = manager.inner.lock();
    if let Ok(mut guard) = locked {
        guard.cancel = None;
    }
}

async fn cleanup_cookie_bot_session(
    app: &AppHandle,
    ctx: &AppContext,
    profile_id: &str,
    pid: u32,
    cdp_port: u16,
    was_preexisting: bool,
    isolated_target_id: Option<&str>,
) -> Result<(), String> {
    if was_preexisting {
        if let Some(tid) = isolated_target_id {
            cdp::close_isolated_page_target(cdp_port, tid).await;
        }
        Ok(())
    } else {
        let closed = crate::close_profile_if_current(ctx, profile_id.to_string(), Some(pid)).await;
        let _ = app.emit("local-api-state-changed", ());
        closed.map(|_| ())
    }
}

async fn process_profile(
    app: &AppHandle,
    plan: &Plan,
    profile: &PlanProfile,
    cancel: &AtomicBool,
) -> Result<ProfileOutcome, String> {
    let ctx = app.state::<AppContext>();
    let manager = app.state::<CookieBotManager>();

    let preexisting_mode = crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .find(|session| session.profile_id == profile.id)
        .map(|session| session.mode);
    let was_preexisting = preexisting_mode.is_some();

    if preexisting_mode
        .as_deref()
        .is_some_and(|mode| mode.eq_ignore_ascii_case("manual"))
    {
        manager.mutate(|status| {
            set_target(
                status,
                &profile.id,
                "launching",
                "检测到人工模式窗口，自动无缝切换至 CDP 模式",
            );
            push_log(
                status,
                format!(
                    "环境「{}」当前以人工模式运行，自动无缝切换至 CDP 模式继续执行…",
                    profile.name
                ),
            );
        });
    } else if preexisting_mode.is_some() {
        manager.mutate(|status| {
            set_target(
                status,
                &profile.id,
                "launching",
                "复用已打开的 CDP 窗口（新建独立标签页）",
            );
            push_log(
                status,
                format!(
                    "环境「{}」已在 CDP 模式运行，新建独立标签页复用现有窗口…",
                    profile.name
                ),
            );
        });
    }

    let view = crate::launch_profile_in_with_search(
        &ctx,
        profile.id.clone(),
        Some("agent".into()),
        true,
        false,
    )
    .await
    .map_err(|error| format!("启动环境失败：{error}"))?;
    let _ = app.emit("local-api-state-changed", ());

    // 对外暴露的 wsEndpoint 是浏览器级地址（供 Playwright connectOverCDP）；
    // Page.* / Runtime.* / Network.setCookies 必须连接页面级目标（/devtools/page/...）。
    let Some(cdp_port) = view.cdp_port else {
        if !was_preexisting {
            let _ = crate::close_profile_if_current(&ctx, profile.id.clone(), Some(view.pid)).await;
            let _ = app.emit("local-api-state-changed", ());
        }
        return Err("环境未以 CDP 模式启动，无法执行页面操作".to_string());
    };
    let (isolated_target_id, page_ws) = if was_preexisting {
        match cdp::create_isolated_page_ws(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await {
            Ok((tid, ws)) => (Some(tid), ws),
            Err(error) => return Err(format!("创建独立任务标签页失败：{error}")),
        }
    } else {
        match cdp::wait_page_ws(cdp_port, cdp::DEFAULT_CDP_TIMEOUT).await {
            Ok(ws) => (None, ws),
            Err(error) => {
                let _ = crate::close_profile_if_current(&ctx, profile.id.clone(), Some(view.pid)).await;
                let _ = app.emit("local-api-state-changed", ());
                return Err(format!("等待页面级 CDP 目标失败：{error}"));
            }
        }
    };
    let mut client = match CdpClient::connect(&page_ws).await {
        Ok(client) => client,
        Err(error) => {
            let _ = cleanup_cookie_bot_session(
                app,
                &ctx,
                &profile.id,
                view.pid,
                cdp_port,
                was_preexisting,
                isolated_target_id.as_deref(),
            )
            .await;
            return Err(format!("连接页面级 CDP 失败：{error}"));
        }
    };
    let _ = client
        .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
        .await;

    let outcome = if plan.mode == "keepalive" {
        drive_keepalive(
            app,
            &ctx,
            &manager,
            &mut client,
            plan,
            profile,
            &view,
            was_preexisting,
            cancel,
        )
        .await
    } else {
        drive_warmup(
            &manager,
            &mut client,
            cdp_port,
            isolated_target_id.as_deref(),
            was_preexisting,
            plan,
            profile,
            cancel,
        )
        .await
    };

    match outcome {
        Ok(ProfileOutcome::NeedsHuman) => Ok(ProfileOutcome::NeedsHuman),
        Ok(other) => {
            drop(client);
            cleanup_cookie_bot_session(
                app,
                &ctx,
                &profile.id,
                view.pid,
                cdp_port,
                was_preexisting,
                isolated_target_id.as_deref(),
            )
            .await?;
            Ok(other)
        }
        Err(error) => {
            drop(client);
            let _ = cleanup_cookie_bot_session(
                app,
                &ctx,
                &profile.id,
                view.pid,
                cdp_port,
                was_preexisting,
                isolated_target_id.as_deref(),
            )
            .await;
            Err(error)
        }
    }
}

pub(crate) fn navigation_error_reason(result: &Result<serde_json::Value, String>) -> Option<String> {
    match result {
        Err(error) => Some(error.clone()),
        Ok(value) => value
            .get("errorText")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("net::ERR_ABORTED"))
            .map(str::to_string),
    }
}

pub(crate) fn format_warmup_summary(
    succeeded: usize,
    total: usize,
    cookie_count: Option<usize>,
) -> String {
    let prefix = if succeeded >= total {
        "已完成预热"
    } else {
        "已完成部分预热"
    };
    let cookie_part = match cookie_count {
        Some(n) => format!(" · 累计 {n} 条 Cookie"),
        None => String::new(),
    };
    format!("{prefix}（{succeeded}/{total} 站点{cookie_part}）")
}

async fn reconnect_warmup_page(
    cdp_port: u16,
    isolated_target_id: Option<&str>,
    client: &mut CdpClient,
) -> Result<(), String> {
    let page_ws = if let Some(tid) = isolated_target_id {
        match cdp::page_ws_for_target(cdp_port, tid, Duration::from_secs(3)).await {
            Ok(ws) => ws,
            Err(_) => cdp::wait_page_ws(cdp_port, Duration::from_secs(5)).await?,
        }
    } else {
        cdp::wait_page_ws(cdp_port, Duration::from_secs(5)).await?
    };
    let mut fresh = CdpClient::connect(&page_ws).await?;
    let _ = fresh.call("Page.enable", json!({})).await;
    let _ = fresh
        .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
        .await;
    *client = fresh;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn drive_warmup(
    manager: &CookieBotManager,
    client: &mut CdpClient,
    cdp_port: u16,
    isolated_target_id: Option<&str>,
    was_preexisting: bool,
    plan: &Plan,
    profile: &PlanProfile,
    cancel: &AtomicBool,
) -> Result<ProfileOutcome, String> {
    let _ = client.call("Page.enable", json!({})).await;
    let total_sites = plan.sites.len();
    let mut cursor = (460.0_f64, 320.0_f64);
    let mut succeeded_sites = 0usize;
    let mut failed_sites: Vec<String> = Vec::new();

    for (idx, site) in plan.sites.iter().enumerate() {
        if cancelled(cancel) {
            return Ok(ProfileOutcome::Cancelled);
        }
        manager.mutate(|status| {
            set_target(
                status,
                &profile.id,
                "visiting",
                format!("正在浏览 ({}/{}) {site}", idx + 1, total_sites),
            );
            push_log(status, format!("打开站点 ({}/{}) {site}", idx + 1, total_sites));
        });

        let nav = client
            .call_with_timeout(
                "Page.navigate",
                json!({ "url": site }),
                Duration::from_secs(35),
            )
            .await;
        if let Some(reason) = navigation_error_reason(&nav) {
            manager.mutate(|status| {
                push_log(
                    status,
                    format!("站点 {site} 访问失败（{reason}），跳过并继续下一站"),
                );
            });
            failed_sites.push(format!("{site}: {reason}"));
            if nav.is_err() {
                let _ = reconnect_warmup_page(cdp_port, isolated_target_id, client).await;
            }
            continue;
        }

        let mut blocked_error_page = false;
        for _ in 0..12 {
            if !sleep_chunked(500, cancel).await {
                return Ok(ProfileOutcome::Cancelled);
            }
            if let Ok(state) = cdp::eval_in_isolated_world_client(
                client,
                "(() => ({ href: location.href || '', ready: document.readyState || 'loading' }))()",
                false,
            )
            .await
            {
                let href = state
                    .get("href")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if href.starts_with("chrome-error://") {
                    blocked_error_page = true;
                    break;
                }
                let ready = state
                    .get("ready")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                if (ready == "interactive" || ready == "complete")
                    && !href.is_empty()
                    && href != "about:blank"
                {
                    break;
                }
            }
        }
        if blocked_error_page {
            let reason = "代理或网络不可达（chrome-error）";
            manager.mutate(|status| {
                push_log(
                    status,
                    format!("站点 {site} 访问失败（{reason}），跳过并继续下一站"),
                );
            });
            failed_sites.push(format!("{site}: {reason}"));
            continue;
        }

        let dwell_secs = pseudo_random_between(plan.min_dwell, plan.max_dwell);
        let segments = if dwell_secs >= 14 { 4u64 } else { 3u64 };
        let per_segment = (dwell_secs * 1_000 / segments).max(500);
        let mut site_ok = true;
        for seg in 0..segments {
            if cancelled(cancel) {
                return Ok(ProfileOutcome::Cancelled);
            }
            let delta_y = if seg + 1 == segments {
                -(140.0 + pseudo_random_between(0, 100) as f64)
            } else {
                260.0 + pseudo_random_between(0, 240) as f64
            };
            if let Err(first_err) = cdp::human_warmup_browse_step(client, &mut cursor, delta_y).await
            {
                let retry = match reconnect_warmup_page(cdp_port, isolated_target_id, client).await {
                    Ok(()) => cdp::human_warmup_browse_step(client, &mut cursor, delta_y).await,
                    Err(_) => Err(first_err),
                };
                if let Err(err) = retry {
                    manager.mutate(|status| {
                        push_log(
                            status,
                            format!("站点 {site} 浏览中断（{err}），跳过并继续下一站"),
                        );
                    });
                    failed_sites.push(format!("{site}: {err}"));
                    site_ok = false;
                    break;
                }
            }
            if !sleep_chunked(per_segment, cancel).await {
                return Ok(ProfileOutcome::Cancelled);
            }
        }
        if site_ok {
            succeeded_sites += 1;
        }
    }

    if succeeded_sites == 0 {
        return Err(format!(
            "全部 {total_sites} 个预热站点均访问失败：{}",
            failed_sites.join("；")
        ));
    }

    let cookie_count = cdp::count_browser_cookies(cdp_port).await;
    Ok(ProfileOutcome::Done {
        summary: format_warmup_summary(succeeded_sites, total_sites, cookie_count),
        kept_window: was_preexisting,
    })
}

#[allow(clippy::too_many_arguments)]
async fn drive_keepalive(
    app: &AppHandle,
    ctx: &AppContext,
    manager: &CookieBotManager,
    client: &mut CdpClient,
    plan: &Plan,
    profile: &PlanProfile,
    view: &crate::models::RunningSessionView,
    was_preexisting: bool,
    cancel: &AtomicBool,
) -> Result<ProfileOutcome, String> {
    let target_url = if plan.inspect_url.is_empty() {
        profile.start_url.clone()
    } else {
        plan.inspect_url.clone()
    };
    let expected = reqwest::Url::parse(&target_url).ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none())
        .ok_or("该环境未配置有效的 HTTP(S) 巡检地址")?;

    manager.mutate(|status| {
        set_target(
            status,
            &profile.id,
            "visiting",
            "正在检查页面状态",
        );
        push_log(status, format!("开始检查环境「{}」", profile.name));
    });
    let _ = client.call("Page.enable", json!({})).await;
    let navigation = client
        .call_with_timeout(
            "Page.navigate",
            json!({ "url": target_url }),
            Duration::from_secs(35),
        )
        .await;
    if let Some(reason) = navigation_error_reason(&navigation) {
        return Err(format!("巡检页面访问失败（{reason}），请检查代理或网络"));
    }
    let mut result = InspectionStatus::Unknown;
    for attempt in 0..16 {
        if !sleep_chunked(500, cancel).await {
            return Ok(ProfileOutcome::Cancelled);
        }
        let snapshot = cdp::eval_in_isolated_world_client(
            client,
            "(() => ({ url: location.href || '', title: document.title || '', ready: document.readyState || 'loading', textSample: (document.body ? (document.body.innerText || '') : '').slice(0, 3000) }))()",
            false,
        )
        .await
        .unwrap_or_default();
        let ready = snapshot["ready"].as_str().unwrap_or_default();
        if ready != "complete" && !(attempt >= 12 && ready == "interactive") {
            continue;
        }
        let url_str = snapshot["url"].as_str().unwrap_or_default();
        let title = snapshot["title"].as_str().unwrap_or_default();
        let text_sample = snapshot["textSample"].as_str().unwrap_or_default();
        if let Ok(url) = reqwest::Url::parse(url_str) {
            result = inspection::classify(
                &url,
                title,
                &expected,
                &plan.success_title,
                &plan.keywords,
            );
            if result == InspectionStatus::Unknown {
                if let Some((anomaly_status, _)) =
                    inspection::classify_live_anomaly(url_str, title, text_sample)
                {
                    result = anomaly_status;
                }
            }
            if result != InspectionStatus::Unknown {
                break;
            }
        }
    }
    if result.needs_human() {
        let marked = mark_session_needs_human(&ctx.sessions, &profile.id, view.pid, true).await;
        if !marked {
            return Ok(ProfileOutcome::Inspected {
                status: InspectionStatus::Unknown,
                kept_window: was_preexisting,
            });
        }
        manager.mutate(|status| {
            set_target(
                status,
                &profile.id,
                "needs_human",
                format!("{}，窗口已保留待人工接管", result.reason()),
            );
            push_log(
                status,
                format!(
                    "环境「{}」{}，保留窗口等待人工接管", profile.name, result.reason()
                ),
            );
        });
        // 立即通知前端状态已变化，避免等待下一次轮询才显示「待人工接管」。
        let _ = app.emit("local-api-state-changed", ());
        // 命中异常关键词即视为需要人工接管：配置了 Webhook 时异步推送手机告警。
        let alert_link = ctx
            .read(|state| Ok(crate::remote_console::alert_link(state, &profile.id)))
            .unwrap_or_default();
        let alert_name = profile.name.clone();
        let alert_handle = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::webhook::send_alert(
                &alert_handle,
                "需要人工接管",
                &format!(
                    "环境「{alert_name}」{}，窗口已保留等待人工接管。", result.reason()
                ),
                &alert_link,
            )
            .await;
        });
        return Ok(ProfileOutcome::NeedsHuman);
    }

    manager.mutate(|status| {
        set_target(
            status,
            &profile.id,
            "waiting",
            result.reason(),
        );
    });
    if !sleep_chunked(plan.hold_secs * 1_000, cancel).await {
        return Ok(ProfileOutcome::Cancelled);
    }
    Ok(ProfileOutcome::Inspected {
        status: result,
        kept_window: was_preexisting,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile_snapshot(id: &str, name: &str, start_url: &str) -> ProfileSnapshot {
        ProfileSnapshot {
            id: id.to_string(),
            name: name.to_string(),
            start_url: start_url.to_string(),
            custom_args: String::new(),
        }
    }

    fn base_config(mode: &str) -> CookieBotConfig {
        CookieBotConfig {
            mode: mode.to_string(),
            profile_ids: vec!["p1".to_string()],
            sites: Vec::new(),
            min_dwell_secs: None,
            max_dwell_secs: None,
            inspect_url: String::new(),
            success_title: String::new(),
            keywords: Vec::new(),
            hold_secs: None,
        }
    }

    #[test]
    fn headless_detection_rejects_only_headless_switches() {
        assert!(contains_headless("--headless"));
        assert!(contains_headless("--disable-gpu --headless=new"));
        assert!(contains_headless("--headless=old --no-sandbox"));
        assert!(!contains_headless("--disable-gpu --window-size=1920,1080"));
        assert!(!contains_headless("--headless-mode"));
    }

    #[test]
    fn config_validation_accepts_defaults_and_rejects_bad_sites() {
        let profiles = vec![profile_snapshot("p1", "环境一", "https://example.com")];
        let plan = validate_config(&base_config("warmup"), &profiles).expect("默认预热配置应通过");
        assert_eq!(plan.sites.len(), DEFAULT_SITES.len());
        assert_eq!(plan.sites[0], DEFAULT_SITES[0]);
        assert_eq!(plan.min_dwell, DEFAULT_MIN_DWELL);
        assert_eq!(plan.max_dwell, DEFAULT_MAX_DWELL);
        assert_eq!(plan.keywords.len(), DEFAULT_KEYWORDS.len());

        let mut bad = base_config("warmup");
        bad.sites = vec!["ftp://example.com".to_string()];
        assert!(validate_config(&bad, &profiles)
            .expect_err("非法协议应被拒绝")
            .contains("http://"));

        let mut bad = base_config("warmup");
        bad.sites = vec!["example.com".to_string()];
        assert!(validate_config(&bad, &profiles).is_err());

        let mut bad = base_config("warmup");
        bad.min_dwell_secs = Some(30);
        bad.max_dwell_secs = Some(10);
        assert!(validate_config(&bad, &profiles)
            .expect_err("最小值大于最大值应被拒绝")
            .contains("停留秒数"));

        let mut bad = base_config("warmup");
        bad.min_dwell_secs = Some(0);
        assert!(validate_config(&bad, &profiles).is_err());

        let mut bad = base_config("warmup");
        bad.mode = "unknown".to_string();
        assert!(validate_config(&bad, &profiles).is_err());

        let mut bad = base_config("warmup");
        bad.profile_ids = vec![];
        assert!(validate_config(&bad, &profiles).is_err());

        let mut duplicate = base_config("warmup");
        duplicate.profile_ids = vec!["p1".into(), "p1".into()];
        assert_eq!(
            validate_config(&duplicate, &profiles)
                .expect("重复环境应去重")
                .profiles
                .len(),
            1
        );
    }

    #[test]
    fn config_validation_handles_keepalive_urls_and_keywords() {
        let profiles = vec![
            profile_snapshot("p1", "环境一", "https://example.com"),
            profile_snapshot("p2", "环境二", ""),
        ];
        let mut config = base_config("keepalive");
        config.profile_ids = vec!["p1".into()];
        config.keywords = vec![
            "Login".to_string(),
            " " .to_string(),
            "login".to_string(),
            "captcha".to_string(),
        ];
        let plan = validate_config(&config, &profiles).expect("巡检配置应通过");
        assert_eq!(plan.keywords, vec!["login".to_string(), "captcha".to_string()]);

        config.profile_ids = vec!["p2".into()];
        assert!(validate_config(&config, &profiles)
            .expect_err("环境未设置起始网址时应报错")
            .contains("巡检 URL"));

        config.inspect_url = "https://example.com/account".to_string();
        assert!(validate_config(&config, &profiles).is_ok());

        config.inspect_url = "example.com/account".to_string();
        assert!(validate_config(&config, &profiles).is_err());

        let mut headless = profile_snapshot("p1", "环境一", "https://example.com");
        headless.custom_args = "--headless --no-sandbox".to_string();
        let mut config = base_config("keepalive");
        config.profile_ids = vec!["p1".into()];
        assert!(validate_config(&config, &[headless])
            .expect_err("headless 环境必须被拒绝")
            .contains("--headless"));
    }

    #[test]
    fn cancel_state_machine_keeps_terminal_targets() {
        let mut status = CookieBotStatus {
            running: true,
            mode: "keepalive".to_string(),
            started_at: Some("2026-12-09T17:00:00+08:00".to_string()),
            current: Some("环境二".to_string()),
            cancel_requested: false,
            targets: vec![
                CookieBotTarget {
                    profile_id: "p1".into(),
                    profile_name: "环境一".into(),
                    state: "done".into(),
                    detail: "已完成".into(),
                },
                CookieBotTarget {
                    profile_id: "p2".into(),
                    profile_name: "环境二".into(),
                    state: "visiting".into(),
                    detail: "正在浏览".into(),
                },
                CookieBotTarget {
                    profile_id: "p3".into(),
                    profile_name: "环境三".into(),
                    state: "needs_human".into(),
                    detail: "待接管".into(),
                },
                CookieBotTarget {
                    profile_id: "p4".into(),
                    profile_name: "环境四".into(),
                    state: "pending".into(),
                    detail: "等待调度".into(),
                },
            ],
            logs: Vec::new(),
        };
        apply_cancel(&mut status);
        assert!(!status.running);
        assert!(status.cancel_requested);
        assert_eq!(status.current, None);
        assert_eq!(status.targets[0].state, "done");
        assert_eq!(status.targets[1].state, "cancelled");
        assert_eq!(status.targets[2].state, "needs_human");
        assert_eq!(status.targets[3].state, "cancelled");
        assert!(status.logs.last().unwrap().contains("任务已停止"));
    }

    #[test]
    fn random_dwell_stays_within_range() {
        assert_eq!(pseudo_random_between(8, 8), 8);
        for _ in 0..50 {
            let value = pseudo_random_between(8, 20);
            assert!((8..=20).contains(&value), "{value}");
        }
    }

    #[test]
    fn status_serializes_camel_case() {
        let status = CookieBotStatus {
            running: false,
            mode: "warmup".to_string(),
            started_at: None,
            current: None,
            cancel_requested: false,
            targets: vec![CookieBotTarget {
                profile_id: "p1".into(),
                profile_name: "环境一".into(),
                state: "pending".into(),
                detail: String::new(),
            }],
            logs: Vec::new(),
        };
        let value = serde_json::to_value(&status).unwrap();
        assert!(value.get("cancelRequested").is_some());
        assert!(value["targets"][0].get("profileId").is_some());
        assert!(value["targets"][0].get("profileName").is_some());
    }

    #[test]
    fn navigation_error_and_warmup_summary_helpers() {
        assert_eq!(navigation_error_reason(&Ok(json!({ "frameId": "f1" }))), None);
        assert_eq!(
            navigation_error_reason(&Ok(json!({ "errorText": "net::ERR_ABORTED" }))),
            None
        );
        assert_eq!(
            navigation_error_reason(&Ok(json!({ "errorText": "net::ERR_TIMED_OUT" }))),
            Some("net::ERR_TIMED_OUT".to_string())
        );
        assert_eq!(
            navigation_error_reason(&Err("transport closed".to_string())),
            Some("transport closed".to_string())
        );

        assert_eq!(
            format_warmup_summary(3, 3, Some(52)),
            "已完成预热（3/3 站点 · 累计 52 条 Cookie）"
        );
        assert_eq!(
            format_warmup_summary(2, 3, None),
            "已完成部分预热（2/3 站点）"
        );
    }
}
