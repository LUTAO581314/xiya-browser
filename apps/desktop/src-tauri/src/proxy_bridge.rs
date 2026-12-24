use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::time::timeout;

use crate::models::{GeoSourceVote, IpCheckResult, ProxyConfig};

const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(12);
const CLIENT_HEADER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BRIDGE_CONNECTIONS: usize = 256;
const MAX_HEADER_BYTES: u64 = 65536;

pub struct ProxyBridgeHandle {
    pub local_port: u16,
    pub upstream_failures: Arc<AtomicU32>,
    relay: Option<crate::relay_sidecar::RelayTunnel>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    cancel_tx: Option<watch::Sender<bool>>,
}

impl ProxyBridgeHandle {
    pub fn upstream_failure_count(&self) -> u32 {
        self.upstream_failures.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        if let Some(mut relay) = self.relay.take() {
            relay.stop();
        }
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for ProxyBridgeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(crate) fn is_forbidden_proxy_target(host: &str) -> bool {
    let bare = host.trim().trim_matches(['[', ']']).trim_end_matches('.');
    if bare.is_empty() {
        return true;
    }
    let lower = bare.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower == "ip6-localhost" {
        return true;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback() || v4.is_unspecified() || v4.is_link_local()
            }
            IpAddr::V6(v6) => {
                if let Some(mapped) = v6.to_ipv4_mapped() {
                    return mapped.is_loopback() || mapped.is_unspecified() || mapped.is_link_local();
                }
                let segs = v6.segments();
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
            }
        };
    }
    false
}

pub async fn start_proxy_bridge(proxy: ProxyConfig) -> Result<ProxyBridgeHandle, String> {
    if proxy.relay.is_some() {
        let tunnel = crate::relay_sidecar::RelayTunnel::start(&proxy)
            .await
            .map_err(|err| {
                crate::logging::warn(
                    "proxy_bridge",
                    "relay_start_failed",
                    serde_json::json!({"proxyId": proxy.id, "error": crate::logging::redact_text(&err)}),
                );
                err
            })?;
        let alive = Arc::clone(&tunnel.alive);
        let synthetic = ProxyConfig {
            id: proxy.id.clone(),
            label: proxy.label.clone(),
            proxy_type: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: tunnel.port,
            username: tunnel.username.clone(),
            password: tunnel.password.clone(),
            expected_country: proxy.expected_country.clone(),
            last_check: None,
            relay: None,
        };
        let mut handle =
            start_proxy_bridge_with_policy(synthetic, false, Some(alive)).await?;
        handle.relay = Some(tunnel);
        crate::logging::info(
            "proxy_bridge",
            "relay_bridge_started",
            serde_json::json!({"proxyId": proxy.id, "localPort": handle.local_port}),
        );
        return Ok(handle);
    }
    start_proxy_bridge_with_policy(proxy, false, None).await
}

async fn start_proxy_bridge_with_policy(
    proxy: ProxyConfig,
    allow_loopback_target: bool,
    upstream_ok: Option<Arc<AtomicBool>>,
) -> Result<ProxyBridgeHandle, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("绑定本地代理桥端口失败: {e}"))?;
    let local_port = listener
        .local_addr()
        .map_err(|e| format!("读取本地代理桥端口失败: {e}"))?
        .port();

    let upstream_failures = Arc::new(AtomicU32::new(0));
    let failures_loop = Arc::clone(&upstream_failures);
    let conn_semaphore = Arc::new(Semaphore::new(MAX_BRIDGE_CONNECTIONS));
    let (tx, mut rx) = oneshot::channel::<()>();
    let (cancel_tx, cancel_rx) = watch::channel(false);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut rx => {
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _peer)) => {
                            let Ok(permit) = Arc::clone(&conn_semaphore).try_acquire_owned() else {
                                drop(stream);
                                continue;
                            };
                            let cfg = proxy.clone();
                            let failures = Arc::clone(&failures_loop);
                            let upstream_ok = upstream_ok.clone();
                            let mut conn_cancel = cancel_rx.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                tokio::select! {
                                    _ = handle_client_connection(stream, cfg, failures, allow_loopback_target, upstream_ok) => {}
                                    _ = async {
                                        loop {
                                            if *conn_cancel.borrow() || conn_cancel.changed().await.is_err() {
                                                break;
                                            }
                                        }
                                    } => {}
                                }
                            });
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });

    Ok(ProxyBridgeHandle {
        local_port,
        upstream_failures,
        relay: None,
        shutdown_tx: Some(tx),
        cancel_tx: Some(cancel_tx),
    })
}

async fn read_until_header_end(stream: &mut TcpStream) -> Result<(Vec<u8>, usize), String> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok((buf, pos + 4));
        }
        if buf.len() as u64 > MAX_HEADER_BYTES {
            return Err("HTTP 请求头过大".to_string());
        }
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| format!("读取浏览器代理请求失败: {e}"))?;
        if n == 0 {
            return Err("浏览器代理连接提前断开".to_string());
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

fn parse_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    let trimmed = authority.trim();
    if trimmed.starts_with('[') {
        if let Some(end) = trimmed.find(']') {
            let host = trimmed[1..end].to_string();
            let rest = &trimmed[end + 1..];
            let port = if let Some(p) = rest.strip_prefix(':') {
                p.parse::<u16>()
                    .map_err(|_| format!("无效端口: {authority}"))?
            } else {
                default_port
            };
            return Ok((host, port));
        }
    }
    if let Some((h, p)) = trimmed.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Ok((h.to_string(), port));
        }
    }
    Ok((trimmed.to_string(), default_port))
}

fn format_authority(host: &str, port: u16) -> String {
    let host = host.trim_matches(['[', ']']);
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

async fn connect_socks5(
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    timeout(
        UPSTREAM_TIMEOUT,
        negotiate_socks5(proxy, target_host, target_port),
    )
    .await
    .map_err(|_| format!("连接上游 SOCKS5 ({}:{}) 超时", proxy.host, proxy.port))?
}

async fn negotiate_socks5(
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<TcpStream, String> {
    let endpoint = (proxy.host.trim_matches(['[', ']']), proxy.port);
    let mut stream = TcpStream::connect(endpoint)
        .await
        .map_err(|e| format!("连接上游 SOCKS5 ({}:{}) 失败: {e}", proxy.host, proxy.port))?;

    let has_auth = !proxy.username.is_empty() || !proxy.password.is_empty();
    if has_auth {
        stream
            .write_all(&[0x05, 0x02, 0x00, 0x02])
            .await
            .map_err(|e| format!("SOCKS5 握手发送失败: {e}"))?;
    } else {
        stream
            .write_all(&[0x05, 0x01, 0x00])
            .await
            .map_err(|e| format!("SOCKS5 握手发送失败: {e}"))?;
    }

    let mut method_resp = [0u8; 2];
    stream
        .read_exact(&mut method_resp)
        .await
        .map_err(|e| format!("读取 SOCKS5 握手响应失败: {e}"))?;
    if method_resp[0] != 0x05 {
        return Err(format!("无效 SOCKS5 版本响应: {}", method_resp[0]));
    }

    match method_resp[1] {
        0x00 => {}
        0x02 => {
            let u_bytes = proxy.username.as_bytes();
            let p_bytes = proxy.password.as_bytes();
            if u_bytes.len() > 255 || p_bytes.len() > 255 {
                return Err("SOCKS5 用户名或密码超过 255 字节".to_string());
            }
            let mut auth_pkt = Vec::with_capacity(3 + u_bytes.len() + p_bytes.len());
            auth_pkt.push(0x01);
            auth_pkt.push(u_bytes.len() as u8);
            auth_pkt.extend_from_slice(u_bytes);
            auth_pkt.push(p_bytes.len() as u8);
            auth_pkt.extend_from_slice(p_bytes);
            stream
                .write_all(&auth_pkt)
                .await
                .map_err(|e| format!("发送 SOCKS5 鉴权失败: {e}"))?;
            let mut auth_resp = [0u8; 2];
            stream
                .read_exact(&mut auth_resp)
                .await
                .map_err(|e| format!("读取 SOCKS5 鉴权响应失败: {e}"))?;
            if auth_resp[1] != 0x00 {
                return Err("上游 SOCKS5 用户名或密码认证被拒绝".to_string());
            }
        }
        other => {
            return Err(format!("上游 SOCKS5 不支持选定的认证方式: {other}"));
        }
    }

    let mut req = Vec::with_capacity(32);
    req.push(0x05); // VER
    req.push(0x01); // CONNECT
    req.push(0x00); // RSV
    if let Ok(ip) = target_host.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            IpAddr::V6(v6) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
        }
    } else {
        let h_bytes = target_host.as_bytes();
        if h_bytes.len() > 255 {
            return Err("目标域名超过 255 字节".to_string());
        }
        req.push(0x03);
        req.push(h_bytes.len() as u8);
        req.extend_from_slice(h_bytes);
    }
    req.extend_from_slice(&target_port.to_be_bytes());

    stream
        .write_all(&req)
        .await
        .map_err(|e| format!("发送 SOCKS5 CONNECT 请求失败: {e}"))?;

    let mut rep_hdr = [0u8; 4];
    stream
        .read_exact(&mut rep_hdr)
        .await
        .map_err(|e| format!("读取 SOCKS5 CONNECT 响应失败: {e}"))?;
    if rep_hdr[0] != 0x05 || rep_hdr[2] != 0x00 {
        return Err("上游 SOCKS5 CONNECT 响应格式异常".to_string());
    }
    if rep_hdr[1] != 0x00 {
        return Err(format!("上游 SOCKS5 连接目标失败，状态码: {}", rep_hdr[1]));
    }
    match rep_hdr[3] {
        0x01 => {
            let mut skip = [0u8; 6];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("读取 SOCKS5 IPv4 地址失败: {e}"))?;
        }
        0x04 => {
            let mut skip = [0u8; 18];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("读取 SOCKS5 IPv6 地址失败: {e}"))?;
        }
        0x03 => {
            let mut dlen = [0u8; 1];
            stream
                .read_exact(&mut dlen)
                .await
                .map_err(|e| format!("读取 SOCKS5 域名长度失败: {e}"))?;
            let mut skip = vec![0u8; dlen[0] as usize + 2];
            stream
                .read_exact(&mut skip)
                .await
                .map_err(|e| format!("读取 SOCKS5 域名地址失败: {e}"))?;
        }
        _ => return Err("上游 SOCKS5 CONNECT 返回未知地址类型".to_string()),
    }

    Ok(stream)
}

async fn connect_http_proxy(proxy: &ProxyConfig) -> Result<TcpStream, String> {
    let endpoint = (proxy.host.trim_matches(['[', ']']), proxy.port);
    timeout(UPSTREAM_TIMEOUT, TcpStream::connect(endpoint))
        .await
        .map_err(|_| format!("连接上游 HTTP 代理 ({}:{}) 超时", proxy.host, proxy.port))?
        .map_err(|e| format!("连接上游 HTTP 代理 ({}:{}) 失败: {e}", proxy.host, proxy.port))
}

fn build_basic_auth_header(proxy: &ProxyConfig) -> Option<String> {
    if proxy.username.is_empty() && proxy.password.is_empty() {
        return None;
    }
    let raw = format!("{}:{}", proxy.username, proxy.password);
    Some(format!("Basic {}", BASE64.encode(raw.as_bytes())))
}

enum RequestBody {
    Empty,
    Fixed(u64),
    Chunked,
}

fn is_header_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b))
}

fn request_body<'a>(headers: impl Iterator<Item = &'a str>) -> Result<RequestBody, String> {
    let mut length = None;
    let mut chunked = false;
    for line in headers.take_while(|line| !line.is_empty()) {
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| "HTTP 请求头格式异常".to_string())?;
        if !is_header_name(name.as_bytes()) {
            return Err("HTTP 请求头字段名无效".to_string());
        }
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err("HTTP 内容长度无效".to_string());
            }
            let size = value.parse::<u64>().map_err(|_| "HTTP 内容长度无效")?;
            if length.replace(size).is_some() {
                return Err("HTTP 请求含重复的 Content-Length".to_string());
            }
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            let last_coding = value.rsplit(',').next().unwrap_or_default().trim();
            if chunked || !last_coding.eq_ignore_ascii_case("chunked") {
                return Err("HTTP 请求的传输编码无效".to_string());
            }
            chunked = true;
        }
    }
    match (length, chunked) {
        (Some(_), true) => Err("HTTP 请求含冲突的内容长度和传输编码".to_string()),
        (_, true) => Ok(RequestBody::Chunked),
        (Some(size), false) => Ok(RequestBody::Fixed(size)),
        (None, false) => Ok(RequestBody::Empty),
    }
}

async fn copy_body_bytes(
    reader: &mut (impl AsyncBufRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    size: u64,
) -> std::io::Result<()> {
    if tokio::io::copy(&mut reader.take(size), writer).await? != size {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "HTTP 请求体提前结束",
        ));
    }
    Ok(())
}

async fn read_chunk_line(
    reader: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<()> {
    line.clear();
    reader.take(MAX_HEADER_BYTES).read_until(b'\n', line).await?;
    if !line.ends_with(b"\r\n") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "HTTP 分块行格式异常",
        ));
    }
    Ok(())
}

async fn copy_request_body(
    reader: &mut (impl AsyncBufRead + Unpin),
    writer: &mut (impl AsyncWrite + Unpin),
    body: RequestBody,
) -> std::io::Result<()> {
    match body {
        RequestBody::Empty => return Ok(()),
        RequestBody::Fixed(size) => return copy_body_bytes(reader, writer, size).await,
        RequestBody::Chunked => {}
    }

    let mut line = Vec::new();
    loop {
        read_chunk_line(reader, &mut line).await?;
        let size_bytes = line[..line.len() - 2]
            .split(|byte| *byte == b';')
            .next()
            .unwrap_or_default();
        let size = std::str::from_utf8(size_bytes)
            .ok()
            .filter(|text| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .and_then(|text| u64::from_str_radix(text, 16).ok())
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "HTTP 分块长度无效"))?;
        writer.write_all(&line).await?;
        if size == 0 {
            break;
        }
        copy_body_bytes(reader, writer, size).await?;
        let mut separator = [0; 2];
        reader.read_exact(&mut separator).await?;
        if &separator != b"\r\n" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP 分块结束符无效",
            ));
        }
        writer.write_all(&separator).await?;
    }

    loop {
        read_chunk_line(reader, &mut line).await?;
        if line == b"\r\n" {
            return writer.write_all(&line).await;
        }
        let name = line.split(|byte| *byte == b':').next().unwrap_or_default();
        if !line.contains(&b':') || !is_header_name(name) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP 分块尾部字段无效",
            ));
        }
        writer.write_all(&line).await?;
    }
}

async fn relay_http_exchange(
    client: &mut TcpStream,
    upstream: &mut TcpStream,
    remaining: &[u8],
    body: RequestBody,
) -> std::io::Result<()> {
    let _ = client.set_nodelay(true);
    let _ = upstream.set_nodelay(true);
    let (client_reader, mut client_writer) = client.split();
    let (mut upstream_reader, mut upstream_writer) = upstream.split();
    let res = {
        let mut request = BufReader::new(remaining.chain(client_reader));
        // Only the framed body of the initial request may cross this origin tunnel.
        // Flush without sending an early TCP FIN because strict SOCKS5 / sing-box
        // relays may abort the response stream upon seeing client half-close.
        let upload = async {
            copy_request_body(&mut request, &mut upstream_writer, body).await?;
            upstream_writer.flush().await
        };
        let response = tokio::io::copy(&mut upstream_reader, &mut client_writer);
        tokio::pin!(response);
        tokio::select! {
            result = &mut response => result.map(|_| ()),
            result = upload => {
                result?;
                response.await.map(|_| ())
            }
        }
    };
    let _ = client_writer.shutdown().await;
    let _ = upstream_writer.shutdown().await;
    res
}

async fn write_kill_switch_502(
    client: &mut TcpStream,
    failures: &AtomicU32,
    detail: &str,
) {
    failures.fetch_add(1, Ordering::Relaxed);
    crate::logging::warn(
        "proxy_bridge",
        "kill_switch_502",
        serde_json::json!({"detail": crate::logging::redact_text(detail)}),
    );
    let body = format!("Xiya Proxy Kill-Switch engaged: {detail}");
    let resp = format!(
        "HTTP/1.1 502 Bad Gateway\r\nX-Xiya-Kill-Switch: engaged\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = client.write_all(resp.as_bytes()).await;
    let _ = client.shutdown().await;
}

async fn handle_client_connection(
    mut client: TcpStream,
    proxy: ProxyConfig,
    upstream_failures: Arc<AtomicU32>,
    allow_loopback_target: bool,
    upstream_ok: Option<Arc<AtomicBool>>,
) -> Result<(), String> {
    let (raw_buf, hdr_end) = timeout(CLIENT_HEADER_TIMEOUT, read_until_header_end(&mut client))
        .await
        .map_err(|_| "读取浏览器代理请求头超时".to_string())??;
    let header_str = String::from_utf8_lossy(&raw_buf[..hdr_end]);
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let version = parts.next().unwrap_or("HTTP/1.1");
    let remaining = &raw_buf[hdr_end..];

    let is_socks5 = proxy.proxy_type.eq_ignore_ascii_case("socks5");
    let relay_dead = || {
        upstream_ok
            .as_ref()
            .is_some_and(|flag| !flag.load(Ordering::Acquire))
    };

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = parse_host_port(target, 443)?;
        if !allow_loopback_target && is_forbidden_proxy_target(&host) {
            let err = format!("已拦截经代理访问本机/链路本地地址 ({host})");
            write_kill_switch_502(&mut client, &upstream_failures, &err).await;
            return Err(err);
        }
        if relay_dead() {
            let err = "Relay 隧道已断开，已阻止直连（kill-switch）".to_string();
            write_kill_switch_502(&mut client, &upstream_failures, &err).await;
            return Err(err);
        }
        if is_socks5 {
            let mut upstream = match connect_socks5(&proxy, &host, port).await {
                Ok(stream) => stream,
                Err(err) => {
                    write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                    return Err(err);
                }
            };
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .map_err(|e| format!("响应浏览器 CONNECT 失败: {e}"))?;
            if !remaining.is_empty() {
                upstream
                    .write_all(remaining)
                    .await
                    .map_err(|e| format!("转发初始数据失败: {e}"))?;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            return Ok(());
        } else {
            let mut upstream = match connect_http_proxy(&proxy).await {
                Ok(stream) => stream,
                Err(err) => {
                    write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                    return Err(err);
                }
            };
            let authority = format_authority(&host, port);
            let mut out = format!("CONNECT {authority} {version}\r\nHost: {authority}\r\n");
            if let Some(auth) = build_basic_auth_header(&proxy) {
                out.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
            }
            out.push_str("\r\n");
            if let Err(e) = upstream.write_all(out.as_bytes()).await {
                let err = format!("发送上游 HTTP CONNECT 失败: {e}");
                write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                return Err(err);
            }

            let (up_buf, up_end) = match timeout(UPSTREAM_TIMEOUT, read_until_header_end(&mut upstream))
                .await
            {
                Ok(Ok(res)) => res,
                Ok(Err(err)) => {
                    write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                    return Err(err);
                }
                Err(_) => {
                    let err = "等待上游 HTTP CONNECT 响应超时".to_string();
                    write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                    return Err(err);
                }
            };
            let up_hdr = String::from_utf8_lossy(&up_buf[..up_end]);
            let status_ok = up_hdr
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                == Some("200");
            if !status_ok {
                let first_line = up_hdr.lines().next().unwrap_or("HTTP Error");
                write_kill_switch_502(&mut client, &upstream_failures, first_line).await;
                return Err(format!("上游 HTTP 代理 CONNECT 失败: {first_line}"));
            }
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .map_err(|e| format!("返回 CONNECT 200 失败: {e}"))?;
            if up_buf.len() > up_end {
                client
                    .write_all(&up_buf[up_end..])
                    .await
                    .map_err(|e| format!("写回上游残余字节失败: {e}"))?;
            }
            if !remaining.is_empty() {
                upstream
                    .write_all(remaining)
                    .await
                    .map_err(|e| format!("转发浏览器残余字节失败: {e}"))?;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            return Ok(());
        }
    }

    // Plain HTTP proxy request (e.g. GET http://example.com/path HTTP/1.1)
    let url = reqwest::Url::parse(target).map_err(|_| "明文 HTTP 请求地址无效")?;
    if url.scheme() != "http" || !url.username().is_empty() || url.password().is_some() {
        return Err("代理请求需要使用无用户凭据的 HTTP 地址".to_string());
    }
    let host = url.host_str().ok_or("明文 HTTP 请求缺少主机")?;
    if !allow_loopback_target && is_forbidden_proxy_target(host) {
        let err = format!("已拦截经代理访问本机/链路本地地址 ({host})");
        write_kill_switch_502(&mut client, &upstream_failures, &err).await;
        return Err(err);
    }
    if relay_dead() {
        let err = "Relay 隧道已断开，已阻止直连（kill-switch）".to_string();
        write_kill_switch_502(&mut client, &upstream_failures, &err).await;
        return Err(err);
    }
    if is_socks5 {
        let port = url.port_or_known_default().unwrap_or(80);
        let authority = url
            .port()
            .map_or_else(|| host.to_string(), |port| format_authority(host, port));
        let mut path = url.path().to_string();
        if let Some(query) = url.query() {
            path.push('?');
            path.push_str(query);
        }
        let body = request_body(lines.clone())?;
        let mut rebuilt =
            format!("{method} {path} {version}\r\nHost: {authority}\r\nConnection: close\r\n");
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let name = line.split_once(':').map_or("", |(name, _)| name.trim());
            if ["Host", "Connection", "Proxy-Connection", "Proxy-Authorization", "Keep-Alive"]
                .iter()
                .any(|excluded| name.eq_ignore_ascii_case(excluded))
            {
                continue;
            }
            rebuilt.push_str(line);
            rebuilt.push_str("\r\n");
        }
        rebuilt.push_str("\r\n");
        let mut upstream = match connect_socks5(&proxy, host.trim_matches(['[', ']']), port).await {
            Ok(stream) => stream,
            Err(err) => {
                write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                return Err(err);
            }
        };
        if let Err(e) = upstream.write_all(rebuilt.as_bytes()).await {
            let err = format!("发送明文 HTTP 请求到 SOCKS5 失败: {e}");
            write_kill_switch_502(&mut client, &upstream_failures, &err).await;
            return Err(err);
        }
        relay_http_exchange(&mut client, &mut upstream, remaining, body)
            .await
            .map_err(|e| format!("转发明文 HTTP 请求失败: {e}"))
    } else {
        let mut upstream = match connect_http_proxy(&proxy).await {
            Ok(stream) => stream,
            Err(err) => {
                write_kill_switch_502(&mut client, &upstream_failures, &err).await;
                return Err(err);
            }
        };
        let body = request_body(lines.clone())?;
        let mut rebuilt = format!("{request_line}\r\nConnection: close\r\n");
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let name = line.split_once(':').map_or("", |(n, _)| n.trim());
            if [
                "Connection",
                "Proxy-Connection",
                "Proxy-Authorization",
                "Keep-Alive",
            ]
            .iter()
            .any(|excluded| name.eq_ignore_ascii_case(excluded))
            {
                continue;
            }
            rebuilt.push_str(line);
            rebuilt.push_str("\r\n");
        }
        if let Some(auth) = build_basic_auth_header(&proxy) {
            rebuilt.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
        }
        rebuilt.push_str("\r\n");
        if let Err(e) = upstream.write_all(rebuilt.as_bytes()).await {
            let err = format!("转发请求到上游 HTTP 代理失败: {e}");
            write_kill_switch_502(&mut client, &upstream_failures, &err).await;
            return Err(err);
        }
        relay_http_exchange(&mut client, &mut upstream, remaining, body)
            .await
            .map_err(|e| format!("转发请求体失败: {e}"))
    }
}

const GEO_PROVIDERS: [(&str, &str); 6] = [
    ("ipwho.is", "https://ipwho.is/"),
    (
        "ip-api.com",
        "http://ip-api.com/json/?fields=status,countryCode,timezone,lat,lon,query",
    ),
    ("ipinfo.io", "https://ipinfo.io/json"),
    ("geojs.io", "https://get.geojs.io/v1/ip/geo.json"),
    ("ipquery.io", "https://api.ipquery.io/?format=json"),
    ("country.is", "https://api.country.is/"),
];

#[derive(Debug, Clone)]
pub(crate) struct ProviderHit {
    pub name: &'static str,
    pub ip: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub latency_ms: u64,
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn norm_country(raw: Option<&str>) -> Option<String> {
    raw.map(|c| c.trim().to_ascii_uppercase())
        .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()))
}

fn norm_tz(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(crate::launcher::canonicalize_iana_timezone)
        .filter(|t| !t.is_empty())
}

fn json_f64(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

pub(crate) fn parse_provider(name: &'static str, v: &Value) -> Option<ProviderHit> {
    let (ip, country, timezone, lat, lon) = match name {
        "ipwho.is" => {
            if v.get("success").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            (
                non_empty_str(v.get("ip")),
                norm_country(v.get("country_code").and_then(Value::as_str)),
                norm_tz(v.pointer("/timezone/id").and_then(Value::as_str)),
                v.get("latitude").and_then(json_f64),
                v.get("longitude").and_then(json_f64),
            )
        }
        "ip-api.com" => {
            if v.get("status").and_then(Value::as_str) != Some("success") {
                return None;
            }
            (
                non_empty_str(v.get("query")),
                norm_country(v.get("countryCode").and_then(Value::as_str)),
                norm_tz(v.get("timezone").and_then(Value::as_str)),
                v.get("lat").and_then(json_f64),
                v.get("lon").and_then(json_f64),
            )
        }
        "ipinfo.io" => {
            let (lat, lon) = non_empty_str(v.get("loc"))
                .and_then(|loc| {
                    let (a, b) = loc.split_once(',')?;
                    let lat = a.trim().parse::<f64>().ok().filter(|n| n.is_finite())?;
                    let lon = b.trim().parse::<f64>().ok().filter(|n| n.is_finite())?;
                    Some((lat, lon))
                })
                .map_or((None, None), |(a, b)| (Some(a), Some(b)));
            (
                non_empty_str(v.get("ip")),
                norm_country(v.get("country").and_then(Value::as_str)),
                norm_tz(v.get("timezone").and_then(Value::as_str)),
                lat,
                lon,
            )
        }
        "geojs.io" => (
            non_empty_str(v.get("ip")),
            norm_country(v.get("country_code").and_then(Value::as_str)),
            norm_tz(v.get("timezone").and_then(Value::as_str)),
            v.get("latitude").and_then(json_f64),
            v.get("longitude").and_then(json_f64),
        ),
        "ipquery.io" => (
            non_empty_str(v.get("ip")),
            norm_country(v.pointer("/location/country_code").and_then(Value::as_str)),
            norm_tz(v.pointer("/location/timezone").and_then(Value::as_str)),
            v.pointer("/location/latitude").and_then(json_f64),
            v.pointer("/location/longitude").and_then(json_f64),
        ),
        "country.is" => (
            non_empty_str(v.get("ip")),
            norm_country(v.get("country").and_then(Value::as_str)),
            None,
            None,
            None,
        ),
        _ => return None,
    };

    if ip.is_none() && country.is_none() {
        return None;
    }

    Some(ProviderHit {
        name,
        ip,
        country,
        timezone,
        lat,
        lon,
        latency_ms: 0,
    })
}

pub(crate) fn aggregate_geo_hits(
    hits: &[ProviderHit],
    expected_country: &str,
    checked_at: &str,
) -> Option<IpCheckResult> {
    if hits.is_empty() {
        return None;
    }

    // Group votes by country in provider order to preserve stable tie-breaking and breakdown formatting.
    let mut country_groups: Vec<(String, Vec<&'static str>)> = Vec::new();
    for h in hits {
        if let Some(ref cc) = h.country {
            if let Some((_, names)) = country_groups.iter_mut().find(|(k, _)| k == cc) {
                names.push(h.name);
            } else {
                country_groups.push((cc.clone(), vec![h.name]));
            }
        }
    }

    let expected_norm = norm_country(Some(expected_country));
    let winner_country = if country_groups.is_empty() {
        None
    } else {
        let max_votes = country_groups.iter().map(|(_, n)| n.len()).max().unwrap_or(0);
        let tied: Vec<&str> = country_groups
            .iter()
            .filter(|(_, n)| n.len() == max_votes)
            .map(|(cc, _)| cc.as_str())
            .collect();
        if let Some(ref exp) = expected_norm {
            if tied.iter().any(|&c| c == exp) {
                Some(exp.clone())
            } else {
                Some(tied[0].to_string())
            }
        } else {
            Some(tied[0].to_string())
        }
    };

    // Tally canonical timezones among hits matching the winning country (or all hits if no country).
    let mut tz_counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (idx, h) in hits.iter().enumerate() {
        let matches_winner = match (&winner_country, &h.country) {
            (Some(w), Some(c)) => w == c,
            (None, _) => true,
            _ => false,
        };
        if matches_winner {
            if let Some(ref tz) = h.timezone {
                tz_counts
                    .entry(tz.as_str())
                    .and_modify(|(cnt, _)| *cnt += 1)
                    .or_insert((1, idx));
            }
        }
    }
    let resolved_tz = tz_counts
        .into_iter()
        .max_by(|(tz_a, (ca, ia)), (tz_b, (cb, ib))| {
            ca.cmp(cb).then_with(|| ib.cmp(ia)).then_with(|| tz_a.cmp(tz_b))
        })
        .map(|(tz, _)| tz.to_string())
        .or_else(|| {
            winner_country
                .as_deref()
                .and_then(crate::launcher::country_to_timezone)
                .map(str::to_string)
        });

    // Majority exit IP + distinct IPs detection.
    let mut ip_counts: Vec<(String, usize)> = Vec::new();
    for h in hits {
        if let Some(ref ip) = h.ip {
            if let Some((_, cnt)) = ip_counts.iter_mut().find(|(k, _)| k == ip) {
                *cnt += 1;
            } else {
                ip_counts.push((ip.clone(), 1));
            }
        }
    }
    let exit_ip = ip_counts
        .iter()
        .enumerate()
        .max_by(|(ia, (_, ca)), (ib, (_, cb))| ca.cmp(cb).then_with(|| ib.cmp(ia)))
        .map(|(_, (ip, _))| ip.clone());

    let coords = hits
        .iter()
        .filter(|h| winner_country.as_ref().is_none_or(|w| h.country.as_ref() == Some(w)))
        .find_map(|h| h.lat.zip(h.lon))
        .or_else(|| hits.iter().find_map(|h| h.lat.zip(h.lon)));
    let (latitude, longitude) = coords.map_or((None, None), |(a, b)| (Some(a), Some(b)));

    let latency_ms = hits.iter().map(|h| h.latency_ms).min().unwrap_or(0);

    let sources: Vec<GeoSourceVote> = hits
        .iter()
        .map(|h| GeoSourceVote {
            name: h.name.to_string(),
            ip: h.ip.clone(),
            country: h.country.clone(),
            timezone: h.timezone.clone(),
        })
        .collect();

    let geo_conflict = country_groups.len() > 1;
    let ip_conflict = ip_counts.len() > 1;
    let mut notes = Vec::new();
    if geo_conflict {
        let mut sorted_groups = country_groups;
        sorted_groups.sort_by_key(|group| std::cmp::Reverse(group.1.len()));
        let breakdown = sorted_groups
            .iter()
            .map(|(cc, names)| format!("{cc}×{}（{}）", names.len(), names.join("、")))
            .collect::<Vec<_>>()
            .join(" / ");
        let aligned_desc = match (&winner_country, &resolved_tz) {
            (Some(cc), Some(tz)) => format!("{cc} · {tz}"),
            (Some(cc), None) => cc.clone(),
            (None, Some(tz)) => tz.clone(),
            (None, None) => "默认配置".to_string(),
        };
        notes.push(format!(
            "出口 IP 在不同地理库中归属不一致：{breakdown}。已按多数结果对齐为 {aligned_desc}；若检测站（如 pingip.co）采用少数派库（例如 ipquery.io），仍会提示时区不符。此类 IP 多为非原生/跨区广播 IP，建议更换原生 IP。"
        ));
    }
    if ip_conflict {
        notes.push("各检测源看到的出口 IP 不一致（疑似轮换代理），时区与指纹可能随 IP 变化失配。".to_string());
    }
    let geo_note = if notes.is_empty() {
        None
    } else {
        Some(notes.join(" "))
    };

    let sources_count = sources.len() as u32;
    let geo_confidence = if geo_conflict {
        "conflict"
    } else if sources_count < GEO_PROVIDERS.len() as u32 {
        "partial"
    } else {
        "full"
    };
    Some(IpCheckResult {
        ok: true,
        exit_ip,
        country: winner_country,
        timezone: resolved_tz,
        latitude,
        longitude,
        latency_ms,
        checked_at: checked_at.to_string(),
        error: None,
        sources,
        geo_conflict,
        geo_note,
        via_relay: false,
        relay_name: None,
        sources_count,
        geo_confidence: geo_confidence.to_string(),
        conflicts: Vec::new(),
    })
}

const PROBE_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(10);
const PROBE_QUORUM_HITS: usize = 2;
const PROBE_SECOND_HIT_GRACE: Duration = Duration::from_millis(750);

type ProbeNegCache = Mutex<HashMap<String, (Instant, IpCheckResult)>>;

fn probe_neg_cache() -> &'static ProbeNegCache {
    static CACHE: OnceLock<ProbeNegCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn proxy_probe_cache_key(proxy: &ProxyConfig) -> String {
    let mut hasher = Sha256::new();
    hasher.update(proxy.proxy_type.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"\0");
    hasher.update(proxy.host.trim().to_ascii_lowercase().as_bytes());
    hasher.update(b"\0");
    hasher.update(proxy.port.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(proxy.username.as_bytes());
    hasher.update(b"\0");
    hasher.update(proxy.password.as_bytes());
    hasher.update(b"\0");
    let relay_json = proxy
        .relay
        .as_ref()
        .and_then(|r| serde_json::to_vec(r).ok())
        .unwrap_or_default();
    hasher.update(&relay_json);
    hex::encode(hasher.finalize())
}

fn get_cached_negative_probe(key: &str, now: Instant) -> Option<IpCheckResult> {
    let mut cache = probe_neg_cache().lock().unwrap_or_else(|e| e.into_inner());
    let (stored_at, result) = cache.get(key)?;
    if now.duration_since(*stored_at) < PROBE_NEGATIVE_CACHE_TTL {
        return Some(result.clone());
    }
    cache.remove(key);
    None
}

fn store_negative_probe(key: String, result: IpCheckResult, now: Instant) {
    let mut cache = probe_neg_cache().lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() > 128 {
        cache.retain(|_, (stored_at, _)| now.duration_since(*stored_at) < PROBE_NEGATIVE_CACHE_TTL);
    }
    cache.insert(key, (now, result));
}

fn clear_negative_probe(key: &str) {
    let mut cache = probe_neg_cache().lock().unwrap_or_else(|e| e.into_inner());
    cache.remove(key);
}

pub async fn check_proxy_ip(proxy: &ProxyConfig) -> IpCheckResult {
    let data_dir = crate::storage::resolve_data_dir();
    check_proxy_ip_in_dir(proxy, &data_dir).await
}

pub async fn check_proxy_ip_in_dir(
    proxy: &ProxyConfig,
    data_dir: &std::path::Path,
) -> IpCheckResult {
    let started = Instant::now();
    let cache_key = proxy_probe_cache_key(proxy);
    if let Some(cached) = get_cached_negative_probe(&cache_key, started) {
        return cached;
    }
    let checked_at = chrono::Utc::now().to_rfc3339();
    let mut _tunnel: Option<crate::relay_sidecar::RelayTunnel> = None;
    let mut via_relay = false;
    let mut relay_name: Option<String> = None;
    let (proxy_url, auth_user, auth_pass) = if proxy.relay.is_some() {
        match crate::relay_sidecar::RelayTunnel::start_with_data_dir(proxy, data_dir).await {
            Ok(tunnel) => {
                via_relay = true;
                relay_name = Some(tunnel.relay_name.clone());
                let url = format!("socks5h://127.0.0.1:{}", tunnel.port);
                let creds = (tunnel.username.clone(), tunnel.password.clone());
                _tunnel = Some(tunnel);
                (url, creds.0, creds.1)
            }
            Err(err) => {
                crate::logging::error(
                    "proxy_bridge",
                    "relay_tunnel_failed",
                    serde_json::json!({"proxyId": proxy.id, "error": crate::logging::redact_text(&err)}),
                );
                return IpCheckResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    checked_at,
                    error: Some(format!("Relay 隧道启动失败（已 fail-close，未回退直连）: {err}")),
                    geo_confidence: "unknown".to_string(),
                    ..Default::default()
                };
            }
        }
    } else {
        let scheme = if proxy.proxy_type.eq_ignore_ascii_case("socks5") {
            "socks5h"
        } else {
            "http"
        };
        (
            format!("{scheme}://{}", format_authority(&proxy.host, proxy.port)),
            proxy.username.clone(),
            proxy.password.clone(),
        )
    };
    let mut rq_proxy = match reqwest::Proxy::all(&proxy_url) {
        Ok(p) => p,
        Err(e) => {
            return IpCheckResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                checked_at,
                error: Some(format!("代理地址格式错误: {e}")),
                ..Default::default()
            }
        }
    };
    if !auth_user.is_empty() || !auth_pass.is_empty() {
        rq_proxy = rq_proxy.basic_auth(&auth_user, &auth_pass);
    }

    let client = match reqwest::Client::builder()
        .proxy(rq_proxy)
        .connect_timeout(std::time::Duration::from_secs(5))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return IpCheckResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                checked_at,
                error: Some(format!("创建 HTTP 客户端失败: {e}")),
                ..Default::default()
            }
        }
    };

    let per_req_timeout = std::time::Duration::from_secs(6);
    let mut race = FuturesUnordered::new();
    for &(name, url) in GEO_PROVIDERS.iter() {
        let client = &client;
        race.push(async move {
            let req_started = Instant::now();
            let resp = client
                .get(url)
                .timeout(per_req_timeout)
                .send()
                .await
                .map_err(|e| classify_reqwest_failure(&e))?;
            let status = resp.status();
            if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                return Err(GeoProbeFailureKind::Authentication);
            }
            if !status.is_success() {
                return Err(GeoProbeFailureKind::InvalidResponse);
            }
            let json: Value = resp
                .json()
                .await
                .map_err(|e| classify_reqwest_failure(&e))?;
            let mut hit = parse_provider(name, &json).ok_or(GeoProbeFailureKind::InvalidResponse)?;
            hit.latency_ms = req_started.elapsed().as_millis() as u64;
            Ok::<ProviderHit, GeoProbeFailureKind>(hit)
        });
    }

    let mut hits: Vec<ProviderHit> = Vec::new();
    let mut failures: Vec<GeoProbeFailureKind> = Vec::new();
    let mut auth_failures = 0usize;
    let mut first_hit_at: Option<tokio::time::Instant> = None;
    loop {
        let next = if let Some(hit_time) = first_hit_at {
            let remaining = (hit_time + PROBE_SECOND_HIT_GRACE)
                .saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match timeout(remaining, race.next()).await {
                Ok(Some(res)) => res,
                Ok(None) | Err(_) => break,
            }
        } else {
            match race.next().await {
                Some(res) => res,
                None => break,
            }
        };
        match next {
            Ok(hit) => {
                if first_hit_at.is_none() {
                    first_hit_at = Some(tokio::time::Instant::now());
                }
                hits.push(hit);
                if hits.len() >= PROBE_QUORUM_HITS {
                    break;
                }
            }
            Err(kind) => {
                if kind == GeoProbeFailureKind::Authentication {
                    auth_failures += 1;
                }
                failures.push(kind);
                if hits.is_empty() && auth_failures >= 2 {
                    break;
                }
            }
        }
    }

    if let Some(mut consensus) = aggregate_geo_hits(&hits, &proxy.expected_country, &checked_at) {
        clear_negative_probe(&cache_key);
        consensus.via_relay = via_relay;
        consensus.relay_name = relay_name.clone();
        if consensus.geo_confidence == "partial" || consensus.geo_confidence == "conflict" {
            crate::logging::warn(
                "proxy_bridge",
                "geo_probe_partial_or_conflict",
                serde_json::json!({
                    "proxyId": proxy.id,
                    "sourcesCount": consensus.sources_count,
                    "geoConfidence": consensus.geo_confidence,
                    "viaRelay": via_relay,
                }),
            );
        }
        return consensus;
    }

    let failure_summary = summarize_geo_probe_failures(&failures, GEO_PROVIDERS.len());
    crate::logging::warn(
        "proxy_bridge",
        "proxy_probe_failed",
        serde_json::json!({
            "proxyId": proxy.id,
            "viaRelay": via_relay,
            "error": failure_summary,
        }),
    );
    let failed = IpCheckResult {
        ok: false,
        latency_ms: started.elapsed().as_millis() as u64,
        checked_at,
        error: Some(failure_summary),
        via_relay,
        relay_name,
        geo_confidence: "conflict".to_string(),
        ..Default::default()
    };
    store_negative_probe(cache_key, failed.clone(), Instant::now());
    failed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GeoProbeFailureKind {
    ConnectionRefused,
    Timeout,
    Authentication,
    Tls,
    Dns,
    Network,
    InvalidResponse,
    Other,
}

fn classify_io_failure(kind: std::io::ErrorKind) -> Option<GeoProbeFailureKind> {
    match kind {
        std::io::ErrorKind::ConnectionRefused => Some(GeoProbeFailureKind::ConnectionRefused),
        std::io::ErrorKind::TimedOut => Some(GeoProbeFailureKind::Timeout),
        std::io::ErrorKind::ConnectionReset
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::NotConnected => Some(GeoProbeFailureKind::Network),
        _ => None,
    }
}

fn classify_proxy_status(status: reqwest::StatusCode) -> Option<GeoProbeFailureKind> {
    if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        Some(GeoProbeFailureKind::Authentication)
    } else {
        None
    }
}

fn classify_reqwest_failure(error: &reqwest::Error) -> GeoProbeFailureKind {
    if error.is_timeout() {
        return GeoProbeFailureKind::Timeout;
    }
    if let Some(status) = error.status() {
        if let Some(kind) = classify_proxy_status(status) {
            return kind;
        }
        if status.is_server_error() || status.is_client_error() {
            return GeoProbeFailureKind::InvalidResponse;
        }
    }
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    let mut technical_text = String::new();
    while let Some(current) = source {
        if let Some(io_error) = current.downcast_ref::<std::io::Error>() {
            if let Some(kind) = classify_io_failure(io_error.kind()) {
                return kind;
            }
        }
        technical_text.push_str(&current.to_string().to_ascii_lowercase());
        technical_text.push(' ');
        source = current.source();
    }
    if technical_text.contains("proxy authentication")
        || technical_text.contains("proxy authorization")
        || technical_text.contains("407 proxy")
        || technical_text.contains("authentication failed")
    {
        return GeoProbeFailureKind::Authentication;
    }
    if technical_text.contains("certificate")
        || technical_text.contains("tls handshake")
        || technical_text.contains("ssl")
        || technical_text.contains("rustls")
    {
        return GeoProbeFailureKind::Tls;
    }
    if technical_text.contains("failed to lookup address")
        || technical_text.contains("dns error")
        || technical_text.contains("name or service not known")
    {
        return GeoProbeFailureKind::Dns;
    }
    if technical_text.contains("connection refused")
        || technical_text.contains("actively refused")
        || technical_text.contains("os error 10061")
        || technical_text.contains("10061")
    {
        return GeoProbeFailureKind::ConnectionRefused;
    }
    if technical_text.contains("timed out") || technical_text.contains("timeout") {
        return GeoProbeFailureKind::Timeout;
    }
    if error.is_decode() {
        return GeoProbeFailureKind::InvalidResponse;
    }
    if error.is_connect() {
        return GeoProbeFailureKind::Network;
    }
    GeoProbeFailureKind::Other
}

fn summarize_geo_probe_failures(failures: &[GeoProbeFailureKind], attempted: usize) -> String {
    if failures.is_empty() {
        return "请求代理出口 IP 失败".to_string();
    }
    let pick = |target: GeoProbeFailureKind| failures.iter().filter(|kind| **kind == target).count();
    let categories = [
        (GeoProbeFailureKind::Authentication, "代理认证失败（请检查账号密码）"),
        (GeoProbeFailureKind::ConnectionRefused, "代理连接被拒绝（请检查地址与端口）"),
        (GeoProbeFailureKind::Timeout, "代理连接超时"),
        (GeoProbeFailureKind::Tls, "TLS/网络握手失败"),
        (GeoProbeFailureKind::Dns, "代理域名解析失败"),
        (GeoProbeFailureKind::InvalidResponse, "检测源返回无效或受限响应"),
        (GeoProbeFailureKind::Network, "代理网络连接失败"),
        (GeoProbeFailureKind::Other, "代理出口 IP 检测失败"),
    ];
    let mut best = (GeoProbeFailureKind::Other, "代理出口 IP 检测失败");
    let mut best_count = 0usize;
    for (kind, label) in categories {
        let count = pick(kind);
        if count > best_count {
            best = (kind, label);
            best_count = count;
        }
    }
    let (_, label) = best;
    format!("{label}（已尝试 {attempted} 个检测源均失败）")
}

pub fn local_socket_addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn plain_http_relays_only_the_first_framed_body() {
        let fixed = &b"helloextra"[..];
        let mut written = Vec::new();
        copy_request_body(&mut BufReader::new(fixed), &mut written, RequestBody::Fixed(5))
            .await
            .unwrap();
        assert_eq!(written, b"hello");

        let chunked = &b"5\r\nhello\r\n0\r\nX-Trailer: ok\r\n\r\nextra"[..];
        written.clear();
        copy_request_body(&mut BufReader::new(chunked), &mut written, RequestBody::Chunked)
            .await
            .unwrap();
        assert_eq!(written, b"5\r\nhello\r\n0\r\nX-Trailer: ok\r\n\r\n");
    }

    #[tokio::test]
    async fn socks5_authenticated_bridge_tunnels_http_traffic() {
        // 1. Start mock HTTP target server
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = target_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello-socks";
                let _ = sock.write_all(resp).await;
            }
        });

        // 2. Start mock authenticated SOCKS5 server (requires user="u1", pass="p1")
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = socks_listener.accept().await {
                // Greeting
                let mut greet = [0u8; 4];
                sock.read_exact(&mut greet).await.unwrap();
                assert_eq!(greet[0], 0x05);
                // Select username/password auth (0x02)
                sock.write_all(&[0x05, 0x02]).await.unwrap();

                // Read RFC 1929 auth
                let mut auth_hdr = [0u8; 2];
                sock.read_exact(&mut auth_hdr).await.unwrap();
                let ulen = auth_hdr[1] as usize;
                let mut ubuf = vec![0u8; ulen];
                sock.read_exact(&mut ubuf).await.unwrap();
                let mut plen_b = [0u8; 1];
                sock.read_exact(&mut plen_b).await.unwrap();
                let mut pbuf = vec![0u8; plen_b[0] as usize];
                sock.read_exact(&mut pbuf).await.unwrap();
                assert_eq!(String::from_utf8_lossy(&ubuf), "u1");
                assert_eq!(String::from_utf8_lossy(&pbuf), "p1");
                sock.write_all(&[0x01, 0x00]).await.unwrap();

                // Read CONNECT request
                let mut req_hdr = [0u8; 4];
                sock.read_exact(&mut req_hdr).await.unwrap();
                assert_eq!(req_hdr[1], 0x01);
                let host = match req_hdr[3] {
                    0x01 => {
                        let mut ip = [0u8; 4];
                        sock.read_exact(&mut ip).await.unwrap();
                        std::net::Ipv4Addr::from(ip).to_string()
                    }
                    0x03 => {
                        let mut dl = [0u8; 1];
                        sock.read_exact(&mut dl).await.unwrap();
                        let mut db = vec![0u8; dl[0] as usize];
                        sock.read_exact(&mut db).await.unwrap();
                        String::from_utf8_lossy(&db).to_string()
                    }
                    other => panic!("unexpected atyp {other}"),
                };
                let mut pbytes = [0u8; 2];
                sock.read_exact(&mut pbytes).await.unwrap();
                let port = u16::from_be_bytes(pbytes);

                let mut target_stream = TcpStream::connect(format!("{host}:{port}")).await.unwrap();
                sock.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .unwrap();
                let _ = tokio::io::copy_bidirectional(&mut sock, &mut target_stream).await;
            }
        });

        // 3. Start our local ProxyBridge pointing at the authenticated SOCKS5 server
        let proxy_cfg = ProxyConfig {
            id: "test-px".to_string(),
            label: "Test SOCKS5".to_string(),
            proxy_type: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: socks_port,
            username: "u1".to_string(),
            password: "p1".to_string(),
            expected_country: "".to_string(),
            last_check: None,
            relay: None,
        };
        let mut bridge = start_proxy_bridge_with_policy(proxy_cfg, true, None).await.unwrap();

        // 4. Connect like Chromium (`--proxy-server=http://127.0.0.1:<bridge_port>`)
        let mut browser_sim = TcpStream::connect(local_socket_addr(bridge.local_port))
            .await
            .unwrap();
        let connect_req = format!(
            "CONNECT 127.0.0.1:{target_port} HTTP/1.1\r\nHost: 127.0.0.1:{target_port}\r\n\r\n"
        );
        browser_sim.write_all(connect_req.as_bytes()).await.unwrap();

        let (hdr_buf, hdr_end) = read_until_header_end(&mut browser_sim).await.unwrap();
        let hdr_str = String::from_utf8_lossy(&hdr_buf[..hdr_end]);
        assert!(hdr_str.contains("200 Connection Established"));

        browser_sim
            .write_all(b"GET /hello HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .unwrap();
        let mut resp_buf = Vec::new();
        browser_sim.read_to_end(&mut resp_buf).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp_buf);
        assert!(resp_str.ends_with("hello-socks"));

        bridge.stop();
    }

    #[tokio::test]
    async fn kill_switch_returns_502_with_header_and_counts_upstream_failure() {
        // Bind and immediately close an upstream port so connection fails reliably.
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);

        let proxy_cfg = ProxyConfig {
            id: "px-dead".to_string(),
            label: "Dead Proxy".to_string(),
            proxy_type: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: dead_port,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let mut bridge = start_proxy_bridge_with_policy(proxy_cfg, true, None).await.unwrap();
        assert_eq!(bridge.upstream_failure_count(), 0);

        let mut client = TcpStream::connect(local_socket_addr(bridge.local_port))
            .await
            .unwrap();
        client
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
            .await
            .unwrap();

        let (hdr_buf, hdr_end) = read_until_header_end(&mut client).await.unwrap();
        let hdr = String::from_utf8_lossy(&hdr_buf[..hdr_end]);
        assert!(hdr.starts_with("HTTP/1.1 502 Bad Gateway"), "{hdr}");
        assert!(hdr.contains("X-Xiya-Kill-Switch: engaged"), "{hdr}");
        assert_eq!(bridge.upstream_failure_count(), 1);

        bridge.stop();
    }

    #[tokio::test]
    async fn bridge_blocks_loopback_and_link_local_ssrf_targets() {
        assert!(is_forbidden_proxy_target("127.0.0.1"));
        assert!(is_forbidden_proxy_target("localhost"));
        assert!(is_forbidden_proxy_target("sub.localhost"));
        assert!(is_forbidden_proxy_target("[::1]"));
        assert!(is_forbidden_proxy_target("169.254.169.254"));
        assert!(!is_forbidden_proxy_target("example.com"));

        let proxy_cfg = ProxyConfig {
            id: "px-ssrf".to_string(),
            label: "Local Upstream".to_string(),
            proxy_type: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let mut bridge = start_proxy_bridge(proxy_cfg).await.unwrap();
        let mut client = TcpStream::connect(local_socket_addr(bridge.local_port))
            .await
            .unwrap();
        client
            .write_all(b"CONNECT 127.0.0.1:18910 HTTP/1.1\r\nHost: 127.0.0.1:18910\r\n\r\n")
            .await
            .unwrap();
        let (hdr_buf, hdr_end) = read_until_header_end(&mut client).await.unwrap();
        let hdr = String::from_utf8_lossy(&hdr_buf[..hdr_end]);
        assert!(hdr.starts_with("HTTP/1.1 502 Bad Gateway"), "{hdr}");
        bridge.stop();
    }

    #[test]
    fn parse_provider_handles_all_six_shapes() {
        let h1 = parse_provider(
            "ipwho.is",
            &serde_json::json!({
                "ip": "23.159.100.123",
                "success": true,
                "country_code": "TH",
                "latitude": 13.75,
                "longitude": 100.50,
                "timezone": { "id": "Asia/Bangkok" }
            }),
        )
        .expect("ipwho.is hit");
        assert_eq!(h1.country.as_deref(), Some("TH"));
        assert_eq!(h1.timezone.as_deref(), Some("Asia/Bangkok"));
        assert_eq!(h1.lat, Some(13.75));
        assert!(parse_provider("ipwho.is", &serde_json::json!({ "success": false })).is_none());

        let h2 = parse_provider(
            "ip-api.com",
            &serde_json::json!({
                "status": "success",
                "countryCode": "TH",
                "timezone": "Asia/Bangkok",
                "lat": 13.7,
                "lon": 100.6,
                "query": "23.159.100.123"
            }),
        )
        .expect("ip-api.com hit");
        assert_eq!(h2.ip.as_deref(), Some("23.159.100.123"));
        assert_eq!(h2.country.as_deref(), Some("TH"));

        let h3 = parse_provider(
            "ipinfo.io",
            &serde_json::json!({
                "ip": "23.159.100.123",
                "country": "TH",
                "loc": "13.7540,100.5014",
                "timezone": "Asia/Bangkok"
            }),
        )
        .expect("ipinfo.io hit");
        assert!((h3.lat.unwrap() - 13.754).abs() < 1e-6);
        assert!((h3.lon.unwrap() - 100.5014).abs() < 1e-6);

        let h4 = parse_provider(
            "geojs.io",
            &serde_json::json!({
                "ip": "23.159.100.123",
                "country_code": "TH",
                "latitude": "13.7442",
                "longitude": "100.4608",
                "timezone": "Asia/Bangkok"
            }),
        )
        .expect("geojs.io hit");
        assert!((h4.lat.unwrap() - 13.7442).abs() < 1e-6);

        let h5 = parse_provider(
            "ipquery.io",
            &serde_json::json!({
                "ip": "23.159.100.123",
                "location": {
                    "country_code": "US",
                    "latitude": 40.7285,
                    "longitude": -74.0148,
                    "timezone": "America/New_York"
                }
            }),
        )
        .expect("ipquery.io hit");
        assert_eq!(h5.country.as_deref(), Some("US"));
        assert_eq!(h5.timezone.as_deref(), Some("America/New_York"));

        let h6 = parse_provider(
            "country.is",
            &serde_json::json!({
                "ip": "23.159.100.123",
                "country": "TH"
            }),
        )
        .expect("country.is hit");
        assert_eq!(h6.country.as_deref(), Some("TH"));
        assert!(h6.timezone.is_none());
    }

    #[test]
    fn aggregate_geo_hits_real_case_majority_th_flags_conflict() {
        let hits = vec![
            ProviderHit { name: "ipwho.is", ip: Some("23.159.100.123".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.75), lon: Some(100.5), latency_ms: 420 },
            ProviderHit { name: "ip-api.com", ip: Some("23.159.100.123".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.7), lon: Some(100.6), latency_ms: 510 },
            ProviderHit { name: "ipinfo.io", ip: Some("23.159.100.123".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.75), lon: Some(100.5), latency_ms: 600 },
            ProviderHit { name: "geojs.io", ip: Some("23.159.100.123".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.74), lon: Some(100.46), latency_ms: 480 },
            ProviderHit { name: "ipquery.io", ip: Some("23.159.100.123".into()), country: Some("US".into()), timezone: Some("America/New_York".into()), lat: Some(40.72), lon: Some(-74.01), latency_ms: 390 },
            ProviderHit { name: "country.is", ip: Some("23.159.100.123".into()), country: Some("TH".into()), timezone: None, lat: None, lon: None, latency_ms: 450 },
        ];
        let res = aggregate_geo_hits(&hits, "", "2026-12-13T15:00:00Z").expect("consensus");
        assert_eq!(res.country.as_deref(), Some("TH"));
        assert_eq!(res.timezone.as_deref(), Some("Asia/Bangkok"));
        assert_eq!(res.latency_ms, 390);
        assert!(res.geo_conflict);
        assert_eq!(res.sources.len(), 6);
        let note = res.geo_note.as_deref().unwrap_or("");
        assert!(note.contains("US×1"), "{note}");
        assert!(note.contains("ipquery.io"), "{note}");
    }

    #[test]
    fn aggregate_geo_hits_tie_prefers_expected_country() {
        let hits = vec![
            ProviderHit { name: "ipwho.is", ip: Some("1.2.3.4".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.75), lon: Some(100.5), latency_ms: 300 },
            ProviderHit { name: "ipquery.io", ip: Some("1.2.3.4".into()), country: Some("US".into()), timezone: Some("America/New_York".into()), lat: Some(40.7), lon: Some(-74.0), latency_ms: 280 },
        ];
        let res = aggregate_geo_hits(&hits, "US", "2026-12-13T15:00:00Z").expect("tie consensus");
        assert_eq!(res.country.as_deref(), Some("US"));
        assert_eq!(res.timezone.as_deref(), Some("America/New_York"));
        assert!(res.geo_conflict);
    }

    #[test]
    fn aggregate_geo_hits_unanimous_has_no_note_and_flags_rotating_ip() {
        let clean_hits = vec![
            ProviderHit { name: "ipwho.is", ip: Some("49.1.2.3".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: Some(13.75), lon: Some(100.5), latency_ms: 200 },
            ProviderHit { name: "country.is", ip: Some("49.1.2.3".into()), country: Some("TH".into()), timezone: None, lat: None, lon: None, latency_ms: 210 },
        ];
        let clean = aggregate_geo_hits(&clean_hits, "TH", "2026-12-13T15:00:00Z").unwrap();
        assert!(!clean.geo_conflict);
        assert!(clean.geo_note.is_none());

        let rotating_hits = vec![
            ProviderHit { name: "ipwho.is", ip: Some("49.1.2.3".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: None, lon: None, latency_ms: 200 },
            ProviderHit { name: "ip-api.com", ip: Some("49.1.2.99".into()), country: Some("TH".into()), timezone: Some("Asia/Bangkok".into()), lat: None, lon: None, latency_ms: 210 },
        ];
        let rotating = aggregate_geo_hits(&rotating_hits, "TH", "2026-12-13T15:00:00Z").unwrap();
        assert!(!rotating.geo_conflict);
        assert!(rotating.geo_note.as_deref().unwrap_or("").contains("轮换"));
    }

    #[test]
    fn proxy_failure_summary_classifies_refused_timeout_and_auth_without_raw_urls() {
        let refused = vec![GeoProbeFailureKind::ConnectionRefused; 6];
        assert_eq!(
            summarize_geo_probe_failures(&refused, GEO_PROVIDERS.len()),
            "代理连接被拒绝（请检查地址与端口）（已尝试 6 个检测源均失败）"
        );

        let timeout = vec![GeoProbeFailureKind::Timeout; 6];
        assert_eq!(
            summarize_geo_probe_failures(&timeout, GEO_PROVIDERS.len()),
            "代理连接超时（已尝试 6 个检测源均失败）"
        );

        let auth = vec![GeoProbeFailureKind::Authentication; 6];
        assert_eq!(
            summarize_geo_probe_failures(&auth, GEO_PROVIDERS.len()),
            "代理认证失败（请检查账号密码）（已尝试 6 个检测源均失败）"
        );

        for failures in [&refused, &timeout, &auth] {
            let summary = summarize_geo_probe_failures(failures, GEO_PROVIDERS.len());
            assert!(!summary.contains("http"), "summary leaked URL: {summary}");
            assert!(!summary.contains("ipwho"), "summary leaked provider: {summary}");
            assert!(!summary.contains("error sending request"));
        }
    }

    #[test]
    fn proxy_failure_classifier_handles_io_kinds_and_407_status() {
        assert_eq!(
            classify_io_failure(std::io::ErrorKind::ConnectionRefused),
            Some(GeoProbeFailureKind::ConnectionRefused)
        );
        assert_eq!(
            classify_io_failure(std::io::ErrorKind::TimedOut),
            Some(GeoProbeFailureKind::Timeout)
        );
        assert_eq!(
            classify_io_failure(std::io::ErrorKind::ConnectionReset),
            Some(GeoProbeFailureKind::Network)
        );
        assert_eq!(
            classify_proxy_status(reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED),
            Some(GeoProbeFailureKind::Authentication)
        );
        assert_eq!(
            classify_proxy_status(reqwest::StatusCode::BAD_GATEWAY),
            None
        );
    }

    #[tokio::test]
    async fn check_proxy_ip_classifies_407_proxy_as_authentication_failure() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = timeout(Duration::from_millis(500), stream.read(&mut buf)).await;
                    let response = concat!(
                        "HTTP/1.1 407 Proxy Authentication Required\r\n",
                        "Proxy-Authenticate: Basic realm=\"test\"\r\n",
                        "Content-Length: 0\r\n",
                        "Connection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let proxy = ProxyConfig {
            id: "proxy-auth-test".to_string(),
            label: "proxy-auth-test".to_string(),
            proxy_type: "http".to_string(),
            host: "127.0.0.1".to_string(),
            port: proxy_port,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let result = timeout(Duration::from_secs(15), check_proxy_ip(&proxy))
            .await
            .expect("check_proxy_ip should finish");
        server.abort();
        assert!(!result.ok);
        let error = result.error.unwrap_or_default();
        assert!(error.contains("代理认证失败"), "unexpected summary: {error}");
        assert!(!error.contains("http://"), "summary leaked URL: {error}");
        assert!(!error.contains("ipwho"), "summary leaked provider: {error}");
    }

    #[tokio::test]
    async fn socks5_plain_http_get_succeeds_without_premature_half_close() {
        // Strict mock origin server.
        let origin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_port = origin_listener.local_addr().unwrap().port();
        let origin = tokio::spawn(async move {
            let (mut sock, _) = origin_listener.accept().await.unwrap();
            let mut req_buf = vec![0u8; 4096];
            let n = timeout(Duration::from_secs(3), sock.read(&mut req_buf))
                .await
                .unwrap()
                .unwrap();
            assert!(n > 0);
            let body = b"socks5-plain-http-ok";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.write_all(body).await.unwrap();
            let _ = sock.shutdown().await;
        });

        // Strict mock SOCKS5 server that checks for premature client TCP FIN before replying.
        let socks_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let socks_port = socks_listener.local_addr().unwrap().port();
        let socks = tokio::spawn(async move {
            let (mut client, _) = socks_listener.accept().await.unwrap();
            let mut greeting = [0u8; 3];
            client.read_exact(&mut greeting).await.unwrap();
            client.write_all(&[0x05, 0x00]).await.unwrap();
            let mut req_hdr = [0u8; 4];
            client.read_exact(&mut req_hdr).await.unwrap();
            let mut addr_buf = [0u8; 4];
            client.read_exact(&mut addr_buf).await.unwrap();
            let mut port_buf = [0u8; 2];
            client.read_exact(&mut port_buf).await.unwrap();
            let target_port = u16::from_be_bytes(port_buf);
            client
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();

            let mut target = TcpStream::connect(("127.0.0.1", target_port)).await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = timeout(Duration::from_secs(3), client.read(&mut buf))
                .await
                .unwrap()
                .unwrap();
            assert!(n > 0);
            target.write_all(&buf[..n]).await.unwrap();

            // Simulate strict SOCKS5/sing-box relay: if client sent FIN early right after GET, abort!
            let mut probe = [0u8; 1];
            match timeout(Duration::from_millis(80), client.read(&mut probe)).await {
                Ok(Ok(0)) => {
                    // Premature half-close observed -> drop without returning response!
                    return;
                }
                _ => {}
            }
            let _ = tokio::io::copy(&mut target, &mut client).await;
            let _ = client.shutdown().await;
        });

        let proxy = ProxyConfig {
            id: "socks5-plain-test".to_string(),
            label: "socks5-plain-test".to_string(),
            proxy_type: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: socks_port,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let bridge_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge_port = bridge_listener.local_addr().unwrap().port();
        let bridge_task = tokio::spawn(async move {
            let (sock, _) = bridge_listener.accept().await.unwrap();
            let _ = handle_client_connection(
                sock,
                proxy,
                Arc::new(AtomicU32::new(0)),
                true,
                None,
            )
            .await;
        });

        let mut client = TcpStream::connect(("127.0.0.1", bridge_port)).await.unwrap();
        let raw_req = format!(
            "GET http://127.0.0.1:{origin_port}/hello HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nConnection: close\r\n\r\n"
        );
        client.write_all(raw_req.as_bytes()).await.unwrap();
        let mut resp = Vec::new();
        timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
            .await
            .unwrap()
            .unwrap();
        let resp_text = String::from_utf8_lossy(&resp);
        assert!(resp_text.contains("200 OK"), "unexpected response: {resp_text:?}");
        assert!(
            resp_text.contains("socks5-plain-http-ok"),
            "missing body (likely premature half-close): {resp_text:?}"
        );

        let _ = bridge_task.await;
        let _ = socks.await;
        let _ = origin.await;
    }

    #[tokio::test]
    async fn socks5_plain_http_dead_upstream_returns_502_kill_switch() {
        let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = unused.local_addr().unwrap().port();
        drop(unused);

        let proxy = ProxyConfig {
            id: "socks5-dead-test".to_string(),
            label: "socks5-dead-test".to_string(),
            proxy_type: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: dead_port,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let bridge_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge_port = bridge_listener.local_addr().unwrap().port();
        let bridge_task = tokio::spawn(async move {
            let (sock, _) = bridge_listener.accept().await.unwrap();
            let _ = handle_client_connection(
                sock,
                proxy,
                Arc::new(AtomicU32::new(0)),
                true,
                None,
            )
            .await;
        });

        let mut client = TcpStream::connect(("127.0.0.1", bridge_port)).await.unwrap();
        client
            .write_all(b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut resp = Vec::new();
        timeout(Duration::from_secs(5), client.read_to_end(&mut resp))
            .await
            .unwrap()
            .unwrap();
        let resp_text = String::from_utf8_lossy(&resp);
        assert!(resp_text.starts_with("HTTP/1.1 502 Bad Gateway"), "got: {resp_text}");
        assert!(resp_text.contains("X-Xiya-Kill-Switch: engaged"), "got: {resp_text}");
        let _ = bridge_task.await;
    }

    #[test]
    fn negative_probe_cache_stores_expires_and_invalidates_on_config_change() {
        let base_proxy = ProxyConfig {
            id: "neg-test".to_string(),
            label: "neg-test".to_string(),
            proxy_type: "socks5".to_string(),
            host: "198.51.100.10".to_string(),
            port: 1080,
            username: "u".to_string(),
            password: "p1".to_string(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        };
        let mut updated_proxy = base_proxy.clone();
        updated_proxy.password = "p2".to_string();
        let key1 = proxy_probe_cache_key(&base_proxy);
        let key2 = proxy_probe_cache_key(&updated_proxy);
        assert_ne!(key1, key2);

        let now = Instant::now();
        let failed = IpCheckResult {
            ok: false,
            error: Some("连接被拒绝".to_string()),
            ..Default::default()
        };
        store_negative_probe(key1.clone(), failed, now);
        assert!(get_cached_negative_probe(&key1, now + Duration::from_secs(5)).is_some());
        assert!(get_cached_negative_probe(&key1, now + PROBE_NEGATIVE_CACHE_TTL + Duration::from_secs(1)).is_none());
        clear_negative_probe(&key1);
    }
}
