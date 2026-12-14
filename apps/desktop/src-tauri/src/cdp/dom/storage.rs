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
use super::{eval_in_isolated_world, eval_in_isolated_world_client, list_page_targets};

pub(crate) fn playwright_cookie_from_cdp(cookie: &Value) -> Option<Value> {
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

pub(crate) const JS_EXPORT_ORIGIN_STORAGE: &str = r#"(async (includeIdb) => {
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

pub(crate) const JS_IMPORT_ORIGIN_STORAGE: &str = r#"(async (payload) => {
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

