use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::models::KernelInfo;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestPlatform {
    #[serde(default)]
    executable_relative_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestVersion {
    version: String,
    status: String,
    published_at: String,
    patches_public: bool,
    notes: String,
    platforms: HashMap<String, ManifestPlatform>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KernelManifest {
    default_version: String,
    versions: Vec<ManifestVersion>,
}

fn custom_kernel_root() -> Option<PathBuf> {
    std::env::var("XIYA_KERNEL_DIR")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn user_kernel_root(local_app_data: &Path) -> PathBuf {
    local_app_data.join("XiyaBrowser").join("kernel")
}

fn kernel_roots() -> Vec<PathBuf> {
    if let Some(custom) = custom_kernel_root() {
        return vec![custom];
    }

    let executable = std::env::current_exe().ok();
    let cwd = std::env::current_dir().ok();
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    find_kernel_roots(
        executable.as_deref(),
        cwd.as_deref(),
        local_app_data.as_deref(),
    )
}

fn find_kernel_roots(
    executable: Option<&Path>,
    cwd: Option<&Path>,
    local_app_data: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut add_root = |path: PathBuf| {
        if !roots.contains(&path) {
            roots.push(path);
        }
    };

    // macOS bundles resources alongside Contents/MacOS; portable builds keep
    // the kernel next to the executable. Prefer either over the working directory.
    let exe_dir = executable.and_then(Path::parent);
    let bundled = exe_dir.and_then(|dir| {
        let mac_resources = (dir.file_name().and_then(|name| name.to_str()) == Some("MacOS"))
            .then(|| dir.parent().map(|contents| contents.join("Resources/kernel")))
            .flatten();
        mac_resources.into_iter().chain(std::iter::once(dir.join("kernel")))
            .find(|root| root.join("manifest.json").is_file())
    });
    if let Some(root) = bundled.as_ref() {
        add_root(root.clone());
    }

    if let Some(dir) = exe_dir {
        for base in dir.ancestors().skip(1).take(7) {
            let root = base.join("kernel");
            if root.join("manifest.json").is_file()
                && (bundled.is_none() || base.join("apps/desktop/src-tauri/tauri.conf.json").is_file())
            {
                add_root(root);
            }
        }
    }
    if bundled.is_none() {
        if let Some(dir) = cwd {
            for base in dir.ancestors().take(4) {
                let root = base.join("kernel");
                if root.join("manifest.json").is_file() {
                    add_root(root);
                }
            }
        }
    }
    if let Some(dir) = local_app_data {
        let root = user_kernel_root(dir);
        if root.is_dir() {
            add_root(root);
        }
    }
    if roots.is_empty() {
        roots.push(PathBuf::from("kernel"));
    }
    roots
}

pub fn resolve_kernel_root() -> PathBuf {
    kernel_roots().remove(0)
}

fn platform_key() -> &'static str {
    if cfg!(target_os = "windows") { "windows-x64" }
    else if cfg!(target_os = "macos") { "macos" }
    else { "linux-x64" }
}

fn find_executable_in_version_dir(version_dir: &Path, rel_hint: Option<&str>, platform: &str) -> Option<PathBuf> {
    if let Some(hint) = rel_hint {
        let p = version_dir.join(hint);
        if p.is_file() {
            return Some(p);
        }
    }
    let executable = match platform {
        "windows-x64" => "chrome.exe",
        "macos" => "Chromium.app/Contents/MacOS/Chromium",
        _ => "chrome",
    };
    let direct = version_dir.join(executable);
    if direct.is_file() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(version_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let nested = path.join(executable);
                if nested.is_file() {
                    return Some(nested);
                }
            }
        }
    }
    None
}

pub fn list_kernels() -> Vec<KernelInfo> {
    let roots = kernel_roots();
    list_kernels_in(&roots)
}

fn list_kernels_in(roots: &[PathBuf]) -> Vec<KernelInfo> {
    list_kernels_for_platform(roots, platform_key())
}

fn list_kernels_for_platform(roots: &[PathBuf], platform: &str) -> Vec<KernelInfo> {
    let find_executable = |version: &str, hint: Option<&str>| {
        roots
            .iter()
            .find_map(|root| find_executable_in_version_dir(&root.join(version), hint, platform))
    };
    if let Some(manifest) = roots.iter().find_map(|root| {
        let raw = fs::read_to_string(root.join("manifest.json")).ok()?;
        serde_json::from_str::<KernelManifest>(&raw).ok()
    }) {
        return manifest
            .versions
            .into_iter()
            .map(|v| {
                let hint = v
                    .platforms
                    .get(platform)
                    .and_then(|p| p.executable_relative_path.as_deref());
                let exe = find_executable(&v.version, hint);
                let installed = exe.is_some();
                let is_default = v.version == manifest.default_version;
                KernelInfo {
                    version: v.version,
                    status: v.status,
                    published_at: v.published_at,
                    patches_public: v.patches_public,
                    notes: v.notes,
                    installed,
                    executable_path: exe.map(|p| p.to_string_lossy().into_owned()),
                    is_default,
                }
            })
            .collect();
    }

    // Fallback if manifest.json is missing
    let exe = find_executable("148.0.7778.215", None);
    vec![KernelInfo {
        version: "148.0.7778.215".to_string(),
        status: "recommended".to_string(),
        published_at: "2026-06-21T04:34:00Z".to_string(),
        patches_public: true,
        notes: "Fallback default kernel entry".to_string(),
        installed: exe.is_some(),
        executable_path: exe.map(|p| p.to_string_lossy().into_owned()),
        is_default: true,
    }]
}

const KERNEL_148_PATCH_OFFSET: u64 = 0x0d4d_7b06;
const KERNEL_148_PREFIX: [u8; 16] = [
    0x44, 0x89, 0xf8, 0xf2, 0x48, 0x0f, 0x2a, 0xc8, 0xf2, 0x0f, 0x5e, 0x0d, 0xda, 0x30, 0x36, 0x03,
];
const KERNEL_148_UNPATCHED: [u8; 16] = [
    0xf2, 0x0f, 0x58, 0x0d, 0x02, 0x4f, 0x23, 0x03, 0xf2, 0x0f, 0x59, 0x0d, 0x2a, 0x94, 0x23, 0x03,
];
const KERNEL_148_PATCHED: [u8; 16] = [
    0xf2, 0x0f, 0x59, 0x0d, 0x32, 0x94, 0x23, 0x03, 0xf2, 0x0f, 0x58, 0x0d, 0x6a, 0x6f, 0xae, 0x03,
];
const KERNEL_148_SUFFIX: [u8; 8] = [0x4c, 0x89, 0xf1, 0xe8, 0x62, 0xec, 0x0e, 0x01];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotfixStatus {
    NotApplicable,
    AlreadyPatched,
    NeedsPatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum HotfixError {
    NotWritable(String),
    Failed(String),
}

impl HotfixError {
    fn message(&self) -> &str {
        match self {
            HotfixError::NotWritable(msg) | HotfixError::Failed(msg) => msg,
        }
    }
}

fn is_not_writable_io_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    #[cfg(windows)]
    {
        return matches!(error.raw_os_error(), Some(5 | 32));
    }
    #[cfg(unix)]
    {
        return matches!(error.raw_os_error(), Some(30));
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

fn inspect_kernel_148_text_metrics(chrome_exe: &Path) -> Result<HotfixStatus, HotfixError> {
    let Some(dir) = chrome_exe.parent() else {
        return Ok(HotfixStatus::NotApplicable);
    };
    let dll_path = dir.join("chrome.dll");
    let meta = match fs::metadata(&dll_path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HotfixStatus::NotApplicable);
        }
        Err(error) => {
            return Err(HotfixError::Failed(format!(
                "读取内核 chrome.dll 元数据失败 ({}): {error}",
                dll_path.display()
            )));
        }
    };
    if !meta.is_file() || meta.len() < KERNEL_148_PATCH_OFFSET + 40 {
        return Ok(HotfixStatus::NotApplicable);
    }

    let mut buf = [0u8; 40];
    let mut reader = fs::File::open(&dll_path)
        .map_err(|e| HotfixError::Failed(format!("读取内核 chrome.dll 失败: {e}")))?;
    reader
        .seek(SeekFrom::Start(KERNEL_148_PATCH_OFFSET))
        .map_err(|e| HotfixError::Failed(format!("定位 chrome.dll TextMetrics 指令失败: {e}")))?;
    reader
        .read_exact(&mut buf)
        .map_err(|e| HotfixError::Failed(format!("读取 chrome.dll TextMetrics 指令失败: {e}")))?;

    if buf[0..16] != KERNEL_148_PREFIX || buf[32..40] != KERNEL_148_SUFFIX {
        return Ok(HotfixStatus::NotApplicable);
    }
    if buf[16..32] == KERNEL_148_PATCHED {
        return Ok(HotfixStatus::AlreadyPatched);
    }
    if buf[16..32] == KERNEL_148_UNPATCHED {
        return Ok(HotfixStatus::NeedsPatch);
    }
    Ok(HotfixStatus::NotApplicable)
}

fn apply_kernel_148_text_metrics_hotfix(chrome_exe: &Path) -> Result<bool, HotfixError> {
    static HOTFIX_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = HOTFIX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    match inspect_kernel_148_text_metrics(chrome_exe)? {
        HotfixStatus::NotApplicable | HotfixStatus::AlreadyPatched => return Ok(false),
        HotfixStatus::NeedsPatch => {}
    }

    let Some(dir) = chrome_exe.parent() else {
        return Ok(false);
    };
    let dll_path = dir.join("chrome.dll");
    let map_write_err = |action: &str, e: std::io::Error| {
        let msg = format!("{action} ({}): {e}", dll_path.display());
        if is_not_writable_io_error(&e) {
            HotfixError::NotWritable(msg)
        } else {
            HotfixError::Failed(msg)
        }
    };

    let mut writer = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dll_path)
        .map_err(|e| map_write_err("打开 chrome.dll 应用 TextMetrics 热修复失败", e))?;
    writer
        .seek(SeekFrom::Start(KERNEL_148_PATCH_OFFSET + 16))
        .map_err(|e| map_write_err("定位 chrome.dll 写入偏移失败", e))?;
    writer
        .write_all(&KERNEL_148_PATCHED)
        .map_err(|e| map_write_err("写入 chrome.dll TextMetrics 热修复失败", e))?;
    writer
        .sync_all()
        .map_err(|e| map_write_err("刷盘 chrome.dll TextMetrics 热修复失败", e))?;
    drop(writer);

    match inspect_kernel_148_text_metrics(chrome_exe)? {
        HotfixStatus::AlreadyPatched => Ok(true),
        other => Err(HotfixError::Failed(format!(
            "chrome.dll TextMetrics 热修复写入后校验未通过 (status={other:?}): {}",
            dll_path.display()
        ))),
    }
}

/// 修复上游 FingerprintChromium 148.0.7778.215（`015-canvas-measure-text.patch`）的静态偏移bug：
/// 原生补丁误将 `factor = (u - 0.5) * 1e-5`（接近 0 甚至负数）直接传入 `TextMetrics::Shuffle`，
/// 导致 `ctx.measureText(text).width` 返回 `~0.0001` 或负值并暴露指纹异常。
///
/// 这里以精确字节签名校验（前 16B、中间 16B、后 8B 完全匹配）原位替换为等价的
/// `factor = u * 1e-5 + 0.999995 = 1.0 + (u - 0.5) * 1e-5 ∈ [0.999995, 1.000005]`；
/// 若已是修复后字节或非目标二进制则跳过；若需要补丁但失败则返回明确错误。
pub fn ensure_kernel_148_text_metrics_hotfix(chrome_exe: &Path) -> Result<bool, String> {
    apply_kernel_148_text_metrics_hotfix(chrome_exe).map_err(|e| e.message().to_string())
}

/// Chromium's Windows sandbox derives named-pipe paths from the executable
/// path.  Keep the executable path well below that limit so the browser does
/// not fail with an internal CHECK (observed as 0x80000003 in chrome.dll).
pub(crate) const WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS: usize = 120;
const KERNEL_STAGE_MARKER: &str = ".xiya-kernel-source";

pub(crate) fn kernel_exe_path_units(path: &Path) -> usize {
    path.to_string_lossy().encode_utf16().count()
}

fn kernel_exe_needs_short_staging(path: &Path) -> bool {
    cfg!(windows) && kernel_exe_path_units(path) > WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS
}

fn short_kernel_runtime_root() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TEMP").map(PathBuf::from))
        .ok_or_else(|| "无法确定用户数据目录，无法为过长内核路径创建短路径副本".to_string())?;
    Ok(base.join("XiyaBrowser").join("kr"))
}

fn file_stamp(path: &Path, out: &mut String) -> Result<(), String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("读取内核文件元数据失败 ({}): {e}", path.display()))?;
    let modified = meta
        .modified()
        .map_err(|e| format!("读取内核文件修改时间失败 ({}): {e}", path.display()))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("内核文件修改时间早于 Unix epoch ({}): {e}", path.display()))?;
    out.push_str(&format!(
        "{}:{}:{}\n",
        path.display(),
        meta.len(),
        modified.as_nanos()
    ));
    Ok(())
}

fn collect_kernel_fingerprint(dir: &Path, out: &mut String) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|e| format!("读取内核目录失败 ({}): {e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取内核目录项失败 ({}): {e}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取内核目录项类型失败 ({}): {e}", path.display()))?;
        if file_type.is_dir() {
            collect_kernel_fingerprint(&path, out)?;
        } else if file_type.is_file() {
            file_stamp(&path, out)?;
        } else {
            return Err(format!("内核目录包含不支持的文件类型: {}", path.display()));
        }
    }
    Ok(())
}

fn kernel_tree_fingerprint(kernel_exe: &Path) -> Result<String, String> {
    let source_dir = kernel_exe
        .parent()
        .ok_or_else(|| format!("内核可执行文件缺少父目录: {}", kernel_exe.display()))?;
    let mut material = String::new();
    collect_kernel_fingerprint(source_dir, &mut material)?;
    let digest = Sha256::digest(material.as_bytes());
    Ok(hex::encode(digest))
}

fn copy_kernel_tree(source_dir: &Path, destination_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(destination_dir)
        .map_err(|e| format!("创建内核短路径目录失败 ({}): {e}", destination_dir.display()))?;
    let mut entries = fs::read_dir(source_dir)
        .map_err(|e| format!("读取内核目录失败 ({}): {e}", source_dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("读取内核目录项失败 ({}): {e}", source_dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let source = entry.path();
        let file_name = entry.file_name();
        let destination = destination_dir.join(&file_name);
        let file_type = entry
            .file_type()
            .map_err(|e| format!("读取内核文件类型失败 ({}): {e}", source.display()))?;
        if file_type.is_dir() {
            copy_kernel_tree(&source, &destination)?;
        } else if file_type.is_file() {
            fs::copy(&source, &destination).map_err(|e| {
                format!("复制内核文件失败 ({} -> {}): {e}", source.display(), destination.display())
            })?;
            // Source installations (e.g. Program Files) may carry the readonly bit;
            // clear it on the user-writable staged copy so hotfixes can be applied.
            let meta = fs::metadata(&destination).map_err(|e| {
                format!("读取内核副本元数据失败 ({}): {e}", destination.display())
            })?;
            let mut perms = meta.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                fs::set_permissions(&destination, perms).map_err(|e| {
                    format!("移除内核副本只读属性失败 ({}): {e}", destination.display())
                })?;
            }
        } else {
            return Err(format!("内核目录包含不支持的文件类型: {}", source.display()));
        }
    }
    Ok(())
}

fn stage_kernel_to_runtime_root(
    kernel_exe: &Path,
    runtime_root: &Path,
) -> Result<PathBuf, String> {
    static STAGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = STAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let source_dir = kernel_exe
        .parent()
        .ok_or_else(|| format!("内核可执行文件缺少父目录: {}", kernel_exe.display()))?;
    let exe_name = kernel_exe
        .file_name()
        .ok_or_else(|| format!("内核可执行文件缺少文件名: {}", kernel_exe.display()))?;
    let fingerprint = kernel_tree_fingerprint(kernel_exe)?;
    let key = &fingerprint[..16];
    let destination_dir = runtime_root.join(key);
    let destination_exe = destination_dir.join(exe_name);
    let marker = destination_dir.join(KERNEL_STAGE_MARKER);

    let marker_matches = match fs::read_to_string(&marker) {
        Ok(content) => content == fingerprint,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("读取内核短路径标记失败 ({}): {error}", marker.display())),
    };
    if destination_exe.is_file() && marker_matches {
        return Ok(destination_exe);
    }

    fs::create_dir_all(runtime_root)
        .map_err(|e| format!("创建内核短路径根目录失败 ({}): {e}", runtime_root.display()))?;
    let temporary_dir = runtime_root.join(format!(".tmp-{}", uuid::Uuid::new_v4()));
    let copy_result = (|| -> Result<(), String> {
        copy_kernel_tree(source_dir, &temporary_dir)?;
        let fingerprint_after_copy = kernel_tree_fingerprint(kernel_exe)?;
        if fingerprint_after_copy != fingerprint {
            return Err("内核目录在复制期间发生变化，请重试".to_string());
        }
        fs::write(temporary_dir.join(KERNEL_STAGE_MARKER), &fingerprint)
            .map_err(|e| format!("写入内核短路径标记失败: {e}"))?;
        let mut stale_backup: Option<PathBuf> = None;
        if destination_dir.exists() {
            let concurrent_marker = fs::read_to_string(&marker).ok();
            if destination_exe.is_file()
                && concurrent_marker.as_deref() == Some(fingerprint_after_copy.as_str())
            {
                // Another process may have committed the same fingerprint while we copied.
                // Best-effort cleanup of our redundant temp copy; the committed copy wins.
                let _ = fs::remove_dir_all(&temporary_dir);
                return Ok(());
            }
            let backup = runtime_root.join(format!(".old-{}", uuid::Uuid::new_v4()));
            match fs::rename(&destination_dir, &backup) {
                Ok(()) => stale_backup = Some(backup),
                Err(error) => {
                    let marker_now = fs::read_to_string(&marker).ok();
                    if destination_exe.is_file()
                        && marker_now.as_deref() == Some(fingerprint_after_copy.as_str())
                    {
                        // Best-effort cleanup of our redundant temp copy; reuse the concurrent commit.
                        let _ = fs::remove_dir_all(&temporary_dir);
                        return Ok(());
                    }
                    return Err(format!(
                        "替换旧的内核短路径副本失败 ({}): {error}",
                        destination_dir.display()
                    ));
                }
            }
        }
        if let Err(error) = fs::rename(&temporary_dir, &destination_dir) {
            if let Some(backup) = stale_backup.as_ref() {
                // Best-effort rollback of the previous copy; the primary rename error is returned.
                let _ = fs::rename(backup, &destination_dir);
            }
            return Err(format!(
                "提交内核短路径副本失败 ({}): {error}",
                destination_dir.display()
            ));
        }
        if let Some(backup) = stale_backup {
            // Best-effort cleanup; a leftover backup does not affect this launch.
            let _ = fs::remove_dir_all(&backup);
        }
        Ok(())
    })();
    if let Err(error) = copy_result {
        // Best-effort cleanup of the failed temp copy; the primary staging error is returned.
        let _ = fs::remove_dir_all(&temporary_dir);
        return Err(error);
    }
    Ok(destination_exe)
}

/// Returns an executable path safe for Chromium's Windows sandbox. When the
/// installed kernel lives in a deep path, a verified short-path copy is cached
/// under the user's local app data directory instead of spawning from the long
/// path (which crashes Chromium 148 with STATUS_BREAKPOINT).
fn prepare_kernel_for_launch_with_root(
    kernel_exe: &Path,
    runtime_root_override: Option<&Path>,
) -> Result<PathBuf, String> {
    let kernel_exe = if kernel_exe.is_absolute() {
        kernel_exe.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("获取当前目录失败，无法解析内核路径: {e}"))?
            .join(kernel_exe)
    };
    let kernel_exe = kernel_exe.as_path();
    let mut needs_patch_fallback = false;
    if !kernel_exe_needs_short_staging(kernel_exe) {
        match inspect_kernel_148_text_metrics(kernel_exe) {
            Ok(HotfixStatus::NotApplicable | HotfixStatus::AlreadyPatched) => {
                return Ok(kernel_exe.to_path_buf());
            }
            Ok(HotfixStatus::NeedsPatch) => match apply_kernel_148_text_metrics_hotfix(kernel_exe) {
                Ok(_) => return Ok(kernel_exe.to_path_buf()),
                Err(HotfixError::NotWritable(_)) => {
                    needs_patch_fallback = true;
                }
                Err(HotfixError::Failed(msg)) => {
                    return Err(format!("KERNEL_HOTFIX_FAILED: {msg}"));
                }
            },
            Err(err) => {
                return Err(format!("KERNEL_HOTFIX_FAILED: {}", err.message()));
            }
        }
    }
    let runtime_root = match runtime_root_override {
        Some(root) => root.to_path_buf(),
        None => short_kernel_runtime_root()?,
    };
    let exe_name = kernel_exe
        .file_name()
        .ok_or_else(|| format!("内核可执行文件缺少文件名: {}", kernel_exe.display()))?;
    let probe_exe = runtime_root.join("0000000000000000").join(exe_name);
    let probe_units = kernel_exe_path_units(&probe_exe);
    if cfg!(windows) && probe_units > WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS {
        return Err(format!(
            "内核路径过长且用户短路径根目录仍过长（预计 {} 字符，限制 {}）：{}",
            probe_units,
            WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS,
            runtime_root.display()
        ));
    }
    let staged_exe = stage_kernel_to_runtime_root(kernel_exe, &runtime_root)?;
    let staged_units = kernel_exe_path_units(&staged_exe);
    if cfg!(windows) && staged_units > WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS {
        return Err(format!(
            "内核路径过长且短路径副本仍超过安全长度（{} 字符，限制 {}）：{}",
            staged_units,
            WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS,
            staged_exe.display()
        ));
    }
    if let Err(err) = apply_kernel_148_text_metrics_hotfix(&staged_exe) {
        return Err(format!("KERNEL_HOTFIX_FAILED: {}", err.message()));
    }
    match inspect_kernel_148_text_metrics(&staged_exe) {
        Ok(HotfixStatus::AlreadyPatched) => {}
        Ok(HotfixStatus::NotApplicable) if !needs_patch_fallback => {}
        Ok(status) => {
            return Err(format!(
                "KERNEL_HOTFIX_FAILED: 短路径内核副本 TextMetrics 补丁校验失败 (status={status:?}): {}",
                staged_exe.display()
            ));
        }
        Err(err) => {
            return Err(format!("KERNEL_HOTFIX_FAILED: {}", err.message()));
        }
    }
    Ok(staged_exe)
}

pub(crate) fn prepare_kernel_for_launch(kernel_exe: &Path) -> Result<PathBuf, String> {
    prepare_kernel_for_launch_with_root(kernel_exe, None)
}

pub fn resolve_kernel_executable(requested_version: &str) -> Result<PathBuf, String> {
    let kernels = list_kernels();
    if let Some(found) = kernels.iter().find(|k| k.version == requested_version) {
        if let Some(path) = &found.executable_path {
            return Ok(PathBuf::from(path));
        }
        let install_location = custom_kernel_root()
            .or_else(|| std::env::var_os("LOCALAPPDATA").map(|dir| user_kernel_root(Path::new(&dir))))
            .unwrap_or_else(resolve_kernel_root);
        return Err(format!(
            "内核 {requested_version} 未安装。可切换到已安装的内核，或将此版本解压至 {}",
            install_location.join(requested_version).display()
        ));
    }
    // Try default installed kernel if requested is unknown
    if let Some(def) = kernels.iter().find(|k| k.is_default && k.installed) {
        if let Some(path) = &def.executable_path {
            return Ok(PathBuf::from(path));
        }
    }
    Err(format!("找不到可用内核版本: {requested_version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_repo_manifest_and_detects_installed_148() {
        let kernels = list_kernels();
        assert!(!kernels.is_empty());
        let k148 = kernels.iter().find(|k| k.version == "148.0.7778.215");
        assert!(k148.is_some(), "manifest should contain 148.0.7778.215");
        let k148 = k148.unwrap();
        assert!(k148.is_default);
        assert!(k148.installed, "148.0.7778.215 executable should be detected on disk");
    }

    #[test]
    fn bundled_kernel_takes_priority_and_optional_user_kernel_is_detected() {
        let base = std::env::temp_dir().join(format!("xiya-kernel-test-{}", uuid::Uuid::new_v4()));
        for (platform, relative) in [
            ("windows-x64", "chrome.exe"),
            ("linux-x64", "chrome"),
            ("macos", "Chromium.app/Contents/MacOS/Chromium"),
        ] {
            let platform_base = base.join(platform);
            let install = platform_base.join("installed");
            let cwd = platform_base.join("elsewhere");
            let local_app_data = platform_base.join("local");
            let bundle_root = install.join("kernel");
            let cwd_root = cwd.join("kernel");
            let user_root = user_kernel_root(&local_app_data);

            let default_path = bundle_root.join("148.0.7778.215").join(relative);
            let cwd_path = cwd_root.join("148.0.7778.215").join(relative);
            let optional_path = user_root.join("150.0.7871.186").join(relative);
            for path in [&default_path, &cwd_path, &optional_path] {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"").unwrap();
            }
            for root in [&bundle_root, &cwd_root] {
                fs::write(root.join("manifest.json"), include_str!("../../../../kernel/manifest.json")).unwrap();
            }

            let roots = find_kernel_roots(Some(&install.join("xiya-browser")), Some(&cwd), Some(&local_app_data));
            assert_eq!(roots, [bundle_root, user_root]);
            let kernels = list_kernels_for_platform(&roots, platform);
            for (version, path) in [("148.0.7778.215", default_path), ("150.0.7871.186", optional_path)] {
                let kernel = kernels.iter().find(|item| item.version == version).unwrap();
                assert_eq!(kernel.executable_path.as_deref().map(Path::new), Some(path.as_path()));
            }
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn discovers_packaged_unix_kernels() {
        let base = std::env::temp_dir().join(format!("xiya-unix-kernel-test-{}", uuid::Uuid::new_v4()));
        for (platform, executable, root, relative) in [
            ("linux-x64", base.join("linux/xiya-browser"), base.join("linux/kernel"), "chrome"),
            ("macos", base.join("Xiya.app/Contents/MacOS/xiya-browser"), base.join("Xiya.app/Contents/Resources/kernel"), "Chromium.app/Contents/MacOS/Chromium"),
        ] {
            let kernel_exe = root.join("148.0.7778.215").join(relative);
            fs::create_dir_all(kernel_exe.parent().unwrap()).unwrap();
            fs::write(&kernel_exe, b"").unwrap();
            fs::write(root.join("manifest.json"), include_str!("../../../../kernel/manifest.json")).unwrap();
            let roots = find_kernel_roots(Some(&executable), None, None);
            assert_eq!(roots[0], root);
            let kernels = list_kernels_for_platform(&roots, platform);
            let kernel = kernels.iter().find(|k| k.version == "148.0.7778.215").unwrap();
            assert_eq!(kernel.executable_path.as_deref().map(Path::new), Some(kernel_exe.as_path()));
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn hotfixes_synthetic_dll_idempotently_and_skips_unrelated_bytes() {
        const PATCH_OFFSET: u64 = 0x0d4d_7b06;
        const PREFIX: [u8; 16] = [
            0x44, 0x89, 0xf8, 0xf2, 0x48, 0x0f, 0x2a, 0xc8, 0xf2, 0x0f, 0x5e, 0x0d, 0xda, 0x30,
            0x36, 0x03,
        ];
        const UNPATCHED: [u8; 16] = [
            0xf2, 0x0f, 0x58, 0x0d, 0x02, 0x4f, 0x23, 0x03, 0xf2, 0x0f, 0x59, 0x0d, 0x2a, 0x94,
            0x23, 0x03,
        ];
        const PATCHED: [u8; 16] = [
            0xf2, 0x0f, 0x59, 0x0d, 0x32, 0x94, 0x23, 0x03, 0xf2, 0x0f, 0x58, 0x0d, 0x6a, 0x6f,
            0xae, 0x03,
        ];
        const SUFFIX: [u8; 8] = [0x4c, 0x89, 0xf1, 0xe8, 0x62, 0xec, 0x0e, 0x01];

        let base = std::env::temp_dir().join(format!("xiya-hotfix-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let exe_path = base.join("chrome.exe");
        let dll_path = base.join("chrome.dll");
        fs::write(&exe_path, b"").unwrap();

        // 1. Unrelated bytes at PATCH_OFFSET should safely return Ok(false) untouched.
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .read(true)
                .open(&dll_path)
                .unwrap();
            file.seek(SeekFrom::Start(PATCH_OFFSET)).unwrap();
            file.write_all(&[0x90u8; 40]).unwrap();
            file.sync_all().unwrap();
        }
        assert!(!ensure_kernel_148_text_metrics_hotfix(&exe_path).unwrap());

        // 2. Exact PREFIX + UNPATCHED + SUFFIX should patch once and be idempotent on retry.
        {
            let mut file = OpenOptions::new().write(true).open(&dll_path).unwrap();
            file.seek(SeekFrom::Start(PATCH_OFFSET)).unwrap();
            file.write_all(&PREFIX).unwrap();
            file.write_all(&UNPATCHED).unwrap();
            file.write_all(&SUFFIX).unwrap();
            file.sync_all().unwrap();
        }
        assert!(ensure_kernel_148_text_metrics_hotfix(&exe_path).unwrap());
        assert!(!ensure_kernel_148_text_metrics_hotfix(&exe_path).unwrap());

        let mut actual = [0u8; 40];
        let mut reader = fs::File::open(&dll_path).unwrap();
        reader.seek(SeekFrom::Start(PATCH_OFFSET)).unwrap();
        reader.read_exact(&mut actual).unwrap();
        assert_eq!(&actual[0..16], &PREFIX);
        assert_eq!(&actual[16..32], &PATCHED);
        assert_eq!(&actual[32..40], &SUFFIX);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn detects_windows_kernel_paths_that_need_short_staging() {
        let short = PathBuf::from(r"C:\Program Files\Xiya Browser\kernel\148.0.7778.215\chrome.exe");
        let long = PathBuf::from(format!(
            "C:\\Users\\qa\\{},\\chrome.exe",
            "deep-segment".repeat(10)
        ));
        assert!(!kernel_exe_needs_short_staging(&short));
        assert!(kernel_exe_needs_short_staging(&long));
    }

    #[test]
    fn stages_kernel_tree_to_short_runtime_root_and_reuses_fresh_cache() {
        let base = std::env::temp_dir().join(format!("xk{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let source_dir = base.join("source-kernel");
        let runtime_root = base.join("kr");
        fs::create_dir_all(source_dir.join("locales")).unwrap();
        fs::write(source_dir.join("chrome.exe"), b"fake-exe").unwrap();
        fs::write(source_dir.join("chrome.dll"), b"fake-dll").unwrap();
        fs::write(source_dir.join("locales").join("zh-CN.pak"), b"locale").unwrap();

        let source_exe = source_dir.join("chrome.exe");
        let first = stage_kernel_to_runtime_root(&source_exe, &runtime_root).unwrap();
        assert_ne!(first, source_exe);
        assert!(first.starts_with(&runtime_root));
        let first_dir = first.parent().unwrap();
        assert_eq!(fs::read(first_dir.join("chrome.dll")).unwrap(), b"fake-dll");
        assert_eq!(fs::read(first_dir.join("locales").join("zh-CN.pak")).unwrap(), b"locale");
        assert_eq!(first.file_name().and_then(|name| name.to_str()), Some("chrome.exe"));

        let second = stage_kernel_to_runtime_root(&source_exe, &runtime_root).unwrap();
        assert_eq!(second, first, "unchanged source should reuse staged kernel");

        fs::write(source_dir.join("chrome.dll"), b"fake-dll-updated").unwrap();
        let third = stage_kernel_to_runtime_root(&source_exe, &runtime_root).unwrap();
        assert_ne!(third, first, "changed source must invalidate cache");
        assert_eq!(fs::read(third.parent().unwrap().join("chrome.dll")).unwrap(), b"fake-dll-updated");

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn prepare_kernel_for_launch_stages_deep_path_into_safe_short_root() {
        let base = std::env::temp_dir().join(format!("xk{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let mut source_dir = base.join("source");
        for index in 0..8 {
            source_dir = source_dir.join(format!("deep-segment-{index:02}"));
        }
        fs::create_dir_all(&source_dir).unwrap();
        fs::write(source_dir.join("chrome.exe"), b"fake-exe").unwrap();
        fs::write(source_dir.join("chrome.dll"), b"fake-dll").unwrap();
        let source_exe = source_dir.join("chrome.exe");
        assert!(kernel_exe_needs_short_staging(&source_exe));

        let runtime_root = base.join("kr");
        if kernel_exe_path_units(&runtime_root.join("0000000000000000").join("chrome.exe"))
            > WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS
        {
            let _ = fs::remove_dir_all(&base);
            return;
        }
        let staged = prepare_kernel_for_launch_with_root(&source_exe, Some(&runtime_root)).unwrap();
        assert_ne!(staged, source_exe);
        assert!(staged.starts_with(&runtime_root));
        assert!(kernel_exe_path_units(&staged) <= WINDOWS_SAFE_KERNEL_EXE_PATH_UNITS);
        assert!(staged.is_file());

        let _ = fs::remove_dir_all(&base);
    }

    fn write_synthetic_unpatched_dll(dll_path: &Path) {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(dll_path)
            .unwrap();
        file.seek(SeekFrom::Start(KERNEL_148_PATCH_OFFSET)).unwrap();
        file.write_all(&KERNEL_148_PREFIX).unwrap();
        file.write_all(&KERNEL_148_UNPATCHED).unwrap();
        file.write_all(&KERNEL_148_SUFFIX).unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn prepare_kernel_stages_and_patches_readonly_unpatched_dll() {
        let base = std::env::temp_dir().join(format!("xkr{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let source_dir = base.join("src");
        let runtime_root = base.join("kr");
        fs::create_dir_all(&source_dir).unwrap();
        let source_exe = source_dir.join("chrome.exe");
        let source_dll = source_dir.join("chrome.dll");
        fs::write(&source_exe, b"fake-exe").unwrap();
        write_synthetic_unpatched_dll(&source_dll);

        let mut perms = fs::metadata(&source_dll).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&source_dll, perms).unwrap();

        let staged = prepare_kernel_for_launch_with_root(&source_exe, Some(&runtime_root))
            .expect("readonly unpatched kernel should stage into writable root and patch");
        assert_ne!(staged, source_exe);
        assert!(staged.starts_with(&runtime_root));
        assert_eq!(
            inspect_kernel_148_text_metrics(&staged).unwrap(),
            HotfixStatus::AlreadyPatched
        );
        // Original read-only source stays untouched.
        assert_eq!(
            inspect_kernel_148_text_metrics(&source_exe).unwrap(),
            HotfixStatus::NeedsPatch
        );

        let mut reset_perms = fs::metadata(&source_dll).unwrap().permissions();
        reset_perms.set_readonly(false);
        let _ = fs::set_permissions(&source_dll, reset_perms);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn prepare_kernel_fails_closed_when_staged_copy_unwritable() {
        let base = std::env::temp_dir().join(format!("xkf{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        let source_dir = base.join("src");
        let runtime_root = base.join("kr");
        fs::create_dir_all(&source_dir).unwrap();
        let source_exe = source_dir.join("chrome.exe");
        let source_dll = source_dir.join("chrome.dll");
        fs::write(&source_exe, b"fake-exe").unwrap();
        write_synthetic_unpatched_dll(&source_dll);

        // Pre-populate a matching staged cache whose chrome.dll is unpatched and readonly.
        let fingerprint = kernel_tree_fingerprint(&source_exe).unwrap();
        let key = &fingerprint[..16];
        let staged_dir = runtime_root.join(key);
        fs::create_dir_all(&staged_dir).unwrap();
        fs::copy(&source_exe, staged_dir.join("chrome.exe")).unwrap();
        let staged_dll = staged_dir.join("chrome.dll");
        fs::copy(&source_dll, &staged_dll).unwrap();
        fs::write(staged_dir.join(KERNEL_STAGE_MARKER), &fingerprint).unwrap();

        let mut src_perms = fs::metadata(&source_dll).unwrap().permissions();
        src_perms.set_readonly(true);
        fs::set_permissions(&source_dll, src_perms).unwrap();
        let mut staged_perms = fs::metadata(&staged_dll).unwrap().permissions();
        staged_perms.set_readonly(true);
        fs::set_permissions(&staged_dll, staged_perms).unwrap();

        let err = prepare_kernel_for_launch_with_root(&source_exe, Some(&runtime_root))
            .expect_err("must fail closed when staged chrome.dll cannot be patched");
        assert!(
            err.contains("KERNEL_HOTFIX_FAILED"),
            "expected structured KERNEL_HOTFIX_FAILED error, got: {err}"
        );

        for path in [&source_dll, &staged_dll] {
            let mut p = fs::metadata(path).unwrap().permissions();
            p.set_readonly(false);
            let _ = fs::set_permissions(path, p);
        }
        let _ = fs::remove_dir_all(&base);
    }
}
