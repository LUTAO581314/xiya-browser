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

pub(crate) fn validate_upload_files(files: &[String]) -> Result<Vec<String>, String> {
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

pub(crate) fn allowed_upload_roots(data_dir: &Path) -> Vec<std::path::PathBuf> {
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
