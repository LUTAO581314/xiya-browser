use base64::Engine as _;
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::{HeaderMap, Response, StatusCode};
use serde_json::{json, Map, Value};
use tauri::AppHandle;
use crate::AppContext;

use super::{
    respond, error, ApiStateChanged, HttpResponse, MCP_VERSIONS, SERVICE_NAME, VERSION,
    COOKIE_REQUEST_LIMIT,
};
use super::tools::{TOOL_NAMES, args_allow, args_optional_profile_id, args_optional_string, args_profile_id, parse_arguments, tools};
use super::rest::{ensure_inject_cookies_source, export_storage_state_action, human_click_action, human_scroll_action, human_type_action, import_storage_state_action, launch_options, manage_guardrails_action, page_navigate_action, page_screenshot_action, page_snapshot_action, page_upload_files_action, profile_summary, profiles, proxies_list, session_summary, sessions};

pub(super) fn rpc_error(id: Value, code: i32, message: &str) -> HttpResponse {
    respond(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

/// 归一化 MCP image content block 的 MIME：`image/jpg`、`image/pjpeg` 统一为 `image/jpeg`。
pub(super) fn normalize_image_mime(raw: &str) -> String {
    let base = raw
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match base.as_str() {
        "image/jpg" | "image/pjpeg" | "image/jpeg" | "jpg" | "jpeg" => "image/jpeg".to_string(),
        "image/png" | "png" => "image/png".to_string(),
        other if other.starts_with("image/") => other.to_string(),
        _ => "image/png".to_string(),
    }
}

/// 拆出 `data:image/...;base64,<payload>` 的归一化 MIME 与原始 base64；非 data URL 返回 None。
fn split_base64_data_url(raw: &str) -> Option<(String, String)> {
    let rest = raw.trim().strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let meta = meta.trim();
    if !meta.to_ascii_lowercase().ends_with(";base64") {
        return None;
    }
    let mime = meta
        .split(';')
        .next()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("image/png");
    Some((normalize_image_mime(mime), payload.to_string()))
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut index = 2usize;
    while index + 1 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        while index < bytes.len() && bytes[index] == 0xFF {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let marker = bytes[index];
        index += 1;
        match marker {
            0x00 | 0x01 | 0xD0..=0xD9 => continue,
            0xDA => break,
            _ => {
                if index + 1 >= bytes.len() {
                    break;
                }
                let length = u16::from_be_bytes([bytes[index], bytes[index + 1]]) as usize;
                if length < 2 || index + length > bytes.len() {
                    break;
                }
                let is_sof = matches!(
                    marker,
                    0xC0 | 0xC1
                        | 0xC2
                        | 0xC3
                        | 0xC5
                        | 0xC6
                        | 0xC7
                        | 0xC9
                        | 0xCA
                        | 0xCB
                        | 0xCD
                        | 0xCE
                        | 0xCF
                );
                if is_sof {
                    if length < 7 {
                        return None;
                    }
                    let height = u16::from_be_bytes([bytes[index + 3], bytes[index + 4]]) as u32;
                    let width = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
                    return (width > 0 && height > 0).then_some((width, height));
                }
                index += length;
            }
        }
    }
    None
}

fn image_dimensions_from_bytes(mime: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    match mime {
        "image/png" => {
            const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            if bytes.len() >= 24 && bytes[..8] == PNG_SIGNATURE && &bytes[12..16] == b"IHDR" {
                let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
                let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
                (width > 0 && height > 0).then_some((width, height))
            } else {
                None
            }
        }
        "image/jpeg" => jpeg_dimensions(bytes),
        _ => None,
    }
}

fn mcp_image_content_result(meta: Value, mime: &str, base64_data: &str) -> Value {
    json!({
        "content": [
            {"type": "image", "data": base64_data, "mimeType": mime},
            {"type": "text", "text": meta.to_string()},
        ],
        "isError": false,
    })
}

/// 将 `page_screenshot` / `edge_screenshot` 的结果转换为标准 MCP image content block
/// （`{"type":"image","data":"<raw_base64>","mimeType":"image/jpeg|image/png"}`）与精简文本元数据块。
///
/// 不再把 200+ KB 的 base64 塞进 text JSON；`data:image/...;base64,` 前缀会被剥离。
/// 结果不含可用图片时返回 None，由调用方回退到普通文本 JSON。
pub(super) fn mcp_screenshot_image_result(tool: &str, data: &Value) -> Option<Value> {
    let (declared_mime, raw_payload) = match tool {
        "page_screenshot" => {
            let raw = data.get("data").and_then(Value::as_str)?;
            let mime = data
                .get("format")
                .and_then(Value::as_str)
                .map(normalize_image_mime);
            (mime, raw.to_string())
        }
        "edge_screenshot" => {
            let raw = data.get("dataUrl").and_then(Value::as_str)?;
            let (mime, payload) = split_base64_data_url(raw)?;
            (Some(mime), payload)
        }
        _ => return None,
    };
    let (prefix_mime, payload) = match split_base64_data_url(&raw_payload) {
        Some((mime, payload)) => (Some(mime), payload),
        None => (None, raw_payload),
    };
    let payload: String = payload.chars().filter(|ch| !ch.is_whitespace()).collect();
    if payload.is_empty() {
        return None;
    }
    let mime = prefix_mime
        .or(declared_mime)
        .or_else(|| {
            data.get("contentType")
                .and_then(Value::as_str)
                .map(normalize_image_mime)
        })
        .unwrap_or_else(|| "image/png".to_string());
    let decoded = match base64::engine::general_purpose::STANDARD.decode(&payload) {
        Ok(decoded) => decoded,
        Err(_) => return None,
    };
    let mut meta = Map::new();
    meta.insert("mimeType".to_string(), Value::String(mime.clone()));
    meta.insert("bytes".to_string(), json!(decoded.len()));
    if let Some((width, height)) = image_dimensions_from_bytes(&mime, &decoded) {
        meta.insert("width".to_string(), json!(width));
        meta.insert("height".to_string(), json!(height));
    }
    if tool == "page_screenshot" {
        if let Some(profile_id) = data.get("profileId").and_then(Value::as_str) {
            meta.insert("profileId".to_string(), Value::String(profile_id.to_string()));
        }
        if let Some(format) = data.get("format").and_then(Value::as_str) {
            meta.insert("format".to_string(), Value::String(format.to_string()));
        }
    }
    Some(mcp_image_content_result(Value::Object(meta), &mime, &payload))
}

/// MCP 版 export_cookies 移除与 `cookies` 数组内容重复的 `cookiesJson` 字符串，
/// 避免响应体积约 2.4x 膨胀；REST 响应保持原样以兼容桌面端与既有调用。
pub(super) fn mcp_export_cookies_payload(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("cookiesJson");
    }
    value
}


async fn mcp_profile_tools(
    ctx: &AppContext,
    id: &Value,
    name: &str,
    args: Map<String, Value>,
    changed: &mut bool,
) -> Result<Result<Value, String>, HttpResponse> {
    Ok(match name {
                "list_profiles" => {
                    if let Err(reason) = args_allow(&args, &[]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    profiles(ctx)
                }
                "list_proxies" => {
                    if let Err(reason) = args_allow(&args, &[]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    proxies_list(ctx)
                }
                "list_sessions" => {
                    if let Err(reason) = args_allow(&args, &[]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    Ok(sessions(ctx).await)
                }
                "create_profile" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &[
                            "name",
                            "group",
                            "platform",
                            "tags",
                            "note",
                            "os",
                            "proxyId",
                            "startUrl",
                            "timezone",
                            "lang",
                            "acceptLang",
                            "autoTimezoneByIp",
                            "autoLangByIp",
                            "spoofFocusVisibility",
                        ],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let Ok(input) =
                        serde_json::from_value::<crate::CreateProfileInput>(Value::Object(args))
                    else {
                        return Err(rpc_error(id.clone(), -32602, "环境资料格式无效"));
                    };
                    crate::create_profile_in(ctx, input).map(|profile| {
                        *changed = true;
                        profile_summary(&profile)
                    })
                }
                "bind_proxy" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "proxyId"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let proxy_id = match args_optional_string(&args, "proxyId", 128) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    if let Some(ref pid) = proxy_id {
                        let valid_px = pid.strip_prefix("px-").is_some_and(|suffix| {
                            !suffix.is_empty()
                                && suffix
                                    .bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        });
                        if !valid_px {
                            return Err(rpc_error(id.clone(), -32602, "proxyId 格式无效"));
                        }
                    }
                    crate::bind_proxy_in(ctx, &profile_id, proxy_id).map(|profile| {
                        *changed = true;
                        profile_summary(&profile)
                    })
                }
                "update_profile_tags" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "tags"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(tags_val) = args.get("tags") else {
                        return Err(rpc_error(id.clone(), -32602, "tags 必须是字符串数组"));
                    };
                    let Ok(tags) = serde_json::from_value::<Vec<String>>(tags_val.clone()) else {
                        return Err(rpc_error(id.clone(), -32602, "tags 必须是字符串数组"));
                    };
                    crate::update_profile_tags_in(ctx, &profile_id, tags).map(|profile| {
                        *changed = true;
                        profile_summary(&profile)
                    })
                }
                "check_profile_consistency" => {
                    if let Err(reason) = args_allow(&args, &["profileId"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    crate::check_profile_consistency_in(ctx, &profile_id).map(|rep| {
                        if !rep.auto_fixed.is_empty() {
                            *changed = true;
                        }
                        json!(rep)
                    })
                }
                "close_profile" => {
                    if let Err(reason) = args_allow(&args, &["profileId"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    crate::close_profile_in(ctx, profile_id)
                        .await
                        .map(|closed| {
                            *changed = closed;
                            json!({"closed":closed})
                        })
                }
                "test_proxy" => {
                    if let Err(reason) = args_allow(&args, &["proxyId"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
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
                        _ => return Err(rpc_error(id.clone(), -32602, "ID 格式无效")),
                    };
                    crate::test_proxy_in(ctx, proxy_id).await.map(|check| {
                        *changed = true;
                        json!(check)
                    })
                }
                "launch_profile" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "mode", "restartIfRunning"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let (mode, restart) = match launch_options(&Value::Object(args)) {
                        Ok(options) => options,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, &reason)),
                    };
                    crate::launch_profile_with_options(ctx, profile_id, mode, restart)
                        .await
                        .map_err(String::from)
                        .map(|session| {
                            *changed = true;
                            session_summary(&session)
                        })
                }
                _ => return Err(rpc_error(id.clone(), -32602, "Unknown tool")),
    })
}

async fn mcp_page_tools(
    ctx: &AppContext,
    app_opt: Option<&AppHandle>,
    id: &Value,
    name: &str,
    args: Map<String, Value>,
    changed: &mut bool,
) -> Result<Result<Value, String>, HttpResponse> {
    Ok(match name {
                "inject_cookies" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "cookies", "url"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let cookies =
                        match args_optional_string(&args, "cookies", COOKIE_REQUEST_LIMIT) {
                            Ok(value) => value,
                            Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                        };
                    let url = match args_optional_string(&args, "url", 4096) {
                        Ok(value) => value,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    match crate::guardrails::check_and_record(
                        ctx,
                        &profile_id,
                        "inject_cookies",
                        1,
                    )
                    .await
                    {
                        Ok(()) => match ensure_inject_cookies_source(
                            ctx,
                            &profile_id,
                            cookies.as_deref(),
                        ) {
                            Ok(()) => crate::inject_profile_cookies_in(
                                ctx,
                                &profile_id,
                                cookies.as_deref(),
                                url.as_deref(),
                            )
                            .await
                            .map(|injected| {
                                *changed = true;
                                json!({"profileId":profile_id,"injected":injected})
                            }),
                            Err(reason) => Err(reason),
                        },
                        Err(err) => Err(err),
                    }
                }
                "export_cookies" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "save"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let save = match args.get("save") {
                        None | Some(Value::Null) => false,
                        Some(Value::Bool(save)) => *save,
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "save 必须是布尔值")),
                    };
                    match crate::guardrails::check_and_record(
                        ctx,
                        &profile_id,
                        "export_cookies",
                        1,
                    )
                    .await
                    {
                        Ok(()) => crate::export_profile_cookies_in(ctx, &profile_id, save)
                            .await
                            .map(|value| {
                                *changed = value["saved"].as_bool().unwrap_or(false);
                                mcp_export_cookies_payload(value)
                            }),
                        Err(err) => Err(err),
                    }
                }
                "export_storage_state" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "includeIndexedDb"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let include_idb = match args.get("includeIndexedDb") {
                        None | Some(Value::Null) => true,
                        Some(Value::Bool(v)) => *v,
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "includeIndexedDb 必须是布尔值")),
                    };
                    export_storage_state_action(ctx, &profile_id, include_idb).await
                }
                "import_storage_state" => {
                    if let Err(reason) =
                        args_allow(&args, &["profileId", "storageState", "navigateOrigin"])
                    {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(storage_state) = args.get("storageState").filter(|v| v.is_object())
                    else {
                        return Err(rpc_error(id.clone(), -32602, "storageState 必须是 JSON 对象"));
                    };
                    let nav = match args.get("navigateOrigin") {
                        None | Some(Value::Null) => true,
                        Some(Value::Bool(v)) => *v,
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "navigateOrigin 必须是布尔值")),
                    };
                    import_storage_state_action(ctx, &profile_id, storage_state, nav).await
                }
                "page_navigate" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "url", "timeoutMs"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(url) = args.get("url").and_then(Value::as_str) else {
                        return Err(rpc_error(id.clone(), -32602, "url 必须是字符串"));
                    };
                    let timeout_ms = match args.get("timeoutMs") {
                        None | Some(Value::Null) => 15_000,
                        Some(Value::Number(n)) if n.as_u64().is_some() => n.as_u64().unwrap(),
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "timeoutMs 必须是整数")),
                    };
                    page_navigate_action(app_opt, ctx, &profile_id, url, timeout_ms).await
                }
                "page_snapshot" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "maxNodes"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let max_nodes = match args.get("maxNodes") {
                        None | Some(Value::Null) => 80,
                        Some(Value::Number(n)) if n.as_u64().is_some() => {
                            n.as_u64().unwrap() as usize
                        }
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "maxNodes 必须是整数")),
                    };
                    page_snapshot_action(app_opt, ctx, &profile_id, max_nodes).await
                }
                "page_screenshot" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "format", "quality"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let format = match args_optional_string(&args, "format", 16) {
                        Ok(Some(f)) if matches!(f.as_str(), "png" | "jpeg") => f,
                        Ok(None) => "png".to_string(),
                        _ => return Err(rpc_error(id.clone(), -32602, "format 仅支持 png 或 jpeg")),
                    };
                    let quality = match args.get("quality") {
                        None | Some(Value::Null) => 85,
                        Some(Value::Number(n))
                            if n.as_u64().is_some_and(|q| (10..=100).contains(&q)) =>
                        {
                            n.as_u64().unwrap() as u8
                        }
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "quality 必须是 10-100 整数")),
                    };
                    page_screenshot_action(ctx, &profile_id, &format, quality).await
                }
                "human_click" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &[
                            "profileId",
                            "backendNodeId",
                            "selector",
                            "button",
                            "clickCount",
                        ],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let backend_node_id = match args.get("backendNodeId") {
                        None | Some(Value::Null) => None,
                        Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64(),
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "backendNodeId 必须是整数")),
                    };
                    let selector = match args_optional_string(&args, "selector", 1024) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    if backend_node_id.is_none()
                        && selector.as_deref().map(str::trim).is_none_or(str::is_empty)
                    {
                        return Err(rpc_error(id.clone(), -32602, "必须提供 backendNodeId 或 selector"));
                    }
                    let button = match args_optional_string(&args, "button", 16) {
                        Ok(Some(b)) if matches!(b.as_str(), "left" | "right" | "middle") => b,
                        Ok(None) => "left".to_string(),
                        _ => return Err(rpc_error(id.clone(), -32602, "button 仅支持 left / right / middle")),
                    };
                    let click_count = match args.get("clickCount") {
                        None | Some(Value::Null) => 1,
                        Some(Value::Number(n))
                            if n.as_i64().is_some_and(|c| (1..=3).contains(&c)) =>
                        {
                            n.as_i64().unwrap()
                        }
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "clickCount 必须是 1-3 整数")),
                    };
                    human_click_action(
                        ctx,
                        &profile_id,
                        backend_node_id,
                        selector.as_deref(),
                        &button,
                        click_count,
                    )
                    .await
                }
                "human_type" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &[
                            "profileId",
                            "text",
                            "backendNodeId",
                            "selector",
                            "clearFirst",
                        ],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(text) = args.get("text").and_then(Value::as_str) else {
                        return Err(rpc_error(id.clone(), -32602, "text 必须是字符串"));
                    };
                    let backend_node_id = match args.get("backendNodeId") {
                        None | Some(Value::Null) => None,
                        Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64(),
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "backendNodeId 必须是整数")),
                    };
                    let selector = match args_optional_string(&args, "selector", 1024) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let clear_first = match args.get("clearFirst") {
                        None | Some(Value::Null) => false,
                        Some(Value::Bool(v)) => *v,
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "clearFirst 必须是布尔值")),
                    };
                    human_type_action(
                        ctx,
                        &profile_id,
                        text,
                        backend_node_id,
                        selector.as_deref(),
                        clear_first,
                    )
                    .await
                }
                "human_scroll" => {
                    if let Err(reason) = args_allow(&args, &["profileId", "deltaY", "deltaX"]) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(delta_y) = args.get("deltaY").and_then(Value::as_f64) else {
                        return Err(rpc_error(id.clone(), -32602, "deltaY 必须是数字"));
                    };
                    let delta_x = match args.get("deltaX") {
                        None | Some(Value::Null) => 0.0,
                        Some(Value::Number(n)) if n.as_f64().is_some() => n.as_f64().unwrap(),
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "deltaX 必须是数字")),
                    };
                    human_scroll_action(ctx, &profile_id, delta_y, delta_x).await
                }
                "manage_guardrails" => {
                    if let Err(reason) =
                        args_allow(&args, &["profileId", "action", "guardrails", "reason"])
                    {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(action) = args.get("action").and_then(Value::as_str) else {
                        return Err(rpc_error(id.clone(), -32602, "action 必须是字符串"));
                    };
                    if !matches!(
                        action,
                        "get"
                            | "configure"
                            | "request_takeover"
                            | "clear_takeover"
                            | "reset_cooldown"
                    ) {
                        return Err(rpc_error(id.clone(), -32602, "action 值无效"));
                    }
                    let reason = match args_optional_string(&args, "reason", 512) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    match manage_guardrails_action(
                        app_opt,
                        ctx,
                        &profile_id,
                        action,
                        args.get("guardrails"),
                        reason.as_deref(),
                    )
                    .await
                    {
                        Ok((val, did_change)) => {
                            if did_change {
                                *changed = true;
                            }
                            Ok(val)
                        }
                        Err(e) => Err(e),
                    }
                }
                _ => return Err(rpc_error(id.clone(), -32602, "Unknown tool")),
    })
}

async fn mcp_hub_tools(
    ctx: &AppContext,
    id: &Value,
    name: &str,
    args: Map<String, Value>,
    _changed: &mut bool,
) -> Result<Result<Value, String>, HttpResponse> {
    Ok(match name {
                "list_team_posts" => {
                    if let Err(reason) =
                        args_allow(&args, &["group", "status", "profileId", "platform", "limit"])
                    {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let group = match args_optional_string(&args, "group", 128) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let status = match args_optional_string(&args, "status", 32) {
                        Ok(Some(s))
                            if matches!(
                                s.as_str(),
                                "pending" | "claimed" | "published" | "needs_review"
                            ) =>
                        {
                            Some(s)
                        }
                        Ok(None) => None,
                        _ => {
                            return Err(rpc_error(
                                id.clone(),
                                -32602,
                                "status 必须是 pending / claimed / published / needs_review",
                            ))
                        }
                    };
                    let profile_id = match args_optional_profile_id(&args, "profileId") {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let platform = match args_optional_string(&args, "platform", 64) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let limit = match args.get("limit") {
                        None | Some(Value::Null) => None,
                        Some(Value::Number(n))
                            if n.as_u64().is_some_and(|v| (1..=500).contains(&v)) =>
                        {
                            Some(n.as_u64().unwrap() as usize)
                        }
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "limit 必须是 1-500 整数")),
                    };
                    crate::team_hub::list_posts_in(ctx, group, status, profile_id, platform, limit)
                        .await
                        .map(|posts| json!({ "posts": posts }))
                }
                "download_team_media" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &["postId", "mediaId", "claimForProfileId", "saveAsPath"],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let post_id = match args_optional_string(&args, "postId", 128) {
                        Ok(Some(v)) => {
                            if crate::team_hub::validate_hub_id(&v, "postId").is_err() {
                                return Err(rpc_error(id.clone(), -32602, "postId 格式无效"));
                            }
                            Some(v)
                        }
                        Ok(None) => None,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let media_id = match args_optional_string(&args, "mediaId", 128) {
                        Ok(Some(v)) => {
                            if crate::team_hub::validate_hub_id(&v, "mediaId").is_err() {
                                return Err(rpc_error(id.clone(), -32602, "mediaId 格式无效"));
                            }
                            Some(v)
                        }
                        Ok(None) => None,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    if post_id.is_none() && media_id.is_none() {
                        return Err(rpc_error(id.clone(), -32602, "必须提供 mediaId 或 postId"));
                    }
                    let claim_for_profile_id =
                        match args_optional_profile_id(&args, "claimForProfileId") {
                            Ok(v) => v,
                            Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                        };
                    let save_as_path = match args_optional_string(&args, "saveAsPath", 1024) {
                        Ok(Some(p)) if !p.trim().is_empty() => Some(p),
                        Ok(None) => None,
                        _ => return Err(rpc_error(id.clone(), -32602, "saveAsPath 必须是非空字符串")),
                    };
                    crate::team_hub::download_hub_media_in(
                        ctx,
                        post_id,
                        media_id,
                        claim_for_profile_id,
                        save_as_path,
                    )
                    .await
                    .map(|downloaded| json!(downloaded))
                }
                "update_team_post_status" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &["postId", "status", "profileId", "publishedUrl", "note"],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let Some(post_id) = args
                        .get("postId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        return Err(rpc_error(id.clone(), -32602, "postId 必须是非空字符串"));
                    };
                    if crate::team_hub::validate_hub_id(post_id, "postId").is_err() {
                        return Err(rpc_error(id.clone(), -32602, "postId 格式无效"));
                    }
                    let Some(status) = args.get("status").and_then(Value::as_str) else {
                        return Err(rpc_error(id.clone(), -32602, "status 必须是字符串"));
                    };
                    if !matches!(
                        status,
                        "pending" | "claimed" | "published" | "needs_review"
                    ) {
                        return Err(rpc_error(
                            id.clone(),
                            -32602,
                            "status 必须是 pending / claimed / published / needs_review",
                        ));
                    }
                    let profile_id = match args_optional_profile_id(&args, "profileId") {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let published_url = match args_optional_string(&args, "publishedUrl", 2048) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let note = match args_optional_string(&args, "note", 2000) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    crate::team_hub::update_hub_post_status_in(
                        ctx,
                        post_id.to_string(),
                        status.to_string(),
                        profile_id,
                        published_url,
                        note,
                    )
                    .await
                    .map(|post| json!(post))
                }
                "page_upload_files" => {
                    if let Err(reason) = args_allow(
                        &args,
                        &["profileId", "files", "backendNodeId", "selector"],
                    ) {
                        return Err(rpc_error(id.clone(), -32602, reason));
                    }
                    let profile_id = match args_profile_id(&args) {
                        Ok(profile_id) => profile_id,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    let Some(files_val) = args.get("files") else {
                        return Err(rpc_error(id.clone(), -32602, "files 必须是非空文件路径数组"));
                    };
                    let Ok(files) = serde_json::from_value::<Vec<String>>(files_val.clone()) else {
                        return Err(rpc_error(id.clone(), -32602, "files 必须是字符串数组"));
                    };
                    if files.is_empty()
                        || files.len() > 32
                        || files
                            .iter()
                            .any(|f| f.trim().is_empty() || f.chars().count() > 1024)
                    {
                        return Err(rpc_error(id.clone(), -32602, "files 必须包含 1-32 个非空文件路径"));
                    }
                    let backend_node_id = match args.get("backendNodeId") {
                        None | Some(Value::Null) => None,
                        Some(Value::Number(n)) if n.as_i64().is_some() => n.as_i64(),
                        Some(_) => return Err(rpc_error(id.clone(), -32602, "backendNodeId 必须是整数")),
                    };
                    let selector = match args_optional_string(&args, "selector", 1024) {
                        Ok(v) => v,
                        Err(reason) => return Err(rpc_error(id.clone(), -32602, reason)),
                    };
                    page_upload_files_action(
                        ctx,
                        &profile_id,
                        &files,
                        backend_node_id,
                        selector.as_deref(),
                    )
                    .await
                }
                _ => return Err(rpc_error(id.clone(), -32602, "Unknown tool")),
    })
}

pub(super) async fn mcp(
    ctx: &AppContext,
    app_opt: Option<&AppHandle>,
    headers: &HeaderMap,
    bytes: &[u8],
) -> HttpResponse {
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
        Some("tools/list") => {
            let mut list = tools();
            list.extend(super::k30_mcp::edge_tools());
            json!({"tools": list})
        }
        Some("tools/call") => {
            let Some(name) = message.pointer("/params/name").and_then(Value::as_str) else {
                return rpc_error(id, -32602, "Unknown tool");
            };
            let is_edge_tool = super::k30_mcp::EDGE_TOOL_NAMES.contains(&name);
            if !TOOL_NAMES.contains(&name) && !is_edge_tool {
                return rpc_error(id, -32602, "Unknown tool");
            }
            let args = match parse_arguments(message.pointer("/params/arguments")) {
                Ok(args) => args,
                Err(reason) => return rpc_error(id, -32602, reason),
            };
            let result = match name {
                "list_profiles" | "list_proxies" | "list_sessions" | "create_profile" | "bind_proxy" | "update_profile_tags" | "check_profile_consistency" | "close_profile" | "test_proxy" | "launch_profile" => {
                    match mcp_profile_tools(ctx, &id, name, args, &mut changed).await {
                        Ok(inner) => inner,
                        Err(response) => return response,
                    }
                }
                "inject_cookies" | "export_cookies" | "export_storage_state" | "import_storage_state" | "page_navigate" | "page_snapshot" | "page_screenshot" | "human_click" | "human_type" | "human_scroll" | "manage_guardrails" => {
                    match mcp_page_tools(ctx, app_opt, &id, name, args, &mut changed).await {
                        Ok(inner) => inner,
                        Err(response) => return response,
                    }
                }
                "list_team_posts" | "download_team_media" | "update_team_post_status" | "page_upload_files" => {
                    match mcp_hub_tools(ctx, &id, name, args, &mut changed).await {
                        Ok(inner) => inner,
                        Err(response) => return response,
                    }
                }
                _ if is_edge_tool => match super::k30_mcp::dispatch_edge_tool(ctx, name, &args).await {
                    Some(inner) => inner,
                    None => return rpc_error(id, -32602, "Unknown tool"),
                },
                _ => return rpc_error(id, -32602, "Unknown tool"),
            };
            match result {
                Ok(data) => {
                    if let Some(image_result) = mcp_screenshot_image_result(name, &data) {
                        image_result
                    } else {
                        json!({"content":[{"type":"text","text":data.to_string()}],"isError":false})
                    }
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
