use std::path::Path;
use std::time::{Duration, Instant};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};
use crate::humanizer;
use crate::launcher::SessionManager;

use super::client::{
    evaluate_json, extract_cdp_exception_message, no_proxy_client, session_cdp_context, target_ws,
    wait_cdp_ready, wait_page_ws, CdpClient, DEFAULT_CDP_TIMEOUT,
};
use super::cookies::{inject_browser_then_page, is_http_url, normalize_same_site, parse_cookies_input};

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

pub(super) const SEARCH_SETTINGS_URL: &str = "chrome://settings/searchEngines";
pub(super) const SEARCH_SETTINGS_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const SEARCH_SETTINGS_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SearchInitialization {
    Configured,
    Preserved(String),
}

// Chromium's search-engine models are independent of the display language.
// Require Ungoogled Chromium's factory provider before modifying this setting.
pub(super) const JS_INITIALIZE_SEARCH_ENGINE: &str = r#"(async () => {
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

pub(super) async fn seed_search_engine_in_settings(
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
pub async fn apply_emulation_overrides_on_client_full(
    client: &mut CdpClient,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<&str>,
) -> Result<(), String> {
    if spoof_focus {
        client
            .call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }))
            .await?;
    }
    if let Some((latitude, longitude)) = geo {
        client
            .call(
                "Emulation.setGeolocationOverride",
                json!({
                    "latitude": latitude,
                    "longitude": longitude,
                    "accuracy": 35.0
                }),
            )
            .await?;
    }
    if let Some(tz) = timezone.map(str::trim).filter(|s| !s.is_empty()) {
        if let Err(err) = client
            .call("Emulation.setTimezoneOverride", json!({ "timezoneId": tz }))
            .await
        {
            if !err.contains("Timezone override is already in effect") {
                return Err(err);
            }
        }
    }
    Ok(())
}

/// 在页面级目标上应用焦点/可见性伪装与地理位置覆盖（绝不调用 `Runtime.enable`）。
pub async fn apply_emulation_overrides_on_client(
    client: &mut CdpClient,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
) -> Result<(), String> {
    apply_emulation_overrides_on_client_full(client, spoof_focus, geo, None).await
}

pub async fn apply_emulation_overrides_full(
    page_ws: &str,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<&str>,
) -> Result<(), String> {
    let tz = timezone.map(str::trim).filter(|s| !s.is_empty());
    if !spoof_focus && geo.is_none() && tz.is_none() {
        return Ok(());
    }
    let mut client = CdpClient::connect(page_ws).await?;
    apply_emulation_overrides_on_client_full(&mut client, spoof_focus, geo, tz).await
}

pub async fn apply_emulation_overrides(
    page_ws: &str,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
) -> Result<(), String> {
    apply_emulation_overrides_full(page_ws, spoof_focus, geo, None).await
}

/// 为运行中的 agent 会话维持常驻 CDP 连接，确保 `Emulation.setFocusEmulationEnabled`、
/// 地理位置与时区覆盖在整个会话与新开标签页期间持续生效，不随单次工具调用结束而失效。
pub fn spawn_emulation_guardian(
    cdp_port: u16,
    spoof_focus: bool,
    geo: Option<(f64, f64)>,
    timezone: Option<String>,
) -> tokio::sync::watch::Sender<bool> {
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    if !spoof_focus
        && geo.is_none()
        && timezone.as_deref().map(str::trim).unwrap_or("").is_empty()
    {
        return shutdown_tx;
    }
    tokio::spawn(async move {
        let mut active_ws: Option<String> = None;
        let mut client: Option<CdpClient> = None;
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tick.tick() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                    let desired_ws = wait_page_ws(cdp_port, Duration::from_millis(800)).await.ok();
                    if desired_ws.is_some() && desired_ws != active_ws {
                        client = None;
                        if let Some(ref ws) = desired_ws {
                            if let Ok(mut c) = CdpClient::connect(ws).await {
                                let _ = apply_emulation_overrides_on_client_full(
                                    &mut c,
                                    spoof_focus,
                                    geo,
                                    timezone.as_deref(),
                                )
                                .await;
                                active_ws = Some(ws.clone());
                                client = Some(c);
                            }
                        }
                    } else if let Some(ref mut c) = client {
                        // Lightweight keepalive ping inside isolated protocol; reconnect if target closed.
                        if c.call("Target.getTargetInfo", json!({})).await.is_err() {
                            client = None;
                            active_ws = None;
                        }
                    }
                }
            }
        }
    });
    shutdown_tx
}

/// 在隔离执行上下文（Isolated World）中执行 JS 表达式，全程不触发主世界 `Runtime.enable`。
pub async fn eval_in_isolated_world_client(
    client: &mut CdpClient,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let frame_tree = client.call("Page.getFrameTree", json!({})).await?;
    let frame_id = frame_tree
        .pointer("/frameTree/frame/id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "无法获取主文档 frameId".to_string())?;
    let world = client
        .call(
            "Page.createIsolatedWorld",
            json!({
                "frameId": frame_id,
                "worldName": "xiya_isolated",
                "grantUniveralAccess": true
            }),
        )
        .await?;
    let context_id = world
        .get("executionContextId")
        .and_then(Value::as_i64)
        .ok_or_else(|| "createIsolatedWorld 未返回 executionContextId".to_string())?;
    let eval_res = client
        .call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "contextId": context_id,
                "returnByValue": true,
                "awaitPromise": await_promise
            }),
        )
        .await?;
    if let Some(exception) = eval_res.get("exceptionDetails") {
        let text = extract_cdp_exception_message(exception);
        return Err(format!("页面隔离执行失败: {text}"));
    }
    Ok(eval_res
        .pointer("/result/value")
        .cloned()
        .unwrap_or(Value::Null))
}

pub async fn eval_in_isolated_world(
    page_ws: &str,
    expression: &str,
    await_promise: bool,
) -> Result<Value, String> {
    let mut client = CdpClient::connect(page_ws).await?;
    eval_in_isolated_world_client(&mut client, expression, await_promise).await
}

pub(super) async fn list_page_targets(cdp_port: u16) -> Result<Vec<(String, String)>, String> {
    let client = no_proxy_client()?;
    let url = format!("http://127.0.0.1:{cdp_port}/json/list");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("读取 CDP 页面列表失败: {e}"))?;
    let items: Value = resp
        .json()
        .await
        .map_err(|e| format!("解析 CDP 页面列表失败: {e}"))?;
    let mut pages = Vec::new();
    if let Some(arr) = items.as_array() {
        for item in arr {
            if item.get("type").and_then(Value::as_str) != Some("page") {
                continue;
            }
            let page_url = item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if !is_http_url(&page_url) {
                continue;
            }
            if let Some(ws) = target_ws(item) {
                pages.push((page_url, ws));
            }
        }
    }
    Ok(pages)
}

pub(super) fn playwright_cookie_from_cdp(cookie: &Value) -> Option<Value> {
    let name = cookie.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let expires = cookie.get("expires").and_then(Value::as_f64).unwrap_or(-1.0);
    let session = cookie
        .get("session")
        .and_then(Value::as_bool)
        .unwrap_or(expires <= 0.0);
    let pw_expires = if session || expires <= 0.0 {
        -1.0
    } else {
        expires
    };
    let same_site = normalize_same_site(cookie.get("sameSite").and_then(Value::as_str))
        .unwrap_or("Lax");
    Some(json!({
        "name": name,
        "value": cookie.get("value").and_then(Value::as_str).unwrap_or_default(),
        "domain": cookie.get("domain").and_then(Value::as_str).unwrap_or_default(),
        "path": cookie.get("path").and_then(Value::as_str).unwrap_or("/"),
        "expires": pw_expires,
        "httpOnly": cookie.get("httpOnly").and_then(Value::as_bool).unwrap_or(false),
        "secure": cookie.get("secure").and_then(Value::as_bool).unwrap_or(false),
        "sameSite": same_site,
    }))
}

pub(super) const JS_EXPORT_ORIGIN_STORAGE: &str = r#"(async (includeIdb) => {
  const readKv = (store) => {
    const out = [];
    try {
      for (let i = 0; i < store.length; i++) {
        const key = store.key(i);
        if (key !== null) out.push({ name: String(key), value: String(store.getItem(key) ?? '') });
      }
    } catch {}
    return out;
  };
  const indexedDBList = [];
  if (includeIdb && typeof indexedDB !== 'undefined' && typeof indexedDB.databases === 'function') {
    try {
      const dbs = await indexedDB.databases();
      for (const info of dbs) {
        if (!info?.name) continue;
        try {
          const db = await new Promise((resolve, reject) => {
            const req = indexedDB.open(info.name);
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => reject(req.error);
          });
          const stores = [];
          const names = Array.from(db.objectStoreNames || []);
          if (names.length > 0) {
            const tx = db.transaction(names, 'readonly');
            for (const storeName of names) {
              const store = tx.objectStore(storeName);
              const records = await new Promise((resolve) => {
                const all = [];
                const cursorReq = store.openCursor();
                cursorReq.onsuccess = (ev) => {
                  const cursor = ev.target.result;
                  if (!cursor || all.length >= 2000) { resolve(all); return; }
                  try {
                    all.push({ key: cursor.key, value: JSON.parse(JSON.stringify(cursor.value)) });
                  } catch {}
                  cursor.continue();
                };
                cursorReq.onerror = () => resolve(all);
              });
              stores.push({
                name: storeName,
                keyPath: store.keyPath,
                autoIncrement: Boolean(store.autoIncrement),
                records
              });
            }
          }
          indexedDBList.push({ name: info.name, version: db.version, stores });
          db.close();
        } catch {}
      }
    } catch {}
  }
  return {
    origin: location.origin,
    localStorage: readKv(localStorage),
    sessionStorage: readKv(sessionStorage),
    indexedDB: indexedDBList
  };
})"#;

/// 导出 Playwright/Patchright 兼容的完整 StorageState（Cookies + localStorage/sessionStorage/indexedDB）。
pub async fn export_storage_state(
    cdp_port: u16,
    include_indexed_db: bool,
) -> Result<Value, String> {
    let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut browser = CdpClient::connect(&browser_ws).await?;
    let raw_cookies = match browser.call("Storage.getCookies", json!({})).await {
        Ok(res) => res
            .get("cookies")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(_) => {
            if let Ok(page_ws) = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await {
                let mut page = CdpClient::connect(&page_ws).await?;
                let _ = page.call("Network.enable", json!({})).await;
                page.call("Network.getAllCookies", json!({}))
                    .await?
                    .get("cookies")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
    };
    let cookies: Vec<Value> = raw_cookies
        .iter()
        .filter_map(playwright_cookie_from_cdp)
        .collect();

    let pages = list_page_targets(cdp_port).await.unwrap_or_default();
    let mut seen_origins = std::collections::HashSet::new();
    let mut origins = Vec::new();
    let expr = format!(
        "({JS_EXPORT_ORIGIN_STORAGE})({})",
        if include_indexed_db { "true" } else { "false" }
    );
    for (page_url, ws_url) in pages {
        let Ok(parsed) = reqwest::Url::parse(&page_url) else {
            continue;
        };
        let origin = parsed.origin().ascii_serialization();
        if !seen_origins.insert(origin.clone()) {
            continue;
        }
        if let Ok(val) = eval_in_isolated_world(&ws_url, &expr, true).await {
            if val.is_object() {
                origins.push(val);
            }
        }
    }

    Ok(json!({
        "cookies": cookies,
        "origins": origins
    }))
}

pub(super) const JS_IMPORT_ORIGIN_STORAGE: &str = r#"(async (payload) => {
  try {
    if (Array.isArray(payload.localStorage)) {
      for (const item of payload.localStorage) {
        if (item && typeof item.name === 'string') {
          localStorage.setItem(item.name, String(item.value ?? ''));
        }
      }
    }
    if (Array.isArray(payload.sessionStorage)) {
      for (const item of payload.sessionStorage) {
        if (item && typeof item.name === 'string') {
          sessionStorage.setItem(item.name, String(item.value ?? ''));
        }
      }
    }
    if (Array.isArray(payload.indexedDB) && typeof indexedDB !== 'undefined') {
      for (const dbSpec of payload.indexedDB) {
        if (!dbSpec?.name || !Array.isArray(dbSpec.stores)) continue;
        try {
          const version = Math.max(1, Number(dbSpec.version) || 1);
          const db = await new Promise((resolve, reject) => {
            const req = indexedDB.open(dbSpec.name, version);
            req.onupgradeneeded = () => {
              const d = req.result;
              for (const s of dbSpec.stores) {
                if (s?.name && !d.objectStoreNames.contains(s.name)) {
                  const opts = {};
                  if (s.keyPath !== undefined && s.keyPath !== null) opts.keyPath = s.keyPath;
                  if (s.autoIncrement) opts.autoIncrement = true;
                  d.createObjectStore(s.name, opts);
                }
              }
            };
            req.onsuccess = () => resolve(req.result);
            req.onerror = () => reject(req.error);
          });
          const names = dbSpec.stores.map(s => s?.name).filter(n => n && db.objectStoreNames.contains(n));
          if (names.length > 0) {
            await new Promise((resolve, reject) => {
              const tx = db.transaction(names, 'readwrite');
              tx.oncomplete = () => resolve();
              tx.onerror = () => reject(tx.error || new Error('IndexedDB transaction error'));
              tx.onabort = () => reject(tx.error || new Error('IndexedDB transaction aborted'));
              for (const s of dbSpec.stores) {
                if (!s?.name || !db.objectStoreNames.contains(s.name) || !Array.isArray(s.records)) continue;
                const store = tx.objectStore(s.name);
                for (const rec of s.records) {
                  if (!rec) continue;
                  try {
                    if (store.keyPath !== null && store.keyPath !== undefined) {
                      store.put(rec.value);
                    } else {
                      store.put(rec.value, rec.key);
                    }
                  } catch {}
                }
              }
            });
          }
          db.close();
        } catch (err) {
          return { error: String(err) };
        }
      }
    }
    return true;
  } catch (err) {
    return { error: String(err) };
  }
})"#;

/// 导入 Playwright/Patchright 兼容的 StorageState（Cookies + origins）。
pub async fn import_storage_state(
    cdp_port: u16,
    state: &Value,
    navigate_origin: bool,
) -> Result<Value, String> {
    let browser_ws = wait_cdp_ready(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut cookies_injected = 0usize;
    if let Some(cookies_val) = state.get("cookies").and_then(Value::as_array) {
        if !cookies_val.is_empty() {
            let raw = serde_json::to_string(cookies_val)
                .map_err(|e| format!("序列化 StorageState cookies 失败: {e}"))?;
            let specs = parse_cookies_input(&raw, "")?;
            cookies_injected = inject_browser_then_page(&browser_ws, cdp_port, &specs).await?;
        }
    }

    let mut origins_restored = 0usize;
    if let Some(origins_arr) = state.get("origins").and_then(Value::as_array) {
        for origin_entry in origins_arr {
            let Some(origin) = origin_entry.get("origin").and_then(Value::as_str) else {
                continue;
            };
            if !is_http_url(origin) {
                continue;
            }
            let pages = list_page_targets(cdp_port).await.unwrap_or_default();
            let matching_ws = pages.into_iter().find_map(|(url, ws)| {
                reqwest::Url::parse(&url)
                    .ok()
                    .filter(|u| u.origin().ascii_serialization() == origin)
                    .map(|_| ws)
            });

            let target_ws = if let Some(ws) = matching_ws {
                Some(ws)
            } else if navigate_origin {
                let ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
                let mut page = CdpClient::connect(&ws).await?;
                let _ = page.call("Page.enable", json!({})).await;
                page.call("Page.navigate", json!({ "url": origin })).await?;
                let deadline = Instant::now() + Duration::from_secs(8);
                while Instant::now() < deadline {
                    if let Ok(ready) = eval_in_isolated_world_client(
                        &mut page,
                        "document.readyState === 'interactive' || document.readyState === 'complete'",
                        false,
                    )
                    .await
                    {
                        if ready.as_bool() == Some(true) {
                            break;
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                Some(ws)
            } else {
                None
            };

            if let Some(ws) = target_ws {
                let payload_json = serde_json::to_string(origin_entry)
                    .map_err(|e| format!("序列化 origin 存储状态失败: {e}"))?;
                let expr = format!("({JS_IMPORT_ORIGIN_STORAGE})({payload_json})");
                let res = eval_in_isolated_world(&ws, &expr, true).await?;
                if let Some(err_msg) = res.get("error").and_then(Value::as_str) {
                    return Err(format!("写入站点存储状态失败 ({origin})：{err_msg}"));
                }
                origins_restored += 1;
            }
        }
    }

    Ok(json!({
        "cookiesInjected": cookies_injected,
        "originsRestored": origins_restored
    }))
}

pub(super) fn box_from_content_quad(quad: &[Value]) -> Option<Value> {
    if quad.len() < 8 {
        return None;
    }
    let xs = [
        quad[0].as_f64()?,
        quad[2].as_f64()?,
        quad[4].as_f64()?,
        quad[6].as_f64()?,
    ];
    let ys = [
        quad[1].as_f64()?,
        quad[3].as_f64()?,
        quad[5].as_f64()?,
        quad[7].as_f64()?,
    ];
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let width = (max_x - min_x).max(0.0);
    let height = (max_y - min_y).max(0.0);
    if width <= 0.5 || height <= 0.5 {
        return None;
    }
    Some(json!({
        "x": min_x.round(),
        "y": min_y.round(),
        "width": width.round(),
        "height": height.round()
    }))
}

pub(super) fn is_interactive_ax_node(node: &Value) -> bool {
    if node.get("ignored").and_then(Value::as_bool) == Some(true) {
        return false;
    }
    if node.get("backendDOMNodeId").and_then(Value::as_i64).is_none() {
        return false;
    }
    let role = node
        .pointer("/role/value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        role.as_str(),
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "combobox"
            | "checkbox"
            | "radio"
            | "switch"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "option"
            | "slider"
            | "spinbutton"
            | "textarea"
            | "listbox"
    ) {
        return true;
    }
    node.get("properties")
        .and_then(Value::as_array)
        .is_some_and(|props| {
            props.iter().any(|p| {
                p.get("name").and_then(Value::as_str) == Some("focusable")
                    && p.pointer("/value/value").and_then(Value::as_bool) == Some(true)
            })
        })
}

/// 通过 Accessibility.getFullAXTree + DOM.getBoxModel 采集页面语义快照（不触发 Runtime.enable）。
pub async fn capture_ax_snapshot(cdp_port: u16, max_nodes: usize) -> Result<Value, String> {
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = client.call("Accessibility.enable", json!({})).await;
    let _ = client.call("DOM.enable", json!({})).await;

    let page_meta = eval_in_isolated_world_client(
        &mut client,
        "(() => ({ url: location.href, title: document.title || '', textSample: (document.body ? (document.body.innerText || '') : '').slice(0, 4000) }))()",
        false,
    )
    .await
    .unwrap_or_else(|_| json!({ "url": "", "title": "", "textSample": "" }));

    let ax_tree = client.call("Accessibility.getFullAXTree", json!({})).await?;
    let limit = max_nodes.clamp(1, 300);
    let mut interactive_nodes = Vec::new();
    if let Some(nodes) = ax_tree.get("nodes").and_then(Value::as_array) {
        for node in nodes {
            if interactive_nodes.len() >= limit {
                break;
            }
            if !is_interactive_ax_node(node) {
                continue;
            }
            let Some(backend_node_id) = node.get("backendDOMNodeId").and_then(Value::as_i64) else {
                continue;
            };
            let bounds = client
                .call("DOM.getBoxModel", json!({ "backendNodeId": backend_node_id }))
                .await
                .ok()
                .and_then(|res| {
                    res.pointer("/model/content")
                        .and_then(Value::as_array)
                        .and_then(|q| box_from_content_quad(q))
                });
            let role = node
                .pointer("/role/value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let name = node
                .pointer("/name/value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let value = node
                .pointer("/value/value")
                .cloned()
                .unwrap_or(Value::Null);
            interactive_nodes.push(json!({
                "backendNodeId": backend_node_id,
                "role": role,
                "name": name,
                "value": value,
                "bounds": bounds,
            }));
        }
    }

    Ok(json!({
        "url": page_meta.get("url").and_then(Value::as_str).unwrap_or_default(),
        "title": page_meta.get("title").and_then(Value::as_str).unwrap_or_default(),
        "interactiveNodes": interactive_nodes,
        "textSample": page_meta.get("textSample").and_then(Value::as_str).unwrap_or_default(),
    }))
}

pub async fn capture_screenshot(
    cdp_port: u16,
    format: &str,
    quality: u8,
) -> Result<String, String> {
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let fmt = if format.eq_ignore_ascii_case("jpeg") || format.eq_ignore_ascii_case("jpg") {
        "jpeg"
    } else {
        "png"
    };
    let params = if fmt == "jpeg" {
        json!({ "format": "jpeg", "quality": quality.clamp(10, 100) })
    } else {
        json!({ "format": "png" })
    };
    let result = client.call("Page.captureScreenshot", params).await?;
    result
        .get("data")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "截图未返回 base64 数据".to_string())
}

pub async fn navigate_stealth(
    manager: &SessionManager,
    profile_id: &str,
    url: &str,
    timeout_ms: u64,
) -> Result<Value, String> {
    if !is_http_url(url) {
        return Err("导航地址必须以 http:// 或 https:// 开头".to_string());
    }
    let (cdp_port, spoof_focus, resolved_geo, _) = session_cdp_context(manager, profile_id).await?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = apply_emulation_overrides_on_client(&mut client, spoof_focus, resolved_geo).await;
    let _ = client.call("Page.enable", json!({})).await;
    client
        .call("Page.navigate", json!({ "url": url.trim() }))
        .await?;

    let wait_budget = Duration::from_millis(timeout_ms.clamp(1_000, 60_000));
    let deadline = Instant::now() + wait_budget;
    let mut meta = json!({ "url": url.trim(), "title": "", "readyState": "loading", "textSample": "" });
    while Instant::now() < deadline {
        if let Ok(state) = eval_in_isolated_world_client(
            &mut client,
            "(() => ({ url: location.href, title: document.title || '', readyState: document.readyState || 'loading', textSample: (document.body ? (document.body.innerText || '') : '').slice(0, 4000) }))()",
            false,
        )
        .await
        {
            meta = state;
            let rs = meta
                .get("readyState")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if rs == "complete" || rs == "interactive" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    Ok(meta)
}

pub(super) fn validate_upload_files(files: &[String]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("files 不能为空，请至少提供一个本地文件路径".to_string());
    }
    let mut resolved = Vec::with_capacity(files.len());
    for raw in files {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("文件路径不能为空字符串".to_string());
        }
        let path = Path::new(trimmed);
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("获取当前工作目录失败：{e}"))?
                .join(path)
        };
        let meta = std::fs::metadata(&abs)
            .map_err(|e| format!("待上传文件不存在或无法访问（{}）：{e}", abs.display()))?;
        if !meta.is_file() {
            return Err(format!("待上传路径不是常规文件：{}", abs.display()));
        }
        resolved.push(abs.to_string_lossy().into_owned());
    }
    Ok(resolved)
}

/// 无 `Runtime.enable` 通过 `DOM.getDocument` / `DOM.querySelector` + `DOM.setFileInputFiles` 注入本地文件。
pub async fn upload_files_to_input(
    cdp_port: u16,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let resolved_files = validate_upload_files(files)?;
    let page_ws = wait_page_ws(cdp_port, DEFAULT_CDP_TIMEOUT).await?;
    let mut client = CdpClient::connect(&page_ws).await?;
    let _ = client.call("DOM.enable", json!({})).await;

    if let Some(bn_id) = backend_node_id {
        client
            .call(
                "DOM.setFileInputFiles",
                json!({
                    "files": resolved_files,
                    "backendNodeId": bn_id
                }),
            )
            .await?;
    } else {
        let css = selector
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("input[type=\"file\"]");
        let doc = client
            .call("DOM.getDocument", json!({ "depth": 1 }))
            .await?;
        let root_node_id = doc
            .pointer("/root/nodeId")
            .and_then(Value::as_i64)
            .ok_or_else(|| "无法获取页面 DOM 根节点".to_string())?;
        let query_res = client
            .call(
                "DOM.querySelector",
                json!({
                    "nodeId": root_node_id,
                    "selector": css
                }),
            )
            .await?;
        let node_id = query_res
            .get("nodeId")
            .and_then(Value::as_i64)
            .filter(|&id| id > 0)
            .ok_or_else(|| format!("未找到匹配的文件输入框：{css}"))?;
        client
            .call(
                "DOM.setFileInputFiles",
                json!({
                    "files": resolved_files,
                    "nodeId": node_id
                }),
            )
            .await?;
    }

    Ok(json!({
        "uploaded": resolved_files.len(),
        "files": resolved_files
    }))
}

pub(super) fn allowed_upload_roots(data_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    for folder in ["hub_media_cache", "agent_uploads"] {
        let dir = data_dir.join(folder);
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(canon) = std::fs::canonicalize(&dir) {
            roots.push(canon);
        }
    }
    roots
}

pub(crate) fn validate_upload_files_sandboxed(
    data_dir: &Path,
    files: &[String],
) -> Result<Vec<String>, String> {
    if std::env::var("XIYA_ALLOW_UNRESTRICTED_AGENT_UPLOAD").as_deref() == Ok("1") {
        return validate_upload_files(files);
    }
    let resolved = validate_upload_files(files)?;
    let roots = allowed_upload_roots(data_dir);
    let mut safe_paths = Vec::with_capacity(resolved.len());
    for raw in resolved {
        let canon = std::fs::canonicalize(&raw)
            .map_err(|e| format!("无法规范化上传文件路径（{raw}）：{e}"))?;
        if !roots.iter().any(|root| canon.starts_with(root)) {
            return Err(format!(
                "安全沙箱已拦截越界上传文件：{raw}。请仅上传位于 {} 或 {} 目录内的素材文件",
                data_dir.join("hub_media_cache").display(),
                data_dir.join("agent_uploads").display()
            ));
        }
        safe_paths.push(canon.to_string_lossy().into_owned());
    }
    Ok(safe_paths)
}

pub async fn upload_files_in_session(
    manager: &SessionManager,
    profile_id: &str,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let _ = validate_upload_files(files)?;
    let (cdp_port, spoof_focus, resolved_geo, _) =
        session_cdp_context(manager, profile_id).await?;
    let _ = (spoof_focus, resolved_geo);
    upload_files_to_input(cdp_port, files, backend_node_id, selector).await
}

pub async fn upload_files_in_session_sandboxed(
    data_dir: &Path,
    manager: &SessionManager,
    profile_id: &str,
    files: &[String],
    backend_node_id: Option<i64>,
    selector: Option<&str>,
) -> Result<Value, String> {
    let safe_files = validate_upload_files_sandboxed(data_dir, files)?;
    let (cdp_port, _, _, _) = session_cdp_context(manager, profile_id).await?;
    upload_files_to_input(cdp_port, &safe_files, backend_node_id, selector).await
}

pub(super) async fn close_search_settings_tab(browser: &mut CdpClient, target_id: &str) -> Result<(), String> {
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
