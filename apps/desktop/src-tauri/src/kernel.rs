use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;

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

/// 修复上游 FingerprintChromium 148.0.7778.215（`015-canvas-measure-text.patch`）的静态偏移bug：
/// 原生补丁误将 `factor = (u - 0.5) * 1e-5`（接近 0 甚至负数）直接传入 `TextMetrics::Shuffle`，
/// 导致 `ctx.measureText(text).width` 返回 `~0.0001` 或负值并暴露指纹异常。
///
/// 这里以精确字节签名校验（前 16B、中间 16B、后 8B 完全匹配）原位替换为等价的
/// `factor = u * 1e-5 + 0.999995 = 1.0 + (u - 0.5) * 1e-5 ∈ [0.999995, 1.000005]`；
/// 若已是修复后字节、或非目标二进制（只读目录 / 测试空文件 / 其他内核版本），则安全跳过，绝不阻塞启动。
pub fn ensure_kernel_148_text_metrics_hotfix(chrome_exe: &Path) -> Result<bool, String> {
    static HOTFIX_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    const PATCH_OFFSET: u64 = 0x0d4d_7b06;
    const PREFIX: [u8; 16] = [
        0x44, 0x89, 0xf8, 0xf2, 0x48, 0x0f, 0x2a, 0xc8, 0xf2, 0x0f, 0x5e, 0x0d, 0xda, 0x30, 0x36,
        0x03,
    ];
    const UNPATCHED: [u8; 16] = [
        0xf2, 0x0f, 0x58, 0x0d, 0x02, 0x4f, 0x23, 0x03, 0xf2, 0x0f, 0x59, 0x0d, 0x2a, 0x94, 0x23,
        0x03,
    ];
    const PATCHED: [u8; 16] = [
        0xf2, 0x0f, 0x59, 0x0d, 0x32, 0x94, 0x23, 0x03, 0xf2, 0x0f, 0x58, 0x0d, 0x6a, 0x6f, 0xae,
        0x03,
    ];
    const SUFFIX: [u8; 8] = [0x4c, 0x89, 0xf1, 0xe8, 0x62, 0xec, 0x0e, 0x01];

    let _guard = HOTFIX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dir) = chrome_exe.parent() else {
        return Ok(false);
    };
    let dll_path = dir.join("chrome.dll");
    let Ok(meta) = fs::metadata(&dll_path) else {
        return Ok(false);
    };
    if !meta.is_file() || meta.len() < PATCH_OFFSET + 40 {
        return Ok(false);
    }

    let mut buf = [0u8; 40];
    {
        let mut reader = fs::File::open(&dll_path)
            .map_err(|e| format!("读取内核 chrome.dll 失败: {e}"))?;
        reader
            .seek(SeekFrom::Start(PATCH_OFFSET))
            .map_err(|e| format!("定位 chrome.dll TextMetrics 指令失败: {e}"))?;
        reader
            .read_exact(&mut buf)
            .map_err(|e| format!("读取 chrome.dll TextMetrics 指令失败: {e}"))?;
    }

    if buf[0..16] != PREFIX || buf[32..40] != SUFFIX {
        return Ok(false);
    }
    if buf[16..32] == PATCHED {
        return Ok(false);
    }
    if buf[16..32] != UNPATCHED {
        return Ok(false);
    }

    let mut writer = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dll_path)
        .map_err(|e| format!("打开 chrome.dll 应用 TextMetrics 热修复失败: {e}"))?;
    writer
        .seek(SeekFrom::Start(PATCH_OFFSET + 16))
        .map_err(|e| format!("定位 chrome.dll 写入偏移失败: {e}"))?;
    writer
        .write_all(&PATCHED)
        .map_err(|e| format!("写入 chrome.dll TextMetrics 热修复失败: {e}"))?;
    writer
        .sync_all()
        .map_err(|e| format!("刷盘 chrome.dll TextMetrics 热修复失败: {e}"))?;
    Ok(true)
}

pub fn resolve_kernel_executable(requested_version: &str) -> Result<PathBuf, String> {
    let kernels = list_kernels();
    if let Some(found) = kernels.iter().find(|k| k.version == requested_version) {
        if let Some(path) = &found.executable_path {
            let exe = PathBuf::from(path);
            let _ = ensure_kernel_148_text_metrics_hotfix(&exe);
            return Ok(exe);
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
            let exe = PathBuf::from(path);
            let _ = ensure_kernel_148_text_metrics_hotfix(&exe);
            return Ok(exe);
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
}
