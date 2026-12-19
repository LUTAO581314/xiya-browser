use hyper::StatusCode;
use serde_json::{json, Value};

use crate::local_api::{respond, HttpResponse};
use super::mcp_media::mcp_screenshot_image_result;

pub(super) fn rpc_error(id: Value, code: i32, message: &str) -> HttpResponse {
    respond(
        StatusCode::OK,
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}}),
    )
}

/// MCP 版 export_cookies 移除与 `cookies` 数组内容重复的 `cookiesJson` 字符串，
/// 避免响应体积约 2.4x 膨胀；REST 响应保持原样以兼容桌面端与既有调用。
pub(super) fn mcp_export_cookies_payload(mut value: Value) -> Value {
    if let Some(object) = value.as_object_mut() {
        object.remove("cookiesJson");
    }
    value
}

/// 将工具执行结果封装为 MCP 响应：截图类返回标准 image 块，其余返回 text JSON。
pub(super) fn mcp_tool_result_value(name: &str, result: Result<Value, String>) -> Value {
    match result {
        Ok(data) => mcp_screenshot_image_result(name, &data)
            .unwrap_or_else(|| json!({"content":[{"type":"text","text":data.to_string()}],"isError":false})),
        Err(message) => json!({"content":[{"type":"text","text":message}],"isError":true}),
    }
}
