//! 环境清洗与自检（Environment Hygiene & Self-Check）：
//! - 自检：检查指纹内核、本地配置加密、多账号防关联（重复指纹种子 / 代理复用）、
//!   失效代理与扩展引用、残留浏览器锁文件、孤立环境目录及可释放缓存体积。
//! - 清洗：在严格跳过运行中环境、完整保留账号 Cookie / Local Storage / IndexedDB / Preferences
//!   的前提下，安全清理缓存与崩溃转储、异常退出残留锁、孤立目录与失效引用，并支持可选修复重复种子。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::kernel::resolve_kernel_executable;
use crate::launcher::list_running_sessions;
use crate::models::{PersistedState, Profile};
use crate::{fresh_profile_seed, local_timestamp, AppContext};

/// 仅包含可安全删除的缓存与崩溃转储目录；绝不触碰 Cookies / Local Storage / IndexedDB / Preferences。
const SAFE_CACHE_DIRS: &[&str] = &[
    "Default/Cache",
    "Default/Code Cache",
    "Default/GPUCache",
    "Default/DawnWebGPUCache",
    "Default/DawnGraphiteCache",
    "Default/Service Worker/CacheStorage",
    "Default/Service Worker/ScriptCache",
    "GrShaderCache",
    "ShaderCache",
    "GraphiteDawnCache",
    "Crashpad",
    "BrowserMetrics",
];

/// 未运行环境中的残留锁文件或临时文件。
const STALE_LOCK_AND_TEMP_FILES: &[&str] = &[
    "SingletonLock",
    "SingletonCookie",
    "SingletonSocket",
    "lockfile",
    "Default/Preferences.tmp",
    "BrowserMetrics-spare.pma",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheckItem {
    pub id: String,
    pub title: String,
    /// `"ok"` | `"warn"` | `"error"`
    pub level: String,
    pub summary: String,
    pub details: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentHealthReport {
    pub checked_at: String,
    /// `"ok"` | `"warn"` | `"error"`
    pub overall: String,
    pub total_profiles: usize,
    pub running_profiles: usize,
    pub reclaimable_bytes: u64,
    pub duplicate_seed_count: usize,
    pub stale_lock_count: usize,
    pub orphan_dir_count: usize,
    pub broken_ref_count: usize,
    pub items: Vec<HealthCheckItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HygieneCleanOptions {
    pub clear_browser_cache: bool,
    pub clear_stale_locks_and_temp: bool,
    pub remove_orphan_dirs_and_refs: bool,
    pub repair_duplicate_seeds: bool,
}

impl Default for HygieneCleanOptions {
    fn default() -> Self {
        Self {
            clear_browser_cache: true,
            clear_stale_locks_and_temp: true,
            remove_orphan_dirs_and_refs: true,
            repair_duplicate_seeds: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HygieneCleanResult {
    pub freed_bytes: u64,
    pub cleaned_profiles: usize,
    pub cleared_locks: usize,
    pub removed_orphan_dirs: usize,
    pub repaired_refs: usize,
    pub repaired_seeds: usize,
    pub skipped_running: usize,
    pub report: EnvironmentHealthReport,
}

fn is_safe_real_path(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => !meta.file_type().is_symlink(),
        Err(_) => false,
    }
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    let mut total: u64 = 0;
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        total = total.saturating_add(dir_size_bytes(&entry.path()));
    }
    total
}

fn list_state_temp_files(data_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(data_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_safe_real_path(&path) || !path.is_file() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "state.json.tmp"
            || (name.starts_with("state.json.") && name.ends_with(".tmp"))
        {
            let is_recent = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| std::time::SystemTime::now().duration_since(mtime).ok())
                .is_some_and(|age| age < std::time::Duration::from_secs(60));
            if !is_recent {
                found.push(path);
            }
        }
    }
    found
}

fn list_orphan_profile_dirs(
    data_dir: &Path,
    profiles: &[Profile],
    running_ids: &HashSet<String>,
) -> Vec<PathBuf> {
    let profiles_root = data_dir.join("profiles");
    let Ok(entries) = fs::read_dir(&profiles_root) else {
        return Vec::new();
    };
    let known: HashSet<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
    let mut orphans = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_safe_real_path(&path) || !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if known.contains(name.as_str()) || running_ids.contains(name.as_str()) {
            continue;
        }
        // 如果是仍在恢复期的 `.deleting-<known_id>`，不要当成孤立目录误删。
        if let Some(target_id) = name.strip_prefix(".deleting-") {
            if known.contains(target_id) || running_ids.contains(target_id) {
                continue;
            }
        }
        orphans.push(path);
    }
    orphans
}

fn format_mb(bytes: u64) -> String {
    if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub fn inspect_state_health(
    data_dir: &Path,
    state: &PersistedState,
    running_ids: &HashSet<String>,
) -> EnvironmentHealthReport {
    let mut items = Vec::with_capacity(6);

    // 1. 内核与防泄露门禁
    let kernel_res = resolve_kernel_executable(&state.settings.kernel_version);
    let mut kernel_details = Vec::new();
    let kernel_level = match &kernel_res {
        Ok(exe) => {
            kernel_details.push(format!("已就绪内核路径：{}", exe.display()));
            if !state.settings.guard_webrtc {
                kernel_details.push("建议开启 WebRTC 禁非代理 UDP，防止泄露内网真实 IP".into());
                "warn"
            } else {
                kernel_details.push(
                    "WebRTC 防泄露（disable_non_proxied_udp）、TextMetrics 亚像素修正与 WebGPU 防直通已就绪"
                        .into(),
                );
                if state.settings.use_system_font_fallback {
                    kernel_details.push(
                        "提示：全局「强制系统字体」开启会削弱跨环境字体防关联，建议关闭以恢复按种子差异化".into(),
                    );
                    "warn"
                } else {
                    "ok"
                }
            }
        }
        Err(err) => {
            kernel_details.push(err.clone());
            "error"
        }
    };
    items.push(HealthCheckItem {
        id: "kernel".into(),
        title: "指纹内核与防泄露门禁".into(),
        level: kernel_level.into(),
        summary: if kernel_res.is_ok() {
            format!("FingerprintChromium {} 就绪", state.settings.kernel_version)
        } else {
            format!("内核 {} 未就绪", state.settings.kernel_version)
        },
        details: kernel_details,
    });

    // 2. 本地加密与配置健康
    let dpapi = crate::storage::uses_dpapi();
    #[cfg(unix)]
    let unix_encrypted = {
        use std::os::unix::fs::PermissionsExt;
        let format_ok = fs::read(data_dir.join("state.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
            .and_then(|value| value.get("format").and_then(|v| v.as_str()).map(str::to_owned))
            .as_deref() == Some("unix-aes256-gcm-v1");
        let key_ok = fs::symlink_metadata(data_dir.join("state.key"))
            .map(|m| m.is_file() && m.len() == 32 && m.permissions().mode() & 0o077 == 0)
            .unwrap_or(false);
        format_ok && key_ok
    };
    #[cfg(not(unix))]
    let unix_encrypted = false;
    let state_tmps = list_state_temp_files(data_dir);
    let mut sec_details = vec![format!(
        "数据目录：{}（{}）",
        data_dir.display(),
        if dpapi {
            "Windows DPAPI 加密保护中"
        } else if unix_encrypted {
            "配置使用 AES-256-GCM 加密；请安全备份 state.json 和 state.key"
        } else {
            "未检测到受保护的本地配置和密钥"
        }
    )];
    if !state_tmps.is_empty() {
        sec_details.push(format!(
            "发现 {} 个残留临时配置文件（state.json*.tmp），可安全清理",
            state_tmps.len()
        ));
    }
    let sec_level = if !(dpapi || unix_encrypted) || !state_tmps.is_empty() {
        "warn"
    } else {
        "ok"
    };
    items.push(HealthCheckItem {
        id: "security".into(),
        title: "本地加密与配置完整性".into(),
        level: sec_level.into(),
        summary: if state_tmps.is_empty() {
            if dpapi {
                "DPAPI 加密正常，无临时残留".into()
            } else if unix_encrypted {
                "检测到加密配置和私有密钥，无临时残留".into()
            } else {
                "未检测到受保护的本地配置".into()
            }
        } else {
            format!("发现 {} 个残留临时配置文件", state_tmps.len())
        },
        details: sec_details,
    });

    // 3. 多账号指纹防关联体检（重复种子 / 代理复用）
    let mut by_seed: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
    let mut by_proxy: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut dup_details = Vec::new();
    let mut cross_os_count = 0usize;
    let is_win_host = cfg!(windows);
    for p in &state.profiles {
        by_seed.entry(p.seed).or_default().push(p.name.as_str());
        if let Some(pid) = p.proxy_id.as_deref().filter(|s| !s.is_empty()) {
            by_proxy.entry(pid).or_default().push(p.name.as_str());
        }
        if is_win_host && !p.os.trim().eq_ignore_ascii_case("windows") {
            cross_os_count += 1;
            dup_details.push(format!(
                "环境「{}」在 Windows 上模拟 {}：高价值外贸老号建议改用 Windows 平台以保证字体度量与协议栈原生一致",
                p.name, p.os
            ));
        }
        if p.disable_webgl_spoof && p.webgpu_policy.trim().eq_ignore_ascii_case("passthrough") {
            dup_details.push(format!(
                "环境「{}」开启了 WebGPU 物理直通，会暴露本机显卡适配器特征",
                p.name
            ));
        }
    }
    let mut duplicate_seed_count = 0usize;
    for (seed, names) in &by_seed {
        if names.len() > 1 {
            duplicate_seed_count += names.len() - 1;
            dup_details.push(format!(
                "指纹种子 {seed} 被 {} 个环境共用：{}",
                names.len(),
                names.join("、")
            ));
        }
    }
    let mut shared_proxy_groups = 0usize;
    for (pid, names) in &by_proxy {
        if names.len() > 1 {
            shared_proxy_groups += 1;
            let label = state
                .proxies
                .iter()
                .find(|px| px.id == *pid)
                .map(|px| px.label.as_str())
                .unwrap_or(pid);
            dup_details.push(format!(
                "代理「{label}」被 {} 个环境共用（同平台多号建议一环境一独享 IP）：{}",
                names.len(),
                names.join("、")
            ));
        }
    }
    let fp_level = if duplicate_seed_count > 0 {
        "error"
    } else if shared_proxy_groups > 0 || cross_os_count > 0 {
        "warn"
    } else {
        "ok"
    };
    let fp_summary = if duplicate_seed_count > 0 {
        format!("发现 {duplicate_seed_count} 处重复指纹种子冲突，建议立即修复")
    } else if shared_proxy_groups > 0 {
        format!(
            "全部 {} 个环境指纹种子唯一；{shared_proxy_groups} 条代理被多环境共用",
            state.profiles.len()
        )
    } else {
        format!("全部 {} 个环境指纹种子均唯一无冲突", state.profiles.len())
    };
    items.push(HealthCheckItem {
        id: "fingerprint".into(),
        title: "多账号指纹防关联体检".into(),
        level: fp_level.into(),
        summary: fp_summary,
        details: dup_details,
    });

    // 4. 代理与扩展引用健康度
    let proxy_ids: HashSet<&str> = state.proxies.iter().map(|p| p.id.as_str()).collect();
    let ext_ids: HashSet<&str> = state.extensions.iter().map(|e| e.id.as_str()).collect();
    let mut broken_ref_count = 0usize;
    let mut dep_details = Vec::new();
    for p in &state.profiles {
        if let Some(pid) = p.proxy_id.as_deref().filter(|s| !s.is_empty()) {
            if !proxy_ids.contains(pid) {
                broken_ref_count += 1;
                dep_details.push(format!("环境「{}」引用了已删除的代理 ID：{pid}", p.name));
            }
        }
        for eid in &p.extension_ids {
            if !ext_ids.contains(eid.as_str()) {
                broken_ref_count += 1;
                dep_details.push(format!("环境「{}」引用了已删除的扩展 ID：{eid}", p.name));
            }
        }
    }
    let mut missing_ext_dirs = 0usize;
    for ext in &state.extensions {
        if ext.enabled && !Path::new(&ext.path).is_dir() {
            missing_ext_dirs += 1;
            dep_details.push(format!("已启用扩展「{}」目录不存在：{}", ext.name, ext.path));
        }
    }
    let failed_proxies = state
        .proxies
        .iter()
        .filter(|p| p.last_check.as_ref().is_some_and(|c| !c.ok))
        .count();
    if failed_proxies > 0 {
        dep_details.push(format!(
            "有 {failed_proxies} 条代理上次测活失败，建议在「网络代理」中复测或替换"
        ));
    }
    let dep_level = if broken_ref_count > 0 || missing_ext_dirs > 0 || failed_proxies > 0 {
        "warn"
    } else {
        "ok"
    };
    items.push(HealthCheckItem {
        id: "dependencies".into(),
        title: "代理节点与扩展引用".into(),
        level: dep_level.into(),
        summary: if broken_ref_count == 0 && missing_ext_dirs == 0 && failed_proxies == 0 {
            format!(
                "{} 条代理、{} 个扩展引用全部正常",
                state.proxies.len(),
                state.extensions.len()
            )
        } else {
            format!(
                "失效引用 {broken_ref_count} 处 · 缺失扩展目录 {missing_ext_dirs} 个 · 异常代理 {failed_proxies} 条"
            )
        },
        details: dep_details,
    });

    // 5. 残留锁文件与孤立目录
    let mut stale_lock_count = 0usize;
    let mut lock_details = Vec::new();
    let profiles_root = data_dir.join("profiles");
    for p in &state.profiles {
        if running_ids.contains(&p.id) {
            continue;
        }
        let dir = profiles_root.join(&p.id);
        if !is_safe_real_path(&dir) || !dir.is_dir() {
            continue;
        }
        let mut found_for_profile = 0usize;
        for rel in STALE_LOCK_AND_TEMP_FILES {
            let target = dir.join(rel);
            if is_safe_real_path(&target) && target.is_file() {
                found_for_profile += 1;
            }
        }
        if found_for_profile > 0 {
            stale_lock_count += found_for_profile;
            lock_details.push(format!(
                "已关闭环境「{}」存在 {found_for_profile} 个残留锁/临时文件",
                p.name
            ));
        }
    }
    let orphans = list_orphan_profile_dirs(data_dir, &state.profiles, running_ids);
    let orphan_dir_count = orphans.len();
    let mut orphan_bytes = 0u64;
    for dir in &orphans {
        let size = dir_size_bytes(dir);
        orphan_bytes = orphan_bytes.saturating_add(size);
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        lock_details.push(format!("孤立环境目录 {name}（{}）", format_mb(size)));
    }
    let lock_level = if stale_lock_count > 0 || orphan_dir_count > 0 {
        "warn"
    } else {
        "ok"
    };
    items.push(HealthCheckItem {
        id: "locks_and_orphans".into(),
        title: "残留锁文件与孤立目录".into(),
        level: lock_level.into(),
        summary: if stale_lock_count == 0 && orphan_dir_count == 0 {
            "未发现残留浏览器锁或孤立目录".into()
        } else {
            format!("残留锁/临时文件 {stale_lock_count} 个 · 孤立目录 {orphan_dir_count} 个")
        },
        details: lock_details,
    });

    // 6. 可释放浏览器缓存空间
    let mut cache_bytes = 0u64;
    for p in &state.profiles {
        if running_ids.contains(&p.id) {
            continue;
        }
        let dir = profiles_root.join(&p.id);
        if !is_safe_real_path(&dir) || !dir.is_dir() {
            continue;
        }
        for rel in SAFE_CACHE_DIRS {
            cache_bytes = cache_bytes.saturating_add(dir_size_bytes(&dir.join(rel)));
        }
    }
    let temp_bytes: u64 = state_tmps.iter().map(|p| dir_size_bytes(p)).sum();
    let reclaimable_bytes = cache_bytes
        .saturating_add(orphan_bytes)
        .saturating_add(temp_bytes);
    let mut cache_details = vec![format!(
        "浏览器缓存与崩溃转储：{}（清洗时完整保留 Cookie / Local Storage / 账号登录态）",
        format_mb(cache_bytes)
    )];
    if !running_ids.is_empty() {
        cache_details.push(format!(
            "当前有 {} 个环境正在运行，清洗时将自动跳过以确保安全",
            running_ids.len()
        ));
    }
    let cache_level = if reclaimable_bytes >= 200 * 1024 * 1024 {
        "warn"
    } else {
        "ok"
    };
    items.push(HealthCheckItem {
        id: "cache".into(),
        title: "磁盘缓存与可释放空间".into(),
        level: cache_level.into(),
        summary: format!("可安全释放 {}", format_mb(reclaimable_bytes)),
        details: cache_details,
    });

    // 7. 跨平台与内核版本一致性体检
    let mut consistency_errors = 0usize;
    let mut consistency_warnings = 0usize;
    let mut consistency_details = Vec::new();
    for p in &state.profiles {
        let rep = crate::consistency::check_profile_snapshot(p, &state.settings.kernel_version);
        if !rep.errors.is_empty() {
            consistency_errors += 1;
            for err in rep.errors {
                consistency_details.push(format!("环境「{}」冲突：{err}", p.name));
            }
        }
        if !rep.warnings.is_empty() || !rep.auto_fixed.is_empty() {
            consistency_warnings += 1;
            for w in rep.warnings {
                consistency_details.push(format!("环境「{}」建议：{w}", p.name));
            }
            for af in rep.auto_fixed {
                consistency_details.push(format!("环境「{}」可自动对齐：{af}", p.name));
            }
        }
    }
    let consistency_level = if consistency_errors > 0 {
        "error"
    } else if consistency_warnings > 0 {
        "warn"
    } else {
        "ok"
    };
    let consistency_summary = if consistency_errors > 0 {
        format!("发现 {consistency_errors} 个环境存在跨平台/UA 冲突")
    } else if consistency_warnings > 0 {
        format!("{consistency_warnings} 个环境存在可对齐的版本或 WebGL 配置建议")
    } else {
        format!(
            "全部 {} 个环境与内核 {} 跨平台一致性良好",
            state.profiles.len(),
            state.settings.kernel_version
        )
    };
    items.push(HealthCheckItem {
        id: "consistency".into(),
        title: "高熵跨平台与内核一致性".into(),
        level: consistency_level.into(),
        summary: consistency_summary,
        details: consistency_details,
    });

    let overall = if items.iter().any(|i| i.level == "error") {
        "error"
    } else if items.iter().any(|i| i.level == "warn") {
        "warn"
    } else {
        "ok"
    };

    EnvironmentHealthReport {
        checked_at: local_timestamp(),
        overall: overall.into(),
        total_profiles: state.profiles.len(),
        running_profiles: running_ids.len(),
        reclaimable_bytes,
        duplicate_seed_count,
        stale_lock_count,
        orphan_dir_count,
        broken_ref_count,
        items,
    }
}

pub fn clean_state_hygiene(
    data_dir: &Path,
    state: &mut PersistedState,
    running_ids: &HashSet<String>,
    options: &HygieneCleanOptions,
) -> Result<(HygieneCleanResult, bool), String> {
    let profiles_root = data_dir.join("profiles");
    let mut freed_bytes = 0u64;
    let mut cleaned_profiles = 0usize;
    let mut cleared_locks = 0usize;
    let mut removed_orphan_dirs = 0usize;
    let mut repaired_refs = 0usize;
    let mut repaired_seeds = 0usize;
    let mut state_dirty = false;
    let skipped_running = state
        .profiles
        .iter()
        .filter(|p| running_ids.contains(&p.id))
        .count();

    // 1 & 2. 清理未运行环境的缓存与残留锁
    if options.clear_browser_cache || options.clear_stale_locks_and_temp {
        for p in &state.profiles {
            if running_ids.contains(&p.id) {
                continue;
            }
            let dir = profiles_root.join(&p.id);
            if !is_safe_real_path(&dir) || !dir.is_dir() {
                continue;
            }
            let mut touched = false;
            if options.clear_browser_cache {
                for rel in SAFE_CACHE_DIRS {
                    let target = dir.join(rel);
                    if !is_safe_real_path(&target) {
                        continue;
                    }
                    let size = dir_size_bytes(&target);
                    let res = if target.is_dir() {
                        fs::remove_dir_all(&target)
                    } else if target.is_file() {
                        fs::remove_file(&target)
                    } else {
                        continue;
                    };
                    if res.is_ok() {
                        freed_bytes = freed_bytes.saturating_add(size);
                        touched = true;
                    }
                }
            }
            if options.clear_stale_locks_and_temp {
                for rel in STALE_LOCK_AND_TEMP_FILES {
                    let target = dir.join(rel);
                    if !is_safe_real_path(&target) || !target.is_file() {
                        continue;
                    }
                    let size = dir_size_bytes(&target);
                    if fs::remove_file(&target).is_ok() {
                        freed_bytes = freed_bytes.saturating_add(size);
                        cleared_locks += 1;
                        touched = true;
                    }
                }
            }
            if touched {
                cleaned_profiles += 1;
            }
        }
    }

    if options.clear_stale_locks_and_temp {
        for tmp in list_state_temp_files(data_dir) {
            let size = dir_size_bytes(&tmp);
            if fs::remove_file(&tmp).is_ok() {
                freed_bytes = freed_bytes.saturating_add(size);
                cleared_locks += 1;
            }
        }
    }

    // 3. 清理孤立环境目录与失效引用
    if options.remove_orphan_dirs_and_refs {
        let orphans = list_orphan_profile_dirs(data_dir, &state.profiles, running_ids);
        for dir in orphans {
            if !is_safe_real_path(&dir) || !dir.is_dir() {
                continue;
            }
            let size = dir_size_bytes(&dir);
            if fs::remove_dir_all(&dir).is_ok() {
                freed_bytes = freed_bytes.saturating_add(size);
                removed_orphan_dirs += 1;
            }
        }

        let proxy_ids: HashSet<String> = state.proxies.iter().map(|p| p.id.clone()).collect();
        let ext_ids: HashSet<String> = state.extensions.iter().map(|e| e.id.clone()).collect();
        let now = local_timestamp();
        let kernel_ver = state.settings.kernel_version.clone();
        for p in &mut state.profiles {
            if let Some(pid) = p.proxy_id.as_deref() {
                if !pid.is_empty() && !proxy_ids.contains(pid) {
                    p.proxy_id = None;
                    repaired_refs += 1;
                    state_dirty = true;
                    p.recent_events
                        .insert(0, format!("{now} 环境清洗：已移除失效代理引用"));
                    p.recent_events.truncate(20);
                }
            }
            let before = p.extension_ids.len();
            p.extension_ids.retain(|id| ext_ids.contains(id));
            let removed = before.saturating_sub(p.extension_ids.len());
            if removed > 0 {
                repaired_refs += removed;
                state_dirty = true;
                p.recent_events.insert(
                    0,
                    format!("{now} 环境清洗：已移除 {removed} 条失效扩展引用"),
                );
                p.recent_events.truncate(20);
            }
            if !running_ids.contains(&p.id) {
                if let Ok(report) = crate::consistency::validate_and_align_profile(p, &kernel_ver) {
                    if !report.auto_fixed.is_empty() {
                        repaired_refs += report.auto_fixed.len();
                        state_dirty = true;
                        p.recent_events.insert(
                            0,
                            format!("{now} 环境清洗：{}", report.auto_fixed.join("；")),
                        );
                        p.recent_events.truncate(20);
                    }
                }
            }
        }
    }

    // 4. 可选修复重复指纹种子（仅在用户明确勾选时执行）
    if options.repair_duplicate_seeds {
        let mut seen = HashSet::new();
        let mut duplicate_indices = Vec::new();
        for (idx, p) in state.profiles.iter().enumerate() {
            if !seen.insert(p.seed) {
                duplicate_indices.push(idx);
            }
        }
        let now = local_timestamp();
        for idx in duplicate_indices {
            if running_ids.contains(&state.profiles[idx].id) {
                continue;
            }
            let old_seed = state.profiles[idx].seed;
            let new_seed = fresh_profile_seed(&state.profiles)?;
            state.profiles[idx].seed = new_seed;
            state.profiles[idx].recent_events.insert(
                0,
                format!("{now} 环境清洗：修复重复指纹种子 {old_seed} -> {new_seed}"),
            );
            state.profiles[idx].recent_events.truncate(20);
            repaired_seeds += 1;
            state_dirty = true;
        }
    }

    let report = inspect_state_health(data_dir, state, running_ids);
    Ok((
        HygieneCleanResult {
            freed_bytes,
            cleaned_profiles,
            cleared_locks,
            removed_orphan_dirs,
            repaired_refs,
            repaired_seeds,
            skipped_running,
            report,
        },
        state_dirty,
    ))
}

#[tauri::command]
pub async fn inspect_environment_health(
    ctx: State<'_, AppContext>,
) -> Result<EnvironmentHealthReport, String> {
    let running_ids: HashSet<String> = list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .map(|s| s.profile_id)
        .collect();
    ctx.read(|state| Ok(inspect_state_health(&ctx.data_dir, state, &running_ids)))
}

#[tauri::command]
pub async fn clean_environment_hygiene(
    ctx: State<'_, AppContext>,
    options: HygieneCleanOptions,
) -> Result<HygieneCleanResult, String> {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    let running_ids: HashSet<String> = list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .map(|s| s.profile_id)
        .collect();
    let mut state_snapshot = ctx.read(|state| Ok(state.clone()))?;
    let (result, dirty) =
        clean_state_hygiene(&ctx.data_dir, &mut state_snapshot, &running_ids, &options)?;
    if dirty {
        let repaired_by_id: HashMap<String, Profile> = state_snapshot
            .profiles
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        ctx.change(|state| {
            for profile in &mut state.profiles {
                if let Some(updated) = repaired_by_id.get(&profile.id) {
                    profile.proxy_id = updated.proxy_id.clone();
                    profile.extension_ids = updated.extension_ids.clone();
                    profile.seed = updated.seed;
                    profile.os_version = updated.os_version.clone();
                    profile.brand = updated.brand.clone();
                    profile.brand_version = updated.brand_version.clone();
                    profile.user_agent = updated.user_agent.clone();
                    profile.disable_webgl_spoof = updated.disable_webgl_spoof;
                    profile.webgpu_policy = updated.webgpu_policy.clone();
                    profile.device_scale_factor = updated.device_scale_factor;
                    profile.recent_events = updated.recent_events.clone();
                }
            }
            Ok(())
        })?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::default_state;

    fn sample_profile(id: &str, name: &str, seed: u32) -> Profile {
        Profile {
            id: id.into(),
            uuid: id.into(),
            name: name.into(),
            group: "外贸组".into(),
            platform: "LinkedIn".into(),
            window_color: "#4F46E5".into(),
            tags: vec![],
            note: String::new(),
            account_username: String::new(),
            account_password: String::new(),
            cookies: String::new(),
            seed,
            os: "windows".into(),
            os_version: String::new(),
            brand: "Chrome".into(),
            brand_version: String::new(),
            user_agent: String::new(),
            cpu_cores: 8,
            device_memory: 16,
            lang: "en-US".into(),
            accept_lang: "en-US,en".into(),
            timezone: "America/New_York".into(),
            auto_timezone_by_ip: true,
            auto_lang_by_ip: false,
            geolocation_mode: "prompt".into(),
            screen_width: 0,
            screen_height: 0,
            hardware_acceleration: true,
            proxy_id: None,
            extension_ids: vec![],
            start_url: String::new(),
            default_mode: "manual".into(),
            clear_on_close: false,
            disable_canvas_spoof: false,
            disable_webgl_spoof: false,
            disable_audio_spoof: false,
            disable_client_rects_spoof: false,
            disable_font_spoof: true,
            webgpu_policy: "disabled".into(),
            device_scale_factor: 1.0,
            webrtc_policy: "disable_non_proxied_udp".into(),
            do_not_track: "default".into(),
            port_scan_protection: true,
            disk_encrypted: true,
            totp_secret: None,
            custom_args: String::new(),
            spoof_focus_visibility: true,
            guardrails: crate::models::ProfileGuardrails::default(),
            action_ledger: crate::models::ProfileActionLedger::default(),
            created_at: "2026-12-11 10:00".into(),
            last_launch: None,
            sessions: 0,
            runtime_min: 0,
            recent_events: vec![],
        }
    }

    #[test]
    fn inspects_and_cleans_safely_while_preserving_cookies_and_running_profiles() {
        let data_dir = std::env::temp_dir().join(format!(
            "xiya-hygiene-test-{}",
            uuid::Uuid::new_v4()
        ));
        let profiles_root = data_dir.join("profiles");
        fs::create_dir_all(&profiles_root).unwrap();

        let mut state = default_state();
        let mut p1 = sample_profile("prof-stopped", "美国领英主号", 123456);
        p1.proxy_id = Some("px-deleted".into());
        p1.extension_ids = vec!["ext-missing".into()];
        let p2 = sample_profile("prof-running", "德国社媒运行中", 123456);
        let p3 = sample_profile("prof-dup", "英国独立站副本", 123456);
        state.profiles = vec![p1, p2, p3];

        // Stopped profile: cache + lock + precious cookies/preferences
        let stopped_dir = profiles_root.join("prof-stopped");
        fs::create_dir_all(stopped_dir.join("Default/Cache")).unwrap();
        fs::create_dir_all(stopped_dir.join("Default/Network")).unwrap();
        fs::write(stopped_dir.join("Default/Cache/chunk.bin"), vec![1u8; 4096]).unwrap();
        fs::write(stopped_dir.join("SingletonLock"), b"stale-lock").unwrap();
        fs::write(stopped_dir.join("Default/Network/Cookies"), b"keep-my-login").unwrap();
        fs::write(stopped_dir.join("Default/Preferences"), b"{\"ok\":true}").unwrap();

        // Running profile: cache must NOT be touched
        let running_dir = profiles_root.join("prof-running");
        fs::create_dir_all(running_dir.join("Default/Cache")).unwrap();
        fs::write(running_dir.join("Default/Cache/live.bin"), vec![2u8; 2048]).unwrap();

        // Orphan profile dir + state tmp files (stale >60s cleaned, fresh <60s preserved)
        let orphan_dir = profiles_root.join("prof-orphan-old");
        fs::create_dir_all(&orphan_dir).unwrap();
        fs::write(orphan_dir.join("leftover.dat"), vec![3u8; 1024]).unwrap();
        let stale_tmp = data_dir.join("state.json.stale.tmp");
        fs::write(&stale_tmp, b"tmp").unwrap();
        let stale_file = fs::OpenOptions::new().write(true).open(&stale_tmp).unwrap();
        stale_file
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
            .unwrap();
        drop(stale_file);
        let fresh_tmp = data_dir.join("state.json.fresh.tmp");
        fs::write(&fresh_tmp, b"tmp").unwrap();

        let running_ids = HashSet::from(["prof-running".to_string()]);
        let report = inspect_state_health(&data_dir, &state, &running_ids);
        assert_eq!(report.duplicate_seed_count, 2);
        assert_eq!(report.stale_lock_count, 1);
        assert_eq!(report.orphan_dir_count, 1);
        assert_eq!(report.broken_ref_count, 2);
        assert!(report.reclaimable_bytes >= 4096 + 1024);

        let (res, dirty) = clean_state_hygiene(
            &data_dir,
            &mut state,
            &running_ids,
            &HygieneCleanOptions {
                clear_browser_cache: true,
                clear_stale_locks_and_temp: true,
                remove_orphan_dirs_and_refs: true,
                repair_duplicate_seeds: true,
            },
        )
        .unwrap();

        assert!(dirty);
        assert_eq!(res.cleaned_profiles, 1);
        assert_eq!(res.cleared_locks, 2); // SingletonLock + state.json.stale.tmp
        assert_eq!(res.removed_orphan_dirs, 1);
        assert_eq!(res.repaired_refs, 2);
        assert_eq!(res.repaired_seeds, 1); // prof-dup deduplicated; prof-running skipped
        assert_eq!(res.skipped_running, 1);

        // Precious login data & running profile cache preserved!
        assert_eq!(
            fs::read(stopped_dir.join("Default/Network/Cookies")).unwrap(),
            b"keep-my-login"
        );
        assert!(stopped_dir.join("Default/Preferences").is_file());
        assert!(!stopped_dir.join("Default/Cache").exists());
        assert!(!stopped_dir.join("SingletonLock").exists());
        assert!(running_dir.join("Default/Cache/live.bin").is_file());
        assert!(!orphan_dir.exists());
        assert!(state.profiles[0].proxy_id.is_none());
        assert!(state.profiles[0].extension_ids.is_empty());
        assert!(!stale_tmp.exists());
        assert!(fresh_tmp.is_file());
        assert_ne!(state.profiles[2].seed, 123456);

        let _ = fs::remove_dir_all(&data_dir);
    }
}
