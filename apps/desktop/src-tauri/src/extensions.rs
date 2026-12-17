use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::models::ExtensionItem;

#[derive(Debug, Deserialize)]
struct ChromeManifest {
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
}

pub fn inspect_extension_dir(dir: &Path) -> Result<(String, String, String), String> {
    if !dir.is_dir() {
        return Err(format!("扩展目录不存在: {}", dir.display()));
    }
    let manifest_path = dir.join("manifest.json");
    if !manifest_path.is_file() {
        return Err(format!("目录内未找到 manifest.json: {}", dir.display()));
    }
    let raw = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("读取 manifest.json 失败: {e}"))?;
    let parsed = serde_json::from_str::<ChromeManifest>(&raw)
        .map_err(|e| format!("解析 manifest.json 失败: {e}"))?;
    let folder_name = dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Extension".to_string());
    let name = parsed
        .name
        .filter(|n| !n.starts_with("__MSG_"))
        .unwrap_or(folder_name);
    let version = parsed.version.unwrap_or_else(|| "1.0.0".to_string());
    let description = parsed
        .description
        .filter(|d| !d.starts_with("__MSG_"))
        .unwrap_or_else(|| "本地导入的 Chrome 扩展".to_string());
    Ok((name, version, description))
}

pub fn scan_data_extensions(data_dir: &Path, existing: &mut Vec<ExtensionItem>) {
    let ext_root = data_dir.join("extensions");
    if !ext_root.is_dir() {
        return;
    }
    if let Ok(entries) = fs::read_dir(&ext_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("manifest.json").is_file() {
                let path_str = path.to_string_lossy().into_owned();
                let already = existing.iter().any(|e| e.path.eq_ignore_ascii_case(&path_str));
                if !already {
                    if let Ok((name, version, description)) = inspect_extension_dir(&path) {
                        existing.push(ExtensionItem {
                            id: format!("ext-{}", &uuid::Uuid::new_v4().to_string()[..8]),
                            name,
                            version,
                            description,
                            path: path_str,
                            scope: "ALL".to_string(),
                            enabled: true,
                        });
                    }
                }
            }
        }
    }
}

pub fn resolve_profile_extension_paths(
    profile_platform: &str,
    profile_group: &str,
    profile_ext_ids: &[String],
    all_extensions: &[ExtensionItem],
) -> Vec<String> {
    let mut paths = Vec::new();
    for ext in all_extensions {
        if !ext.enabled {
            continue;
        }
        let matches_explicit = profile_ext_ids.iter().any(|id| id == &ext.id);
        let matches_scope = ext.scope.eq_ignore_ascii_case("ALL")
            || ext
                .scope
                .strip_prefix("GROUP:")
                .map(|g| !profile_group.is_empty() && g == profile_group)
                .unwrap_or(false)
            || (!profile_platform.is_empty()
                && !ext.scope.eq_ignore_ascii_case("MANUAL")
                && ext.scope.eq_ignore_ascii_case(profile_platform));
        if (matches_explicit || matches_scope)
            && !ext.path.contains(',')
            && Path::new(&ext.path).join("manifest.json").is_file()
        {
            paths.push(ext.path.clone());
        }
    }
    paths
}


const CANVAS_FIX_MANIFEST: &str =
    include_str!("../internal-extensions/canvas-text-fix/manifest.json");
const CANVAS_FIX_SCRIPT: &str = include_str!("../internal-extensions/canvas-text-fix/fix.js");

/// Chromium fingerprint builds up to 150 multiply Canvas text metrics by a tiny
/// factor (upstream `double noise_x = norm_x * 0.00001;`). The bundled extension
/// repairs the getters from DOM measurements, so spoofing stays enabled.
pub fn kernel_may_have_scaled_canvas_metrics(kernel_version: &str) -> bool {
    kernel_version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 148)
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if fs::read_to_string(path).map(|old| old == content).unwrap_or(false) {
        return Ok(());
    }
    let tmp = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        uuid::Uuid::new_v4()
    ));
    fs::write(&tmp, content).map_err(|e| format!("写入内置扩展失败 ({}): {e}", tmp.display()))?;
    if fs::rename(&tmp, path).is_err() {
        // Windows cannot rename over an existing file.
        let _ = fs::remove_file(path);
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("安装内置扩展失败 ({}): {err}", path.display()));
        }
    }
    Ok(())
}

/// Materialize the built-in Canvas text-metrics repair extension under
/// `data_dir/internal-extensions` (kept out of `data_dir/extensions` so it does
/// not show up as a user extension).
pub fn ensure_internal_canvas_extension(data_dir: &Path) -> Result<PathBuf, String> {
    let root: PathBuf = data_dir.join("internal-extensions").join("canvas-text-fix");
    fs::create_dir_all(&root)
        .map_err(|e| format!("创建内置扩展目录失败 ({}): {e}", root.display()))?;
    write_if_changed(&root.join("manifest.json"), CANVAS_FIX_MANIFEST)?;
    write_if_changed(&root.join("fix.js"), CANVAS_FIX_SCRIPT)?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_canvas_extension_is_written_once_and_kept_out_of_user_extensions() {
        let dir = std::env::temp_dir().join(format!("xiya-ext-test-{}", uuid::Uuid::new_v4()));
        let ext = ensure_internal_canvas_extension(&dir).unwrap();
        assert!(ext.join("manifest.json").is_file());
        assert!(ext.join("fix.js").is_file());
        assert!(!dir.join("extensions").exists());
        // A second call with unchanged content leaves files in place.
        let before = fs::metadata(ext.join("fix.js")).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        ensure_internal_canvas_extension(&dir).unwrap();
        let after = fs::metadata(ext.join("fix.js")).unwrap().modified().unwrap();
        assert_eq!(before, after);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scaled_metrics_kernel_detection_starts_at_148() {
        assert!(!kernel_may_have_scaled_canvas_metrics("142.0.7444.175"));
        assert!(kernel_may_have_scaled_canvas_metrics("148.0.7778.215"));
        assert!(kernel_may_have_scaled_canvas_metrics("150.0.7871.186"));
        assert!(!kernel_may_have_scaled_canvas_metrics(""));
    }
}
