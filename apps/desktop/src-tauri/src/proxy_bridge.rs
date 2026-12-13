use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde::Deserialize;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch, Semaphore};
use tokio::time::timeout;

use crate::models::{IpCheckResult, ProxyConfig};

const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(12);
const CLIENT_HEADER_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BRIDGE_CONNECTIONS: usize = 256;
const MAX_HEADER_BYTES: u64 = 65536;

pub struct ProxyBridgeHandle {
    pub local_port: u16,
    pub upstream_failures: Arc<AtomicU32>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    cancel_tx: Option<watch::Sender<bool>>,
}

impl ProxyBridgeHandle {
    pub fn upstream_failure_count(&self) -> u32 {
        self.upstream_failures.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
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
    start_proxy_bridge_with_policy(proxy, false).await
}

async fn start_proxy_bridge_with_policy(
    proxy: ProxyConfig,
    allow_loopback_target: bool,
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
                            let mut conn_cancel = cancel_rx.clone();
                            tokio::spawn(async move {
                                let _permit = permit;
                                tokio::select! {
                                    _ = handle_client_connection(stream, cfg, failures, allow_loopback_target) => {}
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
    let (client_reader, mut client_writer) = client.split();
    let (mut upstream_reader, mut upstream_writer) = upstream.split();
    let mut request = BufReader::new(remaining.chain(client_reader));
    // Only the framed body of the initial request may cross this origin tunnel.
    let upload = async {
        copy_request_body(&mut request, &mut upstream_writer, body).await?;
        upstream_writer.shutdown().await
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
}

async fn write_kill_switch_502(
    client: &mut TcpStream,
    failures: &AtomicU32,
    detail: &str,
) {
    failures.fetch_add(1, Ordering::Relaxed);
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

    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = parse_host_port(target, 443)?;
        if !allow_loopback_target && is_forbidden_proxy_target(&host) {
            let err = format!("已拦截经代理访问本机/链路本地地址 ({host})");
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

#[derive(Debug, Deserialize)]
struct IpApiResponse {
    status: Option<String>,
    #[serde(rename = "countryCode")]
    country_code: Option<String>,
    timezone: Option<String>,
    lat: Option<f64>,
    lon: Option<f64>,
    query: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpWhoIsResponse {
    success: Option<bool>,
    country_code: Option<String>,
    ip: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    timezone: Option<IpWhoTz>,
}

#[derive(Debug, Deserialize)]
struct IpWhoTz {
    id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpApiCoResponse {
    ip: Option<String>,
    country_code: Option<String>,
    timezone: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    error: Option<bool>,
    reason: Option<String>,
}

fn finalize_ip_check_success(
    exit_ip: Option<String>,
    country: Option<String>,
    timezone: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    latency_ms: u64,
    checked_at: String,
) -> IpCheckResult {
    let normalized_country = country
        .map(|c| c.trim().to_ascii_uppercase())
        .filter(|c| c.len() == 2 && c.bytes().all(|b| b.is_ascii_alphabetic()));
    let normalized_tz = timezone
        .map(|t| crate::launcher::canonicalize_iana_timezone(&t))
        .filter(|t| !t.is_empty())
        .or_else(|| {
            normalized_country
                .as_deref()
                .and_then(crate::launcher::country_to_timezone)
                .map(str::to_string)
        });
    IpCheckResult {
        ok: true,
        exit_ip: exit_ip.map(|ip| ip.trim().to_string()).filter(|ip| !ip.is_empty()),
        country: normalized_country,
        timezone: normalized_tz,
        latitude,
        longitude,
        latency_ms,
        checked_at,
        error: None,
    }
}

pub async fn check_proxy_ip(proxy: &ProxyConfig) -> IpCheckResult {
    let started = Instant::now();
    let checked_at = chrono::Utc::now().to_rfc3339();
    let scheme = if proxy.proxy_type.eq_ignore_ascii_case("socks5") {
        "socks5h"
    } else {
        "http"
    };
    let proxy_url = format!("{scheme}://{}", format_authority(&proxy.host, proxy.port));
    let mut rq_proxy = match reqwest::Proxy::all(&proxy_url) {
        Ok(p) => p,
        Err(e) => {
            return IpCheckResult {
                ok: false,
                exit_ip: None,
                country: None,
                timezone: None,
                latitude: None,
                longitude: None,
                latency_ms: started.elapsed().as_millis() as u64,
                checked_at,
                error: Some(format!("代理地址格式错误: {e}")),
            }
        }
    };
    if !proxy.username.is_empty() || !proxy.password.is_empty() {
        rq_proxy = rq_proxy.basic_auth(&proxy.username, &proxy.password);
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
                exit_ip: None,
                country: None,
                timezone: None,
                latitude: None,
                longitude: None,
                latency_ms: started.elapsed().as_millis() as u64,
                checked_at,
                error: Some(format!("创建 HTTP 客户端失败: {e}")),
            }
        }
    };

    let per_req_timeout = std::time::Duration::from_secs(6);
    let mut errors: Vec<String> = Vec::new();

    // Provider 1: ipwho.is
    match client
        .get("https://ipwho.is/")
        .timeout(per_req_timeout)
        .send()
        .await
    {
        Ok(resp) => match resp.json::<IpWhoIsResponse>().await {
            Ok(body) if body.success == Some(true) => {
                return finalize_ip_check_success(
                    body.ip,
                    body.country_code,
                    body.timezone.and_then(|t| t.id),
                    body.latitude,
                    body.longitude,
                    started.elapsed().as_millis() as u64,
                    checked_at,
                );
            }
            Ok(_) => errors.push("ipwho.is 返回失败状态".to_string()),
            Err(e) => errors.push(format!("解析 ipwho.is 响应失败: {e}")),
        },
        Err(e) => errors.push(format!("请求 ipwho.is 失败: {e}")),
    }

    // Provider 2: ipapi.co
    match client
        .get("https://ipapi.co/json/")
        .timeout(per_req_timeout)
        .send()
        .await
    {
        Ok(resp) => match resp.json::<IpApiCoResponse>().await {
            Ok(body) if body.error != Some(true) && (body.ip.is_some() || body.country_code.is_some()) => {
                return finalize_ip_check_success(
                    body.ip,
                    body.country_code,
                    body.timezone,
                    body.latitude,
                    body.longitude,
                    started.elapsed().as_millis() as u64,
                    checked_at,
                );
            }
            Ok(body) => {
                let reason = body.reason.unwrap_or_else(|| "返回失败状态".to_string());
                errors.push(format!("ipapi.co {reason}"));
            }
            Err(e) => errors.push(format!("解析 ipapi.co 响应失败: {e}")),
        },
        Err(e) => errors.push(format!("请求 ipapi.co 失败: {e}")),
    }

    // Provider 3: ip-api.com
    match client
        .get("http://ip-api.com/json/?fields=status,countryCode,timezone,lat,lon,query")
        .timeout(per_req_timeout)
        .send()
        .await
    {
        Ok(resp) => match resp.json::<IpApiResponse>().await {
            Ok(body) if body.status.as_deref() == Some("success") => {
                return finalize_ip_check_success(
                    body.query,
                    body.country_code,
                    body.timezone,
                    body.lat,
                    body.lon,
                    started.elapsed().as_millis() as u64,
                    checked_at,
                );
            }
            Ok(_) => errors.push("ip-api.com 返回失败状态".to_string()),
            Err(e) => errors.push(format!("解析 ip-api.com 响应失败: {e}")),
        },
        Err(e) => errors.push(format!("请求 ip-api.com 失败: {e}")),
    }

    IpCheckResult {
        ok: false,
        exit_ip: None,
        country: None,
        timezone: None,
        latitude: None,
        longitude: None,
        latency_ms: started.elapsed().as_millis() as u64,
        checked_at,
        error: Some(if errors.is_empty() {
            "请求代理出口 IP 失败".to_string()
        } else {
            errors.join("；")
        }),
    }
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
        };
        let mut bridge = start_proxy_bridge_with_policy(proxy_cfg, true).await.unwrap();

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
        };
        let mut bridge = start_proxy_bridge_with_policy(proxy_cfg, true).await.unwrap();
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
}
