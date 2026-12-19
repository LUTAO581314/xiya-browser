use hyper::{Method, StatusCode};
use serde_json::{json, Map, Value};
use tauri::AppHandle;
use crate::launcher::list_running_sessions;
use crate::models::{Profile, RunningSessionView};
use crate::AppContext;

use super::{error, success, HttpResponse};

pub(super) fn profile_summary(profile: &Profile) -> Value {
    json!({
        "id": profile.id,
        "name": profile.name,
        "group": profile.group,
        "platform": profile.platform,
        "tags": profile.tags,
        "proxyId": profile.proxy_id,
        "os": profile.os,
        "osVersion": profile.os_version,
        "brand": profile.brand,
        "brandVersion": profile.brand_version,
        "timezone": profile.timezone,
        "lang": profile.lang,
        "acceptLang": profile.accept_lang,
        "autoTimezoneByIp": profile.auto_timezone_by_ip,
        "autoLangByIp": profile.auto_lang_by_ip,
        "startUrl": profile.start_url,
        "defaultMode": profile.default_mode,
        "webgpuPolicy": profile.webgpu_policy,
        "deviceScaleFactor": profile.device_scale_factor,
        "spoofFocusVisibility": profile.spoof_focus_visibility,
        "guardrails": profile.guardrails,
        "actionLedger": profile.action_ledger,
        "createdAt": profile.created_at,
        "lastLaunch": profile.last_launch,
    })
}

pub(super) fn proxies_list(ctx: &AppContext) -> Result<Value, String> {
    ctx.read(|state| {
        Ok(Value::Array(
            state
                .proxies
                .iter()
                .map(|p| {
                    json!({
                        "id": p.id,
                        "label": p.label,
                        "proxyType": p.proxy_type,
                        "host": p.host,
                        "port": p.port,
                        "expectedCountry": p.expected_country,
                        "lastCheck": p.last_check,
                    })
                })
                .collect(),
        ))
    })
}

pub(super) fn profiles(ctx: &AppContext) -> Result<Value, String> {
    ctx.read(|state| {
        Ok(Value::Array(
            state.profiles.iter().map(profile_summary).collect(),
        ))
    })
}

pub(super) fn session_summary(s: &RunningSessionView) -> Value {
    json!({"profileId":s.profile_id,"pid":s.pid,"mode":s.mode,"cdpPort":s.cdp_port,
        "wsEndpoint":s.ws_endpoint,"bridgePort":s.bridge_port,"startedAt":s.started_at,
        "status":if s.needs_human {"needs_human"} else {"running"}})
}

pub(super) async fn sessions(ctx: &AppContext) -> Value {
    Value::Array(
        list_running_sessions(&ctx.sessions)
            .await
            .iter()
            .map(session_summary)
            .collect(),
    )
}

pub(super) async fn inspect_profile(ctx: &AppContext, profile_id: &str, query: Option<&str>) -> Result<Value, String> {
    use crate::inspection::{check_success_title, Status};
    let start_page = ctx.read(|state| {
        state.profiles.iter().find(|profile| profile.id == profile_id)
            .map(|profile| profile.start_url.clone())
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    })?;
    let mut request_url = reqwest::Url::parse("http://localhost/").expect("literal loopback URL");
    request_url.set_query(query);
    let success_title = request_url.query_pairs().find(|(name, _)| name == "successTitle")
        .map(|(_, value)| value.into_owned()).unwrap_or_default();
    let success_title = check_success_title(&success_title)?;
    let active = list_running_sessions(&ctx.sessions).await.into_iter()
        .find(|session| session.profile_id == profile_id && session.mode == "agent");
    let (status, reason) = match (reqwest::Url::parse(start_page.trim()), active) {
        (_, None) => (Status::Unknown, "当前环境没有可观测的自动化会话"),
        (Ok(expected), Some(session)) if matches!(expected.scheme(), "http" | "https") => {
            match crate::session_tabs::inspect(&ctx.sessions, profile_id, session.pid, &expected, success_title).await {
                Ok(status) => (status, status.reason()),
                Err(_) => (Status::Unknown, "浏览器暂未提供可核对的页面状态"),
            }
        }
        _ => (Status::Unknown, "请先配置环境的 HTTP(S) 启动页"),
    };
    Ok(json!({"profileId":profile_id,"status":status,"reason":reason,"observedAt":chrono::Utc::now().to_rfc3339()}))
}

pub(super) fn metadata(body: Value) -> Result<Map<String, Value>, String> {
    let Value::Object(attrs) = body else {
        return Err("环境资料必须为 JSON 对象".into());
    };
    if attrs.keys().any(|key| {
        !matches!(
            key.as_str(),
            "name"
                | "group"
                | "tags"
                | "platform"
                | "note"
                | "os"
                | "proxyId"
                | "startUrl"
                | "timezone"
                | "lang"
                | "acceptLang"
                | "autoTimezoneByIp"
                | "autoLangByIp"
                | "spoofFocusVisibility"
        )
    }) {
        return Err("包含不支持的环境资料字段".into());
    }
    Ok(attrs)
}

pub(super) fn optional_string(body: &Value, field: &str) -> Result<Option<String>, String> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("{field} 必须是字符串")),
    }
}

pub(super) fn launch_options(body: &Value) -> Result<(Option<String>, bool), String> {
    let mode = optional_string(body, "mode")?;
    if mode.as_deref().is_some_and(|mode| !matches!(mode, "manual" | "agent")) {
        return Err("启动模式仅支持 manual 或 agent".into());
    }
    let restart = match body.get("restartIfRunning") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        _ => return Err("restartIfRunning 必须是布尔值".into()),
    };
    Ok((mode, restart))
}

pub(super) fn only_fields(body: &Value, allowed: &[&str]) -> Result<(), String> {
    match body {
        Value::Null => Ok(()),
        Value::Object(map) => {
            if map.keys().any(|key| !allowed.contains(&key.as_str())) {
                Err("请求体包含不支持的字段".into())
            } else {
                Ok(())
            }
        }
        _ => Err("请求体必须是 JSON 对象".into()),
    }
}

pub(super) async fn check_live_anomaly_and_block(
    app_opt: Option<&AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
    snapshot: &Value,
) -> Result<(), String> {
    let url = snapshot.get("url").and_then(Value::as_str).unwrap_or_default();
    let title = snapshot.get("title").and_then(Value::as_str).unwrap_or_default();
    let text_sample = snapshot
        .get("textSample")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if let Some((_status, reason)) = crate::inspection::classify_live_anomaly(url, title, text_sample) {
        let msg = crate::guardrails::trigger_human_takeover(app_opt, ctx, profile_id, &reason).await?;
        return Err(msg);
    }
    Ok(())
}

pub(super) async fn export_storage_state_action(
    ctx: &AppContext,
    profile_id: &str,
    include_indexed_db: bool,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "export_storage", 1).await?;
    let port = crate::launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    crate::cdp::export_storage_state(port, include_indexed_db).await
}

pub(super) async fn import_storage_state_action(
    ctx: &AppContext,
    profile_id: &str,
    storage_state: &Value,
    navigate_origin: bool,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "import_storage", 1).await?;
    let port = crate::launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    crate::cdp::import_storage_state(port, storage_state, navigate_origin).await
}

pub(super) async fn page_navigate_action(
    app_opt: Option<&AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
    url: &str,
    timeout_ms: u64,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "navigate", 1).await?;
    let meta = crate::cdp::navigate_stealth(&ctx.sessions, profile_id, url, timeout_ms).await?;
    check_live_anomaly_and_block(app_opt, ctx, profile_id, &meta).await?;
    Ok(meta)
}

pub(super) async fn page_snapshot_action(
    app_opt: Option<&AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
    max_nodes: usize,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "snapshot", 1).await?;
    let port = crate::launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    let snap = crate::cdp::capture_ax_snapshot(port, max_nodes).await?;
    check_live_anomaly_and_block(app_opt, ctx, profile_id, &snap).await?;
    Ok(snap)
}

pub(super) async fn page_screenshot_action(
    ctx: &AppContext,
    profile_id: &str,
    format: &str,
    quality: u8,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "screenshot", 1).await?;
    let port = crate::launcher::active_agent_port(&ctx.sessions, profile_id).await?;
    let fmt = if format.eq_ignore_ascii_case("jpeg") || format.eq_ignore_ascii_case("jpg") {
        "jpeg"
    } else {
        "png"
    };
    let data = crate::cdp::capture_screenshot(port, fmt, quality).await?;
    Ok(json!({ "profileId": profile_id, "format": fmt, "data": data }))
}

/// Cookie 存档为空时的统一错误文案：明确区分“Xiya 环境存档为空”和“运行中浏览器无实时 Cookie”。
pub(super) const INJECT_COOKIES_ARCHIVE_EMPTY_ERROR: &str =
    "环境存档中无已保存 Cookie（可先用 export_cookies(save:true) 保存或直接传入 cookies 数组）；该错误仅表示 Xiya 环境存档为空，不代表运行中的浏览器没有实时 Cookie";

/// 注入 Cookie 前校验来源：未显式传入 cookies 时环境存档必须已有 Cookie。
///
/// 在护栏配额与 CDP 会话检查之前执行，避免因“存档为空”消耗配额或返回含糊提示。
pub(super) fn ensure_inject_cookies_source(
    ctx: &AppContext,
    profile_id: &str,
    cookies: Option<&str>,
) -> Result<(), String> {
    if cookies.map(str::trim).is_some_and(|value| !value.is_empty()) {
        return Ok(());
    }
    ctx.read(|state| {
        let profile = state
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .ok_or_else(|| format!("找不到环境: {profile_id}"))?;
        if profile.cookies.trim().is_empty() {
            return Err(INJECT_COOKIES_ARCHIVE_EMPTY_ERROR.to_string());
        }
        Ok(())
    })
}

pub(super) async fn human_click_action(
    ctx: &AppContext,
    profile_id: &str,
    backend_node_id: Option<i64>,
    selector: Option<&str>,
    button: &str,
    click_count: i64,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "click", 1).await?;
    crate::cdp::human_click_in_session(
        &ctx.sessions,
        profile_id,
        backend_node_id,
        selector,
        button,
        click_count,
    )
    .await
}

pub(super) async fn human_type_action(
    ctx: &AppContext,
    profile_id: &str,
    text: &str,
    backend_node_id: Option<i64>,
    selector: Option<&str>,
    clear_first: bool,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "type", 1).await?;
    crate::cdp::human_type_in_session(
        &ctx.sessions,
        profile_id,
        text,
        backend_node_id,
        selector,
        clear_first,
    )
    .await
}

pub(super) async fn human_scroll_action(
    ctx: &AppContext,
    profile_id: &str,
    delta_y: f64,
    delta_x: f64,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "scroll", 1).await?;
    crate::cdp::human_scroll_in_session(&ctx.sessions, profile_id, delta_y, delta_x).await
}

pub(super) async fn page_upload_files_action(
    ctx: &AppContext,
    profile_id: &str,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    crate::guardrails::check_and_record(ctx, profile_id, "upload", 1).await?;
    crate::cdp::upload_files_in_session_sandboxed(
        &ctx.data_dir,
        &ctx.sessions,
        profile_id,
        files,
        backend_node_id,
        selector,
    )
    .await
}

pub(super) async fn manage_guardrails_action(
    app_opt: Option<&AppHandle>,
    ctx: &AppContext,
    profile_id: &str,
    action: &str,
    guardrails_val: Option<&Value>,
    reason: Option<&str>,
) -> Result<(Value, bool), String> {
    match action {
        "get" => crate::guardrails::get_profile_guardrails_in(ctx, profile_id).map(|v| (v, false)),
        "configure" => {
            let val = guardrails_val
                .cloned()
                .ok_or_else(|| "configure 操作需要提供 guardrails 对象".to_string())?;
            let cfg: crate::models::ProfileGuardrails =
                serde_json::from_value(val).map_err(|_| "guardrails 配置格式无效".to_string())?;
            let saved = crate::guardrails::save_profile_guardrails_in(ctx, profile_id, cfg)?;
            Ok((json!({ "profileId": profile_id, "guardrails": saved }), true))
        }
        "request_takeover" => {
            let msg = crate::guardrails::trigger_human_takeover(
                app_opt,
                ctx,
                profile_id,
                reason.unwrap_or_default(),
            )
            .await?;
            Ok((
                json!({ "profileId": profile_id, "needsHuman": true, "message": msg }),
                true,
            ))
        }
        "clear_takeover" => crate::guardrails::clear_human_takeover(app_opt, ctx, profile_id)
            .await
            .map(|v| (v, true)),
        "reset_cooldown" => crate::guardrails::reset_profile_cooldown_in(ctx, profile_id)
            .map(|g| (json!({ "profileId": profile_id, "guardrails": g }), true)),
        _ => Err("不支持的 manage_guardrails 操作".to_string()),
    }
}

pub(super) async fn rest(
    ctx: &AppContext,
    app_opt: Option<&AppHandle>,
    method: &Method,
    path: &str,
    query: Option<&str>,
    body: Value,
) -> HttpResponse {
    let parts: Vec<_> = path.split('/').collect();
    if let Some(edge_response) =
        super::k30_routes::handle_edge_rest(ctx, method.as_str(), &parts, query.unwrap_or(""), &body)
            .await
    {
        return edge_response;
    }
    let result = match (method, parts.as_slice()) {
        (&Method::GET, ["", "api", "v1", "profiles"]) => profiles(ctx),
        (&Method::GET, ["", "api", "v1", "sessions"]) => Ok(sessions(ctx).await),
        (&Method::GET, ["", "api", "v1", "profiles", id, "inspection"]) => {
            inspect_profile(ctx, id, query).await
        }
        (&Method::GET, ["", "api", "v1", "proxies"]) => proxies_list(ctx),
        (&Method::POST, ["", "api", "v1", "profiles"]) => metadata(body).and_then(|attrs| {
            let input = serde_json::from_value(Value::Object(attrs))
                .map_err(|_| "环境资料格式无效".to_string())?;
            crate::create_profile_in(ctx, input).map(|profile| profile_summary(&profile))
        }),
        (&Method::PATCH, ["", "api", "v1", "profiles", id]) => metadata(body).and_then(|attrs| {
            crate::update_profile_in(ctx, (*id).to_owned(), attrs)
                .map(|profile| profile_summary(&profile))
        }),
        (&Method::DELETE, ["", "api", "v1", "profiles", id]) => {
            crate::delete_profiles_in(ctx, vec![(*id).into()])
                .await
                .map(|_| json!({"deleted":true}))
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "proxy"]) => {
            if let Err(message) = only_fields(&body, &["proxyId"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let proxy_id = match optional_string(&body, "proxyId") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            crate::bind_proxy_in(ctx, id, proxy_id).map(|p| profile_summary(&p))
        }
        (&Method::PUT | &Method::POST, ["", "api", "v1", "profiles", id, "tags"]) => {
            if let Err(message) = only_fields(&body, &["tags"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let tags: Vec<String> = match body.get("tags").cloned().map(serde_json::from_value) {
                Some(Ok(list)) => list,
                _ => return error(StatusCode::BAD_REQUEST, "tags 必须是字符串数组"),
            };
            crate::update_profile_tags_in(ctx, id, tags).map(|p| profile_summary(&p))
        }
        (&Method::GET | &Method::POST, ["", "api", "v1", "profiles", id, "consistency"]) => {
            crate::check_profile_consistency_in(ctx, id).map(|rep| json!(rep))
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "launch"]) => {
            if let Err(message) = only_fields(&body, &["mode", "restartIfRunning"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let (mode, restart) = match launch_options(&body) {
                Ok(options) => options,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            match crate::launch_profile_with_options(ctx, (*id).into(), mode, restart).await {
                Ok(session) => Ok(session_summary(&session)),
                Err(crate::LaunchError::Conflict(message)) => {
                    return error(StatusCode::CONFLICT, message)
                }
                Err(crate::LaunchError::Other(message)) => Err(message),
            }
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "close"]) => {
            crate::close_profile_in(ctx, (*id).into())
                .await
                .map(|closed| json!({"closed":closed}))
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "cookies", "inject"]) => {
            if let Err(message) = only_fields(&body, &["cookies", "url"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let cookies = match optional_string(&body, "cookies") {
                Ok(value) => value,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let url = match optional_string(&body, "url") {
                Ok(value) => value,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            match crate::guardrails::check_and_record(ctx, id, "inject_cookies", 1).await {
                Ok(()) => match ensure_inject_cookies_source(ctx, id, cookies.as_deref()) {
                    Ok(()) => crate::inject_profile_cookies_in(
                        ctx,
                        id,
                        cookies.as_deref(),
                        url.as_deref(),
                    )
                    .await
                    .map(|injected| json!({"profileId":id,"injected":injected})),
                    Err(err) => Err(err),
                },
                Err(err) => Err(err),
            }
        }
        (&Method::GET, ["", "api", "v1", "profiles", id, "cookies", "export"]) => {
            let save = match query_param(query, "save") {
                None | Some("false") | Some("0") => false,
                Some("true") | Some("1") => true,
                Some(_) => return error(StatusCode::BAD_REQUEST, "save 仅接受 true 或 false"),
            };
            match crate::guardrails::check_and_record(ctx, id, "export_cookies", 1).await {
                Ok(()) => crate::export_profile_cookies_in(ctx, id, save).await,
                Err(err) => Err(err),
            }
        }
        (&Method::GET, ["", "api", "v1", "profiles", id, "storage-state"]) => {
            let include_idb = match query_param(query, "includeIndexedDb") {
                None | Some("true") | Some("1") => true,
                Some("false") | Some("0") => false,
                Some(_) => return error(StatusCode::BAD_REQUEST, "includeIndexedDb 仅接受 true 或 false"),
            };
            export_storage_state_action(ctx, id, include_idb).await
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "storage-state"]) => {
            let (state_val, nav) = if body.get("storageState").is_some() {
                let nav = body.get("navigateOrigin").and_then(Value::as_bool).unwrap_or(true);
                (body.get("storageState").cloned().unwrap_or(Value::Null), nav)
            } else {
                let nav = query_param(query, "navigateOrigin") != Some("false");
                (body, nav)
            };
            import_storage_state_action(ctx, id, &state_val, nav).await
        }
        (&Method::GET, ["", "api", "v1", "profiles", id, "guardrails"]) => {
            crate::guardrails::get_profile_guardrails_in(ctx, id)
        }
        (&Method::PUT | &Method::POST, ["", "api", "v1", "profiles", id, "guardrails"]) => {
            if let Some(action) = body.get("action").and_then(Value::as_str) {
                let reason = body.get("reason").and_then(Value::as_str);
                manage_guardrails_action(
                    app_opt,
                    ctx,
                    id,
                    action,
                    body.get("guardrails"),
                    reason,
                )
                .await
                .map(|(v, _)| v)
            } else {
                let g_val = body.get("guardrails").cloned().unwrap_or(body);
                manage_guardrails_action(app_opt, ctx, id, "configure", Some(&g_val), None)
                    .await
                    .map(|(v, _)| v)
            }
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "page", "navigate"]) => {
            let Some(url) = body.get("url").and_then(Value::as_str) else {
                return error(StatusCode::BAD_REQUEST, "缺少 url 参数");
            };
            let timeout_ms = body.get("timeoutMs").and_then(Value::as_u64).unwrap_or(15_000);
            page_navigate_action(app_opt, ctx, id, url, timeout_ms).await
        }
        (&Method::GET | &Method::POST, ["", "api", "v1", "profiles", id, "page", "snapshot"]) => {
            let max_nodes = query_param(query, "maxNodes")
                .and_then(|v| v.parse::<usize>().ok())
                .or_else(|| body.get("maxNodes").and_then(Value::as_u64).map(|n| n as usize))
                .unwrap_or(80);
            page_snapshot_action(app_opt, ctx, id, max_nodes).await
        }
        (&Method::GET | &Method::POST, ["", "api", "v1", "profiles", id, "page", "screenshot"]) => {
            let format = query_param(query, "format")
                .or_else(|| body.get("format").and_then(Value::as_str))
                .unwrap_or("png");
            let quality = query_param(query, "quality")
                .and_then(|v| v.parse::<u8>().ok())
                .or_else(|| body.get("quality").and_then(Value::as_u64).map(|n| n as u8))
                .unwrap_or(85);
            page_screenshot_action(ctx, id, format, quality).await
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "page", "click"]) => {
            let backend_node_id = body.get("backendNodeId").and_then(Value::as_i64);
            let selector = body.get("selector").and_then(Value::as_str);
            let button = body.get("button").and_then(Value::as_str).unwrap_or("left");
            let click_count = body.get("clickCount").and_then(Value::as_i64).unwrap_or(1);
            human_click_action(ctx, id, backend_node_id, selector, button, click_count).await
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "page", "type"]) => {
            let Some(text) = body.get("text").and_then(Value::as_str) else {
                return error(StatusCode::BAD_REQUEST, "缺少 text 参数");
            };
            let backend_node_id = body.get("backendNodeId").and_then(Value::as_i64);
            let selector = body.get("selector").and_then(Value::as_str);
            let clear_first = body.get("clearFirst").and_then(Value::as_bool).unwrap_or(false);
            human_type_action(ctx, id, text, backend_node_id, selector, clear_first).await
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "page", "scroll"]) => {
            let Some(delta_y) = body.get("deltaY").and_then(Value::as_f64) else {
                return error(StatusCode::BAD_REQUEST, "缺少 deltaY 参数");
            };
            let delta_x = body.get("deltaX").and_then(Value::as_f64).unwrap_or(0.0);
            human_scroll_action(ctx, id, delta_y, delta_x).await
        }
        (&Method::POST, ["", "api", "v1", "profiles", id, "page", "upload"]) => {
            if let Err(message) = only_fields(&body, &["files", "backendNodeId", "selector"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let files: Vec<String> = match body.get("files").cloned().map(serde_json::from_value) {
                Some(Ok(list)) => list,
                _ => return error(StatusCode::BAD_REQUEST, "files 必须是字符串数组"),
            };
            if files.is_empty() || files.iter().any(|f| f.trim().is_empty()) {
                return error(StatusCode::BAD_REQUEST, "files 不能为空字符串数组");
            }
            let backend_node_id = match body.get("backendNodeId") {
                None | Some(Value::Null) => None,
                Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64(),
                Some(_) => return error(StatusCode::BAD_REQUEST, "backendNodeId 必须是整数"),
            };
            let selector = match optional_string(&body, "selector") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            page_upload_files_action(ctx, id, &files, backend_node_id, selector.as_deref()).await
        }
        (&Method::GET, ["", "api", "v1", "team-hub", "posts"]) => {
            let group = decoded_query_param(query, "group");
            let status = decoded_query_param(query, "status");
            let profile_id = decoded_query_param(query, "profileId");
            let platform = decoded_query_param(query, "platform");
            let limit = match decoded_query_param(query, "limit") {
                None => None,
                Some(raw) => match raw.parse::<usize>() {
                    Ok(v) if (1..=500).contains(&v) => Some(v),
                    _ => return error(StatusCode::BAD_REQUEST, "limit 必须是 1-500 整数"),
                },
            };
            crate::team_hub::list_posts_in(ctx, group, status, profile_id, platform, limit)
                .await
                .map(|posts| json!({ "posts": posts }))
        }
        (&Method::POST, ["", "api", "v1", "team-hub", "posts"]) => {
            let input: crate::team_hub::CreateHubPostInput = match serde_json::from_value(body) {
                Ok(v) => v,
                Err(_) => return error(StatusCode::BAD_REQUEST, "作品参数格式无效"),
            };
            crate::team_hub::create_hub_post_in(ctx, input)
                .await
                .map(|post| json!(post))
        }
        (&Method::POST, ["", "api", "v1", "team-hub", "messages"]) => {
            if let Err(message) = only_fields(&body, &["channelGroup", "body", "postId"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let channel_group = match optional_string(&body, "channelGroup") {
                Ok(Some(g)) if !g.trim().is_empty() => g,
                Ok(_) => "*".to_string(),
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let msg_body = match optional_string(&body, "body") {
                Ok(Some(b)) if !b.trim().is_empty() => b,
                Ok(_) => return error(StatusCode::BAD_REQUEST, "缺少消息正文 body"),
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let post_id = match optional_string(&body, "postId") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            crate::team_hub::send_hub_message_in(ctx, channel_group, msg_body, post_id)
                .await
                .map(|msg| json!(msg))
        }
        (&Method::POST, ["", "api", "v1", "team-hub", "posts", post_id, "download-media"]) => {
            if let Err(message) =
                only_fields(&body, &["mediaId", "claimForProfileId", "saveAsPath"])
            {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let media_id = match optional_string(&body, "mediaId") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let claim_for_profile_id = match optional_string(&body, "claimForProfileId") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let save_as_path = match optional_string(&body, "saveAsPath") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            crate::team_hub::download_hub_media_in(
                ctx,
                Some((*post_id).to_string()),
                media_id,
                claim_for_profile_id,
                save_as_path,
            )
            .await
            .map(|downloaded| json!(downloaded))
        }
        (&Method::PATCH, ["", "api", "v1", "team-hub", "posts", post_id, "status"]) => {
            if let Err(message) =
                only_fields(&body, &["status", "profileId", "publishedUrl", "note"])
            {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let status = match optional_string(&body, "status") {
                Ok(Some(s)) if !s.trim().is_empty() => s,
                Ok(_) => return error(StatusCode::BAD_REQUEST, "缺少 status 参数"),
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let profile_id = match optional_string(&body, "profileId") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let published_url = match optional_string(&body, "publishedUrl") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            let note = match optional_string(&body, "note") {
                Ok(v) => v,
                Err(message) => return error(StatusCode::BAD_REQUEST, message),
            };
            crate::team_hub::update_hub_post_status_in(
                ctx,
                (*post_id).to_string(),
                status,
                profile_id,
                published_url,
                note,
            )
            .await
            .map(|post| json!(post))
        }
        (&Method::POST, ["", "api", "v1", "proxies", id, "test"]) => {
            crate::test_proxy_in(ctx, (*id).into())
                .await
                .map(|result| json!(result))
        }
        _ => return error(StatusCode::NOT_FOUND, "接口不存在"),
    };
    match result {
        Ok(data) => success(data),
        Err(message) if message.starts_with("RATE_LIMIT_COOLDOWN:") => {
            error(StatusCode::TOO_MANY_REQUESTS, message)
        }
        Err(message) if message.starts_with("NEEDS_HUMAN_TAKEOVER:") => {
            error(StatusCode::CONFLICT, message)
        }
        Err(message) => error(StatusCode::BAD_REQUEST, message),
    }
}

pub(super) fn query_param<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then_some(value)
    })
}

pub(super) fn decoded_query_param(query: Option<&str>, name: &str) -> Option<String> {
    let mut url = reqwest::Url::parse("http://localhost/").ok()?;
    url.set_query(query);
    url.query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}
