//! VPN / 机场订阅拉取、多订阅管理、TCP 延迟测速与全局默认云手机节点持久化。
//! 所有节点 URI 与订阅地址均加密保存于 `PersistedState`，严禁写入日志。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::Url;
use serde::{Deserialize, Serialize};
use tauri::State;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::models::K30Error;
use crate::storage::save_state;
use crate::AppContext;

const MAX_SUBSCRIPTION_BYTES: usize = 4 * 1024 * 1024;
const SUBSCRIPTION_TIMEOUT_SECS: u64 = 15;
const TCP_PROBE_TIMEOUT_MS: u64 = 4000;
const TCP_PROBE_CONCURRENCY: usize = 12;

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 本地加密存储的 VPN / 节点条目。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K30VpnNode {
    pub id: String,
    pub name: String,
    /// `vless` | `vmess` | `shadowsocks` | `ssr` | `trojan` | `hysteria2` | `anytls` | `socks5` | `http`
    pub protocol: String,
    /// 原始节点 URI（持久化于加密 `state.json`，严禁写入日志）。
    pub uri: String,
    #[serde(default)]
    pub group: String,
    /// 所属订阅 ID（空字符串表示手动粘贴/旧数据）。
    #[serde(default)]
    pub subscription_id: String,
    /// 所属订阅显示名（便于快速展示）。
    #[serde(default)]
    pub subscription_name: String,
    /// 解析出的服务器主机名或 IP（用于 TCP 测速与简洁展示）。
    #[serde(default)]
    pub server: String,
    /// 解析出的端口（0 表示未提取到）。
    #[serde(default)]
    pub port: u16,
    /// 最近一次 TCP 建连延迟（毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    /// 最近一次测速时间戳（Unix 秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_checked_at: Option<u64>,
    /// 最近一次测速失败原因（不含凭据）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_error: Option<String>,
    /// 是否为机场信息伪节点（剩余流量、套餐到期、官网提示等）。
    #[serde(default)]
    pub is_info: bool,
    /// 可选结构化 mihomo 节点对象（从 Clash YAML 解析时保留）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_config: Option<serde_json::Value>,
}

/// 订阅来源元数据（支持多条订阅独立展示、刷新与删除）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K30VpnSubscription {
    pub id: String,
    pub name: String,
    /// 可选远程订阅 URL（加密落盘，严禁写入日志）。
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub node_count: usize,
    /// 从 `Subscription-Userinfo` 响应头或信息伪节点提取的流量/到期摘要。
    #[serde(default)]
    pub traffic_info: String,
}

/// 远程订阅拉取结果（含 `Subscription-Userinfo` 响应头）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionFetchResult {
    pub content: String,
    #[serde(default)]
    pub userinfo: String,
    #[serde(default)]
    pub content_type: String,
    /// True when fetched through a configured Relay tunnel (no system VPN dependency).
    #[serde(default)]
    pub via_relay: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_name: Option<String>,
}

/// 云手机全局默认出口节点引用。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct K30GlobalDefaultProxy {
    /// `proxy`（Xiya 代理池）| `vpn`（VPN 订阅节点库）
    pub source: String,
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transit_proxy_id: Option<String>,
}

/// 节点测速结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VpnProbeResult {
    pub node_id: String,
    pub latency_ms: Option<u64>,
    pub probe_error: Option<String>,
    pub last_checked_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSubscriptionResponse {
    pub subscriptions: Vec<K30VpnSubscription>,
    pub nodes: Vec<K30VpnNode>,
}

fn ipc_err(err: K30Error) -> String {
    serde_json::to_string(&err.to_value()).unwrap_or_else(|_| err.message)
}

/// 校验订阅链接：仅允许 `http://` / `https://`，拒绝 `file://`、空字符串、回环、未指定及链路本地地址（防 SSRF）。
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
    let host_lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if host_lower == "localhost" || host_lower.ends_with(".localhost") {
        return Err(K30Error::invalid_input("订阅地址不允许指向本机回环地址"));
    }
    if let Ok(ip) = host_lower.parse::<std::net::IpAddr>() {
        let forbidden = match ip {
            std::net::IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_unspecified() || v4.is_link_local()
            }
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_unicast_link_local()
                    || v6
                        .to_ipv4_mapped()
                        .map(|v4| v4.is_loopback() || v4.is_unspecified() || v4.is_link_local())
                        .unwrap_or(false)
            }
        };
        if forbidden {
            return Err(K30Error::invalid_input(
                "订阅地址不允许指向回环、未指定或链路本地元数据地址",
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// 拉取远程 VPN / 机场订阅文本及 `Subscription-Userinfo` 响应头（不打印含 token 的完整 URL，且逐跳校验重定向）。
pub async fn fetch_subscription_meta(raw_url: &str) -> Result<SubscriptionFetchResult, K30Error> {
    fetch_subscription_meta_with_proxy(raw_url, None, None).await
}

/// Fetch subscription metadata, optionally through a configured Xiya Relay proxy.
/// When `proxy` contains a Relay config, a temporary sing-box tunnel is used and
/// dropped before returning; failures never fall back to a direct connection.
pub async fn fetch_subscription_meta_with_proxy(
    raw_url: &str,
    proxy: Option<&crate::models::ProxyConfig>,
    data_dir: Option<&std::path::Path>,
) -> Result<SubscriptionFetchResult, K30Error> {
    let safe_url = validate_subscription_url(raw_url)?;
    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("VPN 订阅重定向次数超过上限");
        }
        if let Err(err) = validate_subscription_url(attempt.url().as_str()) {
            return attempt.error(err.message);
        }
        attempt.follow()
    });
    let mut _tunnel: Option<crate::relay_sidecar::RelayTunnel> = None;
    let mut via_relay = false;
    let mut relay_name = None;
    let mut builder = reqwest::Client::builder();
    if let Some(proxy) = proxy.filter(|proxy| proxy.relay.is_some()) {
        let dir = data_dir
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(crate::storage::resolve_data_dir);
        match crate::relay_sidecar::RelayTunnel::start_with_data_dir(proxy, &dir).await {
            Ok(tunnel) => {
                via_relay = true;
                relay_name = Some(tunnel.relay_name.clone());
                let url = format!("socks5h://127.0.0.1:{}", tunnel.port);
                let mut rq_proxy = reqwest::Proxy::all(&url)
                    .map_err(|_| K30Error::invalid_input("Relay 本地入口格式无效"))?;
                if !tunnel.username.is_empty() || !tunnel.password.is_empty() {
                    rq_proxy = rq_proxy.basic_auth(&tunnel.username, &tunnel.password);
                }
                builder = builder.proxy(rq_proxy);
                _tunnel = Some(tunnel);
            }
            Err(err) => {
                return Err(K30Error::network(format!(
                    "拉取订阅失败：Relay 隧道不可用（已 fail-close，未回退直连）: {}",
                    crate::logging::redact_text(&err)
                )));
            }
        }
    }
    let client = builder
        .timeout(Duration::from_secs(SUBSCRIPTION_TIMEOUT_SECS))
        .redirect(redirect_policy)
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

    let userinfo = resp
        .headers()
        .get("subscription-userinfo")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let bytes = resp
        .bytes()
        .await
        .map_err(|_| K30Error::network("读取 VPN 订阅响应内容失败"))?;
    if bytes.len() > MAX_SUBSCRIPTION_BYTES {
        return Err(K30Error::invalid_response("VPN 订阅内容超过 4 MiB 上限"));
    }
    let content = String::from_utf8(bytes.to_vec())
        .map_err(|_| K30Error::invalid_response("VPN 订阅响应不是有效的 UTF-8 文本"))?;
    Ok(SubscriptionFetchResult {
        content,
        userinfo,
        content_type,
        via_relay,
        relay_name,
    })
}

pub async fn fetch_subscription_text(raw_url: &str) -> Result<String, K30Error> {
    fetch_subscription_meta(raw_url).await.map(|r| r.content)
}

fn normalize_node(mut node: K30VpnNode) -> Option<K30VpnNode> {
    node.id = node.id.trim().to_string();
    node.name = node.name.trim().to_string();
    node.protocol = node.protocol.trim().to_ascii_lowercase();
    node.uri = node.uri.trim().to_string();
    node.group = node.group.trim().to_string();
    node.subscription_id = node.subscription_id.trim().to_string();
    node.subscription_name = node.subscription_name.trim().to_string();
    node.server = node.server.trim().to_string();
    if node.id.is_empty() || node.name.is_empty() || node.uri.is_empty() {
        return None;
    }
    Some(node)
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

pub(crate) fn list_vpn_subscriptions_in(
    ctx: &AppContext,
) -> Result<Vec<K30VpnSubscription>, K30Error> {
    let guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_ref()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
    Ok(state.k30_vpn_subscriptions.clone())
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
    for raw in incoming {
        let Some(node) = normalize_node(raw) else {
            continue;
        };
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

/// 保存或刷新一条订阅（仅替换该订阅自身节点，绝不影响其他订阅；未变更 URI 会保留历史延迟）。
pub(crate) fn save_vpn_subscription_in(
    ctx: &AppContext,
    mut subscription: K30VpnSubscription,
    incoming_nodes: Vec<K30VpnNode>,
) -> Result<SaveSubscriptionResponse, K30Error> {
    subscription.id = subscription.id.trim().to_string();
    subscription.name = subscription.name.trim().to_string();
    subscription.url = subscription.url.trim().to_string();
    if subscription.id.is_empty() {
        return Err(K30Error::invalid_input("订阅 ID 不能为空"));
    }
    if subscription.name.is_empty() {
        return Err(K30Error::invalid_input("订阅名称不能为空"));
    }
    if !subscription.url.is_empty() {
        subscription.url = validate_subscription_url(&subscription.url)?;
    }

    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    // 记录旧订阅内节点的历史测速结果，按 URI 继承
    let prev_probe_by_uri: HashMap<String, (Option<u64>, Option<u64>, Option<String>)> = state
        .k30_vpn_nodes
        .iter()
        .filter(|n| n.subscription_id == subscription.id)
        .map(|n| {
            (
                n.uri.clone(),
                (n.latency_ms, n.last_checked_at, n.probe_error.clone()),
            )
        })
        .collect();

    let mut retained: Vec<K30VpnNode> = state
        .k30_vpn_nodes
        .iter()
        .filter(|n| n.subscription_id != subscription.id)
        .cloned()
        .collect();

    let mut sub_nodes: Vec<K30VpnNode> = Vec::new();
    for mut raw in incoming_nodes {
        raw.subscription_id = subscription.id.clone();
        raw.subscription_name = subscription.name.clone();
        let Some(mut node) = normalize_node(raw) else {
            continue;
        };
        if node.latency_ms.is_none() {
            if let Some((lat, checked, err)) = prev_probe_by_uri.get(&node.uri) {
                node.latency_ms = *lat;
                node.last_checked_at = *checked;
                node.probe_error = err.clone();
            }
        }
        if !sub_nodes.iter().any(|existing| existing.uri == node.uri) {
            sub_nodes.push(node);
        }
    }

    subscription.node_count = sub_nodes.iter().filter(|n| !n.is_info).count();
    subscription.updated_at = now_unix_secs();
    retained.extend(sub_nodes);

    let mut next_subs = state.k30_vpn_subscriptions.clone();
    if let Some(pos) = next_subs.iter().position(|s| s.id == subscription.id) {
        next_subs[pos] = subscription;
    } else {
        next_subs.push(subscription);
    }

    let mut next_state = state.clone();
    next_state.k30_vpn_subscriptions = next_subs.clone();
    next_state.k30_vpn_nodes = retained.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 VPN 订阅失败: {err}")))?;
    *state = next_state;

    Ok(SaveSubscriptionResponse {
        subscriptions: next_subs,
        nodes: retained,
    })
}

pub(crate) fn delete_vpn_subscription_in(
    ctx: &AppContext,
    subscription_id: &str,
) -> Result<SaveSubscriptionResponse, K30Error> {
    let target = subscription_id.trim();
    if target.is_empty() {
        return Err(K30Error::invalid_input("subscription_id 不能为空"));
    }
    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let removed_ids: Vec<String> = state
        .k30_vpn_nodes
        .iter()
        .filter(|n| n.subscription_id == target)
        .map(|n| n.id.clone())
        .collect();
    let next_subs: Vec<K30VpnSubscription> = state
        .k30_vpn_subscriptions
        .iter()
        .filter(|s| s.id != target)
        .cloned()
        .collect();
    let next_nodes: Vec<K30VpnNode> = state
        .k30_vpn_nodes
        .iter()
        .filter(|n| n.subscription_id != target)
        .cloned()
        .collect();

    let mut next_default = state.k30_default_edge_proxy.clone();
    if let Some(ref def) = next_default {
        if def.source == "vpn" && removed_ids.contains(&def.id) {
            next_default = None;
        }
    }

    let mut next_state = state.clone();
    next_state.k30_vpn_subscriptions = next_subs.clone();
    next_state.k30_vpn_nodes = next_nodes.clone();
    next_state.k30_default_edge_proxy = next_default;
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("删除 VPN 订阅失败: {err}")))?;
    *state = next_state;

    Ok(SaveSubscriptionResponse {
        subscriptions: next_subs,
        nodes: next_nodes,
    })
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
    let mut next_subs = state.k30_vpn_subscriptions.clone();
    for sub in &mut next_subs {
        sub.node_count = next_nodes
            .iter()
            .filter(|n| n.subscription_id == sub.id && !n.is_info)
            .count();
    }
    let mut next_default = state.k30_default_edge_proxy.clone();
    if let Some(ref def) = next_default {
        if def.source == "vpn" && def.id == target {
            next_default = None;
        }
    }

    let mut next_state = state.clone();
    next_state.k30_vpn_nodes = next_nodes.clone();
    next_state.k30_vpn_subscriptions = next_subs;
    next_state.k30_default_edge_proxy = next_default;
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存 VPN 节点失败: {err}")))?;
    *state = next_state;
    Ok(next_nodes)
}

pub(crate) fn get_global_default_proxy_in(
    ctx: &AppContext,
) -> Result<Option<K30GlobalDefaultProxy>, K30Error> {
    let guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_ref()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
    Ok(state.k30_default_edge_proxy.clone())
}

pub(crate) fn set_global_default_proxy_in(
    ctx: &AppContext,
    next: Option<K30GlobalDefaultProxy>,
) -> Result<Option<K30GlobalDefaultProxy>, K30Error> {
    let cleaned = match next {
        Some(mut d) => {
            d.source = d.source.trim().to_ascii_lowercase();
            d.id = d.id.trim().to_string();
            d.label = d.label.trim().to_string();
            if d.source != "proxy" && d.source != "vpn" {
                return Err(K30Error::invalid_input("默认节点 source 仅支持 proxy 或 vpn"));
            }
            if d.id.is_empty() {
                return Err(K30Error::invalid_input("默认节点 ID 不能为空"));
            }
            Some(d)
        }
        None => None,
    };

    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;
    let mut next_state = state.clone();
    next_state.k30_default_edge_proxy = cleaned.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存全局默认节点失败: {err}")))?;
    *state = next_state;
    Ok(cleaned)
}

/// 从节点 URI 解析 `(host, port)` 用于 TCP 建连延迟测试（不回显凭据）。
pub fn extract_host_port_from_uri(uri: &str) -> Option<(String, u16)> {
    let trimmed = uri.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = match Url::parse(trimmed) {
        Ok(url) => url,
        Err(_) => return None,
    };
    let host = parsed.host_str()?.trim_matches(['[', ']']).to_string();
    let port = parsed.port_or_known_default()?;
    if host.is_empty() || port == 0 {
        return None;
    }
    Some((host, port))
}

async fn probe_tcp_target(host: String, port: u16, timeout_ms: u64) -> (Option<u64>, Option<String>) {
    let start = Instant::now();
    let target = (host.as_str(), port);
    match tokio::time::timeout(Duration::from_millis(timeout_ms), TcpStream::connect(target)).await {
        Ok(Ok(_stream)) => {
            let ms = start.elapsed().as_millis() as u64;
            (Some(ms.max(1)), None)
        }
        Ok(Err(err)) => (None, Some(format!("连接失败: {}", err.kind()))),
        Err(_) => (None, Some(format!("超时 ({timeout_ms}ms)"))),
    }
}

/// 并发 TCP 延迟测速（跳过信息伪节点），并将最新延迟写回加密存储。
pub async fn probe_vpn_nodes_in(
    ctx: &AppContext,
    node_ids: Option<Vec<String>>,
) -> Result<Vec<K30VpnNode>, K30Error> {
    let all_nodes = list_vpn_nodes_in(ctx)?;
    let filter_set: Option<Vec<String>> = node_ids.map(|ids| {
        ids.into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    });

    let targets: Vec<(String, String, u16)> = all_nodes
        .iter()
        .filter(|n| !n.is_info)
        .filter(|n| match &filter_set {
            Some(ids) if !ids.is_empty() => ids.contains(&n.id),
            _ => true,
        })
        .filter_map(|n| {
            if !n.server.is_empty() && n.port > 0 {
                Some((n.id.clone(), n.server.clone(), n.port))
            } else {
                extract_host_port_from_uri(&n.uri).map(|(h, p)| (n.id.clone(), h, p))
            }
        })
        .collect();

    let sem = Arc::new(Semaphore::new(TCP_PROBE_CONCURRENCY));
    let mut join_set = JoinSet::new();
    for (node_id, host, port) in targets {
        let permit_sem = Arc::clone(&sem);
        join_set.spawn(async move {
            let _permit = permit_sem.acquire_owned().await;
            let (latency_ms, probe_error) =
                probe_tcp_target(host, port, TCP_PROBE_TIMEOUT_MS).await;
            VpnProbeResult {
                node_id,
                latency_ms,
                probe_error,
                last_checked_at: now_unix_secs(),
            }
        });
    }

    let mut results: HashMap<String, VpnProbeResult> = HashMap::new();
    while let Some(joined) = join_set.join_next().await {
        if let Ok(res) = joined {
            results.insert(res.node_id.clone(), res);
        }
    }

    let mut guard = ctx
        .persisted
        .lock()
        .map_err(|_| K30Error::storage("状态锁不可用"))?;
    let state = guard
        .as_mut()
        .map_err(|err| K30Error::storage(format!("本地状态不可用: {err}")))?;

    let mut next_nodes = state.k30_vpn_nodes.clone();
    for node in &mut next_nodes {
        if let Some(res) = results.get(&node.id) {
            node.latency_ms = res.latency_ms;
            node.probe_error = res.probe_error.clone();
            node.last_checked_at = Some(res.last_checked_at);
        }
    }

    let mut next_state = state.clone();
    next_state.k30_vpn_nodes = next_nodes.clone();
    save_state(&ctx.data_dir, &next_state)
        .map_err(|err| K30Error::storage(format!("保存测速结果失败: {err}")))?;
    *state = next_state;
    Ok(next_nodes)
}

#[tauri::command]
pub async fn k30_fetch_subscription(
    ctx: State<'_, AppContext>,
    url: String,
    proxy_id: Option<String>,
) -> Result<String, String> {
    let proxy = lookup_fetch_proxy_in(&ctx, proxy_id.as_deref()).map_err(ipc_err)?;
    let meta = fetch_subscription_meta_with_proxy(&url, proxy.as_ref(), Some(&ctx.data_dir))
        .await
        .map_err(ipc_err)?;
    Ok(meta.content)
}

#[tauri::command]
pub async fn k30_fetch_subscription_meta(
    ctx: State<'_, AppContext>,
    url: String,
    proxy_id: Option<String>,
) -> Result<SubscriptionFetchResult, String> {
    let proxy = lookup_fetch_proxy_in(&ctx, proxy_id.as_deref()).map_err(ipc_err)?;
    fetch_subscription_meta_with_proxy(&url, proxy.as_ref(), Some(&ctx.data_dir))
        .await
        .map_err(ipc_err)
}

fn lookup_fetch_proxy_in(
    ctx: &AppContext,
    proxy_id: Option<&str>,
) -> Result<Option<crate::models::ProxyConfig>, K30Error> {
    let Some(proxy_id) = proxy_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let proxy = ctx
        .read(|state| {
            state
                .proxies
                .iter()
                .find(|proxy| proxy.id == proxy_id)
                .cloned()
                .ok_or_else(|| format!("未找到代理节点: {proxy_id}"))
        })
        .map_err(K30Error::storage)?;
    if proxy.relay.is_none() {
        return Err(K30Error::invalid_input(
            "订阅经 Relay 拉取需要选择已配置 Relay 的代理节点",
        ));
    }
    Ok(Some(proxy))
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

#[tauri::command]
pub async fn k30_list_vpn_subscriptions(
    ctx: State<'_, AppContext>,
) -> Result<Vec<K30VpnSubscription>, String> {
    list_vpn_subscriptions_in(&ctx).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_save_vpn_subscription(
    ctx: State<'_, AppContext>,
    subscription: K30VpnSubscription,
    nodes: Vec<K30VpnNode>,
) -> Result<SaveSubscriptionResponse, String> {
    save_vpn_subscription_in(&ctx, subscription, nodes).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_delete_vpn_subscription(
    ctx: State<'_, AppContext>,
    subscription_id: String,
) -> Result<SaveSubscriptionResponse, String> {
    delete_vpn_subscription_in(&ctx, &subscription_id).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_test_vpn_nodes(
    ctx: State<'_, AppContext>,
    node_ids: Option<Vec<String>>,
) -> Result<Vec<K30VpnNode>, String> {
    probe_vpn_nodes_in(&ctx, node_ids).await.map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_get_global_default_proxy(
    ctx: State<'_, AppContext>,
) -> Result<Option<K30GlobalDefaultProxy>, String> {
    get_global_default_proxy_in(&ctx).map_err(ipc_err)
}

#[tauri::command]
pub async fn k30_set_global_default_proxy(
    ctx: State<'_, AppContext>,
    default_proxy: Option<K30GlobalDefaultProxy>,
) -> Result<Option<K30GlobalDefaultProxy>, String> {
    set_global_default_proxy_in(&ctx, default_proxy).map_err(ipc_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn validate_subscription_url_accepts_https_and_rejects_unsafe() {
        assert!(validate_subscription_url("https://sub.example.com/api?token=abc").is_ok());
        assert!(validate_subscription_url("http://sub.example.com/link").is_ok());
        assert!(validate_subscription_url("").is_err());
        assert!(validate_subscription_url("file:///etc/passwd").is_err());
        assert!(validate_subscription_url("ftp://example.com/sub").is_err());
        assert!(validate_subscription_url("http://127.0.0.1:8080/sub").is_err());
        assert!(validate_subscription_url("http://127.0.0.2/sub").is_err());
        assert!(validate_subscription_url("http://0.0.0.0:18910/sub").is_err());
        assert!(validate_subscription_url("http://[::ffff:127.0.0.1]:18910/sub").is_err());
        assert!(validate_subscription_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_subscription_url("http://localhost/sub").is_err());
        assert!(validate_subscription_url("http://sub.localhost/sub").is_err());
    }

    #[test]
    fn extract_host_port_handles_common_schemes() {
        assert_eq!(
            extract_host_port_from_uri("vless://uuid@edge.example.com:443?type=tcp#JP"),
            Some(("edge.example.com".to_string(), 443))
        );
        assert_eq!(
            extract_host_port_from_uri("socks5://user:pass@1.2.3.4:1080#SG"),
            Some(("1.2.3.4".to_string(), 1080))
        );
        assert_eq!(extract_host_port_from_uri("not-a-uri"), None);
    }

    #[tokio::test]
    async fn probe_tcp_target_measures_open_port_and_reports_closed() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let open_port = listener.local_addr().expect("addr").port();
        let accept_task = tokio::spawn(async move {
            let _ = listener.accept().await;
        });

        let (lat, err) = probe_tcp_target("127.0.0.1".to_string(), open_port, 1000).await;
        assert!(lat.is_some());
        assert!(err.is_none());
        let _ = accept_task.await;

        let closed_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind closed");
        let closed_port = closed_listener.local_addr().expect("addr").port();
        drop(closed_listener);
        let (lat2, err2) = probe_tcp_target("127.0.0.1".to_string(), closed_port, 600).await;
        assert!(lat2.is_none());
        assert!(err2.is_some());
    }
}
