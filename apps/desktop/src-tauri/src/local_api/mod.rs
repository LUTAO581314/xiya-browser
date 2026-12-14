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

mod auth;
use auth::{new_token, authorized, loopback_authority, loopback_origin, checked_allowlist, trusted_authority};
mod tools;
use tools::{TOOL_NAMES, profile_id_schema, proxy_id_schema, tool, tools, validate_profile_id_str, parse_arguments, args_allow, args_profile_id, args_optional_profile_id, args_optional_string};
mod mcp;
use mcp::{rpc_error, mcp};
mod rest;
use rest::{profile_summary, proxies_list, profiles, session_summary, sessions, inspect_profile, metadata, optional_string, launch_options, only_fields, check_live_anomaly_and_block, export_storage_state_action, import_storage_state_action, page_navigate_action, page_snapshot_action, page_screenshot_action, human_click_action, human_type_action, human_scroll_action, page_upload_files_action, manage_guardrails_action, rest, query_param, decoded_query_param};


const VERSION: &str = env!("CARGO_PKG_VERSION");
const SERVICE_NAME: &str = "xiya-browser-local";
const DEFAULT_PORT: u16 = 18910;
const MCP_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
const REQUEST_LIMIT: usize = 64 * 1024;
/// Cookie 注入请求体单独放宽到 512 KiB，其余端点仍为 64 KiB。
const COOKIE_REQUEST_LIMIT: usize = 512 * 1024;
/// 完整 StorageState（含 IndexedDB / LocalStorage）及 /mcp 放宽到 4 MiB。
const STORAGE_STATE_LIMIT: usize = 4 * 1024 * 1024;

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
                    let response = handle_with_app(&ctx, Some(&app), request, port).await;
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






#[cfg(test)]
async fn handle<B>(ctx: &AppContext, request: Request<B>, port: u16) -> HttpResponse
where
    B: hyper::body::Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    handle_with_app(ctx, None, request, port).await
}

async fn handle_with_app<B>(
    ctx: &AppContext,
    app_opt: Option<&AppHandle>,
    request: Request<B>,
    port: u16,
) -> HttpResponse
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
    let body_limit = if path == "/mcp"
        || (path.starts_with("/api/v1/") && path.ends_with("/storage-state"))
    {
        STORAGE_STATE_LIMIT
    } else if path.starts_with("/api/v1/") && path.ends_with("/cookies/inject") {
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
        return mcp(ctx, app_opt, &parts.headers, &bytes).await;
    }
    let body = if bytes.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice::<Value>(&bytes) {
            Ok(value) => value,
            Err(_) => return error(StatusCode::BAD_REQUEST, "请求体必须是 JSON"),
        }
    };
    rest(ctx, app_opt, &parts.method, path, parts.uri.query(), body).await
}


























#[derive(Clone)]
struct ApiStateChanged;













#[cfg(test)]
mod tests;

