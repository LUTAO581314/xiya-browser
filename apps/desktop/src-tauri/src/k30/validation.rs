//! K30 纯校验与响应提取辅助：截图 MIME、GPS、上传路径、HTTP URL 与列表归一化。

use serde_json::Value;

use super::models::K30Error;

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
/// - 可选 `altitude` / `speed` / `bearing` / `horizontalAccuracyMeters` 出现时，`null` 视为未提供；
///   其余值必须为有限数字（拒绝字符串/布尔/数组）。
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
            if raw.is_null() {
                continue;
            }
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
/// 必须是绝对路径、位于安全目录前缀内，且不含 `..` 路径段、反斜杠、NUL 或任何 ASCII 控制字符。
/// 普通文件名中的 `..`（例如 `app..v2.apk`）是合法字符，不视为路径穿越。
pub(crate) fn validate_upload_target_path(path: Option<&str>) -> Result<String, K30Error> {
    let candidate = path
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_UPLOAD_PATH);
    if !candidate.starts_with('/') {
        return Err(K30Error::invalid_input("上传路径必须是绝对路径"));
    }
    if candidate.split('/').any(|segment| segment == "..") {
        return Err(K30Error::invalid_input("上传路径不允许包含 .. 路径段"));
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

pub(crate) fn join_clean_db_ids(db_ids: &[String]) -> Result<String, K30Error> {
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

pub(crate) fn validate_http_url(raw: &str, label: &str) -> Result<String, K30Error> {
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
pub(crate) fn extract_array(v: &Value) -> Vec<Value> {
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
pub(crate) fn extract_instance_list(v: &Value) -> Vec<Value> {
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
