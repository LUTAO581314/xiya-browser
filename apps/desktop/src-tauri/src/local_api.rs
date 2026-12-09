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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            api_enabled: true,
            api_port: 0,
            api_token: String::new(),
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
        if let Some(task) = self.accept.take() {
            task.abort();
        }
        self.port = None;
    }

    fn listen(&mut self, app: AppHandle, listener: TcpListener, port: u16) {
        self.stop();
        self.port = Some(port);
        self.error = None;
        self.accept = Some(tokio::spawn(serve(app, listener, port)));
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    api_enabled: bool,
    api_port: u16,
    api_token: String,
    address: Option<String>,
    error: Option<String>,
}

impl Status {
    fn from(settings: Settings, runtime: &Runtime) -> Self {
        Self {
            api_enabled: settings.api_enabled,
            api_port: settings.api_port,
            api_token: settings.api_token,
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
                runtime.listen(app.clone(), listener, port);
            }
            Ok::<_, String>(())
        })();
        runtime.error = result.err();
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
) -> Result<Status, String> {
    let mut runtime = ctx.local_api.0.lock().map_err(|_| "本地 API 状态锁异常")?;
    let mut config = settings(&ctx)?;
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
        runtime.listen(app, listener, active_port);
    } else if !enabled {
        runtime.stop();
    }
    runtime.error = None;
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
    let supplied = headers
        .get(AUTHORIZATION)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    !token.is_empty() && bool::from(supplied.as_bytes().ct_eq(token.as_bytes()))
}

async fn handle<B>(ctx: &AppContext, request: Request<B>, port: u16) -> HttpResponse
where
    B: hyper::body::Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let authority = format!("127.0.0.1:{port}");
    let headers = request.headers();
    if headers.get(HOST).and_then(|host| host.to_str().ok()) != Some(authority.as_str())
        || headers
            .get(ORIGIN)
            .is_some_and(|origin| origin.as_bytes() != format!("http://{authority}").as_bytes())
    {
        return error(StatusCode::FORBIDDEN, "Host 或 Origin 无效");
    }
    let Ok(config) = settings(ctx) else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "应用状态不可用");
    };
    if !config.api_enabled {
        return error(StatusCode::SERVICE_UNAVAILABLE, "本地 API 已停止");
    }
    if request.method() == Method::GET && request.uri().path() == "/health" {
        return match ctx.read(|state| Ok(state.settings.kernel_version.clone())) {
            Ok(kernel) => success(
                json!({"version":VERSION,"kernelVersion":kernel,"runningSessions":list_running_sessions(&ctx.sessions).await.len()}),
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
            if let Err(message) = only_fields(&body, &["mode"]) {
                return error(StatusCode::BAD_REQUEST, message);
            }
            let mode = match body.get("mode") {
                None | Some(Value::Null) => None,
                Some(Value::String(mode)) => Some(mode.clone()),
                Some(_) => return error(StatusCode::BAD_REQUEST, "mode 必须是字符串"),
            };
            if let Some(mode) = &mode {
                if mode != "manual" && mode != "agent" {
                    return error(StatusCode::BAD_REQUEST, "启动模式仅支持 manual 或 agent");
                }
            }
            crate::launch_profile_in(ctx, (*id).into(), mode)
                .await
                .map(|session| session_summary(&session))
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
                    "mode":{"type":"string","enum":["manual","agent"]}},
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
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"xiya-browser-local","version":VERSION}})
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
                    if let Err(reason) = args_allow(&args, &["profileId", "mode"]) {
                        return rpc_error(id, -32602, reason);
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return rpc_error(id, -32602, reason),
                    };
                    let mode = match args.get("mode") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(mode)) if mode == "manual" || mode == "agent" => {
                            Some(mode.clone())
                        }
                        Some(Value::String(_)) => {
                            return rpc_error(id, -32602, "mode 仅接受 manual 或 agent")
                        }
                        Some(_) => return rpc_error(id, -32602, "mode 必须是字符串"),
                    };
                    crate::launch_profile_in(ctx, profile_id, mode)
                        .await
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
