use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use base64::Engine as _;
use reqwest::{Method, StatusCode};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::oneshot;

use super::models::*;

/// K30 设备客户端
pub struct K30Client {
    http: reqwest::Client,
    base_url: String,
}

impl K30Client {
    /// 使用默认 15s 超时创建客户端
    pub fn new(base_url: &str) -> Result<Self, K30Error> {
        Self::with_timeout(base_url, Duration::from_secs(15))
    }

    /// 使用自定义超时创建客户端
    pub fn with_timeout(base_url: &str, timeout: Duration) -> Result<Self, K30Error> {
        let normalized = normalize_base_url(base_url)?;
        // 禁用所有代理，避免走系统代理
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .no_proxy()
            .build()
            .map_err(|e| K30Error::network(format!("构建 HTTP 客户端失败: {e}")))?;
        Ok(Self {
            http,
            base_url: normalized,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn endpoint(&self, path: &str) -> String {
        let trimmed = path.trim_start_matches('/');
        format!("{}/{}", self.base_url, trimmed)
    }

    /// 统一解析响应包：409(legacy)、非 2xx、业务 code != 200
    fn parse_envelope(
        status: StatusCode,
        body_text: &str,
        path: &str,
    ) -> Result<Value, K30Error> {
        // 409 且 body 含 legacy → legacy 冲突
        if status == StatusCode::CONFLICT && body_text.to_ascii_lowercase().contains("legacy") {
            return Err(K30Error::legacy_conflict(format!(
                "legacy 冲突 ({path}): {body_text}"
            )));
        }
        if !status.is_success() {
            return Err(K30Error::http_status(
                status.as_u16(),
                format!("HTTP {} ({path}): {body_text}", status.as_u16()),
            ));
        }
        let text = body_text.trim();
        if text.is_empty() {
            return Ok(Value::Null);
        }
        let value: Value = serde_json::from_str(text)
            .map_err(|e| K30Error::invalid_response(format!("解析 JSON 失败 ({path}): {e}")))?;
        // 若为对象且含整数 code（!=200）则视为业务错误
        if let Some(obj) = value.as_object() {
            if let Some(code_val) = obj.get("code") {
                if let Some(code) = code_val.as_i64() {
                    if code != 200 {
                        let msg = obj
                            .get("msg")
                            .or_else(|| obj.get("message"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        return Err(K30Error::business(code, msg));
                    }
                }
            }
        }
        Ok(value)
    }

    /// 通用请求，返回解析后的 JSON
    async fn request_json(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, K30Error> {
        let url = self.endpoint(path);
        let mut builder = self.http.request(method.clone(), &url);
        if let Some(b) = body {
            builder = builder.json(b);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| K30Error::network(format!("{method} {path} 失败: {e}")))?;
        let status = resp.status();
        let body_text = resp
            .text()
            .await
            .map_err(|e| K30Error::network(format!("读取响应失败 ({path}): {e}")))?;
        Self::parse_envelope(status, &body_text, path)
    }

    async fn get_json(&self, path: &str) -> Result<Value, K30Error> {
        self.request_json(Method::GET, path, None).await
    }

    async fn post_json(&self, path: &str, body: &Value) -> Result<Value, K30Error> {
        self.request_json(Method::POST, path, Some(body)).await
    }

    // ---- 基础探活 / 主机信息 ----

    pub async fn heartbeat(&self) -> Result<Value, K30Error> {
        self.get_json("/v1/heartbeat").await
    }

    pub async fn system_info(&self) -> Result<Value, K30Error> {
        self.get_json("/v1/systeminfo").await
    }

    pub async fn hardware_cfg(&self) -> Result<Value, K30Error> {
        self.get_json("/v1/get_hardware_cfg").await
    }

    pub async fn net_info(&self) -> Result<Value, K30Error> {
        self.get_json("/v1/net_info").await
    }

    pub async fn network_config(&self) -> Result<Value, K30Error> {
        self.get_json("/sys/network/config").await
    }

    pub async fn storage_status(&self) -> Result<Value, K30Error> {
        self.get_json("/storage/status").await
    }

    // ---- 镜像 / ADI 列表 ----

    pub async fn list_images(&self) -> Result<Vec<Value>, K30Error> {
        let v = self.get_json("/v1/get_img_list").await?;
        // data 为 null 视为空；data 为数组或 data.list
        let items = match v.get("data") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(arr)) => arr.clone(),
            Some(Value::Object(obj)) => obj
                .get("list")
                .and_then(|l| l.as_array())
                .cloned()
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        Ok(items)
    }

    pub async fn list_adi(&self) -> Result<Vec<Value>, K30Error> {
        let v = self.get_json("/v1/get_adi_list").await?;
        let items = v
            .get("data")
            .and_then(|d| d.get("list"))
            .and_then(|l| l.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(items)
    }

    // ---- 实例相关 ----

    pub async fn list_instance_names(&self) -> Result<Vec<String>, K30Error> {
        let v = self.get_json("/container_api/v1/list_names").await?;
        let arr = extract_array(&v);
        let names = arr
            .into_iter()
            .filter_map(|item| {
                if let Some(s) = item.as_str() {
                    Some(s.to_string())
                } else {
                    item.get("db_id")
                        .or_else(|| item.get("name"))
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                }
            })
            .collect();
        Ok(names)
    }

    pub async fn get_instances_db(&self, ids: Option<Vec<String>>) -> Result<Value, K30Error> {
        let body = match ids {
            Some(ids) => json!({ "ids": ids }),
            None => json!({}),
        };
        self.post_json("/container_api/v1/get_db", &body).await
    }

    pub async fn list_instances(&self) -> Result<Vec<Value>, K30Error> {
        let names = self.list_instance_names().await?;
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let v = self.get_instances_db(Some(names)).await?;
        // 归一化：数组 / data.list / data
        Ok(extract_instance_list(&v))
    }

    /// 并行拉取总览所需的所有接口
    pub async fn host_overview(&self) -> Result<Value, K30Error> {
        let (hb, sys, net, netcfg, stor, imgs, adi, inst) = tokio::join!(
            self.heartbeat(),
            self.system_info(),
            self.net_info(),
            self.network_config(),
            self.storage_status(),
            self.list_images(),
            self.list_adi(),
            self.list_instances(),
        );

        let mut warnings: Vec<String> = Vec::new();
        let online = hb.is_ok();

        let heartbeat = match hb {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("heartbeat: {e}"));
                Value::Null
            }
        };
        let system_info = match sys {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("system_info: {e}"));
                Value::Null
            }
        };
        let net_info = match net {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("net_info: {e}"));
                Value::Null
            }
        };
        let network_cfg = match netcfg {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("network_config: {e}"));
                Value::Null
            }
        };
        let storage = match stor {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("storage_status: {e}"));
                Value::Null
            }
        };
        let images = match imgs {
            Ok(v) => json!(v),
            Err(e) => {
                warnings.push(format!("list_images: {e}"));
                json!([])
            }
        };
        let adi_list = match adi {
            Ok(v) => json!(v),
            Err(e) => {
                warnings.push(format!("list_adi: {e}"));
                json!([])
            }
        };
        let instances = match inst {
            Ok(v) => json!(v),
            Err(e) => {
                warnings.push(format!("list_instances: {e}"));
                json!([])
            }
        };

        Ok(json!({
            "online": online,
            "baseUrl": self.base_url,
            "heartbeat": heartbeat,
            "systemInfo": system_info,
            "netInfo": net_info,
            "networkConfig": network_cfg,
            "storageStatus": storage,
            "images": images,
            "adiList": adi_list,
            "instances": instances,
            "warnings": warnings,
        }))
    }

    pub async fn create_instance(
        &self,
        input: &K30CreateInstanceInput,
    ) -> Result<Value, K30Error> {
        if !(1..=12).contains(&input.count) {
            return Err(K30Error::invalid_input("count 必须在 1 到 12 之间"));
        }
        let body = input.to_api_body();
        self.post_json("/container_api/v1/create", &body).await
    }

    pub async fn clone_instance(
        &self,
        input: &K30CloneInstanceInput,
    ) -> Result<Value, K30Error> {
        // 校验 db_id 中的 segment 部分
        let seg = input.db_id_segment();
        validate_db_id(seg)?;
        let body = serde_json::to_value(input)
            .map_err(|_| K30Error::invalid_input("序列化克隆请求失败"))?;
        self.post_json("/container_api/v1/clone", &body).await
    }

    pub async fn instance_action(
        &self,
        action: K30InstanceAction,
        db_ids: &[String],
    ) -> Result<Value, K30Error> {
        if db_ids.is_empty() {
            return Err(K30Error::invalid_input("db_ids 不能为空"));
        }
        let mut valid = Vec::with_capacity(db_ids.len());
        for id in db_ids {
            validate_db_id(id)?;
            valid.push(id.clone());
        }
        let endpoint = action.endpoint();
        let body = json!({ "db_ids": valid });
        self.post_json(endpoint, &body).await
    }

    pub async fn adb_info(&self, db_id: &str) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let path = format!("/container_api/v1/adb_start/{db_id}");
        let v = self.get_json(&path).await?;
        Ok(redact_json_secrets(&v))
    }

    /// 拉取截图；若为图片 Content-Type 则转 dataURL
    pub async fn screenshot_data_url(&self, db_id: &str) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let path = format!("/container_api/v1/screenshots/{db_id}");
        let url = self.endpoint(&path);
        let resp = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| K30Error::network(format!("GET {path} 失败: {e}")))?;
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        if content_type.trim().to_ascii_lowercase().starts_with("image/") {
            if !status.is_success() {
                return Err(K30Error::http_status(
                    status.as_u16(),
                    format!("HTTP {} ({path})", status.as_u16()),
                ));
            }
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| K30Error::network(format!("读取图片失败: {e}")))?;
            let mime = normalize_screenshot_mime(&content_type);
            let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let data_url = format!("data:{};base64,{}", mime, encoded);
            Ok(json!({
                "dataUrl": data_url,
                "contentType": mime,
            }))
        } else {
            // 非图片则按 JSON 信封解析
            let body_text = resp
                .text()
                .await
                .map_err(|e| K30Error::network(format!("读取响应失败 ({path}): {e}")))?;
            Self::parse_envelope(status, &body_text, &path)
        }
    }

    // ---- 代理真实出口探测 ----

    /// 探测指定实例经当前代理绑定的真实容器出口。
    ///
    /// 流程与判定：
    /// 1. `cbs_proxy_get` 读取控制面状态与代理绑定。GET 失败或响应无法解析时返回结构化
    ///    `CONTROL_PLANE_UNAVAILABLE`（不执行 curl，也不猜测代理状态）；无有效绑定
    ///    （`proxy_config` / `spec` 缺失、禁用或为空）时返回 `NO_ACTIVE_PROXY`，避免把直连出口
    ///    误报为代理成功。
    /// 2. 通过 UDP connect 目标宿主机推断本机可达 LAN IP，绑定一次性回调 HTTP 监听并生成随机 token。
    /// 3. 通过异步 `POST /android_api/v1/shell/{db}` 提交 curl 命令：先访问 api.ipify.org，再把
    ///    `token/code/ip` 回调到本地监听；命令与日志不包含任何代理凭据。
    /// 4. 在超时内等待回调：退出码 0 且为合法 IP 才判定 `egressOk=true`。
    ///
    /// 固件的 `engineType=1/applied_rev=0/healthy` 仅作为控制面诊断字段返回，不是成功依据；
    /// `egressOk` 才是唯一权威标记（控制面 `healthy=false` 但真实出口成功时 `egressOk=true`）。
    pub async fn proxy_probe_egress(&self, db_id: &str) -> Result<Value, K30Error> {
        self.proxy_probe_egress_with_timeout(db_id, PROBE_CALLBACK_TIMEOUT)
            .await
    }

    /// 与 [`Self::proxy_probe_egress`] 相同，允许调用方（测试）指定回调等待时长。
    pub(crate) async fn proxy_probe_egress_with_timeout(
        &self,
        db_id: &str,
        callback_timeout: Duration,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let control_started = Instant::now();
        let control_value = match self.proxy_get(db_id).await {
            Ok(value) => value,
            Err(_) => {
                let state = ProbeControlPlaneState::unavailable();
                return serialize_probe_result(
                    &state,
                    false,
                    None,
                    Some("CONTROL_PLANE_UNAVAILABLE"),
                    control_started,
                );
            }
        };
        let Some(data) = control_value.get("data").and_then(Value::as_object) else {
            let state = ProbeControlPlaneState::unavailable();
            return serialize_probe_result(
                &state,
                false,
                None,
                Some("CONTROL_PLANE_UNAVAILABLE"),
                control_started,
            );
        };
        let state = parse_probe_control_plane(data);
        if !state.has_active_proxy {
            return serialize_probe_result(
                &state,
                false,
                None,
                Some("NO_ACTIVE_PROXY"),
                control_started,
            );
        }

        let Some(host_ip) = self.resolve_probe_host_ip(data).await else {
            return serialize_probe_result(
                &state,
                false,
                None,
                Some("PROBE_SETUP_FAILED"),
                control_started,
            );
        };
        let k30_port = self
            .base_host_and_port()
            .map(|(_, port)| port)
            .unwrap_or(18182);
        let Some(local_ip) = detect_local_ip_for(host_ip, k30_port).await else {
            return serialize_probe_result(
                &state,
                false,
                None,
                Some("PROBE_SETUP_FAILED"),
                control_started,
            );
        };
        let listener = match TcpListener::bind(SocketAddr::new(local_ip, 0)).await {
            Ok(listener) => listener,
            Err(_) => {
                return serialize_probe_result(
                    &state,
                    false,
                    None,
                    Some("PROBE_SETUP_FAILED"),
                    control_started,
                );
            }
        };
        let listen_addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(_) => {
                return serialize_probe_result(
                    &state,
                    false,
                    None,
                    Some("PROBE_SETUP_FAILED"),
                    control_started,
                );
            }
        };

        let token = uuid::Uuid::new_v4().simple().to_string();
        let callback_url = format!("http://{}{}", listen_addr, PROBE_CALLBACK_PATH);
        let command = build_probe_shell_command(&callback_url, &token);
        let (sender, receiver) = oneshot::channel::<ProbeCallback>();
        let listener_task = tokio::spawn(run_probe_callback_listener(
            listener,
            token,
            canonical_ip(host_ip),
            sender,
        ));

        // latencyMs 从提交异步 shell 开始计时，覆盖容器 curl 与回调等待。
        let probe_started = Instant::now();
        if self.exec_shell(db_id, &command).await.is_err() {
            listener_task.abort();
            return serialize_probe_result(
                &state,
                false,
                None,
                Some("SHELL_SUBMIT_FAILED"),
                probe_started,
            );
        }
        let callback_outcome = tokio::time::timeout(callback_timeout, receiver).await;
        listener_task.abort();
        match callback_outcome {
            Ok(Ok(callback)) => {
                let (egress_ok, exit_ip, error) = evaluate_probe_callback(&callback);
                serialize_probe_result(
                    &state,
                    egress_ok,
                    exit_ip,
                    error.as_deref(),
                    probe_started,
                )
            }
            Ok(Err(_)) => serialize_probe_result(
                &state,
                false,
                None,
                Some("CALLBACK_LISTENER_CLOSED"),
                probe_started,
            ),
            Err(_) => serialize_probe_result(
                &state,
                false,
                None,
                Some("EGRESS_TIMEOUT"),
                probe_started,
            ),
        }
    }

    // ---- 代理相关 ----

    pub async fn proxy_get(&self, db_id: &str) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let v = self
            .get_json(&format!("/android_api/v1/cbs_proxy_get/{db_id}"))
            .await?;
        // 敏感字段脱敏后返回
        Ok(redact_json_secrets(&v))
    }

    pub async fn proxy_set(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        // 构造现代 + 旧版兼容双形态请求体（不包含于错误信息/日志中的口令）。
        let body = build_k30_proxy_set_body(req)?;
        self.post_json(&format!("/android_api/v1/cbs_proxy_set/{db_id}"), &body)
            .await
    }

    pub async fn proxy_stop(&self, db_id: &str, legacy: bool) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let path = if legacy {
            format!("/android_api/v1/proxy_stop/{db_id}")
        } else {
            format!("/android_api/v1/cbs_proxy_stop/{db_id}")
        };
        let v = self.get_json(&path).await?;
        Ok(redact_json_secrets(&v))
    }

    /// 同时清除 legacy 与 shared-mihomo 两套代理绑定（`proxy_stop` + `cbs_proxy_stop`）。
    ///
    /// 两个停止请求都会尝试发送（best-effort）；任一失败都会返回错误（保留首个失败的错误码），
    /// 不静默吞掉失败或假装清理成功。
    pub async fn clear_proxy_bindings(&self, db_id: &str) -> Result<(), K30Error> {
        validate_db_id(db_id)?;
        let legacy_result = self.proxy_stop(db_id, true).await;
        let modern_result = self.proxy_stop(db_id, false).await;
        match (legacy_result, modern_result) {
            (Ok(_), Ok(_)) => Ok(()),
            (Err(err), Ok(_)) => Err(with_binding_cleanup_context("proxy_stop", err)),
            (Ok(_), Err(err)) => Err(with_binding_cleanup_context("cbs_proxy_stop", err)),
            (Err(first), Err(second)) => {
                let first_code = first.to_string_code();
                let second_code = second.to_string_code();
                let mut combined = with_binding_cleanup_context("proxy_stop", first);
                combined.message = format!(
                    "清除旧代理绑定失败（proxy_stop={first_code}; cbs_proxy_stop={second_code}）"
                );
                Err(combined)
            }
        }
    }

    /// 替换实例代理绑定：先清理两套旧绑定，再设置新代理。
    ///
    /// K30 固件在已有生效绑定时热重绑不会自动应用（返回 code 200 但容器出口回退直连），
    /// 因此 Tauri / MCP 的代理设置入口统一走本方法。
    pub async fn proxy_replace(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        self.clear_proxy_bindings(db_id).await?;
        self.proxy_set(db_id, req).await
    }

    pub async fn switch_from_legacy_proxy(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        // 先清理 legacy 与 shared-mihomo 两套旧绑定，再设置新代理
        self.proxy_replace(db_id, req).await
    }

    // ---- 控制转发 ----

    pub async fn control_forward(
        &self,
        db_id: &str,
        method: &str,
        api_path: &str,
        body: Option<Value>,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        // 校验 api_path，避免明文或 URL 编码路径穿越
        let lower_path = api_path.to_ascii_lowercase();
        if api_path.is_empty()
            || api_path.contains("..")
            || api_path.contains('\\')
            || api_path.contains('\0')
            || lower_path.contains("%2e")
            || lower_path.contains("%5c")
            || lower_path.contains("%2f")
            || lower_path.contains("%00")
        {
            return Err(K30Error::invalid_input("api_path 不能为空或含非法字符"));
        }
        let upper = method.to_ascii_uppercase();
        if !matches!(upper.as_str(), "GET" | "POST" | "PUT" | "DELETE") {
            return Err(K30Error::invalid_input(format!("不支持的 HTTP 方法: {method}")));
        }
        let trimmed = api_path.trim_start_matches('/');
        let path = format!("/android_api/v2/{db_id}/{trimmed}");
        match upper.as_str() {
            "GET" => self.get_json(&path).await,
            "POST" => {
                let b = body.unwrap_or(Value::Null);
                self.post_json(&path, &b).await
            }
            "PUT" => {
                let owned = body.unwrap_or(Value::Null);
                self.request_json(Method::PUT, &path, Some(&owned)).await
            }
            "DELETE" => {
                let owned = body.unwrap_or(Value::Null);
                if owned.is_null() {
                    self.request_json(Method::DELETE, &path, None).await
                } else {
                    self.request_json(Method::DELETE, &path, Some(&owned)).await
                }
            }
            _ => Err(K30Error::invalid_input(format!("不支持的 HTTP 方法: {method}"))),
        }
    }
    /// 在指定实例中异步提交 ADB Shell 命令（不带 `adb shell` 前缀）。
    pub async fn exec_shell(&self, db_id: &str, cmd: &str) -> Result<Value, K30Error> {
        let id = db_id.trim();
        let command = cmd.trim();
        if id.is_empty() {
            return Err(K30Error::invalid_input("db_id 不能为空"));
        }
        if command.is_empty() {
            return Err(K30Error::invalid_input("shell 命令不能为空"));
        }
        let body = json!({ "cmd": command });
        self.post_json(&format!("/android_api/v1/shell/{id}"), &body)
            .await
    }

    /// 向运行中的 Android 实例注入 GPS 定位。
    pub async fn gps_inject(&self, db_id: &str, payload: &Value) -> Result<Value, K30Error> {
        let id = db_id.trim();
        if id.is_empty() {
            return Err(K30Error::invalid_input("db_id 不能为空"));
        }
        validate_gps_payload(payload)?;
        self.post_json(&format!("/android_api/v1/gps_inject/{id}"), payload)
            .await
    }

    /// 通过 HTTP(S) URL 批量安装 APK 到多个实例。
    pub async fn install_apk_from_url_batch(
        &self,
        db_ids: &[String],
        url: &str,
    ) -> Result<Value, K30Error> {
        let ids = join_clean_db_ids(db_ids)?;
        let safe_url = validate_http_url(url, "APK 下载地址")?;
        let body = json!({ "db_ids": ids, "url": safe_url });
        self.post_json("/android_api/v1/install_apk_from_url_batch", &body)
            .await
    }

    /// 通过 HTTP(S) URL 批量上传文件到多个实例。
    pub async fn upload_file_from_url_batch(
        &self,
        db_ids: &[String],
        url: &str,
        path: Option<&str>,
    ) -> Result<Value, K30Error> {
        let ids = join_clean_db_ids(db_ids)?;
        let safe_url = validate_http_url(url, "文件下载地址")?;
        let target_path = validate_upload_target_path(path)?;
        let body = json!({ "db_ids": ids, "url": safe_url, "path": target_path });
        self.post_json("/android_api/v1/upload_file_from_url_batch", &body)
            .await
    }

    /// 批量更新 Android 实例自定义系统属性。
    pub async fn update_user_prop(
        &self,
        db_ids: &[String],
        user_prop: &Value,
        is_restart: bool,
    ) -> Result<Value, K30Error> {
        let ids: Vec<String> = db_ids
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if ids.is_empty() {
            return Err(K30Error::invalid_input("请至少选择一个云手机实例"));
        }
        let prop_str = normalize_user_prop_value(user_prop)?;
        let body = json!({
            "db_ids": ids,
            "user_prop": prop_str,
            "isRestart": is_restart,
        });
        self.post_json("/container_api/v1/update_user_prop", &body)
            .await
    }
}

// ============================================================
// K30 客户端辅助：宿主机解析 / 出口探测监听
// ============================================================

const PROBE_CALLBACK_TIMEOUT: Duration = Duration::from_secs(16);
const PROBE_CALLBACK_PATH: &str = "/probe";
const PROBE_REQUEST_LIMIT: usize = 2048;
const PROBE_CALLBACK_READ_TIMEOUT: Duration = Duration::from_secs(2);

impl K30Client {
    fn base_host_and_port(&self) -> Option<(String, u16)> {
        let parsed = match reqwest::Url::parse(&self.base_url) {
            Ok(url) => url,
            Err(_) => return None,
        };
        let host = match parsed.host_str() {
            Some(host) if !host.trim().is_empty() => host.trim().to_string(),
            _ => return None,
        };
        let port = parsed.port_or_known_default().unwrap_or(18182);
        Some((host, port))
    }

    /// 确定 K30 宿主机 IP：优先 `cbs_proxy_get` 的 `host_ip`/`hostIp`，其次 base_url 主机（必要时解析域名，优先 IPv4）。
    pub(crate) async fn resolve_probe_host_ip(&self, data: &Map<String, Value>) -> Option<IpAddr> {
        if let Some(ip) = data
            .get("host_ip")
            .or_else(|| data.get("hostIp"))
            .and_then(Value::as_str)
            .and_then(|raw| raw.trim().parse::<IpAddr>().ok())
        {
            return Some(ip);
        }
        let (host, port) = self.base_host_and_port()?;
        let unbracketed = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = unbracketed.parse::<IpAddr>() {
            return Some(ip);
        }
        let resolved: Vec<IpAddr> = match tokio::net::lookup_host((host.as_str(), port)).await {
            Ok(addrs) => addrs.map(|addr| addr.ip()).collect(),
            Err(_) => return None,
        };
        if let Some(ipv4) = resolved.iter().copied().find(IpAddr::is_ipv4) {
            return Some(ipv4);
        }
        resolved.into_iter().next()
    }
}

/// 通过 UDP connect 目标宿主机推断本机可达 LAN IP（不发送实际数据包）。
async fn detect_local_ip_for(remote_ip: IpAddr, remote_port: u16) -> Option<IpAddr> {
    let bind_addr = if remote_ip.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = match UdpSocket::bind(bind_addr).await {
        Ok(socket) => socket,
        Err(_) => return None,
    };
    if socket
        .connect(SocketAddr::new(remote_ip, remote_port))
        .await
        .is_err()
    {
        return None;
    }
    let local = match socket.local_addr() {
        Ok(addr) => addr.ip(),
        Err(_) => return None,
    };
    if local.is_unspecified() {
        None
    } else {
        Some(local)
    }
}

fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        other => other,
    }
}

/// 构造异步 shell 探测命令：不包含任何代理凭据，仅包含随机 token 与本机回调地址。
pub(crate) fn build_probe_shell_command(callback_url: &str, token: &str) -> String {
    format!(
        "V=$(curl -sS --max-time 8 https://api.ipify.org 2>/dev/null); C=$?; curl -sS --max-time 5 -G --data-urlencode \"token={token}\" --data-urlencode \"code=$C\" --data-urlencode \"ip=$V\" \"{callback_url}\" >/dev/null 2>&1"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProbeCallback {
    pub token: String,
    pub code: String,
    pub ip: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProbeControlPlaneState {
    pub healthy: bool,
    pub engine_type: i64,
    pub applied_rev: i64,
    pub has_active_proxy: bool,
}

impl ProbeControlPlaneState {
    fn unavailable() -> Self {
        Self {
            healthy: false,
            engine_type: 0,
            applied_rev: 0,
            has_active_proxy: false,
        }
    }
}

fn parse_boolish(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(num) => num.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        _ => false,
    }
}

fn is_explicitly_disabled(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => !*flag,
        Value::Number(num) => num.as_f64().map(|v| v == 0.0).unwrap_or(false),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "0" | "false"
        ),
        _ => false,
    }
}

fn probe_int_field(data: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(value) = data.get(*key) else {
            continue;
        };
        let parsed = match value {
            Value::Number(num) => num.as_i64().or_else(|| {
                num.as_f64()
                    .filter(|v| v.is_finite() && v.fract() == 0.0)
                    .map(|v| v as i64)
            }),
            Value::String(text) => text.trim().parse::<i64>().ok(),
            _ => None,
        };
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn has_non_empty_string_field(obj: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        obj.get(*key)
            .and_then(Value::as_str)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    })
}

/// 判断 `cbs_proxy_get` 的 `data` 是否存在有效代理绑定。
/// 兼容 `proxy_config` / `proxyConfig` / `spec` 结构，以及 `enabled` / `enable` 显式禁用。
/// 无绑定时不能执行出口探测，否则会把宿主机直连出口误判为代理成功。
pub(crate) fn has_active_proxy_binding(data: &Map<String, Value>) -> bool {
    let active = data
        .get("proxy_config")
        .and_then(Value::as_object)
        .or_else(|| data.get("proxyConfig").and_then(Value::as_object))
        .or_else(|| data.get("spec").and_then(Value::as_object));
    let Some(active) = active else {
        return false;
    };
    for container in [active, data] {
        if let Some(flag) = container
            .get("enabled")
            .or_else(|| container.get("enable"))
        {
            if is_explicitly_disabled(flag) {
                return false;
            }
        }
    }
    if active.is_empty() {
        return false;
    }
    if has_non_empty_string_field(
        active,
        &[
            "name",
            "label",
            "server",
            "ip",
            "host",
            "proxyUrl",
            "proxy_url",
            "uri",
        ],
    ) {
        return true;
    }
    if active
        .get("nodes")
        .and_then(Value::as_array)
        .map(|nodes| !nodes.is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(transit) = active.get("transit").and_then(Value::as_object) {
        if has_non_empty_string_field(transit, &["server", "ip", "host"]) {
            return true;
        }
    }
    false
}

/// 解析 `cbs_proxy_get` 的 `data`：
/// - `controlPlaneHealthy` 仅来自 `data.healthy`（缺失时为 false，不依赖响应包级字段）；
/// - `engineType` / `applied_rev` 兼容 camelCase 与 snake_case，缺失时默认 0。
pub(crate) fn parse_probe_control_plane(data: &Map<String, Value>) -> ProbeControlPlaneState {
    ProbeControlPlaneState {
        healthy: data.get("healthy").map(parse_boolish).unwrap_or(false),
        engine_type: probe_int_field(data, &["engineType", "engine_type"]).unwrap_or(0),
        applied_rev: probe_int_field(data, &["applied_rev", "appliedRev"]).unwrap_or(0),
        has_active_proxy: has_active_proxy_binding(data),
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    let millis = started.elapsed().as_millis();
    u64::try_from(millis).unwrap_or(u64::MAX)
}

fn serialize_probe_result(
    state: &ProbeControlPlaneState,
    egress_ok: bool,
    exit_ip: Option<String>,
    error: Option<&str>,
    started: Instant,
) -> Result<Value, K30Error> {
    let result = K30ProxyProbeResult {
        control_plane_healthy: state.healthy,
        engine_type: state.engine_type,
        applied_rev: state.applied_rev,
        egress_ok,
        exit_ip,
        latency_ms: elapsed_ms(started),
        error: error.map(ToString::to_string),
    };
    serde_json::to_value(&result)
        .map_err(|e| K30Error::invalid_response(format!("序列化出口探测结果失败: {e}")))
}

/// 评估回调内容：
/// - 退出码非 0 → `CURL_EXIT_<n>`；
/// - 退出码 0 但 IP 非法 / 未指定地址 → `INVALID_EXIT_IP`；
/// - 缺失或非数字退出码 → `INVALID_CALLBACK`；
/// - 仅退出码 0 且合法 IPv4/IPv6 才返回 `egressOk=true`。
pub(crate) fn evaluate_probe_callback(
    callback: &ProbeCallback,
) -> (bool, Option<String>, Option<String>) {
    let exit_code = match callback.code.trim().parse::<i32>() {
        Ok(code) => code,
        Err(_) => return (false, None, Some("INVALID_CALLBACK".to_string())),
    };
    if exit_code != 0 {
        return (false, None, Some(format!("CURL_EXIT_{exit_code}")));
    }
    match callback.ip.trim().parse::<IpAddr>() {
        Ok(ip) if !ip.is_unspecified() => (true, Some(ip.to_string()), None),
        _ => (false, None, Some("INVALID_EXIT_IP".to_string())),
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 解码 `application/x-www-form-urlencoded` 查询参数（curl `--data-urlencode` 的输出）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        let byte = bytes[idx];
        if byte == b'+' {
            out.push(b' ');
            idx += 1;
        } else if byte == b'%' && idx + 2 < bytes.len() {
            match (hex_nibble(bytes[idx + 1]), hex_nibble(bytes[idx + 2])) {
                (Some(hi), Some(lo)) => {
                    out.push((hi << 4) | lo);
                    idx += 3;
                }
                _ => {
                    out.push(byte);
                    idx += 1;
                }
            }
        } else {
            out.push(byte);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 解析回调 HTTP 请求头：仅接受 `GET /probe?token=...&code=...&ip=...`。
pub(crate) fn parse_probe_callback_request(head: &[u8]) -> Option<ProbeCallback> {
    let text = String::from_utf8_lossy(head);
    let first_line = text.lines().next()?;
    let mut parts = first_line.split_whitespace();
    let method = parts.next()?;
    let target = parts.next()?;
    if method != "GET" {
        return None;
    }
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    if path != PROBE_CALLBACK_PATH {
        return None;
    }
    let mut token = String::new();
    let mut code = String::new();
    let mut ip = String::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        match percent_decode(raw_key).as_str() {
            "token" => token = percent_decode(raw_value),
            "code" => code = percent_decode(raw_value),
            "ip" => ip = percent_decode(raw_value),
            _ => {}
        }
    }
    Some(ProbeCallback { token, code, ip })
}

enum ReadHeadOutcome {
    Complete(Vec<u8>),
    Closed,
    TooLarge,
    Io,
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    (0..=buf.len() - 4).find(|&idx| &buf[idx..idx + 4] == b"\r\n\r\n")
}

async fn read_http_head(stream: &mut TcpStream, limit: usize) -> ReadHeadOutcome {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let read = match stream.read(&mut chunk).await {
            Ok(read) => read,
            Err(_) => return ReadHeadOutcome::Io,
        };
        if read == 0 {
            return ReadHeadOutcome::Closed;
        }
        buf.extend_from_slice(&chunk[..read]);
        if let Some(pos) = find_header_end(&buf) {
            buf.truncate(pos);
            return ReadHeadOutcome::Complete(buf);
        }
        if buf.len() > limit {
            return ReadHeadOutcome::TooLarge;
        }
    }
}

async fn write_probe_http_response(stream: &mut TcpStream, status: &str) {
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    // 回调响应为 best-effort：客户端断开不影响结果经 oneshot 返回。
    if stream.write_all(response.as_bytes()).await.is_err() {
        return;
    }
    if stream.shutdown().await.is_err() {
        // 关闭连接失败同样不影响探测结果。
    }
}

/// 一次性回调监听循环：校验来源 IP、请求大小、token 后返回 200 并触发 oneshot。
async fn run_probe_callback_listener(
    listener: TcpListener,
    expected_token: String,
    expected_source_ip: IpAddr,
    sender: oneshot::Sender<ProbeCallback>,
) {
    let mut sender = Some(sender);
    loop {
        let (mut stream, peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(_) => break,
        };
        if canonical_ip(peer.ip()) != expected_source_ip {
            write_probe_http_response(&mut stream, "403 Forbidden").await;
            continue;
        }
        let head = match tokio::time::timeout(
            PROBE_CALLBACK_READ_TIMEOUT,
            read_http_head(&mut stream, PROBE_REQUEST_LIMIT),
        )
        .await
        {
            Ok(ReadHeadOutcome::Complete(bytes)) => bytes,
            Ok(ReadHeadOutcome::TooLarge) => {
                write_probe_http_response(&mut stream, "413 Payload Too Large").await;
                continue;
            }
            Ok(ReadHeadOutcome::Closed) | Ok(ReadHeadOutcome::Io) | Err(_) => continue,
        };
        let Some(callback) = parse_probe_callback_request(&head) else {
            write_probe_http_response(&mut stream, "400 Bad Request").await;
            continue;
        };
        if callback.token != expected_token {
            // 不匹配的请求（扫描或过期回调）直接拒绝，继续等待合法回调。
            write_probe_http_response(&mut stream, "403 Forbidden").await;
            continue;
        }
        write_probe_http_response(&mut stream, "200 OK").await;
        if let Some(tx) = sender.take() {
            let _ = tx.send(callback);
        }
        break;
    }
}

fn with_binding_cleanup_context(step: &str, mut err: K30Error) -> K30Error {
    err.message = format!("清除旧代理绑定失败（{step}）: {}", err.message);
    err
}

// ============================================================
// 纯函数：截图 MIME / GPS / 上传路径校验
// ============================================================

/// 归一化截图 MIME：去参数、小写化，并把非标准 `image/jpg` / `image/x-jpg` / `image/pjpeg` 映射为 `image/jpeg`。
pub(crate) fn normalize_screenshot_mime(content_type: &str) -> String {
    let base = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "" => "image/png".to_string(),
        "image/jpg" | "image/x-jpg" | "image/pjpeg" => "image/jpeg".to_string(),
        other => other.to_string(),
    }
}

const GPS_REQUIRED_RANGE_FIELDS: [(&str, f64, f64); 2] = [
    ("latitude", -90.0, 90.0),
    ("longitude", -180.0, 180.0),
];
const GPS_OPTIONAL_NUMBER_FIELDS: [&str; 4] = [
    "altitude",
    "speed",
    "bearing",
    "horizontalAccuracyMeters",
];

/// 校验 GPS 注入参数：
/// - `latitude` / `longitude` 必填，必须是有限数字且分别在 [-90, 90] / [-180, 180]；
/// - 可选 `altitude` / `speed` / `bearing` / `horizontalAccuracyMeters` 若出现必须为有限数字（拒绝字符串/布尔/null）。
pub(crate) fn validate_gps_payload(payload: &Value) -> Result<(), K30Error> {
    let obj = payload
        .as_object()
        .ok_or_else(|| K30Error::invalid_input("GPS 参数必须为 JSON 对象"))?;
    for (key, min, max) in GPS_REQUIRED_RANGE_FIELDS {
        let raw = obj
            .get(key)
            .ok_or_else(|| K30Error::invalid_input(format!("{key} 为必填项")))?;
        let value = raw
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| K30Error::invalid_input(format!("{key} 必须为有限数字")))?;
        if value < min || value > max {
            return Err(K30Error::invalid_input(format!(
                "{key} 超出合法范围 [{min}, {max}]"
            )));
        }
    }
    for key in GPS_OPTIONAL_NUMBER_FIELDS {
        if let Some(raw) = obj.get(key) {
            let valid = raw
                .as_f64()
                .map(|value| value.is_finite())
                .unwrap_or(false);
            if !valid {
                return Err(K30Error::invalid_input(format!("{key} 必须为有限数字")));
            }
        }
    }
    Ok(())
}

const DEFAULT_UPLOAD_PATH: &str = "/storage/emulated/0/Download";
const UPLOAD_ALLOWED_PREFIXES: [&str; 3] = [
    "/storage/emulated/0/",
    "/sdcard/",
    "/data/local/tmp/",
];

/// 校验上传目标路径（缺省为 `/storage/emulated/0/Download`）：
/// 必须是绝对路径、位于安全目录前缀内，且不含 `..`、反斜杠、NUL 或任何 ASCII 控制字符。
pub(crate) fn validate_upload_target_path(path: Option<&str>) -> Result<String, K30Error> {
    let candidate = path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_UPLOAD_PATH);
    if !candidate.starts_with('/') {
        return Err(K30Error::invalid_input("上传路径必须是绝对路径"));
    }
    if candidate.contains("..") {
        return Err(K30Error::invalid_input("上传路径不允许包含 .."));
    }
    if candidate.contains('\\') || candidate.contains('\0') {
        return Err(K30Error::invalid_input("上传路径包含非法字符"));
    }
    if candidate.chars().any(|c| c.is_ascii_control()) {
        return Err(K30Error::invalid_input("上传路径不允许包含控制字符"));
    }
    if !UPLOAD_ALLOWED_PREFIXES
        .iter()
        .any(|prefix| candidate.starts_with(prefix))
    {
        return Err(K30Error::invalid_input(
            "上传路径仅允许位于 /storage/emulated/0/、/sdcard/、/data/local/tmp/ 下",
        ));
    }
    Ok(candidate.to_string())
}

fn join_clean_db_ids(db_ids: &[String]) -> Result<String, K30Error> {
    let cleaned: Vec<String> = db_ids
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        return Err(K30Error::invalid_input("请至少选择一个云手机实例"));
    }
    Ok(cleaned.join(","))
}

fn validate_http_url(raw: &str, label: &str) -> Result<String, K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input(format!("{label}不能为空")));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| K30Error::invalid_input(format!("{label}格式无效")))?;
    match parsed.scheme() {
        "http" | "https" => Ok(trimmed.to_string()),
        _ => Err(K30Error::invalid_input(format!(
            "{label}仅支持 http:// 或 https://"
        ))),
    }
}

/// 从多种结构中提取数组：直接数组 / list / data / data.list
fn extract_array(v: &Value) -> Vec<Value> {
    if let Some(arr) = v.as_array() {
        return arr.clone();
    }
    if let Some(obj) = v.as_object() {
        if let Some(Value::Array(arr)) = obj.get("list") {
            return arr.clone();
        }
        if let Some(data) = obj.get("data") {
            if let Some(arr) = data.as_array() {
                return arr.clone();
            }
            if let Some(dobj) = data.as_object() {
                if let Some(Value::Array(arr)) = dobj.get("list") {
                    return arr.clone();
                }
            }
        }
    }
    Vec::new()
}

/// 归一化实例列表：数组 / data.list / data（且 data 为对象时视作单个实例）
fn extract_instance_list(v: &Value) -> Vec<Value> {
    if let Some(arr) = v.as_array() {
        return arr.clone();
    }
    if let Some(obj) = v.as_object() {
        if let Some(data) = obj.get("data") {
            if let Some(arr) = data.as_array() {
                return arr.clone();
            }
            if let Some(dobj) = data.as_object() {
                if let Some(Value::Array(arr)) = dobj.get("list") {
                    return arr.clone();
                }
                // data 本身即单个实例对象
                return vec![data.clone()];
            }
        }
    }
    Vec::new()
}
