use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{Emitter, Manager};
use tokio::net::TcpListener;
use crate::cdp;
use crate::launcher::{active_agent_port, list_running_sessions};
use crate::AppContext;

use super::{
    verify_post_csrf,
    error_response,
    ServerState,
    REMOTE_UI,
    extract_client_limiter_key,
    json_response,
    parse_body,
    tokens_match,
    SESSION_COOKIE,
    SESSION_TTL,
    session_cookie,
    targets_from_list,
    check_auth,
    VERSION,
    access_url,
    page_ws_from_targets,
    CachedThumbnail,
};
use super::screencast::{OVERVIEW_CDP_TIMEOUT, THUMBNAIL_TTL, ws_screencast};
use super::input::{validate_navigate_url};

pub(super) async fn post_csrf_middleware(
    request: axum::http::Request<Body>,
    next: axum::middleware::Next,
) -> Response {
    if let Err(reason) = verify_post_csrf(request.headers()) {
        return error_response(StatusCode::FORBIDDEN, reason);
    }
    next.run(request).await
}

pub(super) async fn serve(state: Arc<ServerState>, listener: TcpListener) {
    use axum::serve::ListenerExt as _;
    let edge_get = super::k30_remote::edge_get_router().layer(
        axum::middleware::from_fn(super::k30_remote::sanitize_team_response),
    );
    let edge_post = super::k30_remote::edge_post_router().layer(
        axum::middleware::from_fn(super::k30_remote::sanitize_team_response),
    );
    let csrf_posts = Router::new()
        .route("/remote/api/logout", post(api_logout))
        .route("/remote/api/profiles/{id}/launch", post(api_launch))
        .route("/remote/api/profiles/{id}/close", post(api_close))
        .route("/remote/api/profiles/{id}/takeover", post(api_takeover))
        .route("/remote/api/profiles/{id}/navigate", post(api_navigate))
        .route("/remote/api/profiles/{id}/reload", post(api_reload))
        .route("/remote/api/profiles/{id}/back", post(api_back))
        .route("/remote/api/profiles/{id}/forward", post(api_forward))
        .route("/remote/api/profiles/{id}/tabs/new", post(api_tab_new))
        .route("/remote/api/profiles/{id}/tabs/close", post(api_tab_close))
        .route("/remote/api/cookie-bot/stop", post(api_cookie_bot_stop))
        .merge(edge_post)
        .route_layer(axum::middleware::from_fn(post_csrf_middleware));
    let router = Router::new()
        .route("/remote", get(index_page))
        .route("/remote/", get(index_page))
        .route("/remote/api/login", post(api_login))
        .route("/remote/api/overview", get(api_overview))
        .route("/remote/api/profiles", get(api_profiles))
        .route("/remote/api/profiles/{id}/targets", get(api_targets))
        .route("/remote/api/profiles/{id}/thumbnail", get(api_thumbnail))
        .route("/remote/api/profiles/{id}/credentials", get(api_credentials))
        .route("/remote/ws/screencast/{id}", get(ws_screencast))
        .merge(edge_get)
        .merge(super::k30_stream_relay::k30_stream_router())
        .merge(csrf_posts)
        .fallback(|| async { error_response(StatusCode::NOT_FOUND, "接口不存在") })
        .with_state(state);
    let listener = listener.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    if let Err(error) = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    {
        eprintln!("远程监工服务已退出：{error}");
    }
}

pub(super) async fn index_page() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/html; charset=utf-8")
        .header("cache-control", "no-store")
        .body(Body::from(REMOTE_UI))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "页面加载失败"))
}

pub(super) async fn api_login(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = Instant::now();
    let limiter_key = extract_client_limiter_key(addr.ip(), &headers);
    if let Some(retry) = state.limiter.locked_seconds(limiter_key, now) {
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "尝试过于频繁，请稍后再试", "retryAfterSeconds": retry }),
        );
    }
    #[derive(Deserialize)]
    struct LoginBody {
        token: String,
    }
    let body: LoginBody = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    if tokens_match(body.token.trim(), &state.config.access_token) {
        state.limiter.record_success(limiter_key);
        let sid = state.sessions.create(now);
        let cookie = format!(
            "{SESSION_COOKIE}={sid}; HttpOnly; SameSite=Strict; Path=/remote; Max-Age={}",
            SESSION_TTL.as_secs()
        );
        let mut response = json_response(StatusCode::OK, json!({ "ok": true }));
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().insert(SET_COOKIE, value);
        }
        return response;
    }
    if let Some(retry) = state.limiter.record_failure(limiter_key, now) {
        return json_response(
            StatusCode::TOO_MANY_REQUESTS,
            json!({ "error": "尝试过于频繁，请稍后再试", "retryAfterSeconds": retry }),
        );
    }
    error_response(StatusCode::UNAUTHORIZED, "口令错误")
}

pub(super) async fn api_logout(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Some(sid) = session_cookie(&headers) {
        state.sessions.remove(&sid);
    }
    let mut response = json_response(StatusCode::OK, json!({ "ok": true }));
    let clear = format!(
        "{SESSION_COOKIE}=; HttpOnly; SameSite=Strict; Path=/remote; Max-Age=0"
    );
    if let Ok(value) = HeaderValue::from_str(&clear) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    response
}

pub(super) async fn fetch_active_tab_info(client: &reqwest::Client, cdp_port: u16) -> Option<(String, String)> {
    let response = match client
        .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            eprintln!("[remote_console] 读取活动标签页失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    if !response.status().is_success() {
        return None;
    }
    let bytes = match response.bytes().await {
        Ok(data) => data,
        Err(err) => {
            eprintln!("[remote_console] 读取活动标签页响应体失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    let targets = match targets_from_list(&bytes) {
        Ok(list) => list,
        Err(err) => {
            eprintln!("[remote_console] 解析活动标签页列表失败 (port={cdp_port}): {err}");
            return None;
        }
    };
    let first = targets.first()?;
    let title = first.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let url = first.get("url").and_then(Value::as_str).unwrap_or("").to_string();
    Some((title, url))
}

pub(super) async fn build_profiles_payload(state: &ServerState) -> Vec<Value> {
    let sessions = list_running_sessions(&state.ctx.sessions).await;
    let tab_client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(OVERVIEW_CDP_TIMEOUT)
        .build()
        .ok();
    let tab_futures = sessions.iter().filter_map(|view| {
        if view.mode != "agent" {
            return None;
        }
        let port = view.cdp_port?;
        let client = tab_client.as_ref()?.clone();
        let profile_id = view.profile_id.clone();
        Some(async move {
            let info = fetch_active_tab_info(&client, port).await;
            (profile_id, info)
        })
    });
    let tab_results: HashMap<String, (String, String)> = futures_util::future::join_all(tab_futures)
        .await
        .into_iter()
        .filter_map(|(id, info)| info.map(|v| (id, v)))
        .collect();

    state
        .ctx
        .read(|persisted| {
            let profiles: Vec<Value> = persisted
                .profiles
                .iter()
                .map(|profile| {
                    let running = sessions.iter().find(|view| view.profile_id == profile.id);
                    let proxy_label = profile
                        .proxy_id
                        .as_ref()
                        .and_then(|proxy_id| persisted.proxies.iter().find(|proxy| &proxy.id == proxy_id))
                        .map(|proxy| format!("{}:{}", proxy.host, proxy.port))
                        .unwrap_or_default();
                    let is_agent = running.is_some_and(|view| view.mode == "agent" && view.cdp_port.is_some());
                    let tab = tab_results.get(&profile.id);
                    json!({
                        "id": profile.id,
                        "name": profile.name,
                        "group": profile.group,
                        "platform": profile.platform,
                        "startUrl": profile.start_url,
                        "running": running.is_some(),
                        "mode": running.map(|view| view.mode.clone()),
                        "cdpPort": running.and_then(|view| view.cdp_port),
                        "needsHuman": running.map(|view| view.needs_human).unwrap_or(false),
                        "proxyLabel": proxy_label,
                        "supported": true,
                        "activeTitle": tab.map(|(title, _)| title.as_str()),
                        "activeUrl": tab.map(|(_, url)| url.as_str()),
                        "hasThumbnail": is_agent,
                    })
                })
                .collect();
            Ok(profiles)
        })
        .unwrap_or_default()
}

pub(super) async fn api_overview(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let payload = build_profiles_payload(&state).await;
    let cookie_bot = crate::cookie_bot::snapshot_shared(&state.app.state::<crate::cookie_bot::CookieBotManager>());
    json_response(
        StatusCode::OK,
        json!({
            "host": {
                "title": "Xiya Browser",
                "version": VERSION,
                "bindHost": state.config.bind_host,
                "port": state.config.port,
                "online": state.online.load(Ordering::SeqCst),
                "allowCredentialCopy": state.config.allow_credential_copy,
                "accessUrl": access_url(&state.config, state.config.port),
            },
            "profiles": payload,
            "cookieBot": {
                "running": cookie_bot.running,
                "mode": cookie_bot.mode,
                "current": cookie_bot.current,
                "logs": cookie_bot.logs.iter().rev().take(5).cloned().collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>(),
            },
        }),
    )
}

pub(super) async fn api_profiles(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let payload = build_profiles_payload(&state).await;
    json_response(StatusCode::OK, json!({ "profiles": payload }))
}

pub(super) fn profile_not_found(id: &str) -> Response {
    error_response(StatusCode::BAD_REQUEST, format!("找不到环境: {id}"))
}

pub(super) async fn api_launch(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    _body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    match crate::launch_profile_with_options(&state.ctx, profile_id.clone(), Some("agent".to_string()), true)
        .await
        .map_err(String::from)
    {
        Ok(view) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(
                StatusCode::OK,
                json!({
                    "profileId": view.profile_id,
                    "mode": view.mode,
                    "pid": view.pid,
                    "cdpPort": view.cdp_port,
                    "wsEndpoint": view.ws_endpoint,
                    "status": "running",
                }),
            )
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

pub(super) async fn api_close(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    match crate::close_profile_in(&state.ctx, profile_id.clone()).await {
        Ok(closed) => {
            if let Ok(mut cache) = state.thumbnail_cache.lock() {
                cache.remove(&profile_id);
            }
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(StatusCode::OK, json!({ "closed": closed }))
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

pub(super) async fn api_takeover(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Deserialize)]
    struct TakeoverBody {
        #[serde(rename = "needsHuman")]
        needs_human: bool,
    }
    let body: TakeoverBody = match parse_body(&body) {
        Ok(body) => body,
        Err(response) => return response,
    };
    let sessions = list_running_sessions(&state.ctx.sessions).await;
    let Some(view) = sessions.iter().find(|view| view.profile_id == profile_id) else {
        return profile_not_found(&profile_id);
    };
    let pid = view.pid;
    match crate::set_session_takeover_in(&state.app, &state.ctx, &profile_id, pid, body.needs_human)
        .await
    {
        Ok(()) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(
                StatusCode::OK,
                json!({ "ok": true, "needsHuman": body.needs_human }),
            )
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

pub(super) async fn fetch_targets_json(cdp_port: u16) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(format!("http://127.0.0.1:{cdp_port}/json/list"))
        .send()
        .await
        .map_err(|_| "浏览器暂未提供标签页列表".to_string())?;
    if !response.status().is_success() {
        return Err("浏览器未返回标签页列表".to_string());
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|_| "读取标签页列表超时".to_string())?;
    Ok(bytes.to_vec())
}

pub(super) async fn page_ws_for(
    ctx: &AppContext,
    profile_id: &str,
    target_id: Option<&str>,
) -> Result<String, String> {
    let port = active_agent_port(&ctx.sessions, profile_id).await?;
    if let Some(target_id) = target_id.filter(|id| !id.is_empty()) {
        let listing = fetch_targets_json(port).await?;
        page_ws_from_targets(&listing, target_id)
    } else {
        cdp::wait_page_ws(port, cdp::DEFAULT_CDP_TIMEOUT).await
    }
}

pub(super) fn jpeg_response(jpeg: Bytes) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "image/jpeg")
        .header(CACHE_CONTROL, "private, max-age=2")
        .body(Body::from(jpeg))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "缩略图响应构建失败"))
}

pub(super) async fn api_thumbnail(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if let Ok(mut cache) = state.thumbnail_cache.lock() {
        cache.retain(|_, entry| entry.captured_at.elapsed() < THUMBNAIL_TTL);
        if let Some(cached) = cache.get(&profile_id) {
            return jpeg_response(cached.jpeg.clone());
        }
    }
    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::NOT_FOUND, error),
    };
    let ws_url = match cdp::wait_page_ws(port, Duration::from_millis(800)).await {
        Ok(ws_url) => ws_url,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let capture = async {
        let mut client = cdp::CdpClient::connect(&ws_url).await?;
        let result = client
            .call(
                "Page.captureScreenshot",
                json!({
                    "format": "jpeg",
                    "quality": 55,
                    "optimizeForSpeed": true,
                }),
            )
            .await?;
        let data = result
            .get("data")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "浏览器未返回缩略图数据".to_string())?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| "缩略图解码失败".to_string())?;
        Ok::<Bytes, String>(Bytes::from(bytes))
    };
    let jpeg = match tokio::time::timeout(Duration::from_millis(2500), capture).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(error)) => return error_response(StatusCode::BAD_GATEWAY, error),
        Err(_) => return error_response(StatusCode::GATEWAY_TIMEOUT, "获取缩略图超时"),
    };
    if let Ok(mut cache) = state.thumbnail_cache.lock() {
        cache.insert(
            profile_id,
            CachedThumbnail {
                jpeg: jpeg.clone(),
                captured_at: Instant::now(),
            },
        );
    }
    jpeg_response(jpeg)
}

pub(super) async fn api_targets(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    match fetch_targets_json(port).await.and_then(|listing| targets_from_list(&listing)) {
        Ok(targets) => json_response(StatusCode::OK, json!({ "targets": targets })),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

#[derive(Default, Deserialize)]
pub(super) struct PageCommandBody {
    #[serde(default)]
    url: String,
    #[serde(default, rename = "targetId")]
    target_id: Option<String>,
}

pub(super) async fn read_page_command(body: &Bytes, require_url: bool) -> Result<PageCommandBody, Response> {
    if body.is_empty() {
        return Ok(PageCommandBody::default());
    }
    let parsed: PageCommandBody = parse_body(body)?;
    if require_url {
        validate_navigate_url(&parsed.url).map_err(|error| error_response(StatusCode::BAD_REQUEST, error))?;
    }
    Ok(parsed)
}

pub(super) async fn run_page_command(
    state: &Arc<ServerState>,
    profile_id: &str,
    page: &PageCommandBody,
    command: &'static str,
) -> Response {
    let ws_url = match page_ws_for(&state.ctx, profile_id, page.target_id.as_deref()).await {
        Ok(ws_url) => ws_url,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let mut client = match cdp::CdpClient::connect(&ws_url).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("连接浏览器调试接口失败：{error}"))
        }
    };
    let result = match command {
        "navigate" => {
            let _ = client.call("Page.enable", json!({})).await;
            client
                .call("Page.navigate", json!({ "url": page.url.trim() }))
                .await
                .map(|_| ())
        }
        "reload" => {
            let _ = client.call("Page.enable", json!({})).await;
            client.call("Page.reload", json!({ "ignoreCache": true })).await.map(|_| ())
        }
        "back" | "forward" => {
            let _ = client.call("Page.enable", json!({})).await;
            match client.call("Page.getNavigationHistory", json!({})).await {
                Ok(history) => {
                    let current_idx = history
                        .get("currentIndex")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let entries = history
                        .get("entries")
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let target_idx = if command == "back" {
                        current_idx.checked_sub(1)
                    } else {
                        current_idx.checked_add(1)
                    };
                    if let Some(entry_id) = target_idx
                        .and_then(|idx| usize::try_from(idx).ok())
                        .and_then(|idx| entries.get(idx))
                        .and_then(|entry| entry.get("id"))
                        .and_then(Value::as_i64)
                    {
                        client
                            .call("Page.navigateToHistoryEntry", json!({ "entryId": entry_id }))
                            .await
                            .map(|_| ())
                    } else {
                        Ok(())
                    }
                }
                Err(error) => Err(error),
            }
        }
        _ => Err("未知页面指令".to_string()),
    };
    drop(client);
    match result {
        Ok(()) => json_response(StatusCode::OK, json!({ "ok": true })),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

pub(super) async fn api_navigate(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, true).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "navigate").await
}

pub(super) async fn api_reload(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "reload").await
}

pub(super) async fn api_back(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "back").await
}

pub(super) async fn api_forward(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let page = match read_page_command(&body, false).await {
        Ok(page) => page,
        Err(response) => return response,
    };
    run_page_command(&state, &profile_id, &page, "forward").await
}

pub(super) async fn api_tab_new(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Default, Deserialize)]
    struct NewTabBody {
        #[serde(default)]
        url: Option<String>,
    }
    let parsed: NewTabBody = if body.is_empty() {
        NewTabBody::default()
    } else {
        match parse_body(&body) {
            Ok(parsed) => parsed,
            Err(response) => return response,
        }
    };
    let raw_url = parsed.url.unwrap_or_default();
    let trimmed = raw_url.trim();
    let target_url = if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("about:blank") {
        "about:blank".to_string()
    } else {
        match validate_navigate_url(trimmed) {
            Ok(valid) => valid,
            Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
        }
    };

    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let browser_ws = match cdp::wait_cdp_ready(port, Duration::from_secs(4)).await {
        Ok(ws) => ws,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let mut browser = match cdp::CdpClient::connect(&browser_ws).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_GATEWAY, format!("连接浏览器主通道失败：{error}"))
        }
    };
    let created = match browser
        .call("Target.createTarget", json!({ "url": target_url }))
        .await
    {
        Ok(value) => value,
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("新建标签页失败：{error}"))
        }
    };
    let Some(target_id) = created
        .get("targetId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
    else {
        return error_response(StatusCode::BAD_GATEWAY, "浏览器未返回新标签页 ID");
    };
    let _ = browser
        .call("Target.activateTarget", json!({ "targetId": target_id }))
        .await;
    drop(browser);

    let mut targets = Vec::new();
    for _ in 0..10 {
        if let Ok(listing) = fetch_targets_json(port).await {
            if page_ws_from_targets(&listing, &target_id).is_ok() {
                targets = targets_from_list(&listing).unwrap_or_default();
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(35)).await;
    }

    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "targetId": target_id,
            "url": target_url,
            "targets": targets,
        }),
    )
}

pub(super) async fn api_tab_close(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    #[derive(Deserialize)]
    struct CloseTabBody {
        #[serde(rename = "targetId")]
        target_id: String,
    }
    let parsed: CloseTabBody = match parse_body(&body) {
        Ok(parsed) => parsed,
        Err(response) => return response,
    };
    let target_id = parsed.target_id.trim().to_string();
    if target_id.is_empty() {
        return error_response(StatusCode::BAD_REQUEST, "缺少要关闭的标签页 ID");
    }

    let port = match active_agent_port(&state.ctx.sessions, &profile_id).await {
        Ok(port) => port,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let before_targets = match fetch_targets_json(port)
        .await
        .and_then(|listing| targets_from_list(&listing))
    {
        Ok(targets) => targets,
        Err(error) => return error_response(StatusCode::BAD_REQUEST, error),
    };
    let Some(idx) = before_targets
        .iter()
        .position(|t| t.get("id").and_then(Value::as_str) == Some(target_id.as_str()))
    else {
        return error_response(StatusCode::NOT_FOUND, "找不到该标签页，可能已关闭");
    };
    if before_targets.len() <= 1 {
        return error_response(
            StatusCode::BAD_REQUEST,
            "至少需保留一个标签页，如需关闭浏览器请返回总览点击停止",
        );
    }
    let next_target_id = if idx > 0 {
        before_targets[idx - 1]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    } else {
        before_targets[1]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };

    let browser_ws = match cdp::wait_cdp_ready(port, Duration::from_secs(4)).await {
        Ok(ws) => ws,
        Err(error) => return error_response(StatusCode::BAD_GATEWAY, error),
    };
    let mut browser = match cdp::CdpClient::connect(&browser_ws).await {
        Ok(client) => client,
        Err(error) => {
            return error_response(StatusCode::BAD_GATEWAY, format!("连接浏览器主通道失败：{error}"))
        }
    };
    match browser
        .call("Target.closeTarget", json!({ "targetId": target_id }))
        .await
    {
        Ok(res) => {
            if res.get("success").and_then(Value::as_bool) == Some(false) {
                return error_response(StatusCode::BAD_REQUEST, "浏览器拒绝关闭该标签页");
            }
        }
        Err(error) => {
            return error_response(StatusCode::BAD_REQUEST, format!("关闭标签页失败：{error}"))
        }
    }
    if !next_target_id.is_empty() {
        let _ = browser
            .call("Target.activateTarget", json!({ "targetId": next_target_id }))
            .await;
    }
    drop(browser);

    tokio::time::sleep(Duration::from_millis(25)).await;
    let after_targets = fetch_targets_json(port)
        .await
        .and_then(|listing| targets_from_list(&listing))
        .unwrap_or_else(|_| {
            before_targets
                .into_iter()
                .filter(|t| t.get("id").and_then(Value::as_str) != Some(target_id.as_str()))
                .collect()
        });

    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "closedTargetId": target_id,
            "nextTargetId": next_target_id,
            "targets": after_targets,
        }),
    )
}

pub(super) async fn api_credentials(
    State(state): State<Arc<ServerState>>,
    Path(profile_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    if !state.config.allow_credential_copy {
        return error_response(StatusCode::FORBIDDEN, "主机未开启远程复制凭据");
    }
    if let Err(error) = crate::team_sync::ensure_cookie_export_allowed(&state.ctx) {
        return error_response(StatusCode::FORBIDDEN, error);
    }
    match state.ctx.read(|persisted| {
        persisted
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| {
                json!({
                    "profileId": profile.id,
                    "username": profile.account_username,
                    "password": profile.account_password,
                })
            })
            .ok_or_else(|| format!("找不到环境: {profile_id}"))
    }) {
        Ok(value) => json_response(StatusCode::OK, value),
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

pub(super) async fn api_cookie_bot_stop(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(response) = check_auth(&state, &headers) {
        return response;
    }
    let manager = state.app.state::<crate::cookie_bot::CookieBotManager>();
    match crate::cookie_bot::request_stop_shared(&manager) {
        Ok(_) => {
            let _ = state.app.emit("local-api-state-changed", ());
            json_response(StatusCode::OK, json!({ "ok": true }))
        }
        Err(error) => error_response(StatusCode::BAD_REQUEST, error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScreencastQuery {
    #[serde(default)]
    pub(super) target_id: Option<String>,
    #[serde(default)]
    pub(super) quality: Option<u8>,
    #[serde(default)]
    pub(super) max_width: Option<u32>,
    #[serde(default)]
    pub(super) max_height: Option<u32>,
    #[serde(default)]
    pub(super) max_fps: Option<u8>,
    #[serde(default)]
    pub(super) every_nth_frame: Option<u8>,
    #[serde(default)]
    pub(super) vw: Option<u32>,
    #[serde(default)]
    pub(super) vh: Option<u32>,
    #[serde(default)]
    pub(super) dpr: Option<f64>,
}
