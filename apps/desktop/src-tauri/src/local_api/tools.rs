use std::time::Duration;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN, WWW_AUTHENTICATE};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use serde_json::{json, Map, Value};
use subtle::ConstantTimeEq;
use tauri::{AppHandle, Emitter, Manager, State};
use crate::launcher::list_running_sessions;
use crate::models::{Profile, RunningSessionView};
use crate::AppContext;

use super::{
    COOKIE_REQUEST_LIMIT,
    Runtime,
};

pub(super) const TOOL_NAMES: [&str; 25] = [
    "list_profiles",
    "list_proxies",
    "test_proxy",
    "create_profile",
    "bind_proxy",
    "update_profile_tags",
    "check_profile_consistency",
    "launch_profile",
    "close_profile",
    "list_sessions",
    "inject_cookies",
    "export_cookies",
    "export_storage_state",
    "import_storage_state",
    "page_navigate",
    "page_snapshot",
    "page_screenshot",
    "human_click",
    "human_type",
    "human_scroll",
    "manage_guardrails",
    "list_team_posts",
    "download_team_media",
    "update_team_post_status",
    "page_upload_files",
];

pub(super) fn profile_id_schema() -> Value {
    json!({"type":"string","pattern":"^prof-[A-Za-z0-9-]+$","maxLength":128})
}

pub(super) fn proxy_id_schema() -> Value {
    json!({"type":"string","pattern":"^px-[A-Za-z0-9-]+$","maxLength":128})
}

pub(super) fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({"name":name,"description":description,"inputSchema":schema})
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        tool(
            "list_profiles",
            "读取脱敏环境列表（含代理、系统、时区、语言、护栏与配额台账）",
            json!({"type":"object","additionalProperties":false}),
        ),
        tool(
            "list_proxies",
            "读取已配置代理节点列表（脱敏，不含代理密码）",
            json!({"type":"object","additionalProperties":false}),
        ),
        tool(
            "test_proxy",
            "检测已配置代理的连通性、出口 IP、国家与经纬度",
            json!({"type":"object","additionalProperties":false,
                "properties":{"proxyId":proxy_id_schema()},
                "required":["proxyId"]}),
        ),
        tool(
            "create_profile",
            "创建新浏览器指纹环境并自动执行跨平台一致性与 IP 语言/时区对齐",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "name":{"type":"string","minLength":1,"maxLength":128},
                    "group":{"type":"string","maxLength":128},
                    "platform":{"type":"string","maxLength":64},
                    "tags":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":32},
                    "note":{"type":"string","maxLength":2048},
                    "os":{"type":"string","enum":["windows","macos","linux"]},
                    "proxyId":{"type":["string","null"],"maxLength":128},
                    "startUrl":{"type":"string","maxLength":2048},
                    "timezone":{"type":"string","maxLength":64},
                    "lang":{"type":"string","maxLength":32},
                    "acceptLang":{"type":"string","maxLength":128},
                    "autoTimezoneByIp":{"type":"boolean"},
                    "autoLangByIp":{"type":"boolean"},
                    "spoofFocusVisibility":{"type":"boolean"}
                },
                "required":["name"]
            }),
        ),
        tool(
            "bind_proxy",
            "为指定环境绑定或解绑代理（proxyId 为 null 表示解绑）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "proxyId":{"type":["string","null"],"maxLength":128}
                },
                "required":["profileId"]
            }),
        ),
        tool(
            "update_profile_tags",
            "更新指定环境的标签列表",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "tags":{"type":"array","items":{"type":"string","maxLength":64},"maxItems":32}
                },
                "required":["profileId","tags"]
            }),
        ),
        tool(
            "check_profile_consistency",
            "执行跨平台高熵指纹与内核 148 版本一致性体检与自动对齐",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{"profileId":profile_id_schema()},
                "required":["profileId"]
            }),
        ),
        tool(
            "launch_profile",
            "以 manual 或 agent（CDP）模式启动环境；含代理熔断门禁与护栏配额检查",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema(),
                    "mode":{"type":"string","enum":["manual","agent"]},
                    "restartIfRunning":{"type":"boolean","default":false}},
                "required":["profileId"]}),
        ),
        tool(
            "close_profile",
            "关闭指定环境并释放本地进程与代理桥",
            json!({"type":"object","additionalProperties":false,
                "properties":{"profileId":profile_id_schema()},"required":["profileId"]}),
        ),
        tool(
            "list_sessions",
            "读取本地会话状态（含 cdpPort / wsEndpoint / bridgePort）",
            json!({"type":"object","additionalProperties":false}),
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
        tool(
            "export_storage_state",
            "导出 Playwright 兼容的完整 StorageState（Cookies + localStorage/sessionStorage/IndexedDB）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "includeIndexedDb":{"type":"boolean","default":true}
                },
                "required":["profileId"]
            }),
        ),
        tool(
            "import_storage_state",
            "导入 Playwright 兼容的 StorageState（Cookies + origins）到运行中会话",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "storageState":{"type":"object"},
                    "navigateOrigin":{"type":"boolean","default":true}
                },
                "required":["profileId","storageState"]
            }),
        ),
        tool(
            "page_navigate",
            "控制运行中会话导航至指定 HTTP(S) 页面，并执行实时风控/验证码/掉线检测",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "url":{"type":"string","maxLength":4096},
                    "timeoutMs":{"type":"integer","minimum":1000,"maximum":60000}
                },
                "required":["profileId","url"]
            }),
        ),
        tool(
            "page_snapshot",
            "无 Runtime.enable 采集页面无障碍语义树（AXTree）交互节点与坐标",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "maxNodes":{"type":"integer","minimum":1,"maximum":300}
                },
                "required":["profileId"]
            }),
        ),
        tool(
            "page_screenshot",
            "采集当前运行中页面的 base64 截图（png 或 jpeg）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "format":{"type":"string","enum":["png","jpeg"]},
                    "quality":{"type":"integer","minimum":10,"maximum":100}
                },
                "required":["profileId"]
            }),
        ),
        tool(
            "human_click",
            "使用 WindMouse 物理轨迹与高斯区域采样点击指定元素（backendNodeId 或 selector）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "backendNodeId":{"type":"integer"},
                    "selector":{"type":"string","maxLength":1024},
                    "button":{"type":"string","enum":["left","right","middle"]},
                    "clickCount":{"type":"integer","minimum":1,"maximum":3}
                },
                "required":["profileId"]
            }),
        ),
        tool(
            "human_type",
            "使用对数正态人工打字节律输入文本（可选先点击定位与清空输入框）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "text":{"type":"string","maxLength":16384},
                    "backendNodeId":{"type":"integer"},
                    "selector":{"type":"string","maxLength":1024},
                    "clearFirst":{"type":"boolean"}
                },
                "required":["profileId","text"]
            }),
        ),
        tool(
            "human_scroll",
            "使用惯性衰减曲线模拟真实滚轮滚动",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "deltaY":{"type":"number"},
                    "deltaX":{"type":"number"}
                },
                "required":["profileId","deltaY"]
            }),
        ),
        tool(
            "manage_guardrails",
            "读取或配置 AI 防风控护栏（配额、静默时段、人工接管与冷却重置）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "action":{"type":"string","enum":["get","configure","request_takeover","clear_takeover","reset_cooldown"]},
                    "guardrails":{"type":"object"},
                    "reason":{"type":"string","maxLength":512}
                },
                "required":["profileId","action"]
            }),
        ),
        tool(
            "list_team_posts",
            "查询 Team Server 协同作品/视频派单池（支持按分组、状态、环境与平台筛选）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "group":{"type":"string","maxLength":128},
                    "status":{"type":"string","enum":["pending","claimed","published","needs_review"]},
                    "profileId":profile_id_schema(),
                    "platform":{"type":"string","maxLength":64},
                    "limit":{"type":"integer","minimum":1,"maximum":500}
                }
            }),
        ),
        tool(
            "download_team_media",
            "从 Team Server 断点续传并校验 SHA-256 下载待发布媒体到本机缓存目录（可选认领作品）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "postId":{"type":"string","minLength":1,"maxLength":128},
                    "mediaId":{"type":"string","minLength":1,"maxLength":128},
                    "claimForProfileId":profile_id_schema(),
                    "saveAsPath":{"type":"string","minLength":1,"maxLength":1024}
                }
            }),
        ),
        tool(
            "update_team_post_status",
            "更新 Team Server 协同作品状态（认领、回填已发布链接、标记需复核）",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "postId":{"type":"string","minLength":1,"maxLength":128},
                    "status":{"type":"string","enum":["pending","claimed","published","needs_review"]},
                    "profileId":profile_id_schema(),
                    "publishedUrl":{"type":"string","maxLength":2048},
                    "note":{"type":"string","maxLength":2000}
                },
                "required":["postId","status"]
            }),
        ),
        tool(
            "page_upload_files",
            "无 Runtime.enable 通过 CDP DOM.setFileInputFiles 向网页文件输入框注入本机文件",
            json!({
                "type":"object",
                "additionalProperties":false,
                "properties":{
                    "profileId":profile_id_schema(),
                    "files":{"type":"array","items":{"type":"string","minLength":1,"maxLength":1024},"minItems":1,"maxItems":32},
                    "backendNodeId":{"type":"integer"},
                    "selector":{"type":"string","maxLength":1024}
                },
                "required":["profileId","files"]
            }),
        ),
    ]
}

pub(super) fn validate_profile_id_str(id: &str) -> Result<String, &'static str> {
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

pub(super) fn parse_arguments(args: Option<&Value>) -> Result<Map<String, Value>, &'static str> {
    match args {
        None => Ok(Map::new()),
        Some(Value::Object(map)) => Ok(map.clone()),
        Some(_) => Err("arguments 必须是 JSON 对象"),
    }
}

pub(super) fn args_allow(args: &Map<String, Value>, allowed: &[&str]) -> Result<(), &'static str> {
    if args.keys().any(|key| !allowed.contains(&key.as_str())) {
        Err("包含不支持的参数")
    } else {
        Ok(())
    }
}

pub(super) fn args_profile_id(args: &Map<String, Value>) -> Result<String, &'static str> {
    let id = args
        .get("profileId")
        .and_then(Value::as_str)
        .ok_or("profileId 必须是字符串")?;
    validate_profile_id_str(id)
}

pub(super) fn args_optional_profile_id(
    args: &Map<String, Value>,
    field: &str,
) -> Result<Option<String>, &'static str> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => validate_profile_id_str(id).map(Some),
        Some(_) => Err("profileId 必须是字符串"),
    }
}

pub(super) fn args_optional_string(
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
