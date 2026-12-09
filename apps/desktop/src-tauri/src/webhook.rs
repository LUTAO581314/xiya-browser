//! M4 手机告警 Webhook 推送：把桌面端需要人工关注的事件（人工接管、任务完成等）
//! 转发到飞书自定义机器人、企业微信群机器人、Telegram Bot、Bark 或自定义 HTTP 端点。
//!
//! 触发点：事件发生处调用 `tauri::async_runtime::spawn(webhook::send_alert(...))`，
//! 本模块自身只做一次带 5 秒超时的异步 POST，绝不 panic、不阻塞调用方；
//! `webhook.enabled == false` 或地址为空时不发起任何网络请求。

use std::time::Duration;

use base64::Engine as _;
use chrono::{DateTime, Local, Utc};
use reqwest::header::{HeaderName, HeaderValue, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::Manager;

/// 告警推送请求超时（秒），避免手机端离线时拖住后台任务。
const REQUEST_TIMEOUT_SECS: u64 = 5;
/// HMAC-SHA256 的分组长度（RFC 2104 / FIPS 180-4 规定 SHA-256 为 64 字节）。
const HMAC_SHA256_BLOCK_SIZE: usize = 64;
/// 测试推送使用的固定标题。
const TEST_ALERT_TITLE: &str = "Xiya Browser 测试推送";
/// 测试推送使用的固定正文。
const TEST_ALERT_BODY: &str = "这是一条测试告警，收到即配置成功。";

/// 当前支持的推送渠道。
pub const PROVIDERS: [&str; 5] = ["feishu", "wecom", "telegram", "bark", "custom"];

/// 手机告警推送配置，持久化在 `PersistedState.webhook`，默认关闭。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebhookConfig {
    /// 是否启用手机告警推送（默认关闭，单机模式不发任何外部请求）。
    pub enabled: bool,
    /// "feishu" | "wecom" | "telegram" | "bark" | "custom"
    pub provider: String,
    /// 机器人 Webhook / Bot API 完整地址。
    pub url: String,
    /// Telegram 专用 chat id；其他渠道忽略。
    pub chat_id: String,
    /// 飞书签名密钥或 custom 渠道的共享密钥；其他渠道忽略。
    pub secret: String,
}

impl Default for WebhookConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "feishu".to_string(),
            url: String::new(),
            chat_id: String::new(),
            secret: String::new(),
        }
    }
}

/// 一次已经渲染好的 Webhook 推送请求（纯数据，便于单测）。
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookRequest {
    /// 最终 POST 地址。
    pub url: String,
    /// 额外请求头（不含 Content-Type，由发送方统一补齐）。
    pub headers: Vec<(String, String)>,
    /// JSON body。
    pub body: serde_json::Value,
}

/// 校验推送配置：渠道合法、地址合法，启用时地址不能为空。
pub fn validate_config(config: &WebhookConfig) -> Result<(), String> {
    let provider = normalized_provider(config);
    if !PROVIDERS.contains(&provider.as_str()) {
        return Err(format!("不支持的推送渠道: {}", config.provider.trim()));
    }

    let url = config.url.trim();
    if config.enabled && url.is_empty() {
        return Err("启用告警推送时 Webhook 地址不能为空".to_string());
    }

    let lower = url.to_ascii_lowercase();
    if url.is_empty() || !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Webhook 地址无效，必须以 http:// 或 https:// 开头".to_string());
    }

    Ok(())
}

/// 按当前时间构造推送请求（timestamp 由内部取当前秒级时间）。
pub fn build_webhook_payload(
    config: &WebhookConfig,
    title: &str,
    body: &str,
    link: &str,
) -> Result<WebhookRequest, String> {
    let now_ts = Utc::now().timestamp().to_string();
    build_webhook_payload_at(config, title, body, link, &now_ts)
}

/// 统一文本格式：`[title]\nbody\nlink`，link 为空时省略最后一行。
pub fn render_message(title: &str, body: &str, link: &str) -> String {
    let mut text = format!("[{title}]\n{body}");
    let link = link.trim();
    if !link.is_empty() {
        text.push('\n');
        text.push_str(link);
    }
    text
}

/// 异步推送一次告警。读取持久化配置后按渠道构造并发送；
/// 仅在 `enabled == true` 且地址非空时发起请求，失败只写 `eprintln!` 日志。
pub async fn send_alert(app: &tauri::AppHandle, title: &str, body: &str, link: &str) {
    let config = match load_config(app) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("[webhook] 读取告警配置失败：{error}");
            return;
        }
    };
    if !config.enabled || config.url.trim().is_empty() {
        return;
    }

    let request = match build_webhook_payload(&config, title, body, link) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("[webhook] 构造告警请求失败：{error}");
            return;
        }
    };
    let client = match build_client(&config) {
        Ok(client) => client,
        Err(error) => {
            eprintln!("[webhook] {error}");
            return;
        }
    };

    match post_json(&client, &request).await {
        Ok(response) => {
            let status = response.status();
            if !status.is_success() {
                eprintln!("[webhook] 告警推送失败：HTTP {status}");
            }
        }
        Err(error) => eprintln!("[webhook] 告警推送失败：{error}"),
    }
}

/// 发送一条同步测试推送：校验配置、构造请求、POST 并检查状态码。
/// 成功返回面向用户的中文提示；失败返回可直接展示的错误信息。
pub async fn send_test(app: &tauri::AppHandle) -> Result<String, String> {
    let config = load_config(app)?;
    validate_config(&config)?;

    let link = current_remote_link(app);
    let request = build_webhook_payload(&config, TEST_ALERT_TITLE, TEST_ALERT_BODY, &link)?;
    let client = build_client(&config)?;
    let response = post_json(&client, &request).await?;

    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        let preview: String = text.chars().take(200).collect();
        let preview = preview.trim();
        return if preview.is_empty() {
            Err(format!("推送失败：HTTP {status}"))
        } else {
            Err(format!("推送失败：HTTP {status}，响应：{preview}"))
        };
    }

    Ok("测试推送已发送，请检查手机是否收到".to_string())
}

// ---------------------------------------------------------------------------
// 内部实现
// ---------------------------------------------------------------------------

fn normalized_provider(config: &WebhookConfig) -> String {
    config.provider.trim().to_ascii_lowercase()
}

/// 测试推送里附带的远程监工直达地址（优选中继地址，其次 `publicBaseUrl`）。
fn current_remote_link(app: &tauri::AppHandle) -> String {
    let ctx = app.state::<crate::AppContext>();
    match ctx.read(|state| Ok(crate::remote_console::remote_base(state))) {
        Ok(link) => link,
        Err(error) => {
            eprintln!("[webhook] 读取远程监工地址失败：{error}");
            String::new()
        }
    }
}

fn load_config(app: &tauri::AppHandle) -> Result<WebhookConfig, String> {
    let ctx = app.state::<crate::AppContext>();
    ctx.read(|state| Ok(state.webhook.clone()))
}

/// 是否允许使用系统代理：Telegram 在部分网络需经代理访问 api.telegram.org；
/// 飞书/企微/国内 Bark/自定义通常为内网或国内直连，直连可避免代理劫持与额外延迟。
fn webhook_uses_system_proxy(config: &WebhookConfig) -> bool {
    normalized_provider(config) == "telegram"
}

/// 构造推送 HTTP 客户端：
/// - 设置 `XIYA_WEBHOOK_PROXY` 时对该代理显式生效（任意渠道）；
/// - 否则 Telegram 走系统代理，其余渠道强制直连。
fn build_client(config: &WebhookConfig) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS));
    let explicit_proxy = std::env::var("XIYA_WEBHOOK_PROXY")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    match explicit_proxy {
        Some(proxy) => {
            let proxy = reqwest::Proxy::all(&proxy)
                .map_err(|error| format!("XIYA_WEBHOOK_PROXY 配置无效：{error}"))?;
            builder = builder.proxy(proxy);
        }
        None if !webhook_uses_system_proxy(config) => {
            builder = builder.no_proxy();
        }
        None => {}
    }
    builder
        .build()
        .map_err(|error| format!("创建 HTTP 客户端失败：{error}"))
}

async fn post_json(
    client: &reqwest::Client,
    request: &WebhookRequest,
) -> Result<reqwest::Response, String> {
    let mut builder = client
        .post(&request.url)
        .header(CONTENT_TYPE, "application/json")
        .json(&request.body);
    for (name, value) in &request.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| format!("请求头名称无效：{error}"))?;
        let value =
            HeaderValue::from_str(value).map_err(|error| format!("请求头内容无效：{error}"))?;
        builder = builder.header(name, value);
    }
    builder
        .send()
        .await
        .map_err(|error| format!("推送请求失败：{error}"))
}

/// 与 [`build_webhook_payload`] 相同，但时间戳由调用方注入，便于单测。
fn build_webhook_payload_at(
    config: &WebhookConfig,
    title: &str,
    body: &str,
    link: &str,
    now_ts: &str,
) -> Result<WebhookRequest, String> {
    validate_config(config)?;

    let provider = normalized_provider(config);
    let url = config.url.trim().to_string();
    let link = link.trim();
    let rendered = render_message(title, body, link);

    match provider.as_str() {
        "feishu" => Ok(WebhookRequest {
            url,
            headers: Vec::new(),
            body: build_feishu_body(&config.secret, &rendered, now_ts),
        }),
        "wecom" => {
            if !url.to_ascii_lowercase().starts_with("https://") {
                return Err("企业微信机器人地址必须是 https:// 开头".to_string());
            }
            Ok(WebhookRequest {
                url,
                headers: Vec::new(),
                body: json!({
                    "msgtype": "text",
                    "text": { "content": rendered },
                }),
            })
        }
        "telegram" => {
            let chat_id = config.chat_id.trim();
            let mut body = json!({ "text": rendered });
            if !chat_id.is_empty() {
                body["chat_id"] = Value::String(chat_id.to_string());
                body["disable_web_page_preview"] = Value::Bool(false);
            }
            Ok(WebhookRequest {
                url,
                headers: Vec::new(),
                body,
            })
        }
        "bark" => {
            let mut text = body.to_string();
            if !link.is_empty() {
                text.push('\n');
                text.push_str(link);
            }
            let mut payload = json!({
                "title": title,
                "body": text,
            });
            if !link.is_empty() {
                payload["url"] = Value::String(link.to_string());
            }
            Ok(WebhookRequest {
                url,
                headers: Vec::new(),
                body: payload,
            })
        }
        "custom" => {
            let mut headers = Vec::new();
            if !config.secret.is_empty() {
                headers.push(("X-Xiya-Secret".to_string(), config.secret.clone()));
            }
            Ok(WebhookRequest {
                url,
                headers,
                body: json!({
                    "title": title,
                    "body": body,
                    "link": link,
                    "source": "xiya-browser",
                    "timestamp": rfc3339_local(now_ts),
                }),
            })
        }
        other => Err(format!("不支持的推送渠道: {other}")),
    }
}

/// 飞书自定义机器人签名：
/// `string_to_sign = "{timestamp}\n{secret}"`，`sign = base64(HMAC-SHA256(string_to_sign, ""))`。
fn feishu_sign(secret: &str, timestamp: &str) -> String {
    let string_to_sign = format!("{timestamp}\n{secret}");
    let digest = hmac_sha256(string_to_sign.as_bytes(), b"");
    base64::engine::general_purpose::STANDARD.encode(digest)
}

fn build_feishu_body(secret: &str, text: &str, timestamp: &str) -> Value {
    let mut body = json!({
        "msg_type": "text",
        "content": { "text": text },
    });
    if !secret.is_empty() {
        body["timestamp"] = Value::String(timestamp.to_string());
        body["sign"] = Value::String(feishu_sign(secret, timestamp));
    }
    body
}

/// 手写 HMAC-SHA256（key 超长时先做 SHA-256，再按 64 字节分组异或 ipad/opad）。
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut normalized_key = [0u8; HMAC_SHA256_BLOCK_SIZE];
    if key.len() > HMAC_SHA256_BLOCK_SIZE {
        let digest = Sha256::digest(key);
        normalized_key.copy_from_slice(&digest);
    } else {
        normalized_key[..key.len()].copy_from_slice(key);
    }

    let mut inner_pad = [0x36u8; HMAC_SHA256_BLOCK_SIZE];
    let mut outer_pad = [0x5cu8; HMAC_SHA256_BLOCK_SIZE];
    for index in 0..HMAC_SHA256_BLOCK_SIZE {
        inner_pad[index] ^= normalized_key[index];
        outer_pad[index] ^= normalized_key[index];
    }

    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_digest);
    let digest = outer.finalize();

    let mut output = [0u8; 32];
    output.copy_from_slice(&digest);
    output
}

/// 秒级时间戳转本地时区 RFC3339（custom 渠道用）；非法输入退回当前本地时间。
fn rfc3339_local(timestamp: &str) -> String {
    if let Ok(seconds) = timestamp.trim().parse::<i64>() {
        if let Some(datetime) = DateTime::<Utc>::from_timestamp(seconds, 0) {
            return datetime.with_timezone(&Local).to_rfc3339();
        }
    }
    Local::now().to_rfc3339()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(provider: &str, url: &str) -> WebhookConfig {
        WebhookConfig {
            enabled: true,
            provider: provider.to_string(),
            url: url.to_string(),
            chat_id: String::new(),
            secret: String::new(),
        }
    }

    #[test]
    fn hmac_sha256_matches_known_vector() {
        let digest = hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog");
        assert_eq!(
            hex::encode(digest),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn telegram_uses_system_proxy_while_domestic_channels_go_direct() {
        assert!(webhook_uses_system_proxy(&config(
            "telegram",
            "https://api.telegram.org/botTOKEN/sendMessage"
        )));
        for provider in ["feishu", "wecom", "bark", "custom"] {
            assert!(
                !webhook_uses_system_proxy(&config(provider, "http://127.0.0.1:9000/hook")),
                "{provider} 应直连"
            );
        }
    }

    #[test]
    fn feishu_payload_without_secret() {
        let config = config(
            "feishu",
            "https://open.feishu.cn/open-apis/bot/v2/hook/demo",
        );
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();

        assert_eq!(
            request.url,
            "https://open.feishu.cn/open-apis/bot/v2/hook/demo"
        );
        assert_eq!(request.body["msg_type"], "text");
        assert_eq!(request.body["content"]["text"], "[标题]\n正文");
        assert!(request.body.get("timestamp").is_none());
        assert!(request.body.get("sign").is_none());
        assert!(request.headers.is_empty());
    }

    #[test]
    fn feishu_payload_with_secret_contains_signature() {
        let mut config = config(
            "feishu",
            "https://open.feishu.cn/open-apis/bot/v2/hook/demo",
        );
        config.secret = "demo".to_string();
        let request = build_webhook_payload_at(
            &config,
            "标题",
            "正文",
            "https://example.com/remote",
            "1700000000",
        )
        .unwrap();

        assert_eq!(request.body["timestamp"], "1700000000");
        let sign = request.body["sign"].as_str().unwrap();
        assert_eq!(sign, feishu_sign("demo", "1700000000"));
        assert_eq!(sign.len(), 44);
        assert!(sign.ends_with('='));
        assert_eq!(
            request.body["content"]["text"],
            "[标题]\n正文\nhttps://example.com/remote"
        );

        // 同一时间戳 + 同一 secret 的签名必须稳定，避免重试时被飞书判定非法。
        assert_eq!(
            feishu_sign("demo", "1700000000"),
            feishu_sign("demo", "1700000000")
        );
    }

    #[test]
    fn wecom_payload_uses_msgtype_text() {
        let mut config = config(
            " WeCom ",
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=demo",
        );
        config.secret = "ignored".to_string();
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();

        assert_eq!(request.body["msgtype"], "text");
        assert_eq!(request.body["text"]["content"], "[标题]\n正文");
        assert!(request.body.get("sign").is_none());
        assert_eq!(request.body.as_object().map(|object| object.len()), Some(2));

        let mut plain = config.clone();
        plain.url = "http://qyapi.weixin.qq.com/cgi-bin/webhook/send?key=demo".to_string();
        assert!(build_webhook_payload_at(&plain, "标题", "正文", "", "1700000000").is_err());
    }

    #[test]
    fn telegram_payload_respects_chat_id() {
        let mut config = config(
            "telegram",
            "https://api.telegram.org/bot123:token/sendMessage",
        );
        config.chat_id = " 42 ".to_string();
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();

        assert_eq!(request.body["chat_id"], "42");
        assert_eq!(request.body["disable_web_page_preview"], false);
        assert_eq!(request.body["text"], "[标题]\n正文");

        config.chat_id.clear();
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();
        assert!(request.body.get("chat_id").is_none());
        assert!(request.body.get("disable_web_page_preview").is_none());
        assert_eq!(request.body["text"], "[标题]\n正文");
    }

    #[test]
    fn bark_payload_omits_empty_link() {
        let config = config("bark", "https://api.day.app/demo");
        let request = build_webhook_payload_at(
            &config,
            "标题",
            "正文",
            "https://example.com/page",
            "1700000000",
        )
        .unwrap();

        assert_eq!(request.body["title"], "标题");
        assert_eq!(request.body["body"], "正文\nhttps://example.com/page");
        assert_eq!(request.body["url"], "https://example.com/page");

        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();
        assert!(request.body.get("url").is_none());
        assert_eq!(request.body["body"], "正文");
    }

    #[test]
    fn custom_payload_sets_source_and_secret_header() {
        let mut config = config("custom", "https://example.com/hook");
        config.secret = "s3cr3t".to_string();
        let request = build_webhook_payload_at(
            &config,
            "标题",
            "正文",
            "https://example.com/page",
            "1700000000",
        )
        .unwrap();

        assert_eq!(request.body["source"], "xiya-browser");
        assert_eq!(request.body["title"], "标题");
        assert_eq!(request.body["body"], "正文");
        assert_eq!(request.body["link"], "https://example.com/page");
        let timestamp = request.body["timestamp"].as_str().unwrap();
        let parsed = chrono::DateTime::parse_from_rfc3339(timestamp).unwrap();
        assert_eq!(parsed.timestamp(), 1_700_000_000);
        assert!(request
            .headers
            .iter()
            .any(|(name, value)| name == "X-Xiya-Secret" && value == "s3cr3t"));

        config.secret.clear();
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();
        assert!(request.headers.is_empty());
    }

    #[test]
    fn validate_config_rejects_bad_provider_and_url() {
        let mut config = config("feishu", "https://example.com/hook");
        config.provider = "dingtalk".to_string();
        assert_eq!(
            validate_config(&config).unwrap_err(),
            "不支持的推送渠道: dingtalk"
        );

        config.provider = "FEISHU".to_string();
        config.url = String::new();
        config.enabled = false;
        assert_eq!(
            validate_config(&config).unwrap_err(),
            "Webhook 地址无效，必须以 http:// 或 https:// 开头"
        );

        config.enabled = true;
        assert_eq!(
            validate_config(&config).unwrap_err(),
            "启用告警推送时 Webhook 地址不能为空"
        );

        config.enabled = false;
        config.url = "file:///tmp/hook".to_string();
        assert_eq!(
            validate_config(&config).unwrap_err(),
            "Webhook 地址无效，必须以 http:// 或 https:// 开头"
        );

        config.url = "  https://example.com/hook  ".to_string();
        assert!(validate_config(&config).is_ok());
        let request = build_webhook_payload_at(&config, "标题", "正文", "", "1700000000").unwrap();
        assert_eq!(request.url, "https://example.com/hook");
    }

    #[test]
    fn render_message_with_and_without_link() {
        assert_eq!(render_message("标题", "正文", ""), "[标题]\n正文");
        assert_eq!(
            render_message("标题", "正文", "https://example.com/page"),
            "[标题]\n正文\nhttps://example.com/page"
        );
        assert_eq!(render_message("标题", "", ""), "[标题]\n");
        assert_eq!(
            render_message("标题", "", "https://example.com/page"),
            "[标题]\n\nhttps://example.com/page"
        );
    }

    #[test]
    fn default_config_and_serde_defaults() {
        let config = WebhookConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.provider, "feishu");
        assert!(config.url.is_empty());
        assert!(config.chat_id.is_empty());
        assert!(config.secret.is_empty());

        let parsed: WebhookConfig = serde_json::from_str("{}").unwrap();
        assert!(!parsed.enabled);
        assert_eq!(parsed.provider, "feishu");
        assert!(parsed.url.is_empty());

        let parsed: WebhookConfig =
            serde_json::from_str(r#"{"enabled":true,"url":"https://example.com/hook"}"#).unwrap();
        assert!(parsed.enabled);
        assert_eq!(parsed.provider, "feishu");
        assert_eq!(parsed.url, "https://example.com/hook");

        let value = serde_json::to_value(WebhookConfig {
            chat_id: "42".to_string(),
            ..WebhookConfig::default()
        })
        .unwrap();
        assert_eq!(value["chatId"], "42");
        assert_eq!(value["provider"], "feishu");
    }

    #[test]
    fn remote_link_prefers_relay_then_public_base() {
        let mut state = crate::models::PersistedState::default();
        assert_eq!(crate::remote_console::remote_base(&state), "");
        state.remote_console.public_base_url = "https://console.example.com/".into();
        assert_eq!(
            crate::remote_console::remote_base(&state),
            "https://console.example.com/remote"
        );
        state.team.server_url = "https://team.example.com".into();
        state.relay.enabled = true;
        state.relay.host_id = "my-pc".into();
        assert_eq!(
            crate::remote_console::remote_base(&state),
            "https://team.example.com/relay/my-pc/remote"
        );
    }

    #[test]
    fn public_payload_builder_uses_current_timestamp() {
        let mut config = config(
            "feishu",
            "https://open.feishu.cn/open-apis/bot/v2/hook/demo",
        );
        config.secret = "demo".to_string();

        let before = Utc::now().timestamp();
        let request = build_webhook_payload(&config, "标题", "正文", "").unwrap();
        let after = Utc::now().timestamp();

        let timestamp: i64 = request.body["timestamp"].as_str().unwrap().parse().unwrap();
        assert!(timestamp >= before && timestamp <= after);
    }
}
