use std::collections::HashMap;
use std::fs;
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

    // Tauri's Windows resource directory is the main executable's directory.
    // Always prefer those resources to any matching tree in the working directory.
    let exe_dir = executable.and_then(Path::parent);
    let bundled = exe_dir
        .map(|dir| dir.join("kernel"))
        .filter(|dir| dir.join("manifest.json").is_file());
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

fn find_executable_in_version_dir(version_dir: &Path, rel_hint: Option<&str>) -> Option<PathBuf> {
    if let Some(hint) = rel_hint {
        let p = version_dir.join(hint);
        if p.is_file() {
            return Some(p);
        }
    }
    let direct = version_dir.join("chrome.exe");
    if direct.is_file() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(version_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let nested = path.join("chrome.exe");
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
    let find_executable = |version: &str, hint: Option<&str>| {
        roots
            .iter()
            .find_map(|root| find_executable_in_version_dir(&root.join(version), hint))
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
                    .get("windows-x64")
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
        assert!(k148.installed, "148.0.7778.215 chrome.exe should be detected on disk");
    }

    #[test]
    fn bundled_kernel_takes_priority_and_optional_user_kernel_is_detected() {
        let base = std::env::temp_dir().join(format!("xiya-kernel-test-{}", uuid::Uuid::new_v4()));
        let install = base.join("installed");
        let cwd = base.join("elsewhere");
        let local_app_data = base.join("local");
        let bundle_root = install.join("kernel");
        let cwd_root = cwd.join("kernel");
        let user_root = user_kernel_root(&local_app_data);

        let default_path = bundle_root.join("148.0.7778.215/chrome.exe");
        let cwd_path = cwd_root.join("148.0.7778.215/chrome.exe");
        let optional_path = user_root.join("150.0.7871.186/chrome.exe");
        for path in [&default_path, &cwd_path, &optional_path] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"").unwrap();
        }
        for root in [&bundle_root, &cwd_root] {
            fs::write(
                root.join("manifest.json"),
                include_str!("../../../../kernel/manifest.json"),
            )
            .unwrap();
        }

        let roots = find_kernel_roots(
            Some(&install.join("xiya-browser.exe")),
            Some(&cwd),
            Some(&local_app_data),
        );
        assert_eq!(roots, [bundle_root, user_root]);
        let kernels = list_kernels_in(&roots);
        for (version, path) in [
            ("148.0.7778.215", default_path),
            ("150.0.7871.186", optional_path),
        ] {
            let kernel = kernels.iter().find(|item| item.version == version).unwrap();
            assert_eq!(
                kernel.executable_path.as_deref().map(Path::new),
                Some(path.as_path())
            );
        }
        fs::remove_dir_all(base).unwrap();
    }
}
