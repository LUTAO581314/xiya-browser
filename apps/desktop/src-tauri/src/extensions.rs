use std::fs;
use std::path::Path;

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
