//! Managed sing-box sidecar for Unified Relay (VLESS + Reality) tunnels.
//! Implemented in v0.5.2; see proxy_relay for the pure config/parser layer.

use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::models::ProxyConfig;
use crate::proxy_relay::{
    build_sing_box_config, parse_relay_node, validate_relay_config, ParsedRelayNode, RelayRole,
};

const SING_BOX_VERSION: &str = "1.14.8";
const SING_BOX_DIR_NAME: &str = "sing-box-1.14.8";
const LOCAL_READY_TIMEOUT: Duration = Duration::from_secs(6);
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const STDERR_TAIL_LIMIT_BYTES: usize = 8192;
const STDERR_TAIL_LINES: usize = 60;
const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;
const MAX_EXTRACT_BYTES: u64 = 128 * 1024 * 1024;
const REMOTE_PROBE_HOST: &str = "api.ipify.org";
const REMOTE_PROBE_PORT: u16 = 443;
/// Windows `CREATE_NO_WINDOW`：避免后台 sing-box 弹出控制台窗口。
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SENSITIVE_LOG_MARKERS: &[&str] = &[
    "://",
    "uuid",
    "password",
    "passwd",
    "secret",
    "token",
    "bearer",
    "authorization",
    "username",
    "user=",
    "pbk",
    "public_key",
    "short_id",
    "sid=",
];

/// 运行中的 sing-box 中继隧道（本地 SOCKS5 入站 → VLESS Reality 中继 → 可选链式出口）。
pub struct RelayTunnel {
    /// 本地 SOCKS5 监听端口（仅 127.0.0.1）。
    pub port: u16,
    /// 本地 SOCKS5 认证用户名（随机生成，不写入日志）。
    pub username: String,
    /// 本地 SOCKS5 认证口令（随机生成，不写入日志）。
    pub password: String,
    pub relay_name: String,
    pub role: RelayRole,
    pub alive: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    config_dir: PathBuf,
    stderr_tail: Arc<Mutex<VecDeque<String>>>,
    monitor: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<()>>,
}

/// `RelayTunnel` 持有本地 SOCKS 口令，Debug 输出必须脱敏。
impl fmt::Debug for RelayTunnel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayTunnel")
            .field("port", &self.port)
            .field("username", &"<redacted>")
            .field("password", &"<redacted>")
            .field("relay_name", &self.relay_name)
            .field("role", &self.role)
            .field("alive", &self.alive.load(Ordering::SeqCst))
            .finish()
    }
}

impl RelayTunnel {
    /// 使用默认应用数据目录启动中继隧道。
    pub async fn start(proxy: &ProxyConfig) -> Result<Self, String> {
        let data_dir = crate::storage::resolve_data_dir();
        Self::start_with_data_dir(proxy, &data_dir).await
    }

    /// 使用指定数据目录启动中继隧道（供测试与指定数据目录的调用方使用）。
    pub async fn start_with_data_dir(proxy: &ProxyConfig, data_dir: &Path) -> Result<Self, String> {
        let relay_cfg = proxy
            .relay
            .as_ref()
            .ok_or_else(|| "未配置中继节点".to_string())?;
        validate_relay_config(
            relay_cfg,
            &relay_cfg.exit_mode,
            &proxy.proxy_type,
            &proxy.host,
            proxy.port,
        )?;

        match spawn_for_role(proxy, RelayRole::Primary, data_dir).await {
            Ok((primary, true)) => Ok(primary),
            Ok((primary, false)) => {
                if relay_cfg.backup.is_none() {
                    // 主节点本地可用但远端探测失败：保留隧道，由上层请求 fail-close 为 502。
                    return Ok(primary);
                }
                let mut primary = primary;
                match spawn_for_role(proxy, RelayRole::Backup, data_dir).await {
                    Ok((backup, _backup_remote_ok)) => {
                        primary.stop();
                        Ok(backup)
                    }
                    Err(_backup_err) => {
                        if primary.alive.load(Ordering::SeqCst) {
                            Ok(primary)
                        } else {
                            primary.stop();
                            Err("主节点与备用节点均无法建立中继隧道".to_string())
                        }
                    }
                }
            }
            Err(primary_err) => {
                if relay_cfg.backup.is_none() {
                    return Err(primary_err);
                }
                match spawn_for_role(proxy, RelayRole::Backup, data_dir).await {
                    Ok((backup, _backup_remote_ok)) => Ok(backup),
                    Err(backup_err) => Err(format!(
                        "主节点与备用节点均启动失败（主节点：{primary_err}；备用节点：{backup_err}）"
                    )),
                }
            }
        }
    }

    /// 最近一段已脱敏的 sing-box stderr 输出（最多约 8KB），用于错误定位；不含凭据。
    pub fn stderr_tail(&self) -> Vec<String> {
        let guard = match self.stderr_tail.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.iter().cloned().collect()
    }

    /// 停止隧道并清理运行目录；可重复调用。
    pub fn stop(&mut self) {
        self.alive.store(false, Ordering::SeqCst);
        let taken = {
            let mut guard = lock_child(&self.child);
            guard.take()
        };
        if let Some(mut child) = taken {
            terminate_child(&mut child);
        }
        if let Some(handle) = self.monitor.take() {
            if handle.join().is_err() {
                // 监控线程 panic 不影响停止：子进程已在上方终止。
            }
        }
        if let Some(handle) = self.stderr_reader.take() {
            if handle.join().is_err() {
                // 日志线程 panic 不影响停止：管道随子进程结束而关闭。
            }
        }
        cleanup_config_dir_best_effort(&self.config_dir);
    }
}

impl Drop for RelayTunnel {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 解析 sing-box 可执行文件：仅检查显式环境变量与固定候选路径，不搜索 `PATH`，
/// 避免从工作目录/PATH 劫持到非预期二进制。
pub fn resolve_sing_box_binary(data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("XIYA_SING_BOX_BIN") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let candidate = PathBuf::from(trimmed);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let file_name = binary_file_name();
    let mut candidates: Vec<PathBuf> = Vec::new();
    let data_dir = match data_dir {
        Some(dir) => dir.to_path_buf(),
        None => crate::storage::resolve_data_dir(),
    };
    candidates.push(data_dir.join("bin").join(SING_BOX_DIR_NAME).join(&file_name));

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("sing-box").join("1.14.8").join(&file_name));
            candidates.push(exe_dir.join("sing-box").join(&file_name));
            candidates.push(
                exe_dir
                    .join("Resources")
                    .join("sing-box")
                    .join("1.14.8")
                    .join(&file_name),
            );
            candidates.push(exe_dir.join("Resources").join("sing-box").join(&file_name));
            candidates.push(
                exe_dir
                    .join("..")
                    .join("Resources")
                    .join("sing-box")
                    .join("1.14.8")
                    .join(&file_name),
            );
            candidates.push(
                exe_dir
                    .join("..")
                    .join("Resources")
                    .join("sing-box")
                    .join(&file_name),
            );
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("sing-box").join("1.14.8").join(&file_name));
        candidates.push(cwd.join("sing-box").join(&file_name));
    }

    candidates.into_iter().find(|path| path.is_file())
}

/// 返回可用的 sing-box 1.14.8 二进制路径；未找到时按固定 SHA-256 清单自动下载安装，
/// 设置 `XIYA_SING_BOX_NO_DOWNLOAD=1` 时跳过网络并返回明确错误。
pub async fn ensure_sing_box_binary(data_dir: &Path) -> Result<PathBuf, String> {
    if let Some(found) = resolve_sing_box_binary(Some(data_dir)) {
        let verify_path = found.clone();
        verify_version_async(verify_path).await?;
        return Ok(found);
    }
    if download_disabled() {
        return Err("未找到 sing-box 1.14.8 二进制（已禁用自动下载）".to_string());
    }
    let artifact = artifact_for(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| "未找到 sing-box 1.14.8 二进制，且当前平台不支持自动下载".to_string())?;
    download_sing_box(data_dir, &artifact).await
}

/// 运行 `<bin> version` 校验版本号包含 `1.14.8`（最长 5 秒）。
pub fn verify_version(bin: &Path) -> Result<(), String> {
    let mut command = Command::new(bin);
    command
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|_| "无法启动 sing-box 进行版本校验".to_string())?;
    let mut stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            terminate_child(&mut child);
            return Err("无法读取 sing-box 版本输出".to_string());
        }
    };
    let deadline = Instant::now() + VERSION_PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    terminate_child(&mut child);
                    return Err("sing-box 版本校验超时".to_string());
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                terminate_child(&mut child);
                return Err("sing-box 版本校验失败".to_string());
            }
        }
    };
    let mut output = Vec::new();
    let mut limited = (&mut stdout).take(64 * 1024);
    if limited.read_to_end(&mut output).is_err() {
        return Err("sing-box 版本校验失败".to_string());
    }
    if !status.success() {
        return Err("sing-box 版本校验失败".to_string());
    }
    let text = String::from_utf8_lossy(&output);
    if !text.contains(SING_BOX_VERSION) {
        return Err(format!("sing-box 版本不匹配（需要 {SING_BOX_VERSION}）"));
    }
    Ok(())
}

async fn verify_version_async(bin: PathBuf) -> Result<(), String> {
    match tokio::task::spawn_blocking(move || verify_version(&bin)).await {
        Ok(result) => result,
        Err(_) => Err("sing-box 版本校验任务失败".to_string()),
    }
}

fn binary_file_name() -> String {
    if cfg!(windows) {
        "sing-box.exe".to_string()
    } else {
        "sing-box".to_string()
    }
}

fn download_disabled() -> bool {
    match std::env::var("XIYA_SING_BOX_NO_DOWNLOAD") {
        Ok(value) => matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveKind {
    Zip,
    TarGz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SingBoxArtifact {
    url: &'static str,
    sha256: &'static str,
    entry: &'static str,
    archive: ArchiveKind,
}

fn artifact_for(os: &str, arch: &str) -> Option<SingBoxArtifact> {
    match (os, arch) {
        ("windows", "x86_64") => Some(SingBoxArtifact {
            url: "https://github.com/SagerNet/sing-box/releases/download/v1.14.8/sing-box-1.14.8-windows-amd64.zip",
            sha256: "2d92eebbfe43cba7830eabac506309a97bf7ba6b2e8ba54543dc49baf3fb84f6",
            entry: "sing-box.exe",
            archive: ArchiveKind::Zip,
        }),
        ("linux", "x86_64") => Some(SingBoxArtifact {
            url: "https://github.com/SagerNet/sing-box/releases/download/v1.14.8/sing-box-1.14.8-linux-amd64.tar.gz",
            sha256: "6e8f1df4be5a483351e55a2e6ab24e21b7a2c804d2d787a7899c7a969ee9f9b7",
            entry: "sing-box",
            archive: ArchiveKind::TarGz,
        }),
        ("macos", "aarch64") => Some(SingBoxArtifact {
            url: "https://github.com/SagerNet/sing-box/releases/download/v1.14.8/sing-box-1.14.8-darwin-arm64.tar.gz",
            sha256: "89026ec3dc441b8d0c78f2ca80c7d01629e89b389324eec21d1273902ce564f6",
            entry: "sing-box",
            archive: ArchiveKind::TarGz,
        }),
        _ => None,
    }
}

async fn download_sing_box(data_dir: &Path, artifact: &SingBoxArtifact) -> Result<PathBuf, String> {
    let bin_dir = data_dir.join("bin");
    if let Err(e) = fs::create_dir_all(&bin_dir) {
        return Err(format!("无法创建 sing-box 目录: {e}"));
    }
    let tmp_path = bin_dir.join(format!(".download-{}.tmp", Uuid::new_v4().simple()));
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(180))
        .user_agent(format!("xiya-browser/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "初始化 sing-box 下载客户端失败".to_string())?;
    let response = match client.get(artifact.url).send().await {
        Ok(response) => response,
        Err(_) => {
            cleanup_file_best_effort(&tmp_path);
            return Err("下载 sing-box 1.14.8 失败（网络不可用）".to_string());
        }
    };
    if !response.status().is_success() {
        cleanup_file_best_effort(&tmp_path);
        return Err(format!(
            "下载 sing-box 1.14.8 失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp_path) {
        Ok(file) => file,
        Err(e) => return Err(format!("创建 sing-box 下载临时文件失败: {e}")),
    };
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut stream = response.bytes_stream();
    let mut write_failed = false;
    let mut read_failed = false;
    while let Some(chunk_result) = stream.next().await {
        let chunk = match chunk_result {
            Ok(chunk) => chunk,
            Err(_) => {
                read_failed = true;
                break;
            }
        };
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_DOWNLOAD_BYTES {
            drop(file);
            cleanup_file_best_effort(&tmp_path);
            return Err("sing-box 下载文件超过大小限制".to_string());
        }
        hasher.update(&chunk);
        if file.write_all(&chunk).is_err() {
            write_failed = true;
            break;
        }
    }
    if read_failed || write_failed {
        drop(file);
        cleanup_file_best_effort(&tmp_path);
        return Err("下载 sing-box 1.14.8 中断".to_string());
    }
    if let Err(e) = file.flush().and_then(|_| file.sync_all()) {
        drop(file);
        cleanup_file_best_effort(&tmp_path);
        return Err(format!("写入 sing-box 下载临时文件失败: {e}"));
    }
    drop(file);

    let actual = hex::encode(hasher.finalize());
    if actual != artifact.sha256 {
        cleanup_file_best_effort(&tmp_path);
        return Err("sing-box 下载文件校验失败（SHA-256 不匹配）".to_string());
    }

    let bytes = match extract_entry(&tmp_path, artifact) {
        Ok(bytes) => bytes,
        Err(e) => {
            cleanup_file_best_effort(&tmp_path);
            return Err(e);
        }
    };

    let target_dir = bin_dir.join(SING_BOX_DIR_NAME);
    if let Err(e) = fs::create_dir_all(&target_dir) {
        cleanup_file_best_effort(&tmp_path);
        return Err(format!("无法创建 sing-box 安装目录: {e}"));
    }
    let target_path = target_dir.join(artifact.entry);
    let stage_path = target_dir.join(format!(".sing-box-{}.tmp", Uuid::new_v4().simple()));
    if let Err(e) = write_staged_binary(&stage_path, &bytes) {
        cleanup_file_best_effort(&stage_path);
        cleanup_file_best_effort(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&stage_path, &target_path) {
        cleanup_file_best_effort(&stage_path);
        cleanup_file_best_effort(&tmp_path);
        return Err(format!("安装 sing-box 二进制失败: {e}"));
    }
    cleanup_file_best_effort(&tmp_path);

    if let Err(e) = verify_version_async(target_path.clone()).await {
        cleanup_file_best_effort(&target_path);
        return Err(e);
    }
    Ok(target_path)
}

fn write_staged_binary(stage_path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o755);
    }
    let mut file = options
        .open(stage_path)
        .map_err(|e| format!("写入 sing-box 二进制失败: {e}"))?;
    file.write_all(bytes)
        .and_then(|_| file.flush())
        .and_then(|_| file.sync_all())
        .map_err(|e| format!("写入 sing-box 二进制失败: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(stage_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置 sing-box 可执行权限失败: {e}"))?;
    }
    Ok(())
}

fn extract_entry(archive_path: &Path, artifact: &SingBoxArtifact) -> Result<Vec<u8>, String> {
    match artifact.archive {
        ArchiveKind::Zip => extract_from_zip(archive_path, artifact.entry),
        ArchiveKind::TarGz => extract_from_tar_gz(archive_path, artifact.entry),
    }
}

fn archive_entry_matches(path: &str, entry_name: &str) -> bool {
    path.rsplit(['/', '\\']).next() == Some(entry_name)
}

fn extract_from_zip(path: &Path, entry_name: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|_| "读取 sing-box 下载文件失败".to_string())?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
        if !entry.is_file() || !archive_entry_matches(entry.name(), entry_name) {
            continue;
        }
        let declared = entry.size();
        if declared > MAX_EXTRACT_BYTES {
            return Err("sing-box 压缩包条目超过大小限制".to_string());
        }
        let mut data = Vec::with_capacity(declared.min(MAX_EXTRACT_BYTES) as usize);
        let mut limited = (&mut entry).take(MAX_EXTRACT_BYTES + 1);
        limited
            .read_to_end(&mut data)
            .map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
        if data.len() as u64 > MAX_EXTRACT_BYTES {
            return Err("sing-box 压缩包条目超过大小限制".to_string());
        }
        if data.is_empty() {
            return Err("sing-box 压缩包条目为空".to_string());
        }
        return Ok(data);
    }
    Err("sing-box 压缩包中未找到目标二进制".to_string())
}

fn extract_from_tar_gz(path: &Path, entry_name: &str) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|_| "读取 sing-box 下载文件失败".to_string())?;
    let decoder = GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
    for entry in entries {
        let mut entry = entry.map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
        let header = entry.header();
        if !header.entry_type().is_file() {
            continue;
        }
        let entry_path = match entry.path() {
            Ok(path) => path.into_owned(),
            Err(_) => return Err("sing-box 压缩包条目路径无效".to_string()),
        };
        let matches = entry_path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == entry_name);
        if !matches {
            continue;
        }
        let declared = entry.size();
        if declared > MAX_EXTRACT_BYTES {
            return Err("sing-box 压缩包条目超过大小限制".to_string());
        }
        let mut data = Vec::with_capacity(declared.min(MAX_EXTRACT_BYTES) as usize);
        let mut limited = (&mut entry).take(MAX_EXTRACT_BYTES + 1);
        limited
            .read_to_end(&mut data)
            .map_err(|_| "解压 sing-box 压缩包失败".to_string())?;
        if data.len() as u64 > MAX_EXTRACT_BYTES {
            return Err("sing-box 压缩包条目超过大小限制".to_string());
        }
        if data.is_empty() {
            return Err("sing-box 压缩包条目为空".to_string());
        }
        return Ok(data);
    }
    Err("sing-box 压缩包中未找到目标二进制".to_string())
}

/// 启动指定角色的 sing-box 并等待本地 SOCKS 就绪；返回 `(tunnel, remote_probe_ok)`。
async fn spawn_for_role(
    proxy: &ProxyConfig,
    role: RelayRole,
    data_dir: &Path,
) -> Result<(RelayTunnel, bool), String> {
    let binary = ensure_sing_box_binary(data_dir).await?;
    spawn_for_role_with_binary(proxy, role, data_dir, &binary).await
}

async fn spawn_for_role_with_binary(
    proxy: &ProxyConfig,
    role: RelayRole,
    data_dir: &Path,
    binary: &Path,
) -> Result<(RelayTunnel, bool), String> {
    let relay_cfg = proxy
        .relay
        .as_ref()
        .ok_or_else(|| "未配置中继节点".to_string())?;
    let node = match role {
        RelayRole::Primary => &relay_cfg.primary,
        RelayRole::Backup => relay_cfg
            .backup
            .as_ref()
            .ok_or_else(|| "未配置备用中继节点".to_string())?,
    };
    let parsed = parse_relay_node(&node.name, &node.uri)?;

    let port = pick_free_port()?;
    let username = format!("xiya-{}", Uuid::new_v4().simple());
    let password = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

    let config = build_sing_box_config(proxy, role, port, &username, &password)?;
    let config_dir = data_dir
        .join("run")
        .join(format!("relay-{}", Uuid::new_v4().simple()));
    let config_path = match write_relay_config(&config_dir, &config) {
        Ok(path) => path,
        Err(e) => {
            cleanup_config_dir_best_effort(&config_dir);
            return Err(e);
        }
    };

    let mut command = Command::new(binary);
    command
        .arg("run")
        .arg("-c")
        .arg(&config_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            cleanup_config_dir_best_effort(&config_dir);
            return Err(format!("启动 sing-box 失败: {e}"));
        }
    };

    let stderr = match child.stderr.take() {
        Some(stderr) => stderr,
        None => {
            terminate_child(&mut child);
            cleanup_config_dir_best_effort(&config_dir);
            return Err("无法捕获 sing-box 错误输出".to_string());
        }
    };

    let secrets = collect_log_secrets(proxy, &parsed, &username, &password);
    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let tail_for_thread = Arc::clone(&stderr_tail);
    let stderr_handle = match thread::Builder::new()
        .name("xiya-relay-stderr".to_string())
        .spawn(move || drain_stderr(stderr, tail_for_thread, secrets))
    {
        Ok(handle) => handle,
        Err(_) => {
            terminate_child(&mut child);
            cleanup_config_dir_best_effort(&config_dir);
            return Err("启动 sing-box 日志线程失败".to_string());
        }
    };

    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(Some(child)));
    let alive = Arc::new(AtomicBool::new(true));
    let monitor_child = Arc::clone(&child_slot);
    let monitor_alive = Arc::clone(&alive);
    let monitor_dir = config_dir.clone();
    let monitor_handle = match thread::Builder::new()
        .name("xiya-relay-monitor".to_string())
        .spawn(move || monitor_child_process(monitor_child, monitor_alive, monitor_dir))
    {
        Ok(handle) => handle,
        Err(_) => {
            {
                let mut guard = lock_child(&child_slot);
                if let Some(mut process) = guard.take() {
                    terminate_child(&mut process);
                }
            }
            if stderr_handle.join().is_err() {
                // 日志线程 panic 不影响启动失败回滚。
            }
            cleanup_config_dir_best_effort(&config_dir);
            return Err("启动 sing-box 监控线程失败".to_string());
        }
    };

    let mut tunnel = RelayTunnel {
        port,
        username,
        password,
        relay_name: parsed.name.clone(),
        role,
        alive,
        child: child_slot,
        config_dir: config_dir.clone(),
        stderr_tail,
        monitor: Some(monitor_handle),
        stderr_reader: Some(stderr_handle),
    };

    let ready_port = tunnel.port;
    let ready_user = tunnel.username.clone();
    let ready_pass = tunnel.password.clone();
    let ready_alive = Arc::clone(&tunnel.alive);
    let ready_child = Arc::clone(&tunnel.child);
    let ready_result = match tokio::task::spawn_blocking(move || {
        wait_local_ready(
            ready_port,
            &ready_user,
            &ready_pass,
            &ready_alive,
            &ready_child,
        )
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Err("等待 sing-box 本地就绪任务失败".to_string()),
    };
    if let Err(e) = ready_result {
        tunnel.stop();
        return Err(e);
    }

    // sing-box 启动时一次性读取配置；本地就绪后立即删除磁盘上的配置文件，减少凭据落盘窗口。
    cleanup_file_best_effort(&config_dir.join("config.json"));

    let probe_port = tunnel.port;
    let probe_user = tunnel.username.clone();
    let probe_pass = tunnel.password.clone();
    let remote_ok = match tokio::task::spawn_blocking(move || {
        remote_probe(probe_port, &probe_user, &probe_pass)
    })
    .await
    {
        Ok(ok) => ok,
        Err(_) => false,
    };

    if !tunnel.alive.load(Ordering::SeqCst) {
        tunnel.stop();
        return Err("sing-box 在就绪后提前退出".to_string());
    }
    Ok((tunnel, remote_ok))
}

fn collect_log_secrets(
    proxy: &ProxyConfig,
    parsed: &ParsedRelayNode,
    username: &str,
    password: &str,
) -> Vec<String> {
    let mut secrets: Vec<String> = vec![
        username.to_string(),
        password.to_string(),
        parsed.uuid.clone(),
        parsed.public_key.clone(),
        parsed.short_id.clone(),
    ];
    if let Some(relay) = &proxy.relay {
        secrets.push(relay.primary.uri.trim().to_string());
        if let Some(backup) = &relay.backup {
            secrets.push(backup.uri.trim().to_string());
        }
    }
    if !proxy.username.is_empty() {
        secrets.push(proxy.username.clone());
    }
    if !proxy.password.is_empty() {
        secrets.push(proxy.password.clone());
    }
    secrets.retain(|secret| secret.chars().count() >= 4);
    secrets.sort_by(|a, b| b.len().cmp(&a.len()));
    secrets.dedup();
    secrets
}

fn sanitize_log_line(line: &str, secrets: &[String]) -> String {
    let cleaned: String = line
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut redacted = cleaned;
    for secret in secrets {
        if secret.chars().count() >= 4 && redacted.contains(secret.as_str()) {
            redacted = redacted.replace(secret.as_str(), "[redacted]");
        }
    }
    let mut out = String::new();
    let mut redact_next = false;
    for (index, token) in redacted.split_whitespace().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let lower = token.to_ascii_lowercase();
        let auth_marker = lower.contains("authorization") || lower.contains("bearer");
        if redact_next
            || auth_marker
            || SENSITIVE_LOG_MARKERS.iter().any(|marker| lower.contains(marker))
        {
            out.push_str("[redacted]");
            // `Authorization: Bearer <token>` 等两段式凭据：紧随其后的 token 一并脱敏。
            redact_next = auth_marker;
        } else {
            redact_next = false;
            out.extend(token.chars().take(512));
        }
        if out.chars().count() >= 1024 {
            break;
        }
    }
    out.chars().take(1024).collect()
}

fn push_stderr_tail(tail: &Arc<Mutex<VecDeque<String>>>, line: String) {
    let mut guard = match tail.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.push_back(line);
    while guard.len() > STDERR_TAIL_LINES {
        guard.pop_front();
    }
    let mut total: usize = guard.iter().map(|line| line.len() + 1).sum();
    while total > STDERR_TAIL_LIMIT_BYTES {
        match guard.pop_front() {
            Some(removed) => total = total.saturating_sub(removed.len() + 1),
            None => break,
        }
    }
}

fn drain_stderr(stderr: ChildStderr, tail: Arc<Mutex<VecDeque<String>>>, secrets: Vec<String>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let raw = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        let sanitized = sanitize_log_line(&raw, &secrets);
        if sanitized.is_empty() {
            continue;
        }
        push_stderr_tail(&tail, sanitized);
    }
}

fn lock_child(slot: &Arc<Mutex<Option<Child>>>) -> MutexGuard<'_, Option<Child>> {
    match slot.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn terminate_child(child: &mut Child) {
    if child.kill().is_err() {
        // 进程可能已自然退出；继续 wait 回收句柄。
    }
    if child.wait().is_err() {
        // 回收失败时放弃句柄，由操作系统在父进程退出后回收。
    }
}

fn monitor_child_process(
    child: Arc<Mutex<Option<Child>>>,
    alive: Arc<AtomicBool>,
    config_dir: PathBuf,
) {
    loop {
        if !alive.load(Ordering::SeqCst) {
            break;
        }
        thread::sleep(Duration::from_millis(150));
        if !alive.load(Ordering::SeqCst) {
            break;
        }
        let exited = {
            let mut guard = lock_child(&child);
            let mut take = false;
            match guard.as_mut() {
                None => break,
                Some(process) => match process.try_wait() {
                    Ok(Some(_status)) => {
                        take = true;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        terminate_child(process);
                        take = true;
                    }
                },
            }
            if take {
                *guard = None;
            }
            take
        };
        if exited {
            alive.store(false, Ordering::SeqCst);
            cleanup_config_dir_best_effort(&config_dir);
            break;
        }
    }
}

/// best-effort 清理中继运行目录：仅在进程已终止/启动失败回滚/自然退出后调用。
/// 配置文件在本地就绪后已优先删除；残留空目录不影响隧道状态，失败不向主流程传播。
fn cleanup_config_dir_best_effort(dir: &Path) {
    if let Err(e) = fs::remove_dir_all(dir) {
        if e.kind() != std::io::ErrorKind::NotFound {
            // 无日志通道：忽略清理失败，不改变隧道停止/启动的判定。
        }
    }
}

/// best-effort 删除单个临时文件（下载临时文件、就绪后的运行配置或回滚产物）。
fn cleanup_file_best_effort(path: &Path) {
    if let Err(e) = fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            // 无日志通道：残留临时文件在后续停止或用户清理时移除。
        }
    }
}

fn pick_free_port() -> Result<u16, String> {
    for _ in 0..2 {
        match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(listener) => {
                let port = listener
                    .local_addr()
                    .map_err(|_| "无法读取本地中继监听端口".to_string())?
                    .port();
                drop(listener);
                if port != 0 {
                    return Ok(port);
                }
            }
            Err(_) => continue,
        }
    }
    Err("无法分配本地中继监听端口".to_string())
}

fn write_relay_config(config_dir: &Path, config: &Value) -> Result<PathBuf, String> {
    fs::create_dir_all(config_dir).map_err(|_| "无法创建中继运行目录".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::set_permissions(config_dir, fs::Permissions::from_mode(0o700)).is_err() {
            return Err("无法设置中继运行目录权限".to_string());
        }
    }
    let config_path = config_dir.join("config.json");
    let data = serde_json::to_vec(config).map_err(|_| "生成中继配置失败".to_string())?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&config_path)
        .map_err(|e| format!("写入中继配置失败: {e}"))?;
    if let Err(e) = file.write_all(&data).and_then(|_| file.sync_all()) {
        return Err(format!("写入中继配置失败: {e}"));
    }
    Ok(config_path)
}

fn configure_local_stream(stream: &TcpStream, timeout: Duration) -> bool {
    stream.set_nodelay(true).is_ok()
        && stream.set_read_timeout(Some(timeout)).is_ok()
        && stream.set_write_timeout(Some(timeout)).is_ok()
}

fn write_all_before(stream: &mut TcpStream, data: &[u8], deadline: Instant) -> Result<(), String> {
    let mut offset = 0usize;
    while offset < data.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("SOCKS 写入超时".to_string());
        }
        if stream.set_write_timeout(Some(remaining)).is_err() {
            return Err("SOCKS 写入超时设置失败".to_string());
        }
        match stream.write(&data[offset..]) {
            Ok(0) => return Err("SOCKS 连接已关闭".to_string()),
            Ok(written) => offset += written,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err("SOCKS 写入失败".to_string()),
        }
    }
    Ok(())
}

fn read_exact_before(stream: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> Result<(), String> {
    let mut offset = 0usize;
    while offset < buf.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("SOCKS 读取超时".to_string());
        }
        if stream.set_read_timeout(Some(remaining)).is_err() {
            return Err("SOCKS 读取超时设置失败".to_string());
        }
        match stream.read(&mut buf[offset..]) {
            Ok(0) => return Err("SOCKS 连接已关闭".to_string()),
            Ok(read) => offset += read,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err("SOCKS 读取失败".to_string()),
        }
    }
    Ok(())
}

fn socks5_authenticate(
    stream: &mut TcpStream,
    username: &str,
    password: &str,
    deadline: Instant,
) -> Result<(), String> {
    let user = username.as_bytes();
    let pass = password.as_bytes();
    if user.is_empty() || pass.is_empty() || user.len() > 255 || pass.len() > 255 {
        return Err("SOCKS 凭据长度无效".to_string());
    }
    // 同时声明无认证(0x00)与用户名密码(0x02)，sing-box 配置了 users 时应选择 0x02。
    write_all_before(stream, &[0x05, 0x02, 0x00, 0x02], deadline)?;
    let mut greeting = [0u8; 2];
    read_exact_before(stream, &mut greeting, deadline)?;
    if greeting != [0x05, 0x02] {
        return Err("SOCKS 服务端未选择用户名密码认证".to_string());
    }
    let mut auth = Vec::with_capacity(3 + user.len() + pass.len());
    auth.push(0x01);
    auth.push(user.len() as u8);
    auth.extend_from_slice(user);
    auth.push(pass.len() as u8);
    auth.extend_from_slice(pass);
    write_all_before(stream, &auth, deadline)?;
    let mut response = [0u8; 2];
    read_exact_before(stream, &mut response, deadline)?;
    if response != [0x01, 0x00] {
        return Err("SOCKS 用户名密码认证被拒绝".to_string());
    }
    Ok(())
}

fn wait_local_ready(
    port: u16,
    username: &str,
    password: &str,
    alive: &AtomicBool,
    child: &Arc<Mutex<Option<Child>>>,
) -> Result<(), String> {
    let deadline = Instant::now() + LOCAL_READY_TIMEOUT;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    loop {
        if !alive.load(Ordering::SeqCst) {
            return Err("sing-box 进程提前退出".to_string());
        }
        {
            let mut guard = lock_child(child);
            match guard.as_mut() {
                None => return Err("sing-box 进程提前退出".to_string()),
                Some(process) => match process.try_wait() {
                    Ok(Some(_status)) => return Err("sing-box 进程提前退出".to_string()),
                    Ok(None) => {}
                    Err(_) => return Err("无法检查 sing-box 进程状态".to_string()),
                },
            }
        }
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) {
            if configure_local_stream(&stream, Duration::from_millis(500)) {
                let handshake_deadline = Instant::now() + Duration::from_millis(500);
                if socks5_authenticate(&mut stream, username, password, handshake_deadline).is_ok() {
                    return Ok(());
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("sing-box 本地 SOCKS 未在限定时间内就绪".to_string());
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn remote_probe(port: u16, username: &str, password: &str) -> bool {
    let deadline = Instant::now() + REMOTE_PROBE_TIMEOUT;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    if !configure_local_stream(&stream, Duration::from_millis(500)) {
        return false;
    }
    if socks5_authenticate(&mut stream, username, password, deadline).is_err() {
        return false;
    }
    let host = REMOTE_PROBE_HOST.as_bytes();
    let mut request = Vec::with_capacity(7 + host.len());
    request.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host.len() as u8]);
    request.extend_from_slice(host);
    request.extend_from_slice(&REMOTE_PROBE_PORT.to_be_bytes());
    if write_all_before(&mut stream, &request, deadline).is_err() {
        return false;
    }
    let mut reply = [0u8; 4];
    if read_exact_before(&mut stream, &mut reply, deadline).is_err() {
        return false;
    }
    reply[0] == 0x05 && reply[1] == 0x00
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy_relay::{normalize_relay_node, ProxyRelayConfig, RelayNodeConfig};
    use std::ffi::OsString;

    const TEST_UUID: &str = "11111111-2222-3333-4444-555555555555";
    const TEST_PBK_ENCODED: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const DUMMY_URI: &str = "vless://11111111-2222-3333-4444-555555555555@127.0.0.1:1?security=reality&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sni=example.com&flow=xtls-rprx-vision&fp=chrome&sid=abcd#Dummy%20Relay";

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }

        fn remove(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    fn env_lock() -> MutexGuard<'static, ()> {
        match ENV_LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn temp_data_dir(tag: &str) -> PathBuf {
        let name = format!("xiya-relay-{tag}-{}", Uuid::new_v4().simple());
        let primary = std::env::temp_dir().join(&name);
        match fs::create_dir_all(&primary) {
            Ok(()) => primary,
            Err(primary_err) => {
                // 某些受限测试执行环境禁止测试进程写入系统临时目录；回退到 crate target 下的测试目录。
                let fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("target")
                    .join("relay-test-tmp")
                    .join(&name);
                match fs::create_dir_all(&fallback) {
                    Ok(()) => fallback,
                    Err(fallback_err) => panic!(
                        "create temp data dir failed: {}: {primary_err}; {}: {fallback_err}",
                        primary.display(),
                        fallback.display()
                    ),
                }
            }
        }
    }

    fn dummy_node(host: &str, port: u16, fragment: &str) -> RelayNodeConfig {
        let uri = format!(
            "vless://{TEST_UUID}@{host}:{port}?security=reality&pbk={TEST_PBK_ENCODED}&sni=example.com&flow=xtls-rprx-vision&fp=chrome&sid=abcd#{fragment}"
        );
        normalize_relay_node(None, &uri).expect("normalize dummy node")
    }

    fn dummy_proxy(backup: bool) -> ProxyConfig {
        ProxyConfig {
            id: "relay-proxy".to_string(),
            label: "Relay Test".to_string(),
            proxy_type: "direct".to_string(),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: Some(ProxyRelayConfig {
                primary: dummy_node("127.0.0.1", 1, "Dummy%20Relay"),
                backup: if backup {
                    Some(dummy_node("127.0.0.1", 2, "Backup%20Relay"))
                } else {
                    None
                },
                exit_mode: "relay".to_string(),
            }),
        }
    }

    #[test]
    fn relay_tunnel_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<RelayTunnel>();
    }

    #[test]
    fn artifact_manifest_matches_pinned_platforms() {
        let windows = artifact_for("windows", "x86_64").expect("windows artifact");
        assert_eq!(windows.archive, ArchiveKind::Zip);
        assert_eq!(windows.entry, "sing-box.exe");
        assert!(windows.url.ends_with("v1.14.8/sing-box-1.14.8-windows-amd64.zip"));
        assert_eq!(
            windows.sha256,
            "2d92eebbfe43cba7830eabac506309a97bf7ba6b2e8ba54543dc49baf3fb84f6"
        );

        let linux = artifact_for("linux", "x86_64").expect("linux artifact");
        assert_eq!(linux.archive, ArchiveKind::TarGz);
        assert_eq!(linux.entry, "sing-box");
        assert!(linux.url.ends_with("v1.14.8/sing-box-1.14.8-linux-amd64.tar.gz"));
        assert_eq!(
            linux.sha256,
            "6e8f1df4be5a483351e55a2e6ab24e21b7a2c804d2d787a7899c7a969ee9f9b7"
        );

        let macos = artifact_for("macos", "aarch64").expect("macos artifact");
        assert_eq!(macos.archive, ArchiveKind::TarGz);
        assert_eq!(macos.entry, "sing-box");
        assert!(macos.url.ends_with("v1.14.8/sing-box-1.14.8-darwin-arm64.tar.gz"));
        assert_eq!(
            macos.sha256,
            "89026ec3dc441b8d0c78f2ca80c7d01629e89b389324eec21d1273902ce564f6"
        );

        assert!(artifact_for("windows", "aarch64").is_none());
        assert!(artifact_for("freebsd", "x86_64").is_none());
    }

    #[test]
    fn archive_entry_matching_only_uses_file_name() {
        assert!(archive_entry_matches("sing-box-1.14.8-windows-amd64/sing-box.exe", "sing-box.exe"));
        assert!(archive_entry_matches("sing-box.exe", "sing-box.exe"));
        assert!(archive_entry_matches("dir\\sing-box.exe", "sing-box.exe"));
        assert!(!archive_entry_matches("sing-box-1.14.8-windows-amd64/other.exe", "sing-box.exe"));
        assert!(!archive_entry_matches("../sing-box.exe/evil", "sing-box.exe"));
    }

    #[test]
    fn sanitize_log_line_redacts_known_and_pattern_secrets() {
        let secrets = vec![
            "local-secret-pass".to_string(),
            TEST_UUID.to_string(),
            TEST_PBK_ENCODED.to_string(),
            DUMMY_URI.to_string(),
        ];
        let line = format!(
            "FATAL inbound user=local-user password=local-secret-pass uuid={TEST_UUID} uri={DUMMY_URI} Authorization: Bearer tok123\x1b[31m"
        );
        let sanitized = sanitize_log_line(&line, &secrets);
        for secret in [
            "local-secret-pass",
            TEST_UUID,
            TEST_PBK_ENCODED,
            "vless://",
            "Bearer",
            "tok123",
            "\x1b",
            "password=",
            "user=",
        ] {
            assert!(!sanitized.contains(secret), "leaked {secret}: {sanitized}");
        }
        assert!(sanitized.contains("FATAL"));
        assert!(sanitized.contains("[redacted]"));

        let long_line = "x".repeat(5000);
        assert!(sanitize_log_line(&long_line, &[]).chars().count() <= 1024);
        assert_eq!(sanitize_log_line("   \t  ", &[]), "");
    }

    #[test]
    fn stderr_tail_keeps_bounded_window() {
        let tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        for i in 0..200 {
            push_stderr_tail(&tail, format!("line-{i}-{}", "y".repeat(200)));
        }
        let guard = tail.lock().expect("lock tail");
        assert!(guard.len() <= STDERR_TAIL_LINES);
        let total: usize = guard.iter().map(|line| line.len() + 1).sum();
        assert!(total <= STDERR_TAIL_LIMIT_BYTES, "total={total}");
        assert!(guard.back().is_some_and(|line| line.starts_with("line-199-")));
    }

    #[test]
    fn resolver_prefers_env_override_and_data_dir_candidate() {
        let _lock = env_lock();
        let tmp = temp_data_dir("resolve");
        let data_bin_dir = tmp.join("bin").join(SING_BOX_DIR_NAME);
        fs::create_dir_all(&data_bin_dir).expect("create bin dir");
        let data_bin = data_bin_dir.join(binary_file_name());
        fs::write(&data_bin, b"placeholder").expect("write placeholder binary");

        let _no_bin = EnvVarGuard::remove("XIYA_SING_BOX_BIN");
        let found = resolve_sing_box_binary(Some(&tmp));
        assert_eq!(found, Some(data_bin.clone()));

        let env_bin = tmp.join("custom-sing-box");
        fs::write(&env_bin, b"placeholder").expect("write env binary");
        let _bin_guard = EnvVarGuard::set("XIYA_SING_BOX_BIN", env_bin.to_string_lossy().as_ref());
        assert_eq!(resolve_sing_box_binary(Some(&tmp)), Some(env_bin));

        // 环境变量指向不存在的文件时回退到数据目录候选。
        let missing = tmp.join("missing-binary");
        let _bin_guard = EnvVarGuard::set("XIYA_SING_BOX_BIN", missing.to_string_lossy().as_ref());
        assert_eq!(resolve_sing_box_binary(Some(&tmp)), Some(data_bin));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn ensure_sing_box_binary_respects_no_download_and_returns_existing() {
        let _lock = env_lock();
        let tmp = temp_data_dir("ensure");

        let no_download_result = {
            let _no_bin = EnvVarGuard::remove("XIYA_SING_BOX_BIN");
            let _no_download = EnvVarGuard::set("XIYA_SING_BOX_NO_DOWNLOAD", "1");
            if resolve_sing_box_binary(Some(&tmp)).is_none() {
                Some(ensure_sing_box_binary(&tmp).await)
            } else {
                None
            }
        };
        if let Some(result) = no_download_result {
            let err = result.expect_err("must not download");
            assert!(err.contains("未找到 sing-box 1.14.8 二进制"), "err={err}");
        }

        // 若本机已有真实 1.14.8 二进制，验证“已存在则直接返回”的路径（会执行 version 校验）。
        let real = {
            let _no_bin = EnvVarGuard::remove("XIYA_SING_BOX_BIN");
            let _no_download = EnvVarGuard::remove("XIYA_SING_BOX_NO_DOWNLOAD");
            resolve_sing_box_binary(None)
        };
        if let Some(real_bin) = real {
            let _bin_guard =
                EnvVarGuard::set("XIYA_SING_BOX_BIN", real_bin.to_string_lossy().as_ref());
            let _no_download = EnvVarGuard::remove("XIYA_SING_BOX_NO_DOWNLOAD");
            let got = ensure_sing_box_binary(&tmp)
                .await
                .expect("existing binary should be returned");
            assert_eq!(got, real_bin);
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    #[ignore = "needs a local sing-box 1.14.8 binary; starts a real local tunnel with unreachable relay"]
    async fn tunnel_starts_with_unreachable_relay_selects_backup_and_cleans_up() {
        let _lock = env_lock();
        let _no_bin = EnvVarGuard::remove("XIYA_SING_BOX_BIN");
        let _no_download = EnvVarGuard::remove("XIYA_SING_BOX_NO_DOWNLOAD");
        let real = resolve_sing_box_binary(None).expect("sing-box 1.14.8 binary not found");
        let _bin_guard = EnvVarGuard::set("XIYA_SING_BOX_BIN", real.to_string_lossy().as_ref());

        let data_dir = temp_data_dir("tunnel");
        let proxy_debug = format!("{:?}", dummy_proxy(false));
        assert!(!proxy_debug.contains("vless://"));
        assert!(!proxy_debug.contains(TEST_UUID));

        // 仅主节点：远端探测失败时保留本地隧道（由上层请求 fail-close）。
        let primary_proxy = dummy_proxy(false);
        let mut primary_tunnel = RelayTunnel::start_with_data_dir(&primary_proxy, &data_dir)
            .await
            .expect("primary-only tunnel should start");
        assert_eq!(primary_tunnel.role, RelayRole::Primary);
        assert_eq!(primary_tunnel.relay_name, "Dummy Relay");
        assert!(primary_tunnel.alive.load(Ordering::SeqCst));
        assert!(primary_tunnel.stderr_tail().iter().all(|line| {
            !line.contains(TEST_UUID) && !line.contains("vless://")
        }));
        primary_tunnel.stop();
        assert!(!primary_tunnel.alive.load(Ordering::SeqCst));

        // 主备双节点：主节点远端探测失败后切到本地可用的备用节点。
        let proxy = dummy_proxy(true);
        let mut tunnel = RelayTunnel::start_with_data_dir(&proxy, &data_dir)
            .await
            .expect("tunnel should start with local readiness even when remote probe fails");
        assert_eq!(tunnel.role, RelayRole::Backup);
        assert_eq!(tunnel.relay_name, "Backup Relay");
        assert!(tunnel.alive.load(Ordering::SeqCst));
        assert_ne!(tunnel.port, 0);
        let tunnel_debug = format!("{tunnel:?}");
        assert!(!tunnel_debug.contains(tunnel.password.as_str()));
        assert!(!tunnel_debug.contains(tunnel.username.as_str()));

        // 运行目录中配置应已删除（启动就绪后立即清理）。
        let run_dir = data_dir.join("run");
        if let Ok(entries) = fs::read_dir(&run_dir) {
            for entry in entries.flatten() {
                let config_path = entry.path().join("config.json");
                assert!(!config_path.exists(), "config.json should be removed after readiness");
            }
        }

        // 本地 SOCKS 端口可连接并完成认证握手。
        let addr = SocketAddr::from(([127, 0, 0, 1], tunnel.port));
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .expect("local socks port reachable");
        assert!(configure_local_stream(&stream, Duration::from_secs(2)));
        socks5_authenticate(
            &mut stream,
            &tunnel.username,
            &tunnel.password,
            Instant::now() + Duration::from_secs(2),
        )
        .expect("local socks auth works");
        drop(stream);

        // 错误口令必须被拒绝（fail-closed 的本地 SOCKS 鉴权）。
        let mut bad_stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
            .expect("local socks port reachable");
        assert!(configure_local_stream(&bad_stream, Duration::from_secs(2)));
        assert!(socks5_authenticate(
            &mut bad_stream,
            &tunnel.username,
            "wrong-password",
            Instant::now() + Duration::from_secs(2),
        )
        .is_err());
        drop(bad_stream);

        tunnel.stop();
        assert!(!tunnel.alive.load(Ordering::SeqCst));

        // stop 后运行目录下不应残留 relay-* 目录。
        if let Ok(entries) = fs::read_dir(&run_dir) {
            let leftovers: Vec<_> = entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("relay-")
                })
                .collect();
            assert!(leftovers.is_empty(), "config dirs leaked: {leftovers:?}");
        }
        let _ = fs::remove_dir_all(&data_dir);
    }
}
