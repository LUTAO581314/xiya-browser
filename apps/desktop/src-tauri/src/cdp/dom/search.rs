use std::path::Path;
use std::time::{Duration, Instant};
use futures_util::stream::{SplitSink, SplitStream};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use crate::humanizer;
use crate::launcher::SessionManager;

use super::super::client::{
    evaluate_json, extract_cdp_exception_message, no_proxy_client, session_cdp_context, target_ws,
    wait_cdp_ready, wait_page_ws, CdpClient, DEFAULT_CDP_TIMEOUT,
};
use super::super::cookies::{inject_browser_then_page, is_http_url, normalize_same_site, parse_cookies_input};
/// Chromium does not persist a selection for the factory default. Once a profile
/// records a provider, preserve it, including an explicit choice of No Search.
pub(crate) fn default_search_engine_is_configured(user_data_dir: &Path) -> Result<bool, String> {
    let path = user_data_dir.join("Default").join("Preferences");
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("读取浏览器 Preferences 失败：{error}")),
    };
    let root: Value = serde_json::from_str(&raw)
        .map_err(|error| format!("解析浏览器 Preferences 失败：{error}"))?;
    let root = root
        .as_object()
        .ok_or("浏览器 Preferences 根节点格式异常")?;
    let mut configured = false;
    for key in ["default_search_provider", "default_search_provider_data"] {
        if let Some(provider) = root.get(key) {
            let provider = provider.as_object().ok_or("浏览器搜索引擎设置格式异常")?;
            configured |= !provider.is_empty();
        }
    }
    Ok(configured)
}

pub(crate) const SEARCH_SETTINGS_URL: &str = "chrome://settings/searchEngines";
pub(crate) const SEARCH_SETTINGS_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const SEARCH_SETTINGS_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SearchInitialization {
    Configured,
    Preserved(String),
}

// Chromium's search-engine models are independent of the display language.
// Require Ungoogled Chromium's factory provider before modifying this setting.
pub(crate) const JS_INITIALIZE_SEARCH_ENGINE: &str = r#"(async () => {
  if (location.protocol !== 'chrome:' || location.hostname !== 'settings' ||
      location.pathname !== '/searchEngines') {
    return { error: '搜索设置页地址不符' };
  }

  function all(selector, root = document) {
    const matches = Array.from(root.querySelectorAll(selector));
    for (const element of root.querySelectorAll('*')) {
      if (element.shadowRoot) matches.push(...all(selector, element.shadowRoot));
    }
    return matches;
  }

  async function waitFor(check) {
    for (let attempt = 0; attempt < 50; attempt += 1) {
      const result = check();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    return null;
  }

  const searchUrl = 'https://www.google.com/search?q=%s';
  const normalizedUrl = url => (url || '').replace('{searchTerms}', '%s');
  const isGoogle = engine => engine && engine.keyword === 'google.com' &&
      normalizedUrl(engine.url) === searchUrl;
  const isFactoryNoSearch = engine => engine && engine.name === 'No Search' &&
      engine.keyword === 'nosearch' && normalizedUrl(engine.url) === 'http://%s';
  const entries = () => all('settings-search-engine-entry');
  const selected = () => {
    const searchPage = all('settings-search-page')[0];
    const defaultEngine = searchPage?.defaultSearchEngine_;
    return defaultEngine?.keyword ? defaultEngine :
        entries().map(entry => entry.engine).find(engine => engine?.default);
  };
  const googleRow = () => entries().find(entry => isGoogle(entry.engine));

  const active = await waitFor(selected);
  if (!active) return { error: '搜索设置页未显示当前默认项' };
  if (active.isManaged || !isFactoryNoSearch(active)) {
    return { status: 'already_set', name: active.name };
  }

  if (!googleRow()) {
    if (entries().some(entry => entry.engine?.keyword === 'google.com')) {
      return { error: '已有其他搜索引擎使用 google.com 快捷字词' };
    }
    const add = await waitFor(() => all('#addSearchEngine')[0]);
    if (!add || add.disabled) return { error: '找不到可用的添加搜索引擎按钮' };
    add.click();
    const fields = await waitFor(() => {
      const dialog = all('settings-search-engine-edit-dialog')[0]?.shadowRoot;
      if (!dialog) return null;
      const inputs = ['searchEngine', 'keyword', 'queryUrl']
          .map(id => dialog.getElementById(id));
      return inputs.every(field => field?.shadowRoot?.querySelector('input')) ?
          { dialog, inputs } : null;
    });
    if (!fields) return { error: '添加搜索引擎对话框未就绪' };
    for (const [field, value] of fields.inputs.map((field, index) =>
         [field, ['Google', 'google.com', searchUrl][index]])) {
      const input = field.shadowRoot.querySelector('input');
      input.value = value;
      input.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
    }
    const save = await waitFor(() => {
      const button = fields.dialog.getElementById('actionButton');
      return button && !button.disabled ? button : null;
    });
    if (!save) return { error: '搜索引擎信息未通过浏览器校验' };
    const current = selected();
    if (!current) return { error: '无法确认当前默认搜索引擎' };
    if (current.isManaged || !isFactoryNoSearch(current)) {
      return { status: 'already_set', name: current.name };
    }
    save.click();
  }

  const row = await waitFor(googleRow);
  if (!row) return { error: '未找到刚添加的 Google 搜索引擎' };
  if (row.engine.canBeDefault === false) return { error: '浏览器不允许选择该搜索引擎' };
  let makeDefault = row.shadowRoot?.getElementById('makeDefault');
  if (!makeDefault) {
    row.shadowRoot?.querySelector('.icon-more-vert')?.click();
    makeDefault = await waitFor(() => row.shadowRoot?.getElementById('makeDefault'));
  }
  if (!makeDefault || makeDefault.disabled) return { error: '找不到可用的设为默认按钮' };
  const current = selected();
  if (!current) return { error: '无法确认当前默认搜索引擎' };
  if (current.isManaged || !isFactoryNoSearch(current)) {
    return { status: 'already_set', name: current.name };
  }
  makeDefault.click();
  if (!await waitFor(() => isGoogle(selected()))) {
    return { error: '浏览器未采用 Google 作为默认搜索引擎' };
  }
  return { status: 'configured' };
})()"#;

/// Seed Google in an existing local Chromium session that still uses No Search.
/// Use one background settings tab and close only that tab when finished.
pub(crate) async fn configure_default_search_engine(
    cdp_port: u16,
    browser_ws: &str,
) -> Result<SearchInitialization, String> {
    let endpoint = reqwest::Url::parse(browser_ws).map_err(|_| "浏览器调试地址格式异常")?;
    if cdp_port == 0
        || endpoint.scheme() != "ws"
        || endpoint.host_str() != Some("127.0.0.1")
        || endpoint.port_or_known_default() != Some(cdp_port)
        || !endpoint.path().starts_with("/devtools/browser/")
        || !endpoint.username().is_empty()
        || endpoint.password().is_some()
        || endpoint.query().is_some()
        || endpoint.fragment().is_some()
    {
        return Err("搜索引擎初始化只接受当前会话的本机调试地址".to_string());
    }

    // Finish cleaning up the temporary tab even if the caller stops awaiting us.
    tokio::spawn(async move { seed_search_engine_in_settings(cdp_port, endpoint.as_str()).await })
        .await
        .map_err(|error| format!("搜索引擎初始化任务异常：{error}"))?
}

pub(crate) async fn seed_search_engine_in_settings(
    cdp_port: u16,
    browser_ws: &str,
) -> Result<SearchInitialization, String> {
    let deadline = tokio::time::Instant::now() + SEARCH_SETTINGS_TIMEOUT;
    let mut browser = tokio::time::timeout_at(deadline, CdpClient::connect(browser_ws))
        .await
        .map_err(|_| "连接搜索设置页超时")??;
    let created = tokio::time::timeout_at(
        deadline,
        browser.call(
            "Target.createTarget",
            json!({ "url": SEARCH_SETTINGS_URL, "background": true }),
        ),
    )
    .await
    .map_err(|_| "打开搜索设置页超时")??;
    let target_id = created
        .get("targetId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("浏览器未返回有效的搜索设置页标签")?;

    let result = tokio::time::timeout_at(deadline, async {
        if !target_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("浏览器返回的搜索设置页标签格式异常".to_string());
        }
        let page_ws = format!("ws://127.0.0.1:{cdp_port}/devtools/page/{target_id}");
        let mut page = CdpClient::connect(&page_ws).await?;
        let state = loop {
            let state = evaluate_json(&mut page, JS_INITIALIZE_SEARCH_ENGINE).await?;
            if state.get("error").and_then(Value::as_str) != Some("搜索设置页地址不符") {
                break state;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        match state.get("status").and_then(Value::as_str) {
            Some("configured") => Ok(SearchInitialization::Configured),
            Some("already_set") => {
                let name = state
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                Ok(SearchInitialization::Preserved(name.to_string()))
            }
            _ => Err(state
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("浏览器未返回搜索引擎设置结果")
                .to_string()),
        }
    })
    .await
    .unwrap_or_else(|_| Err("搜索引擎初始化超时".to_string()));

    match close_search_settings_tab(&mut browser, target_id).await {
        Ok(()) => result,
        Err(cleanup_error) => match result {
            Ok(_) => Err(cleanup_error),
            Err(error) => Err(format!("{error}。{cleanup_error}")),
        },
    }
}

/// 在页面级目标上应用焦点/可见性伪装、地理位置覆盖与时区覆盖（绝不调用 `Runtime.enable`）。

pub(crate) async fn close_search_settings_tab(browser: &mut CdpClient, target_id: &str) -> Result<(), String> {
    tokio::time::timeout(SEARCH_SETTINGS_CLOSE_TIMEOUT, async {
        let close = browser
            .call("Target.closeTarget", json!({ "targetId": target_id }))
            .await;
        loop {
            let listing = browser.call("Target.getTargets", json!({})).await?;
            let targets = listing["targetInfos"]
                .as_array()
                .ok_or("浏览器未返回标签列表")?;
            if !targets
                .iter()
                .any(|target| target["targetId"].as_str() == Some(target_id))
            {
                return Ok(());
            }
            if let Err(error) = &close {
                return Err(error.clone());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "关闭搜索设置页超时".to_string())?
    .map_err(|error| format!("关闭搜索设置页失败：{error}"))
}
