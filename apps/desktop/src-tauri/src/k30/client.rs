use std::time::Duration;

use base64::Engine as _;
use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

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
        self.get_json(&path).await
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

        if content_type.starts_with("image/") {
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
            let mime = content_type
                .split(';')
                .next()
                .unwrap_or("image/png")
                .trim()
                .to_string();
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

    pub async fn proxy_set(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        // 注意：错误信息与日志均不包含原始密码
        let body = serde_json::to_value(req)
            .map_err(|_| K30Error::invalid_input("序列化代理设置请求失败"))?;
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
        self.get_json(&path).await
    }

    pub async fn switch_from_legacy_proxy(
        &self,
        db_id: &str,
        req: &K30ProxyRequest,
    ) -> Result<Value, K30Error> {
        // 先停止 legacy 代理，再设置新代理
        self.proxy_stop(db_id, true).await?;
        self.proxy_set(db_id, req).await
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
        // 校验 api_path，避免路径穿越
        if api_path.is_empty() || api_path.contains("..") || api_path.contains('\\') {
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
