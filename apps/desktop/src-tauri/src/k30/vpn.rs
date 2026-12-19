//! VPN / 机场订阅拉取与节点库持久化（加密保存于 `PersistedState.k30_vpn_nodes`）。

use std::time::Duration;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::models::K30Error;
use crate::storage::save_state;
use crate::AppContext;

const MAX_SUBSCRIPTION_BYTES: usize = 4 * 1024 * 1024;
const SUBSCRIPTION_TIMEOUT_SECS: u64 = 15;

/// 本地加密存储的 VPN / 节点条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K30VpnNode {
    pub id: String,
    pub name: String,
    /// `vless` | `vmess` | `shadowsocks` | `ssr` | `trojan` | `hysteria2` | `socks5` | `http`
    pub protocol: String,
    /// 原始节点 URI（持久化于加密 `state.json`，严禁写入日志）。
    pub uri: String,
    #[serde(default)]
    pub group: String,
    /// 可选结构化 mihomo 节点对象（从 Clash YAML 解析时保留）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_config: Option<serde_json::Value>,
}

fn ipc_err(err: K30Error) -> String {
    serde_json::to_string(&err.to_value()).unwrap_or_else(|_| err.message)
}

/// 校验订阅链接：仅允许 `http://` / `https://`，拒绝 `file://`、空字符串与本机回环地址。
pub fn validate_subscription_url(raw: &str) -> Result<String, K30Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(K30Error::invalid_input("订阅地址不能为空"));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| K30Error::invalid_input("订阅地址格式无效"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return Err(K30Error::invalid_input("订阅地址仅支持 http:// 或 https://")),
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| K30Error::invalid_input("订阅地址缺少主机名"))?;
    let host_lower = host.to_ascii_lowercase();
    if host_lower == "localhost"
        || host_lower == "127.0.0.1"
        || host_lower == "::1"
        || host_lower == "[::1]"
    {
        return Err(K30Error::invalid_input("订阅地址不允许指向本机回环地址"));
    }
    Ok(trimmed.to_string())
}

/// 拉取远程 VPN / 机场订阅文本（不打印含 token 的完整 URL）。
pub async fn fetch_subscription_text(raw_url: &str) -> Result<String, K30Error> {
    let safe_url = validate_subscription_url(raw_url)?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(SUBSCRIPTION_TIMEOUT_SECS))
        .user_agent("clash-meta/1.18")
        .build()
        .map_err(|err| K30Error::network(format!("构建订阅请求客户端失败: {err}")))?;

    let resp = client
        .get(&safe_url)
        .send()
        .await
        .map_err(|_| K30Error::network("拉取 VPN 订阅失败，请检查网络或订阅链接是否有效"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(K30Error::http_status(
            status.as_u16(),
            format!("拉取 VPN 订阅返回异常状态码 HTTP {}", status.as_u16()),
        ));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|_| K30Error::network("读取 VPN 订阅响应内容失败"))?;
    if bytes.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(K30Error::invalid_response("VPN 订阅内容超过 4 MiB 上限"));
    }
    String::from_utf8(bytes.to_vec())
        .map_err(|_| K30Error::invalid_response("VPN 订阅响应不是有效的 UTF-8 文本"))
}

pub(crate) fn list_vpn_nodes_in(ctx: &AppContext) -> Result<Vec<K30VpnNode>, K30Error> {
    let guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_ref()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
    Ok(state.k30_vpn_nodes.clone())
}

pub(crate) fn save_vpn_nodes_in(
    ctx: &AppContext,
    incoming: Vec<K30VpnNode>,
) -> Result<Vec<K30VpnNode>, K30Error> {
    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let mut next_nodes = state.k30_vpn_nodes.clone();
    for mut node in incoming {
        node.name = node.name.trim().to_string();
        node.protocol = node.protocol.trim().to_ascii_lowercase();
        node.uri = node.uri.trim().to_string();
        node.group = node.group.trim().to_string();
        if node.id.trim().is_empty() || node.name.is_empty() || node.uri.is_empty() {
            continue;
        }
        if let Some(pos) = next_nodes
            .iter()
            .position(|existing| existing.id == node.id || existing.uri == node.uri)
        {
            next_nodes[pos] = node;
        } else {
            next_nodes.push(node);
        }
    }

    let mut next_state = state.clone();
    next_state.k30_vpn_nodes = next_nodes.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 VPN 节点失败: {err}")))?;
    *state = next_state;
    Ok(next_nodes)
}

pub(crate) fn delete_vpn_node_in(
    ctx: &AppContext,
    node_id: &str,
) -> Result<Vec<K30VpnNode>, K30Error> {
    let target = node_id.trim();
    if target.is_empty() {
        return Err(K30Error::invalid_input("node_id 不能为空"));
    }
    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let next_nodes: Vec<K30VpnNode> = state
        .k30_vpn_nodes
        .iter()
        .filter(|n| n.id != target)
        .cloned()
        .collect();
    let mut next_state = state.clone();
    next_state.k30_vpn_nodes = next_nodes.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 VPN 节点失败: {err}")))?;
    *state = next_state;
    Ok(next_nodes)
}

#[tauri::command]
pub async fn k30_fetch_subscription(url: String) -> Result<String, String> {
    fetch_subscription_text(&url).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_list_vpn_nodes(ctx: State<'_, AppContext>) -> Result<Vec<K30VpnNode>, String> {
    list_vpn_nodes_in(&ctx).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_save_vpn_nodes(
    ctx: State<'_, AppContext>,
    nodes: Vec<K30VpnNode>,
) -> Result<Vec<K30VpnNode>, String> {
    save_vpn_nodes_in(&ctx, nodes).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_delete_vpn_node(
    ctx: State<'_, AppContext>,
    node_id: String,
) -> Result<Vec<K30VpnNode>, String> {
    delete_vpn_node_in(&ctx, &node_id).map_err(ipc_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_subscription_url_accepts_https_and_rejects_unsafe() {
        assert!(validate_subscription_url("https://sub.example.com/api?token=abc").is_ok());
        assert!(validate_subscription_url("http://sub.example.com/link").is_ok());
        assert!(validate_subscription_url("").is_err());
        assert!(validate_subscription_url("file:///etc/passwd").is_err());
        assert!(validate_subscription_url("ftp://example.com/sub").is_err());
        assert!(validate_subscription_url("http://127.0.0.1:8080/sub").is_err());
        assert!(validate_subscription_url("http://localhost/sub").is_err());
    }
}
