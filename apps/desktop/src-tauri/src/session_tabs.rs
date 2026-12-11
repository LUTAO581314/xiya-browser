use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::launcher::SessionManager;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_TABS: usize = 50;

#[derive(Deserialize)]
struct Target {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
}

#[derive(Serialize)]
pub struct TabSummary {
    title: String,
    origin: String,
}

fn summarize_tabs(targets: Vec<Target>) -> Vec<TabSummary> {
    targets
        .into_iter()
        .filter_map(|target| {
            if target.kind != "page" {
                return None;
            }
            let url = reqwest::Url::parse(&target.url).ok()?;
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            Some(TabSummary {
                title: target.title.chars().take(160).collect(),
                origin: url.origin().ascii_serialization(),
            })
        })
        .take(MAX_TABS)
        .collect()
}

async fn active_port(manager: &SessionManager, profile_id: &str, pid: u32) -> Result<u16, String> {
    let mut sessions = manager.sessions.lock().await;
    let session = sessions
        .get_mut(profile_id)
        .filter(|session| session.pid == pid)
        .ok_or_else(|| "会话已结束或已重新启动".to_string())?;
    if !session.mode.eq_ignore_ascii_case("agent") || !matches!(session.child.try_wait(), Ok(None))
    {
        return Err("当前没有可观测的自动化会话".to_string());
    }
    session
        .cdp_port
        .ok_or_else(|| "当前没有可观测的自动化会话".to_string())
}

pub async fn list(
    manager: &SessionManager,
    profile_id: &str,
    pid: u32,
) -> Result<Vec<TabSummary>, String> {
    Ok(summarize_tabs(fetch_tabs(manager, profile_id, pid).await?))
}

pub(crate) async fn inspect(
    manager: &SessionManager,
    profile_id: &str,
    pid: u32,
    expected: &reqwest::Url,
    success_title: &str,
) -> Result<crate::inspection::Status, String> {
    let status = fetch_tabs(manager, profile_id, pid).await?.into_iter()
        .filter(|target| target.kind == "page")
        .filter_map(|target| {
            let url = reqwest::Url::parse(&target.url).ok()?;
            Some(crate::inspection::classify(&url, &target.title, expected, success_title, &[]))
        })
        .max()
        .unwrap_or(crate::inspection::Status::Unknown);
    Ok(status)
}

async fn fetch_tabs(manager: &SessionManager, profile_id: &str, pid: u32) -> Result<Vec<Target>, String> {
    let port = active_port(manager, profile_id, pid).await?;
    static CLIENT: OnceLock<Result<reqwest::Client, reqwest::Error>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(2))
                .build()
        })
        .as_ref()
        .map_err(|_| "无法初始化标签页观测服务".to_string())?;
    let mut response = client
        .get(format!("http://127.0.0.1:{port}/json/list"))
        .send()
        .await
        .map_err(|_| "浏览器暂未提供标签页列表".to_string())?;
    if !response.status().is_success() {
        return Err("浏览器未返回标签页列表".to_string());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "读取标签页列表超时".to_string())?
    {
        if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
            return Err("浏览器标签页列表过大".to_string());
        }
        bytes.extend_from_slice(&chunk);
    }
    if active_port(manager, profile_id, pid).await? != port {
        return Err("会话已重新启动".to_string());
    }
    serde_json::from_slice(&bytes).map_err(|_| "浏览器返回的标签页列表无效".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_keeps_only_page_titles_and_web_origins() {
        let tabs = summarize_tabs(serde_json::from_slice(br#"[
          {"type":"page","title":"Example","url":"https://user:password@example.test:8443/private?token=123#fragment","webSocketDebuggerUrl":"ignored"},
          {"type":"service_worker","title":"Worker","url":"https://example.test/worker.js"},
          {"type":"page","title":"Settings","url":"chrome://settings/"},
          {"type":"page","title":"Document","url":"file:///C:/private.html"}
        ]"#).unwrap());
        assert_eq!(
            serde_json::to_value(tabs).unwrap(),
            serde_json::json!([
                {"title":"Example","origin":"https://example.test:8443"}
            ])
        );
    }
}
