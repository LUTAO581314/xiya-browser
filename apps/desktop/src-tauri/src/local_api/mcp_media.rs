// MCP 截图/图片内容块辅助函数（从 mcp.rs 拆出，保持行为不变）。
use base64::Engine as _;
use serde_json::{json, Map, Value};

use super::tools::{args_allow, args_optional_string, args_profile_id};

/// 解析 page_screenshot 参数（校验逻辑与 MCP 分支保持一致）。
pub(super) fn parse_page_screenshot_args(
    args: &Map<String, Value>,
) -> Result<(String, String, u8), String> {
    args_allow(args, &["profileId", "format", "quality"])?;
    let profile_id = args_profile_id(args)?;
    let format = match args_optional_string(args, "format", 16)? {
        Some(f) if matches!(f.as_str(), "png" | "jpeg") => f,
        None => "png".to_string(),
        Some(_) => return Err("format 仅支持 png 或 jpeg".to_string()),
    };
    let quality = match args.get("quality") {
        None | Some(Value::Null) => 85,
        Some(Value::Number(n)) if n.as_u64().is_some_and(|q| (10..=100).contains(&q)) => {
            n.as_u64().unwrap_or(85) as u8
        }
        Some(_) => return Err("quality 必须是 10-100 整数".to_string()),
    };
    Ok((profile_id, format, quality))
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
