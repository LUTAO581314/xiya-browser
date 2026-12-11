use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN, WWW_AUTHENTICATE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::launcher::list_running_sessions;
use crate::models::{Profile, RunningSessionView};
use crate::AppContext;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const SERVICE_NAME: &str = "xiya-browser-local";
const DEFAULT_PORT: u16 = 18910;
const MCP_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
const REQUEST_LIMIT: usize = 64 * 1024;
/// Cookie 注入请求体单独放宽到 512 KiB，其余端点仍为 64 KiB。
const COOKIE_REQUEST_LIMIT: usize = 512 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    api_enabled: bool,
    api_port: u16,
    api_token: String,
    allow_proxy_hosts: Vec<String>,
    allow_proxy_origins: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            api_enabled: true,
            api_port: DEFAULT_PORT,
            api_token: String::new(),
            allow_proxy_hosts: Vec::new(),
            allow_proxy_origins: Vec::new(),
        }
    }
}

impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("api_enabled", &self.api_enabled)
            .field("api_port", &self.api_port)
            .finish_non_exhaustive()
    }
}

fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

#[derive(Clone, Default)]
pub struct Controller(Arc<Mutex<Runtime>>);

#[derive(Default)]
struct Runtime {
    port: Option<u16>,
    accept: Option<JoinHandle<()>>,
    error: Option<String>,
    discovery_dir: Option<PathBuf>,
    discovery_lock: Option<fs::File>,
    instance_id: Option<uuid::Uuid>,
}

fn lock_discovery(dir: &Path) -> Result<fs::File, String> {
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .open(dir.join(".api-discovery.lock"))
        .map_err(|error| format!("无法打开本地 API 发现文件锁：{error}"))?;
    file.try_lock().map_err(|error| format!("无法锁定本地 API 发现文件：{error}"))?;
    Ok(file)
}

fn write_discovery_file(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!("{name}.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn clear_discovery(dir: &Path) {
    for name in ["api.port", "api.endpoint.json"] {
        let _ = fs::remove_file(dir.join(name));
    }
}

fn publish_discovery(dir: &Path, port: u16, instance_id: uuid::Uuid) -> io::Result<()> {
    let endpoint = json!({
        "service": SERVICE_NAME,
        "port": port,
        "instanceId": instance_id,
    });
    write_discovery_file(dir, "api.endpoint.json", endpoint.to_string().as_bytes())?;
    write_discovery_file(dir, "api.port", format!("{port}\n").as_bytes())
}

impl Controller {
    pub fn stop(&self) {
        if let Ok(mut runtime) = self.0.lock() {
            runtime.stop();
        }
    }
}

impl Runtime {
    fn stop(&mut self) {
        self.stop_listening();
        self.discovery_lock.take();
    }

    fn stop_listening(&mut self) {
        if let Some(task) = self.accept.take() {
            task.abort();
        }
        self.port = None;
        self.instance_id = None;
        if let Some(dir) = self.discovery_dir.take() {
            clear_discovery(&dir);
        }
    }

    fn listen(&mut self, app: AppHandle, listener: TcpListener, port: u16, dir: &Path) {
        self.stop_listening();
        self.port = Some(port);
        let instance_id = uuid::Uuid::new_v4();
        self.instance_id = Some(instance_id);
        self.discovery_dir = Some(dir.to_path_buf());
        self.accept = Some(tokio::spawn(serve(app, listener, port)));
        self.publish(dir);
    }

    fn publish(&mut self, dir: &Path) {
        let (Some(port), Some(instance_id)) = (self.port, self.instance_id) else {
            return;
        };
        self.error = publish_discovery(dir, port, instance_id).err().map(|error| {
            clear_discovery(dir);
            format!("API 已监听，但无法写入端口发现文件：{error}")
        });
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    api_enabled: bool,
    api_port: u16,
    api_token: String,
    allow_proxy_hosts: Vec<String>,
    allow_proxy_origins: Vec<String>,
    address: Option<String>,
    error: Option<String>,
}

impl Status {
    fn from(settings: Settings, runtime: &Runtime) -> Self {
        Self {
            api_enabled: settings.api_enabled,
            api_port: settings.api_port,
            api_token: settings.api_token,
            allow_proxy_hosts: settings.allow_proxy_hosts,
            allow_proxy_origins: settings.allow_proxy_origins,
            address: runtime.port.map(|port| format!("http://127.0.0.1:{port}")),
            error: runtime.error.clone(),
        }
    }
}

fn bind(port: u16) -> Result<(TcpListener, u16), String> {
    let socket = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .map_err(|error| format!("本地 API 监听失败：{error}"))?;
    let port = socket
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    socket
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let listener = TcpListener::from_std(socket).map_err(|error| error.to_string())?;
    Ok((listener, port))
}

fn settings(ctx: &AppContext) -> Result<Settings, String> {
    ctx.read(|state| Ok(state.local_api.clone()))
}

pub fn start(app: &AppHandle) {
    let ctx = app.state::<AppContext>();
    if let Ok(mut runtime) = ctx.local_api.0.lock() {
        let result = (|| {
            let claim = if runtime.discovery_lock.is_none() {
                Some(lock_discovery(&ctx.data_dir)?)
            } else {
                None
            };
            if runtime.port.is_none() {
                clear_discovery(&ctx.data_dir);
            }
            let mut config = settings(&ctx)?;
            if config.api_token.is_empty() {
                config.api_token = new_token();
                ctx.change(|state| {
                    state.local_api = config.clone();
                    Ok(())
                })?;
            }
            if config.api_enabled && runtime.port.is_none() {
                let (listener, port) = bind(config.api_port)?;
                if claim.is_some() {
                    runtime.discovery_lock = claim;
                }
                runtime.listen(app.clone(), listener, port, &ctx.data_dir);
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = result {
            runtime.error = Some(error);
        }
    };
}

#[tauri::command]
pub async fn get_local_api(ctx: State<'_, AppContext>) -> Result<Status, String> {
    let runtime = ctx.local_api.0.lock().map_err(|_| "本地 API 状态锁异常")?;
    Ok(Status::from(settings(&ctx)?, &runtime))
}

#[tauri::command]
pub async fn configure_local_api(
    app: AppHandle,
    ctx: State<'_, AppContext>,
    enabled: bool,
    port: u16,
    allow_proxy_hosts: Option<Vec<String>>,
    allow_proxy_origins: Option<Vec<String>>,
) -> Result<Status, String> {
    let mut runtime = ctx.local_api.0.lock().map_err(|_| "本地 API 状态锁异常")?;
    let mut config = settings(&ctx)?;
    if let Some(hosts) = allow_proxy_hosts {
        config.allow_proxy_hosts = checked_allowlist(hosts, loopback_authority)?;
    }
    if let Some(origins) = allow_proxy_origins {
        config.allow_proxy_origins = checked_allowlist(origins, loopback_origin)?;
    }
    let claim = if runtime.discovery_lock.is_none() {
        Some(lock_discovery(&ctx.data_dir)?)
    } else {
        None
    };
    let reuse = runtime
        .port
        .is_some_and(|active| active == port || (port == 0 && config.api_port == 0));
    let binding = if enabled && !reuse {
        Some(bind(port)?)
    } else {
        None
    };
    config.api_enabled = enabled;
    config.api_port = port;
    if config.api_token.is_empty() {
        config.api_token = new_token();
    }
    ctx.change(|state| {
        state.local_api = config.clone();
        Ok(())
    })?;
    if let Some((listener, active_port)) = binding {
        if claim.is_some() {
            runtime.discovery_lock = claim;
        }
        runtime.listen(app, listener, active_port, &ctx.data_dir);
    } else if !enabled {
        clear_discovery(&ctx.data_dir);
        runtime.stop();
        runtime.error = None;
    } else {
        runtime.publish(&ctx.data_dir);
    }
    Ok(Status::from(config, &runtime))
}

#[tauri::command]
pub async fn rotate_local_api_token(ctx: State<'_, AppContext>) -> Result<Status, String> {
    let runtime = ctx.local_api.0.lock().map_err(|_| "本地 API 状态锁异常")?;
    let config = ctx.change(|state| {
        state.local_api.api_token = new_token();
        Ok(state.local_api.clone())
    })?;
    Ok(Status::from(config, &runtime))
}

#[tauri::command]
pub async fn check_local_api(ctx: State<'_, AppContext>) -> Result<Value, String> {
    let port = ctx
        .local_api
        .0
        .lock()
        .map_err(|_| "本地 API 状态锁异常")?
        .port
        .ok_or_else(|| "本地 API 已停止".to_string())?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    let response = client
        .get(format!("http://127.0.0.1:{port}/health"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?;
    let data = response
        .json::<Value>()
        .await
        .map_err(|error| error.to_string())?;
    Ok(json!({"latencyMs": started.elapsed().as_millis(), "response": data}))
}

async fn serve(app: AppHandle, listener: TcpListener, port: u16) {
    let connections = Arc::new(Semaphore::new(16));
    while let Ok((stream, _)) = listener.accept().await {
        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };
        let app = app.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let service = service_fn(move |request: Request<hyper::body::Incoming>| {
                let app = app.clone();
                async move {
                    let ctx = app.state::<AppContext>();
                    let mutation = request.method() != Method::GET
                        && request.uri().path().starts_with("/api/v1/");
                    let response = handle(&ctx, request, port).await;
                    if (mutation && response.status().is_success())
                        || response.extensions().get::<ApiStateChanged>().is_some()
                    {
                        let _ = app.emit("local-api-state-changed", ());
                    }
                    Ok::<_, std::convert::Infallible>(response)
                }
            });
            let _ = http1::Builder::new()
                .keep_alive(false)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

type HttpResponse = Response<Full<Bytes>>;

fn respond(status: StatusCode, payload: Value) -> HttpResponse {
    let mut response = Response::new(Full::new(Bytes::from(payload.to_string())));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, "application/json".parse().unwrap());
    response
        .headers_mut()
        .insert(CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

fn error(status: StatusCode, message: impl AsRef<str>) -> HttpResponse {
    respond(
        status,
        json!({"ok":false,"data":null,"error":message.as_ref()}),
    )
}

fn success(data: Value) -> HttpResponse {
    respond(StatusCode::OK, json!({"ok":true,"data":data,"error":null}))
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    if headers.get_all(AUTHORIZATION).iter().count() != 1 {
        return false;
    }
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    !token.is_empty() && bool::from(supplied.as_bytes().ct_eq(token.as_bytes()))
}

fn loopback_authority(input: &str) -> Option<String> {
    let (host, port) = input.rsplit_once(':')?;
    let host = host.to_ascii_lowercase();
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
        || !port.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|port| *port != 0)?;
    Some(format!("{host}:{port}"))
}

fn loopback_origin(input: &str) -> Option<String> {
    let (scheme, authority) = input.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    Some(format!("{scheme}://{}", loopback_authority(authority)?))
}

fn checked_allowlist(
    entries: Vec<String>,
    normalize: fn(&str) -> Option<String>,
) -> Result<Vec<String>, String> {
    if entries.len() > 16 {
        return Err("每个可信本机来源列表最多允许 16 项".into());
    }
    let mut allowed = Vec::new();
    for entry in entries {
        let value = normalize(entry.trim()).ok_or(
            "可信本机来源必须为 localhost、127.0.0.1 或 [::1] 加明确端口；Origin 还需 http:// 或 https://",
        )?;
        if !allowed.contains(&value) {
            allowed.push(value);
        }
    }
    Ok(allowed)
}

fn trusted_authority(headers: &HeaderMap, authority: &str, config: &Settings) -> bool {
    if headers.get_all(HOST).iter().count() != 1 || headers.get_all(ORIGIN).iter().count() > 1 {
        return false;
    }
    let host_allowed = headers.get(HOST).and_then(|value| value.to_str().ok())
        .and_then(loopback_authority)
        .is_some_and(|host| host == authority || config.allow_proxy_hosts.contains(&host));
    let origin_allowed = headers.get(ORIGIN).is_none_or(|value| {
        value.to_str().ok().and_then(loopback_origin).is_some_and(|origin| {
            origin == format!("http://{authority}") || config.allow_proxy_origins.contains(&origin)
        })
    });
    host_allowed && origin_allowed
}

async fn handle<B>(ctx: &AppContext, request: Request<B>, port: u16) -> HttpResponse
where
    B: hyper::body::Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let authority = format!("127.0.0.1:{port}");
    let headers = request.headers();
    let Ok(config) = settings(ctx) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "应用状态不可用");
    };
    if !trusted_authority(headers, &authority, &config) {
        return error(StatusCode::FORBIDDEN, "Host 或 Origin 无效");
    }
    if !config.api_enabled {
        return error(StatusCode::SERVICE_UNAVAILABLE, "本地 API 已停止");
    }
    if request.method() == Method::GET && request.uri().path() == "/health" {
        let instance_id = ctx.local_api.0.lock().ok().and_then(|runtime| {
            (runtime.port == Some(port)).then_some(runtime.instance_id).flatten()
        });
        return match ctx.read(|state| Ok(state.settings.kernel_version.clone())) {
            Ok(kernel) => success(
                json!({"service":SERVICE_NAME,"instanceId":instance_id,"version":VERSION,"kernelVersion":kernel,"runningSessions":list_running_sessions(&ctx.sessions).await.len()}),
            ),
            Err(message) => error(StatusCode::SERVICE_UNAVAILABLE, message),
        };
    }
    if !authorized(headers, &config.api_token) {
        let mut response = error(StatusCode::UNAUTHORIZED, "Bearer Token 无效或缺失");
        response
            .headers_mut()
            .insert(WWW_AUTHENTICATE, "Bearer".parse().unwrap());
        return response;
    }
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    if path == "/mcp" && parts.method != Method::POST {
        let mut response = error(StatusCode::METHOD_NOT_ALLOWED, "此端点接受 JSON-RPC POST");
        response
            .headers_mut()
            .insert(hyper::header::ALLOW, "POST".parse().unwrap());
        return response;
    }
    let body_limit = if path.starts_with("/api/v1/") && path.ends_with("/cookies/inject") {
        COOKIE_REQUEST_LIMIT
    } else {
        REQUEST_LIMIT
    };
    let bytes = match timeout(
        Duration::from_secs(5),
        Limited::new(body, body_limit).collect(),
    )
    .await
    {
        Ok(Ok(collected)) => collected.to_bytes(),
        Ok(Err(_)) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("请求体无效或超过 {} KiB", body_limit / 1024),
            )
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "读取请求超时"),
    };
    if path == "/mcp" {
        return mcp(ctx, &parts.headers, &bytes).await;
    }
    let body = if bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => value,
            Err(_) => return error(StatusCode::BAD_REQUEST, "请求体必须是 JSON"),
        }
    };
    rest(ctx, &parts.method, path, parts.uri.query(), body).await
}

fn profile_summary(profile: &Profile) -> Value {
    json!({"id":profile.id,"name":profile.name,"group":profile.group,"platform":profile.platform,
        "tags":profile.tags,"createdAt":profile.created_at,"lastLaunch":profile.last_launch})
}

fn profiles(ctx: &AppContext) -> Result<Value, String> {
    ctx.read(|state| {
        Ok(Value::Array(
            state.profiles.iter().map(profile_summary).collect(),
        ))
    })
}

fn session_summary(s: &RunningSessionView) -> Value {
    json!({"profileId":s.profile_id,"pid":s.pid,"mode":s.mode,"cdpPort":s.cdp_port,
        "wsEndpoint":s.ws_endpoint,"bridgePort":s.bridge_port,"startedAt":s.started_at,
        "status":if s.needs_human {"needs_human"} else {"running"}})
}

async fn sessions(ctx: &AppContext) -> Value {
    Value::Array(
        list_running_sessions(&ctx.sessions)
            .await
            .iter()
            .map(session_summary)
            .collect(),
    )
}

async fn inspect_profile(ctx: &AppContext, profile_id: &str, query: Option<&str>) -> Result<Value, String> {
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

fn metadata(body: Value) -> Result<Map<String, Value>, String> {
    let Value::Object(attrs) = body else {
        return Err("环境资料必须为 JSON 对象".into());
    };
    if attrs.keys().any(|key| {
        !matches!(
            key.as_str(),
            "name" | "group" | "tags" | "platform" | "note"
        )
    }) {
        return Err("仅支持 name、group、tags、platform 和 note".into());
    }
    Ok(attrs)
}

fn optional_string(body: &Value, field: &str) -> Result<Option<String>, String> {
    match body.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("{field} 必须是字符串")),
    }
}

fn launch_options(body: &Value) -> Result<(Option<String>, bool), String> {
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

fn only_fields(body: &Value, allowed: &[&str]) -> Result<(), String> {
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

async fn rest(
    ctx: &AppContext,
    method: &Method,
    path: &str,
    query: Option<&str>,
    body: Value,
) -> HttpResponse {
    let parts: Vec<_> = path.split('/').collect();
    let result = match (method, parts.as_slice()) {
        (&Method::GET, ["", "api", "v1", "profiles"]) => profiles(ctx),
        (&Method::GET, ["", "api", "v1", "sessions"]) => Ok(sessions(ctx).await),
        (&Method::GET, ["", "api", "v1", "profiles", id, "inspection"]) => {
            inspect_profile(ctx, id, query).await
        }
        (&Method::GET, ["", "api", "v1", "proxies"]) => ctx.read(|state| {
            Ok(Value::Array(state.proxies.iter().map(|p|
            json!({"id":p.id,"label":p.label,"proxyType":p.proxy_type,"host":p.host,"port":p.port,
                "expectedCountry":p.expected_country,"lastCheck":p.last_check})
        ).collect()))
        }),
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
            crate::inject_profile_cookies_in(ctx, id, cookies.as_deref(), url.as_deref())
                .await
                .map(|injected| json!({"profileId":id,"injected":injected}))
        }
        (&Method::GET, ["", "api", "v1", "profiles", id, "cookies", "export"]) => {
            let save = match query_param(query, "save") {
                None | Some("false") | Some("0") => false,
                Some("true") | Some("1") => true,
                Some(_) => return error(StatusCode::BAD_REQUEST, "save 仅接受 true 或 false"),
            };
            crate::export_profile_cookies_in(ctx, id, save).await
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
        Err(message) => error(StatusCode::BAD_REQUEST, message),
    }
}

fn query_param<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then_some(value)
    })
}

fn rpc_error(id: Value, code: i32, message: &str) -> HttpResponse {
    respond(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

#[derive(Clone)]
struct ApiStateChanged;

const TOOL_NAMES: [&str; 7] = [
    "list_profiles",
    "list_sessions",
    "close_profile",
    "test_proxy",
    "launch_profile",
    "inject_cookies",
    "export_cookies",
];

fn profile_id_schema() -> Value {
    json!({"type":"string","pattern":"^prof-[A-Za-z0-9-]+$","maxLength":128})
}

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":schema})
}

fn tools() -> Vec<Value> {
    vec![
        tool(
            "list_profiles",
            "读取脱敏环境列表",
            json!({"type":"object","additionalProperties":false}),
        ),
        tool(
            "list_sessions",
            "读取本地会话状态（含 cdpPort / wsEndpoint / bridgePort）",
            json!({"type":"object","additionalProperties":false}),
        ),
        tool(
            "close_profile",
            "关闭指定环境并释放本地进程与代理桥",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema()},"required":["profileId"]}),
        ),
        tool(
            "test_proxy",
            "检测已配置代理的连通性",
            json!({"type":"object","additionalProperties":false,
                "properties":{"proxyId":{"type":"string","pattern":"^px-[A-Za-z0-9-]+$","maxLength":128}},
                "required":["proxyId"]}),
        ),
        tool(
            "launch_profile",
            "以 manual 或 agent（CDP）模式启动环境；agent 模式返回 cdpPort 与 wsEndpoint",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema(),
                    "mode":{"type":"string","enum":["manual","agent"]},
                    "restartIfRunning":{"type":"boolean","default":false}},
                "required":["profileId"]}),
        ),
        tool(
            "inject_cookies",
            "向运行中的 agent 会话注入 Cookie；缺省使用档案已存 Cookie 与起始网址",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema(),
                    "cookies":{"type":"string","maxLength":COOKIE_REQUEST_LIMIT},
                    "url":{"type":"string","maxLength":4096}},
                "required":["profileId"]}),
        ),
        tool(
            "export_cookies",
            "导出运行中 agent 会话的 Cookie；save=true 时同步写回档案",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema(),"save":{"type":"boolean"}},
                "required":["profileId"]}),
        ),
    ]
}

fn parse_arguments(args: Option<&Value>) -> Result<Map<String, Value>, &'static str> {
    match args {
        None => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err("arguments 必须是 JSON 对象"),
    }
}

fn args_allow(args: &Map<String, Value>, allowed: &[&str]) -> Result<(), &'static str> {
    if args.keys().any(|key| !allowed.contains(&key.as_str())) {
        Err("包含不支持的参数")
    } else {
        Ok(())
    }
}

fn args_profile_id(args: &Map<String, Value>) -> Result<String, &'static str> {
    let id = args
        .get("profileId")
        .and_then(Value::as_str)
        .ok_or("profileId 必须是字符串")?;
    let suffix = id.strip_prefix("prof-").filter(|suffix| !suffix.is_empty());
    if id.len() > 128
        || !suffix.is_some_and(|suffix| {
            suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return Err("ID 格式无效");
    }
    Ok(id.to_owned())
}

fn args_optional_string(
    args: &Map<String, Value>,
    field: &str,
    max_length: usize,
) -> Result<Option<String>, &'static str> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.len() <= max_length => Ok(Some(value.clone())),
        Some(Value::String(_)) => Err("字符串参数超过长度上限"),
        Some(_) => Err("字符串参数类型无效"),
    }
}

async fn mcp(ctx: &AppContext, headers: &HeaderMap, bytes: &[u8]) -> HttpResponse {
    if headers.get("mcp-protocol-version").is_some_and(|header| {
        header
            .to_str()
            .map_or(true, |version| !MCP_VERSIONS.contains(&version))
    }) {
        return error(StatusCode::BAD_REQUEST, "不支持该 MCP 协议版本");
    }
    let Ok(message) = serde_json::from_slice::<Value>(bytes) else {
        return rpc_error(Value::Null, -32700, "Parse error");
    };
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return rpc_error(id, -32600, "Invalid request");
    }
    if message.get("id").is_none()
        && message
            .get("method")
            .and_then(Value::as_str)
            .is_some_and(|method| method.starts_with("notifications/"))
    {
        let mut response = Response::new(Full::new(Bytes::new()));
        *response.status_mut() = StatusCode::ACCEPTED;
        return response;
    }
    if !id.is_string() && !id.is_i64() && !id.is_u64() {
        return rpc_error(Value::Null, -32600, "Invalid request ID");
    }
    let mut changed = false;
    let result = match message.get("method").and_then(Value::as_str) {
        Some("initialize") => {
            let Some(version) = message
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
            else {
                return rpc_error(id, -32602, "Missing protocolVersion");
            };
            let version = if MCP_VERSIONS.contains(&version) {
                version
            } else {
                MCP_VERSIONS[0]
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":SERVICE_NAME,"version":VERSION}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools": tools()}),
        Some("tools/call") => {
            let Some(name) = message.pointer("/params/name").and_then(Value::as_str) else {
                return rpc_error(id, -32602, "Unknown tool");
            };
            if !TOOL_NAMES.contains(&name) {
                return rpc_error(id, -32602, "Unknown tool");
            }
            let args = match parse_arguments(message.pointer("/params/arguments")) {
                Ok(args) => args,
                Err(reason) => return rpc_error(id, -32602, reason),
            };
            let result = match name {
                "list_profiles" => {
                    if let Err(reason) = args_allow(&args, &[]) {
                        return rpc_error(id, -32602, reason);
                    }
                    profiles(ctx)
                }
                "list_sessions" => {
                    if let Err(reason) = args_allow(&args, &[]) {
                        return rpc_error(id, -32602, reason);
                    }
                    Ok(sessions(ctx).await)
                }
                "close_profile" => {
                    if let Err(reason) = args_allow(&args, &["profileId"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    crate::close_profile_in(ctx, profile_id)
                        .await
                        .map(|closed| {
                            changed = closed;
                            json!({"closed":closed})
                        })
                }
                "test_proxy" => {
                    if let Err(reason) = args_allow(&args, &["proxyId"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let proxy_id = match args.get("proxyId").and_then(Value::as_str) {
                        Some(id)
                            if id.len() <= 128
                                && id
                                    .strip_prefix("px-")
                                    .is_some_and(|suffix| {
                                        !suffix.is_empty()
                                            && suffix.bytes().all(|byte| {
                                                byte.is_ascii_alphanumeric() || byte == b'-'
                                            })
                                    }) =>
                        {
                            id.to_owned()
                        }
                        _ => return rpc_error(id, -32602, "ID 格式无效"),
                    };
                    crate::test_proxy_in(ctx, proxy_id).await.map(|check| {
                        changed = true;
                        json!(check)
                    })
                }
                "launch_profile" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "mode", "restartIfRunning"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    let (mode, restart) = match launch_options(&Value::Object(args)) {
                        Ok(options) => options,
                        Err(reason) => return rpc_error(id, -32602, &reason),
                    };
                    crate::launch_profile_with_options(ctx, profile_id, mode, restart)
                        .await
                        .map_err(String::from)
                        .map(|session| {
                            changed = true;
                            session_summary(&session)
                        })
                }
                "inject_cookies" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "cookies", "url"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    let cookies =
                        match args_optional_string(&args, "cookies", COOKIE_REQUEST_LIMIT) {
                            Ok(value) => value,
                            Err(reason) => return rpc_error(id, -32602, reason),
                        };
                    let url = match args_optional_string(&args, "url", 4096) {
                        Ok(value) => value,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    crate::inject_profile_cookies_in(
                        ctx,
                        &profile_id,
                        cookies.as_deref(),
                        url.as_deref(),
                    )
                    .await
                    .map(|injected| {
                        changed = true;
                        json!({"profileId":profile_id,"injected":injected})
                    })
                }
                "export_cookies" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "save"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    let save = match args.get("save") {
                        None | Some(Value::Null) => false,
                        Some(Value::Bool(save)) => *save,
                        Some(_) => return rpc_error(id, -32602, "save 必须是布尔值"),
                    };
                    crate::export_profile_cookies_in(ctx, &profile_id, save)
                        .await
                        .map(|value| {
                            changed = value["saved"].as_bool().unwrap_or(false);
                            value
                        })
                }
                _ => return rpc_error(id, -32602, "Unknown tool"),
            };
            match result {
                Ok(data) => {
                    json!({"content":[{"type":"text","text":data.to_string()}],"isError":false})
                }
                Err(message) => json!({"content":[{"type":"text","text":message}],"isError":true}),
            }
        }
        _ => return rpc_error(id, -32601, "Method not found"),
    };
    let mut response = respond(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"result":result}),
    );
    if changed {
        response.extensions_mut().insert(ApiStateChanged);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> AppContext {
        let mut state = crate::storage::default_state();
        state.local_api.api_token = new_token();
        AppContext {
            data_dir: std::env::temp_dir().join(format!("xiya-api-test-{}", uuid::Uuid::new_v4())),
            persisted: Arc::new(Mutex::new(Ok(state))),
            sessions: Default::default(),
            profile_lifecycle: Default::default(),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        }
    }

    fn request(
        method: Method,
        uri: &str,
        bearer: Option<&str>,
        body: Value,
    ) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HOST, "127.0.0.1:18801");
        if let Some(token) = bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        builder
            .body(Full::new(Bytes::from(body.to_string())))
            .unwrap()
    }

    async fn json_body(response: HttpResponse) -> Value {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn fixed_default_and_discovery_match_active_listener() {
        assert_eq!(serde_json::from_value::<Settings>(json!({})).unwrap().api_port, 18910);
        assert_eq!(serde_json::from_value::<Settings>(json!({"apiPort":0})).unwrap().api_port, 0);
        let ctx = context();
        fs::create_dir_all(&ctx.data_dir).unwrap();
        let (listener, port) = bind(0).unwrap();
        assert_eq!(listener.local_addr().unwrap().ip(), std::net::Ipv4Addr::LOCALHOST);
        assert!(bind(port).is_err());
        let instance_id = uuid::Uuid::new_v4();
        let lock = lock_discovery(&ctx.data_dir).unwrap();
        assert!(lock_discovery(&ctx.data_dir).is_err());
        let mut runtime = Runtime {
            discovery_dir: Some(ctx.data_dir.clone()),
            discovery_lock: Some(lock),
            instance_id: Some(instance_id),
            port: Some(port),
            ..Runtime::default()
        };
        runtime.publish(&ctx.data_dir);
        assert!(runtime.error.is_none());
        assert_eq!(fs::read_to_string(ctx.data_dir.join("api.port")).unwrap().trim(), port.to_string());
        let endpoint: Value = serde_json::from_slice(&fs::read(ctx.data_dir.join("api.endpoint.json")).unwrap()).unwrap();
        assert_eq!(endpoint, json!({"service":SERVICE_NAME,"instanceId":instance_id,"port":port}));
        *ctx.local_api.0.lock().unwrap() = runtime;
        let health = handle(&ctx, Request::builder().uri("/health")
            .header(HOST, format!("127.0.0.1:{port}"))
            .body(Full::new(Bytes::new())).unwrap(), port).await;
        assert_eq!(json_body(health).await["data"]["instanceId"], endpoint["instanceId"]);
        ctx.local_api.stop();
        assert!(!ctx.data_dir.join("api.port").exists());
        assert!(!ctx.data_dir.join("api.endpoint.json").exists());
        assert!(lock_discovery(&ctx.data_dir).is_ok());
        fs::remove_dir_all(&ctx.data_dir).unwrap();
    }

    #[tokio::test]
    async fn proxy_allowlist_accepts_exact_loopback_and_preserves_auth() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        {
            let mut guard = ctx.persisted.lock().unwrap();
            let config = &mut guard.as_mut().unwrap().local_api;
            config.allow_proxy_hosts = checked_allowlist(vec!["LOCALHOST:18080".into()], loopback_authority).unwrap();
            config.allow_proxy_origins = checked_allowlist(vec!["http://localhost:18080".into()], loopback_origin).unwrap();
        }
        for (host, origin, credential, expected) in [
            ("localhost:18080", "http://localhost:18080", Some(token.as_str()), StatusCode::OK),
            ("localhost:18080", "http://localhost:18080", None, StatusCode::UNAUTHORIZED),
            ("localhost:18081", "http://localhost:18080", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("localhost:18080", "http://localhost:18081", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("localhost:18080", "null", Some(token.as_str()), StatusCode::FORBIDDEN),
            ("evil.test:18080", "http://localhost:18080", Some(token.as_str()), StatusCode::FORBIDDEN),
        ] {
            let mut req = request(Method::GET, "/api/v1/profiles", credential, Value::Null);
            req.headers_mut().insert(HOST, host.parse().unwrap());
            req.headers_mut().insert(ORIGIN, origin.parse().unwrap());
            assert_eq!(handle(&ctx, req, 18801).await.status(), expected);
        }
        assert!(checked_allowlist(vec!["https://localhost:18080/path".into()], loopback_origin).is_err());
        assert!(checked_allowlist(vec!["*".into()], loopback_authority).is_err());
    }

    #[tokio::test]
    async fn inspection_reports_unknown_for_inactive_profiles() {
        let ctx = context();
        let profile = crate::create_profile_in(&ctx, serde_json::from_value(json!({
            "name":"test-inspection", "startUrl":"https://service.example/"
        })).unwrap()).unwrap();
        let token = settings(&ctx).unwrap().api_token;
        let route = format!("/api/v1/profiles/{}/inspection", profile.id);
        let response = handle(&ctx, request(Method::GET, &route, Some(&token), Value::Null), 18801).await;
        assert_eq!(json_body(response).await["data"]["status"], "unknown");
        fs::remove_dir_all(&ctx.data_dir).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "opens an isolated visible Chromium profile against a loopback fixture"]
    async fn e2e_switch_modes_and_keep_profile_data() {
        use futures_util::FutureExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let ctx = context();
        let fixture = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = fixture.local_addr().unwrap();
        let visited = Arc::new(AtomicBool::new(false));
        let first_visit = visited.clone();
        let site = tokio::spawn(async move {
            while let Ok((mut stream, _)) = fixture.accept().await {
                let mut request = [0; 2048];
                let Ok(Ok(received)) = timeout(Duration::from_secs(2), stream.read(&mut request)).await else {
                    continue;
                };
                let set_cookie = if request[..received].starts_with(b"GET / HTTP/")
                    && !first_visit.swap(true, Ordering::SeqCst) {
                    "Set-Cookie: xiya_fixture=continuity; Max-Age=600; Path=/\r\n"
                } else {
                    ""
                };
                let body = "<!doctype html><title>Xiya local test</title><p>Fixture</p>";
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n{set_cookie}\r\n{body}", body.len());
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        let profile = crate::create_profile_in(&ctx, serde_json::from_value(json!({
            "name": "Xiya local fixture", "startUrl": format!("http://{address}/"),
            "clearOnClose": true,
        })).unwrap()).unwrap();
        let token = settings(&ctx).unwrap().api_token;
        let prefix = format!("/api/v1/profiles/{}", profile.id);
        let launch = format!("{prefix}/launch");
        let validated = std::panic::AssertUnwindSafe(async {
            let result = |method, route: &str, body| {
                let req = request(method, route, Some(&token), body);
                handle(&ctx, req, 18801)
            };
            let manual = json_body(result(Method::POST, &launch, json!({"mode":"manual"})).await).await;
            assert_eq!(manual["data"]["mode"], "manual", "{manual}");
            assert!(manual["data"]["wsEndpoint"].is_null());
            timeout(Duration::from_secs(10), async {
                while !visited.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(50)).await; }
            }).await.expect("Chromium loaded fixture");
            tokio::time::sleep(Duration::from_millis(700)).await;
            let conflict = result(Method::POST, &launch, json!({"mode":"agent"})).await;
            assert_eq!(conflict.status(), StatusCode::CONFLICT);
            let agent = json_body(result(Method::POST, &launch, json!({
                "mode":"agent", "restartIfRunning":true
            })).await).await;
            assert_eq!(agent["data"]["mode"], "agent", "{agent}");
            assert!(agent["data"]["wsEndpoint"].as_str().is_some());
            assert_ne!(manual["data"]["pid"], agent["data"]["pid"]);
            let reused = json_body(result(Method::POST, &launch, json!({"mode":"agent"})).await).await;
            assert_eq!(agent["data"]["pid"], reused["data"]["pid"]);

            let cookie_route = format!("{prefix}/cookies/export");
            let export = json_body(result(Method::GET, &cookie_route, Value::Null).await).await;
            assert!(export["data"]["cookies"].as_array().is_some_and(|cookies| {
                cookies.iter().any(|cookie| cookie["name"] == "xiya_fixture" && cookie["value"] == "continuity")
            }), "{export}");
            let inject = json_body(result(Method::POST, &format!("{prefix}/cookies/inject"), json!({
                "url":format!("http://{address}/"), "cookies":"xiya_probe=local-demo"
            })).await).await;
            assert_eq!(inject["data"]["injected"], 1, "{inject}");
            let inspection = format!("{prefix}/inspection?successTitle=Xiya%20local%20test");
            timeout(Duration::from_secs(8), async {
                loop {
                    let report = json_body(result(Method::GET, &inspection, Value::Null).await).await;
                    if report["data"]["status"] == "online" { break; }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }).await.expect("inspection confirmed fixture title");
            crate::launcher::mark_session_needs_human(&ctx.sessions, &profile.id, agent["data"]["pid"].as_u64().unwrap() as u32, true).await;
            let takeover = result(Method::POST, &launch, json!({"mode":"manual","restartIfRunning":true})).await;
            assert_eq!(takeover.status(), StatusCode::CONFLICT);
            crate::launcher::mark_session_needs_human(&ctx.sessions, &profile.id, agent["data"]["pid"].as_u64().unwrap() as u32, false).await;
            ctx.change(|state| {
                state.profiles.iter_mut().find(|item| item.id == profile.id).unwrap().clear_on_close = false;
                Ok(())
            }).unwrap();
            let manual_again = json_body(result(Method::POST, &launch, json!({
                "mode":"manual", "restartIfRunning":true
            })).await).await;
            assert_eq!(manual_again["data"]["mode"], "manual", "{manual_again}");
            let close = json_body(result(Method::POST, &format!("{prefix}/close"), Value::Null).await).await;
            assert_eq!(close["data"]["closed"], true);
            let reopened = json_body(result(Method::POST, &launch, json!({"mode":"agent"})).await).await;
            assert_eq!(reopened["data"]["mode"], "agent", "{reopened}");
            let persisted = json_body(result(Method::GET, &cookie_route, Value::Null).await).await;
            assert!(persisted["data"]["cookies"].as_array().is_some_and(|cookies| {
                cookies.iter().any(|cookie| cookie["name"] == "xiya_fixture" && cookie["value"] == "continuity")
            }), "{persisted}");
        }).catch_unwind().await;
        let _ = crate::close_profile_in(&ctx, profile.id).await;
        site.abort();
        let _ = fs::remove_dir_all(&ctx.data_dir);
        if let Err(error) = validated {
            std::panic::resume_unwind(error);
        }
    }

    #[tokio::test]
    async fn public_health_and_protected_requests() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let health = handle(
            &ctx,
            request(Method::GET, "/health", None, Value::Null),
            18801,
        )
        .await;
        assert_eq!(health.status(), StatusCode::OK);
        assert_eq!(json_body(health).await["data"]["version"], VERSION);
        for (credential, expected) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some("wrong"), StatusCode::UNAUTHORIZED),
            (Some(token.as_str()), StatusCode::OK),
        ] {
            let response = handle(
                &ctx,
                request(
                    Method::GET,
                    "/api/v1/profiles?includeSecrets=true",
                    credential,
                    Value::Null,
                ),
                18801,
            )
            .await;
            assert_eq!(response.status(), expected);
        }
        let mut cross_origin = request(Method::GET, "/health", None, Value::Null);
        cross_origin
            .headers_mut()
            .insert(ORIGIN, "https://example.test".parse().unwrap());
        assert_eq!(
            handle(&ctx, cross_origin, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
        // agent 模式已放开给本地 API：不存在的环境仍返回 400，但错误信息不再是模式拒绝。
        let agent = request(
            Method::POST,
            "/api/v1/profiles/prof-test/launch",
            Some(&token),
            json!({"mode":"agent"}),
        );
        let response = handle(&ctx, agent, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = json_body(response).await;
        assert!(body["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
        let invalid_mode = request(
            Method::POST,
            "/api/v1/profiles/prof-test/launch",
            Some(&token),
            json!({"mode":"headless"}),
        );
        let response = handle(&ctx, invalid_mode, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("manual 或 agent"));
    }

    #[tokio::test]
    async fn mcp_negotiates_and_lists_management_tools() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let initialize = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}
            }),
        );
        let result = json_body(handle(&ctx, initialize, 18801).await).await;
        assert_eq!(result["id"], 1);
        assert_eq!(result["result"]["protocolVersion"], "2025-11-25");
        let list = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        );
        let result = json_body(handle(&ctx, list, 18801).await).await;
        let names: Vec<&str> = result["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "list_profiles",
                "list_sessions",
                "close_profile",
                "test_proxy",
                "launch_profile",
                "inject_cookies",
                "export_cookies",
            ]
        );
        let definitions = result["result"]["tools"].as_array().unwrap().clone();
        for schema in &definitions {
            assert_eq!(schema["inputSchema"]["additionalProperties"], false);
        }
        let launch = definitions
            .iter()
            .find(|tool| tool["name"] == "launch_profile")
            .unwrap();
        assert_eq!(
            launch["inputSchema"]["properties"]["mode"]["enum"],
            json!(["manual", "agent"])
        );
        assert_eq!(launch["inputSchema"]["required"], json!(["profileId"]));
        let export = definitions
            .iter()
            .find(|tool| tool["name"] == "export_cookies")
            .unwrap();
        assert_eq!(
            export["inputSchema"]["properties"]["save"]["type"],
            "boolean"
        );
        let inject = definitions
            .iter()
            .find(|tool| tool["name"] == "inject_cookies")
            .unwrap();
        assert_eq!(
            inject["inputSchema"]["properties"]["cookies"]["maxLength"],
            COOKIE_REQUEST_LIMIT
        );
        let call = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_profiles","arguments":{}}
            }),
        );
        let result = json_body(handle(&ctx, call, 18801).await).await;
        assert_eq!(result["result"]["content"][0]["text"], "[]");
    }

    #[tokio::test]
    async fn mcp_validates_management_tool_arguments_and_dispatches_known_ids() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        for (tool, args) in [
            ("close_profile", json!({})),
            ("close_profile", json!({"profileId": 42})),
            (
                "close_profile",
                json!({"profileId":"prof-demo","extra":true}),
            ),
            ("close_profile", json!({"profileId":"prof-../other"})),
            ("test_proxy", json!({"profileId":"prof-demo"})),
            ("test_proxy", json!({"proxyId":"px-"})),
            ("list_profiles", json!(null)),
            ("launch_profile", json!({})),
            ("launch_profile", json!({"profileId":"prof-demo","mode":"headless"})),
            ("launch_profile", json!({"profileId":"prof-demo","mode":42})),
            (
                "launch_profile",
                json!({"profileId":"prof-demo","extra":true}),
            ),
            ("inject_cookies", json!({"profileId":"prof-demo","cookies":42})),
            ("inject_cookies", json!({"profileId":"prof-demo","url":42})),
            ("export_cookies", json!({})),
            (
                "export_cookies",
                json!({"profileId":"prof-demo","save":"yes"}),
            ),
            (
                "export_cookies",
                json!({"profileId":"prof-demo","cookies":"x"}),
            ),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["error"]["code"], -32602, "{tool}");
        }

        let close = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"close_profile","arguments":{"profileId":"prof-demo"}}
            }),
        );
        let closed = json_body(handle(&ctx, close, 18801).await).await;
        assert_eq!(closed["result"]["isError"], false);
        assert_eq!(closed["result"]["content"][0]["text"], "{\"closed\":false}");

        let proxy = request(
            Method::POST,
            "/mcp",
            Some(&token),
            json!({
                "jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"test_proxy","arguments":{"proxyId":"px-missing"}}
            }),
        );
        let result = json_body(handle(&ctx, proxy, 18801).await).await;
        assert_eq!(result["result"]["isError"], true);
        assert!(result["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("px-missing"));

        // 新增的 CDP / Cookie 工具复用既有业务函数：环境不存在时以工具错误返回，而不是参数错误。
        for (id, tool, args) in [
            (
                10,
                "launch_profile",
                json!({"profileId":"prof-demo","mode":"agent"}),
            ),
            (11, "inject_cookies", json!({"profileId":"prof-demo"})),
            (
                12,
                "export_cookies",
                json!({"profileId":"prof-demo","save":true}),
            ),
        ] {
            let call = request(
                Method::POST,
                "/mcp",
                Some(&token),
                json!({
                    "jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":tool,"arguments":args}
                }),
            );
            let result = json_body(handle(&ctx, call, 18801).await).await;
            assert_eq!(result["result"]["isError"], true, "{tool}");
            assert!(
                result["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .contains("找不到环境"),
                "{tool}"
            );
        }
    }

    #[tokio::test]
    async fn mcp_enforces_original_authority_and_token_checks_before_dispatch() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        let payload = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
        for credential in [None, Some("incorrect")] {
            let denied = handle(
                &ctx,
                request(Method::POST, "/mcp", credential, payload.clone()),
                18801,
            )
            .await;
            assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        }
        let mut other_host = request(Method::POST, "/mcp", Some(&token), payload.clone());
        other_host
            .headers_mut()
            .insert(HOST, "example.test:18801".parse().unwrap());
        assert_eq!(
            handle(&ctx, other_host, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
        let mut other_origin = request(Method::POST, "/mcp", Some(&token), payload);
        other_origin
            .headers_mut()
            .insert(ORIGIN, "https://example.test".parse().unwrap());
        assert_eq!(
            handle(&ctx, other_origin, 18801).await.status(),
            StatusCode::FORBIDDEN
        );
    }

    fn raw_request(
        method: Method,
        uri: &str,
        bearer: Option<&str>,
        body: Vec<u8>,
    ) -> Request<Full<Bytes>> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(HOST, "127.0.0.1:18801");
        if let Some(token) = bearer {
            builder = builder.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        builder.body(Full::new(Bytes::from(body))).unwrap()
    }

    #[tokio::test]
    async fn rest_cookie_endpoints_and_body_limits() {
        let ctx = context();
        let token = settings(&ctx).unwrap().api_token;
        for (body, expected, contains) in [
            (
                json!({"cookies":42}),
                StatusCode::BAD_REQUEST,
                "cookies 必须是字符串",
            ),
            (
                json!({"url":42}),
                StatusCode::BAD_REQUEST,
                "url 必须是字符串",
            ),
            (
                json!({"cookie":"x"}),
                StatusCode::BAD_REQUEST,
                "不支持的字段",
            ),
            (
                json!({"cookies":"a=b"}),
                StatusCode::BAD_REQUEST,
                "找不到环境",
            ),
        ] {
            let response = handle(
                &ctx,
                request(
                    Method::POST,
                    "/api/v1/profiles/prof-missing/cookies/inject",
                    Some(&token),
                    body,
                ),
                18801,
            )
            .await;
            assert_eq!(response.status(), expected);
            assert!(json_body(response).await["error"]
                .as_str()
                .unwrap()
                .contains(contains));
        }
        // 注入端点放宽到 512 KiB：300 KiB 请求体通过限流，随后因环境不存在返回 400。
        let response = handle(
            &ctx,
            request(
                Method::POST,
                "/api/v1/profiles/prof-missing/cookies/inject",
                Some(&token),
                json!({"cookies": "a".repeat(300 * 1024)}),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
        // 超过 512 KiB 仍被限流。
        let response = handle(
            &ctx,
            raw_request(
                Method::POST,
                "/api/v1/profiles/prof-missing/cookies/inject",
                Some(&token),
                format!("{{\"cookies\":\"{}\"}}", "a".repeat(COOKIE_REQUEST_LIMIT)).into_bytes(),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // 其他端点保持 64 KiB 上限。
        let response = handle(
            &ctx,
            raw_request(
                Method::POST,
                "/api/v1/profiles",
                Some(&token),
                format!("{{\"name\":\"{}\"}}", "a".repeat(REQUEST_LIMIT)).into_bytes(),
            ),
            18801,
        )
        .await;
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // 导出 Cookie：save 参数校验与环境不存在。
        let invalid = request(
            Method::GET,
            "/api/v1/profiles/prof-missing/cookies/export?save=yes",
            Some(&token),
            Value::Null,
        );
        assert_eq!(
            handle(&ctx, invalid, 18801).await.status(),
            StatusCode::BAD_REQUEST
        );
        let missing = request(
            Method::GET,
            "/api/v1/profiles/prof-missing/cookies/export?save=true",
            Some(&token),
            Value::Null,
        );
        let response = handle(&ctx, missing, 18801).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(json_body(response).await["error"]
            .as_str()
            .unwrap()
            .contains("找不到环境"));
    }

    #[test]
    fn tool_arguments_reject_overlong_and_mistyped_strings() {
        let args = json!({"cookies": "x".repeat(COOKIE_REQUEST_LIMIT + 1)});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "cookies", COOKIE_REQUEST_LIMIT),
            Err("字符串参数超过长度上限")
        );
        let args = json!({"url": 42});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "url", 4096),
            Err("字符串参数类型无效")
        );
        let args = json!({"url": "https://example.com/login"});
        let map = parse_arguments(Some(&args)).unwrap();
        assert_eq!(
            args_optional_string(&map, "url", 4096).unwrap().as_deref(),
            Some("https://example.com/login")
        );
    }

    #[test]
    fn session_summary_exposes_cdp_endpoint() {
        let view = RunningSessionView {
            profile_id: "prof-demo".into(),
            mode: "agent".into(),
            pid: 42,
            cdp_port: Some(9333),
            ws_endpoint: Some("ws://127.0.0.1:9333/devtools/browser/abc".into()),
            bridge_port: Some(18888),
            started_at: "2026-12-09T00:00:00+08:00".into(),
            needs_human: true,
        };
        let summary = session_summary(&view);
        assert_eq!(summary["cdpPort"], 9333);
        assert_eq!(
            summary["wsEndpoint"],
            "ws://127.0.0.1:9333/devtools/browser/abc"
        );
        assert_eq!(summary["bridgePort"], 18888);
        assert_eq!(summary["status"], "needs_human");
    }

    #[tokio::test]
    async fn dynamic_port_binds_only_to_ipv4_loopback() {
        let (listener, port) = bind(0).unwrap();
        assert!(port > 0);
        assert_eq!(
            listener.local_addr().unwrap().ip(),
            std::net::Ipv4Addr::LOCALHOST
        );
    }
}
