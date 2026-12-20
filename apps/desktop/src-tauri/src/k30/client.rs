use std::time::Duration;

use base64::Engine as _;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

use super::models::*;
use super::proxy_payload::*;
use super::validation::*;

/// 旧绑定已清除后设置新代理失败时的 fail-open 状态提示。
pub(crate) const PROXY_REPLACE_FAIL_OPEN_WARNING: &str =
    "旧代理已清除，当前实例已回退宿主机直连（fail-open），请立即重绑或关机";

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

    /// 通用请求，返回解析后的 JSON；`timeout` 为 None 时沿用客户端默认超时。
    async fn request_json_with_timeout(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        timeout: Option<Duration>,
    ) -> Result<Value, K30Error> {
        let url = self.endpoint(path);
        let mut builder = self.http.request(method.clone(), &url);
        if let Some(b) = body {
            builder = builder.json(b);
        }
        if let Some(limit) = timeout {
            builder = builder.timeout(limit);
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

    /// 通用请求，返回解析后的 JSON
    async fn request_json(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, K30Error> {
        self.request_json_with_timeout(method, path, body, None)
            .await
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
        let (hb, sys, hw, net, netcfg, stor, imgs, adi, inst) = tokio::join!(
            self.heartbeat(),
            self.system_info(),
            self.hardware_cfg(),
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
        let hardware_cfg = match hw {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("hardware_cfg: {e}"));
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
            "hardwareCfg": hardware_cfg,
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

    // ---- 代理相关 ----

    pub async fn proxy_get(&self, db_id: &str) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let v = self
            .get_json(&format!("/android_api/v1/cbs_proxy_get/{db_id}"))
            .await?;
        // 敏感字段脱敏后返回
        Ok(redact_json_secrets(&v))
    }

    /// 查询出口 IP 归属地（K30 `ip_geo`，可显式指定出口 IP，避免使用旧 ProxyIP 缓存）。
    pub async fn ip_geo(&self, db_id: &str, ip: Option<&str>) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let mut path = format!("/android_api/v1/ip_geo/{db_id}");
        if let Some(raw) = ip {
            let parsed = raw
                .trim()
                .parse::<std::net::IpAddr>()
                .map_err(|_| K30Error::invalid_input("出口 IP 格式无效"))?;
            path.push_str("?ip=");
            path.push_str(&parsed.to_string());
        }
        self.get_json(&path).await
    }

    pub async fn proxy_set(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        validate_k30_proxy_request(req)?;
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

    /// 清理阶段调用停止接口：把明确的“尚未绑定”业务响应视为成功，真实网络/HTTP 错误继续失败。
    async fn stop_binding_ignoring_no_binding(
        &self,
        db_id: &str,
        legacy: bool,
    ) -> Result<Value, K30Error> {
        match self.proxy_stop(db_id, legacy).await {
            Ok(value) => Ok(value),
            Err(err) if is_no_binding_response_error(&err) => Ok(Value::Null),
            Err(err) => Err(err),
        }
    }

    /// 同时清除 legacy 与 shared-mihomo 两套代理绑定（`proxy_stop` + `cbs_proxy_stop`）。
    ///
    /// 两个停止请求都会尝试发送（best-effort）；明确的“尚未绑定代理”业务响应按清理成功处理。
    /// 仅当两套停止接口都发生真实通信/服务端失败时才返回错误；单侧失败在旧/新固件混用
    /// （某一侧接口未实现或本就没有该引擎绑定）时视为已尽力清理，不阻断后续绑定。
    pub async fn clear_proxy_bindings(&self, db_id: &str) -> Result<(), K30Error> {
        validate_db_id(db_id)?;
        let legacy_result = self.stop_binding_ignoring_no_binding(db_id, true).await;
        let modern_result = self.stop_binding_ignoring_no_binding(db_id, false).await;
        match (legacy_result, modern_result) {
            (Ok(_), Ok(_)) => Ok(()),
            // Single-side failure is tolerated: legacy and shared engines are mutually
            // exclusive on some firmware and one stop endpoint may not exist.
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => Ok(()),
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

    /// 替换实例代理绑定（按固件引擎能力选择安全路径）：
    /// - 校验在一切网络操作之前执行，非法请求不会清除现有绑定；
    /// - `engineType=2`（shared-mihomo）：支持原子覆盖，直接 `POST cbs_proxy_set`，不先 stop；
    /// - `engineType=1/0`（legacy / K30 CBS 1.1.9.3.1 回读口径）：实机验证直接覆盖会返回
    ///   code 200 但容器出口回退宿主机直连（fail-open 泄露真实 IP），因此保留先清理两套绑定
    ///   再设置的安全路径；清理成功后设置失败返回 `PROXY_CLEARED_REBIND_FAILED` + fail-open 提示。
    pub async fn proxy_replace(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        validate_k30_proxy_request(req)?;
        let current = self.proxy_get(db_id).await?;
        let engine_type = current
            .pointer("/data/engineType")
            .or_else(|| current.pointer("/data/engine_type"))
            .and_then(|value| {
                value.as_i64().or_else(|| {
                    value
                        .as_str()
                        .and_then(|text| text.trim().parse::<i64>().ok())
                })
            })
            .unwrap_or(0);
        if engine_type == 2 {
            return self.proxy_set(db_id, req).await;
        }
        self.clear_proxy_bindings(db_id).await?;
        match self.proxy_set(db_id, req).await {
            Ok(value) => Ok(value),
            Err(err) => Err(K30Error {
                code: K30ErrorCode::ProxyClearedRebindFailed,
                message: format!("{}；{}", err.message, PROXY_REPLACE_FAIL_OPEN_WARNING),
                http_status: err.http_status,
                api_code: err.api_code,
            }),
        }
    }

    pub async fn switch_from_legacy_proxy(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        validate_k30_proxy_request(req)?;
        // 仅在用户确认 409 legacy 冲突后调用：先停 legacy，再切到 cbs shared-mihomo。
        self.stop_binding_ignoring_no_binding(db_id, true).await?;
        match self.proxy_set(db_id, req).await {
            Ok(value) => Ok(value),
            Err(err) => Err(K30Error {
                code: K30ErrorCode::ProxyClearedRebindFailed,
                message: format!("{}；{}", err.message, PROXY_REPLACE_FAIL_OPEN_WARNING),
                http_status: err.http_status,
                api_code: err.api_code,
            }),
        }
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
    /// 在指定实例中同步提交 Shell 命令（不带 `adb shell` 前缀）。
    pub async fn exec_shell(&self, db_id: &str, cmd: &str) -> Result<Value, K30Error> {
        self.exec_shell_with_timeout(db_id, cmd, None).await
    }

    /// 在指定实例中提交 Shell 命令，允许为长耗时探测覆盖单次请求超时。
    pub async fn exec_shell_with_timeout(
        &self,
        db_id: &str,
        cmd: &str,
        timeout: Option<Duration>,
    ) -> Result<Value, K30Error> {
        let id = db_id.trim();
        let command = cmd.trim();
        if id.is_empty() {
            return Err(K30Error::invalid_input("db_id 不能为空"));
        }
        if command.is_empty() {
            return Err(K30Error::invalid_input("shell 命令不能为空"));
        }
        let body = json!({ "cmd": command });
        self.request_json_with_timeout(
            Method::POST,
            &format!("/android_api/v1/shell/{id}"),
            Some(&body),
            timeout,
        )
        .await
    }

    /// 向运行中的 Android 实例注入 GPS 定位。
    pub async fn gps_inject(&self, db_id: &str, payload: &Value) -> Result<Value, K30Error> {
        let id = validate_db_id(db_id)?;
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

fn with_binding_cleanup_context(step: &str, mut err: K30Error) -> K30Error {
    err.message = format!("清除旧代理绑定失败（{step}）: {}", err.message);
    err
}

const NO_BINDING_MESSAGE_MARKERS: [&str; 5] = [
    "未设置代理",
    "未绑定",
    "no proxy",
    "not set",
    "not bound",
];

/// 识别“尚未绑定代理”的业务响应（常见为 `code: 0` + `未设置代理` / `no proxy` 等）。
/// 仅业务错误且消息命中明确标记时视为可忽略；网络与 HTTP 错误不会被当作成功。
pub(crate) fn is_no_binding_response_error(err: &K30Error) -> bool {
    if err.code != K30ErrorCode::ApiBusinessError {
        return false;
    }
    let lower = err.message.to_ascii_lowercase();
    NO_BINDING_MESSAGE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}
