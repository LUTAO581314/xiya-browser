//! 会话白名单打包与崩溃安全解包。
//!
//! 只同步登录态、历史、书签与扩展设置，不打包浏览器缓存。
//! 解包先把新文件写入暂存目录，再把旧白名单挪到备份目录，最后改名落入目标路径。
//! 中途崩溃时，下次解包会从备份恢复，避免「先删后写」留下空会话。

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;

/// 会话快照白名单：只同步登录态、历史、书签与扩展设置，绝不打包浏览器缓存。
/// 不含 Chromium `Login Data`（浏览器保存的密码库）；是否纳入同步仍未决定。
pub(crate) const SESSION_WHITELIST: &[&str] = &[
    "Default/Network/Cookies",
    "Default/Network/Cookies-journal",
    "Default/Network/Cookies-wal",
    "Default/Cookies",
    "Default/Cookies-journal",
    "Default/Cookies-wal",
    "Default/History",
    "Default/History-journal",
    "Default/History-wal",
    "Default/Bookmarks",
    "Default/Bookmarks.bak",
    "Default/Visited Links",
    "Default/Web Data",
    "Default/Web Data-journal",
    "Default/Local Storage/leveldb",
    "Default/Session Storage",
    "Default/IndexedDB",
    "Default/Extension State",
    "Default/Local Extension Settings",
    "Default/Sync Extension Settings",
    "Default/Preferences",
];

pub(crate) const UNPACK_STAGE_DIR: &str = ".xiya-unpack-stage";
pub(crate) const UNPACK_BACKUP_DIR: &str = ".xiya-unpack-backup";
pub(crate) const UNPACK_COMMITTED: &str = ".xiya-unpack-committed";
const UNPACK_COMMITTED_TMP: &str = ".xiya-unpack-committed.tmp";
const UNPACK_BACKUP_READY: &str = ".xiya-backup-ready";
const UNPACK_LOCAL_STATE_ABSENT: &str = ".xiya-local-state-absent";
const LOCAL_STATE_FILE: &str = "Local State";
const LOCAL_STATE_TMP_FILE: &str = "Local State.xiya-tmp";

/// 快照中携带的 Chromium `os_crypt` 主密钥（仅 Windows）。
/// Windows 版 Chromium 用 DPAPI 保护 Cookie 加密密钥，换一台电脑或另一个 Windows 账户就解不开，
/// 成员打开环境会被要求重新登录。打包时在本机解开密钥放进（已端到端加密的）快照，
/// 解包时再用接收方自己的 DPAPI 重新保护并写回 `Local State`。
pub(crate) const OS_KEY_ENTRY: &str = ".xiya-os-crypt-key";

#[cfg(windows)]
fn export_os_key(user_data_dir: &Path) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let text = fs::read_to_string(user_data_dir.join(LOCAL_STATE_FILE)).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let raw = STANDARD
        .decode(json["os_crypt"]["encrypted_key"].as_str()?)
        .ok()?;
    let key = crate::storage::dpapi_unprotect(raw.strip_prefix(b"DPAPI")?).ok()?;
    (key.len() == 32).then_some(key)
}

#[cfg(not(windows))]
fn export_os_key(_user_data_dir: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
fn import_os_key(user_data_dir: &Path, key: &[u8]) -> Result<(), String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if key.len() != 32 {
        return Err("快照中的浏览器加密密钥长度无效".to_string());
    }
    let path = user_data_dir.join(LOCAL_STATE_FILE);
    let mut json = fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if !json["os_crypt"].is_object() {
        json["os_crypt"] = serde_json::json!({});
    }
    let mut blob = b"DPAPI".to_vec();
    blob.extend(crate::storage::dpapi_protect(key)?);
    json["os_crypt"]["encrypted_key"] = serde_json::Value::String(STANDARD.encode(blob));
    let bytes = serde_json::to_vec(&json).map_err(|e| format!("序列化 Local State 失败：{e}"))?;
    let tmp = user_data_dir.join(LOCAL_STATE_TMP_FILE);
    fs::write(&tmp, bytes).map_err(|e| format!("写入 Local State 失败：{e}"))?;
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("替换 Local State 失败：{e}"))?;
    }
    fs::rename(&tmp, &path).map_err(|e| format!("提交 Local State 失败：{e}"))
}

#[cfg(not(windows))]
fn import_os_key(_user_data_dir: &Path, _key: &[u8]) -> Result<(), String> {
    Ok(())
}

const EXCLUDED_DIRS: &[&str] = &[
    "Cache",
    "Code Cache",
    "GPUCache",
    "ShaderCache",
    "GrShaderCache",
    "Service Worker",
    "CacheStorage",
    "blob_storage",
];

const MAX_ENTRIES: usize = 50_000;
const MAX_TOTAL_UNPACKED: u64 = 1024 * 1024 * 1024; // 1 GiB
const MAX_SINGLE_FILE: u64 = 256 * 1024 * 1024; // 256 MiB

fn excluded_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    EXCLUDED_DIRS
        .iter()
        .any(|dir| dir.eq_ignore_ascii_case(name))
        || lower.ends_with(".lock")
        || matches!(
            name,
            "LOCK" | "SingletonLock" | "SingletonCookie" | "SingletonSocket" | "SingletonPending"
        )
}

pub(crate) fn allowed_session_path(relative: &str) -> bool {
    if relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    SESSION_WHITELIST
        .iter()
        .any(|prefix| relative == *prefix || relative.starts_with(&format!("{prefix}/")))
}

fn collect_files(
    root: &Path,
    relative_prefix: &str,
    out: &mut Vec<PathBuf>,
    relative_out: &mut Vec<String>,
) -> Result<(), String> {
    let directory = root.join(relative_prefix);
    let metadata = match fs::symlink_metadata(&directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("读取会话目录失败：{error}")),
    };
    if metadata.is_file() {
        out.push(directory);
        relative_out.push(relative_prefix.replace('\\', "/"));
        return Ok(());
    }
    if !metadata.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(&directory)
        .map_err(|error| format!("读取会话目录失败：{error}"))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        if excluded_name(&name) {
            continue;
        }
        let relative = format!("{relative_prefix}/{}", name.replace('\\', "/"));
        collect_files(root, &relative, out, relative_out)?;
    }
    Ok(())
}

/// 打包白名单内的会话文件，返回 (tar.gz 字节, 打包的相对路径列表)。
pub(crate) fn pack_session(user_data_dir: &Path) -> Result<(Vec<u8>, Vec<String>), String> {
    if !user_data_dir.is_dir() {
        return Err("本地会话目录不存在".to_string());
    }
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    for prefix in SESSION_WHITELIST {
        let mut full_paths = Vec::new();
        let mut relative_paths = Vec::new();
        collect_files(user_data_dir, prefix, &mut full_paths, &mut relative_paths)?;
        files.extend(full_paths.into_iter().zip(relative_paths));
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (full, relative) in &files {
        let mut attempt = 0;
        let (meta, data) = loop {
            match fs::File::open(full).and_then(|mut file| {
                let meta = file.metadata()?;
                let mut buf = Vec::with_capacity(meta.len().min(4 * 1024 * 1024) as usize);
                file.read_to_end(&mut buf)?;
                Ok((meta, buf))
            }) {
                Ok(pair) => break pair,
                Err(error) if error.raw_os_error() == Some(32) && attempt < 4 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                Err(error) => return Err(format!("读取会话文件失败：{error}")),
            }
        };
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&meta);
        header.set_size(data.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, relative, data.as_slice())
            .map_err(|error| format!("写入快照失败：{error}"))?;
    }
    if !files.is_empty() {
        if let Some(key) = export_os_key(user_data_dir) {
            let mut header = tar::Header::new_gnu();
            header.set_size(key.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder
                .append_data(&mut header, OS_KEY_ENTRY, key.as_slice())
                .map_err(|error| format!("写入快照失败：{error}"))?;
        }
    }
    let encoder = builder
        .into_inner()
        .map_err(|error| format!("生成快照失败：{error}"))?;
    let bytes = encoder
        .finish()
        .map_err(|error| format!("压缩快照失败：{error}"))?;
    Ok((
        bytes,
        files.into_iter().map(|(_, relative)| relative).collect(),
    ))
}

fn invalid_relative_path(relative: &str) -> bool {
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.contains('\0')
        || relative.contains('\\')
    {
        return true;
    }
    if relative.len() >= 2 {
        let bytes = relative.as_bytes();
        if bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            return true;
        }
    }
    relative
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
}

fn metadata_if_exists(path: &Path) -> std::io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn remove_path(path: &Path) -> std::io::Result<bool> {
    match metadata_if_exists(path)? {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(path)?;
            Ok(true)
        }
        Some(_) => {
            fs::remove_file(path)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn is_backup_metadata(name: &OsStr) -> bool {
    name == OsStr::new(UNPACK_BACKUP_READY)
        || name == OsStr::new(UNPACK_LOCAL_STATE_ABSENT)
        || name == OsStr::new(".xiya-backup-ready.tmp")
        || name == OsStr::new(".xiya-local-state-absent.tmp")
        || name == OsStr::new(".xiya-local-state-backup.tmp")
}

fn copy_file_atomically(source: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| "恢复会话文件失败：目标路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|error| format!("恢复会话目录失败：{error}"))?;
    let mut temp_name = OsString::from(".");
    temp_name.push(dest.file_name().unwrap_or_else(|| OsStr::new("restore")));
    temp_name.push(".xiya-restore-tmp");
    let temp = parent.join(temp_name);
    let _ = remove_path(&temp);
    fs::copy(source, &temp).map_err(|error| format!("恢复会话文件失败：{error}"))?;
    let committed = (|| {
        remove_path(dest).map_err(|error| format!("恢复会话文件失败：{error}"))?;
        fs::rename(&temp, dest).map_err(|error| format!("恢复会话文件失败：{error}"))
    })();
    if committed.is_err() {
        let _ = fs::remove_file(&temp);
    }
    committed
}

fn restore_backup_tree(backup: &Path, user_data_dir: &Path) -> Result<(), String> {
    fn walk(backup: &Path, user_data_dir: &Path, relative: &Path) -> Result<(), String> {
        let source = backup.join(relative);
        let metadata =
            fs::symlink_metadata(&source).map_err(|error| format!("读取解包备份失败：{error}"))?;
        if metadata.is_dir() {
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包备份失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包备份失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                if relative.as_os_str().is_empty() && is_backup_metadata(&entry.file_name()) {
                    continue;
                }
                walk(backup, user_data_dir, &relative.join(entry.file_name()))?;
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Ok(());
        }
        copy_file_atomically(&source, &user_data_dir.join(relative))
    }

    let absent_marker = backup.join(UNPACK_LOCAL_STATE_ABSENT);
    match metadata_if_exists(&absent_marker)
        .map_err(|error| format!("读取解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_file() => {
            let local_state = user_data_dir.join(LOCAL_STATE_FILE);
            remove_path(&local_state).map_err(|error| format!("恢复 Local State 失败：{error}"))?;
        }
        Some(_) => return Err("解包备份中的 Local State 状态标记无效".to_string()),
        None => {}
    }
    walk(backup, user_data_dir, Path::new(""))
}

fn remove_session_paths(user_data_dir: &Path) -> Result<(), String> {
    for prefix in SESSION_WHITELIST {
        let path = user_data_dir.join(prefix);
        remove_path(&path).map_err(|error| format!("回滚会话文件失败（{prefix}）：{error}"))?;
    }
    Ok(())
}

fn cleanup_committed_unpack(user_data_dir: &Path) -> Result<(), String> {
    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    match metadata_if_exists(&backup).map_err(|error| format!("检查解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(&backup).map_err(|error| format!("清理解包备份失败：{error}"))?;
        }
        Some(_) => return Err("解包备份路径不是目录".to_string()),
        None => {}
    }
    match metadata_if_exists(&stage).map_err(|error| format!("检查解包暂存失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            fs::remove_dir_all(&stage).map_err(|error| format!("清理解包暂存失败：{error}"))?;
        }
        Some(_) => return Err("解包暂存路径不是目录".to_string()),
        None => {}
    }
    let _ = fs::remove_file(user_data_dir.join(UNPACK_COMMITTED_TMP));
    let _ = fs::remove_file(user_data_dir.join(LOCAL_STATE_TMP_FILE));
    fs::remove_file(&committed).map_err(|error| format!("清理解包完成标记失败：{error}"))
}

/// 若上次解包在替换过程中崩溃，把备份还原回用户目录；若提交标记已落盘，只清理回滚数据。
pub(crate) fn recover_interrupted_unpack(user_data_dir: &Path) -> Result<(), String> {
    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    match metadata_if_exists(&committed)
        .map_err(|error| format!("读取解包完成标记失败：{error}"))?
    {
        Some(metadata) if metadata.is_file() => return cleanup_committed_unpack(user_data_dir),
        Some(_) => return Err("解包完成标记不是普通文件".to_string()),
        None => {}
    }
    let _ = fs::remove_file(user_data_dir.join(UNPACK_COMMITTED_TMP));
    match metadata_if_exists(&backup).map_err(|error| format!("读取解包备份失败：{error}"))?
    {
        Some(metadata) if metadata.is_dir() => {
            let ready = backup.join(UNPACK_BACKUP_READY);
            match metadata_if_exists(&ready)
                .map_err(|error| format!("读取解包备份失败：{error}"))?
            {
                Some(metadata) if metadata.is_file() => remove_session_paths(user_data_dir)?,
                Some(_) => return Err("解包备份完成标记无效".to_string()),
                None => {}
            }
            restore_backup_tree(&backup, user_data_dir)?;
            match metadata_if_exists(&stage)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
            {
                Some(metadata) if metadata.is_dir() => {
                    fs::remove_dir_all(&stage)
                        .map_err(|error| format!("清理解包暂存失败：{error}"))?;
                }
                Some(_) => return Err("解包暂存路径不是目录".to_string()),
                None => {}
            }
            fs::rename(&backup, &stage).map_err(|error| format!("清理解包备份失败：{error}"))?;
            fs::remove_dir_all(&stage).map_err(|error| format!("清理解包备份失败：{error}"))?;
        }
        Some(_) => return Err("解包备份路径不是目录".to_string()),
        None => {
            match metadata_if_exists(&stage)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
            {
                Some(metadata) if metadata.is_dir() => {
                    fs::remove_dir_all(&stage)
                        .map_err(|error| format!("清理解包暂存失败：{error}"))?;
                }
                Some(_) => return Err("解包暂存路径不是目录".to_string()),
                None => {}
            }
        }
    }
    let _ = fs::remove_file(user_data_dir.join(LOCAL_STATE_TMP_FILE));
    Ok(())
}

fn move_whitelist_to_backup(user_data_dir: &Path, backup: &Path) -> Result<(), String> {
    for prefix in SESSION_WHITELIST {
        let existing = user_data_dir.join(prefix);
        if metadata_if_exists(&existing)
            .map_err(|error| format!("读取旧会话文件失败（{prefix}）：{error}"))?
            .is_none()
        {
            continue;
        }
        let dest = backup.join(prefix);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建解包备份目录失败：{error}"))?;
        }
        if metadata_if_exists(&dest)
            .map_err(|error| format!("读取旧解包备份失败：{error}"))?
            .is_some()
        {
            remove_path(&dest).map_err(|error| format!("清理旧解包备份失败：{error}"))?;
        }
        fs::rename(&existing, &dest).map_err(|error| format!("备份旧会话文件失败：{error}"))?;
    }
    Ok(())
}

fn backup_local_state(user_data_dir: &Path, backup: &Path) -> Result<(), String> {
    let source = user_data_dir.join(LOCAL_STATE_FILE);
    let metadata = match fs::symlink_metadata(&source) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let temp = backup.join(".xiya-local-state-absent.tmp");
            let marker = backup.join(UNPACK_LOCAL_STATE_ABSENT);
            let _ = fs::remove_file(&temp);
            if let Err(error) = fs::write(&temp, b"absent") {
                let _ = fs::remove_file(&temp);
                return Err(format!("记录 Local State 状态失败：{error}"));
            }
            if let Err(error) = fs::rename(&temp, &marker) {
                let _ = fs::remove_file(&temp);
                return Err(format!("记录 Local State 状态失败：{error}"));
            }
            return Ok(());
        }
        Err(error) => return Err(format!("读取 Local State 失败：{error}")),
    };
    if !metadata.is_file() {
        return Err("本地 Local State 不是普通文件，无法安全备份".to_string());
    }
    let dest = backup.join(LOCAL_STATE_FILE);
    let temp = backup.join(".xiya-local-state-backup.tmp");
    let _ = fs::remove_file(&temp);
    if let Err(error) = fs::copy(&source, &temp) {
        let _ = fs::remove_file(&temp);
        return Err(format!("备份 Local State 失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &dest) {
        let _ = fs::remove_file(&temp);
        return Err(format!("备份 Local State 失败：{error}"));
    }
    Ok(())
}

fn write_backup_ready_marker(backup: &Path) -> Result<(), String> {
    let temp = backup.join(".xiya-backup-ready.tmp");
    let ready = backup.join(UNPACK_BACKUP_READY);
    let _ = fs::remove_file(&temp);
    if let Err(error) = fs::write(&temp, b"ready") {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包备份完成失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &ready) {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包备份完成失败：{error}"));
    }
    Ok(())
}

fn write_commit_marker(user_data_dir: &Path) -> Result<(), String> {
    let temp = user_data_dir.join(UNPACK_COMMITTED_TMP);
    let committed = user_data_dir.join(UNPACK_COMMITTED);
    let _ = fs::remove_file(&temp);
    if let Err(error) = fs::write(&temp, b"ok") {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包完成失败：{error}"));
    }
    if let Err(error) = fs::rename(&temp, &committed) {
        let _ = fs::remove_file(&temp);
        return Err(format!("标记解包完成失败：{error}"));
    }
    Ok(())
}

fn commit_stage(stage: &Path, user_data_dir: &Path) -> Result<Vec<String>, String> {
    fn walk(
        stage: &Path,
        user_data_dir: &Path,
        relative: &Path,
        written: &mut Vec<String>,
    ) -> Result<(), String> {
        let source = stage.join(relative);
        if relative.as_os_str().is_empty() {
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包暂存失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                walk(stage, user_data_dir, Path::new(&entry.file_name()), written)?;
            }
            return Ok(());
        }
        let metadata =
            fs::symlink_metadata(&source).map_err(|error| format!("读取解包暂存失败：{error}"))?;
        if metadata.is_dir() {
            fs::create_dir_all(user_data_dir.join(relative))
                .map_err(|error| format!("创建快照目录失败：{error}"))?;
            let mut entries: Vec<_> = fs::read_dir(&source)
                .map_err(|error| format!("读取解包暂存失败：{error}"))?
                .collect::<Result<_, _>>()
                .map_err(|error| format!("读取解包暂存失败：{error}"))?;
            entries.sort_by_key(|entry| entry.file_name());
            for entry in entries {
                walk(
                    stage,
                    user_data_dir,
                    &relative.join(entry.file_name()),
                    written,
                )?;
            }
            return Ok(());
        }
        if !metadata.is_file() {
            return Ok(());
        }
        let dest = user_data_dir.join(relative);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建快照目录失败：{error}"))?;
        }
        remove_path(&dest).map_err(|error| format!("替换会话文件失败：{error}"))?;
        fs::rename(&source, &dest).map_err(|error| format!("提交会话文件失败：{error}"))?;
        let relative_name = relative.to_string_lossy().replace('\\', "/");
        written.push(relative_name);
        Ok(())
    }

    let mut written = Vec::new();
    if stage.is_dir() {
        walk(stage, user_data_dir, Path::new(""), &mut written)?;
    }
    Ok(written)
}

/// 严格校验并解压快照到用户数据目录，返回写入的文件列表。
/// 防御：绝对路径、`..` 穿越、Windows 盘符、符号链接、非白名单路径、超大体积。
/// 落盘使用暂存目录 + 备份改名，崩溃后可由 [`recover_interrupted_unpack`] 还原旧会话。
pub(crate) fn unpack_session(user_data_dir: &Path, bytes: &[u8]) -> Result<Vec<String>, String> {
    unpack_session_with(user_data_dir, bytes, |dir, os_key| match os_key {
        Some(key) => import_os_key(dir, key),
        None => Ok(()),
    })
}

fn unpack_session_with<F>(
    user_data_dir: &Path,
    bytes: &[u8],
    finalize: F,
) -> Result<Vec<String>, String>
where
    F: FnOnce(&Path, Option<&[u8]>) -> Result<(), String>,
{
    recover_interrupted_unpack(user_data_dir)?;
    let decoder = GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.set_ignore_zeros(true);
    let mut staged_dirs: Vec<String> = Vec::new();
    let mut staged_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    let mut os_key: Option<Vec<u8>> = None;
    let entries = archive
        .entries()
        .map_err(|error| format!("解析快照失败：{error}"))?;
    for (index, entry) in entries.enumerate() {
        if index >= MAX_ENTRIES {
            return Err("快照条目数量超出上限，已拒绝解压".to_string());
        }
        let mut entry = entry.map_err(|error| format!("解析快照条目失败：{error}"))?;
        let path = entry
            .path()
            .map_err(|error| format!("快照条目路径非法：{error}"))?
            .to_string_lossy()
            .replace('\\', "/");
        if invalid_relative_path(&path) {
            return Err(format!("快照包含非法路径，已拒绝解压：{path}"));
        }
        if path == OS_KEY_ENTRY {
            let mut key = Vec::new();
            entry
                .by_ref()
                .take(257)
                .read_to_end(&mut key)
                .map_err(|error| format!("读取快照条目失败：{error}"))?;
            os_key = Some(key);
            continue;
        }
        if !allowed_session_path(&path) {
            return Err(format!("快照包含白名单之外的路径，已拒绝解压：{path}"));
        }
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            staged_dirs.push(path);
            continue;
        }
        if !entry_type.is_file() {
            return Err(format!(
                "快照包含不允许的条目类型（符号链接等），已拒绝解压：{path}"
            ));
        }
        let size = entry.size();
        if size > MAX_SINGLE_FILE {
            return Err(format!("快照单文件超出上限：{path}"));
        }
        total = total.saturating_add(size);
        if total > MAX_TOTAL_UNPACKED {
            return Err("快照解压总体积超出上限，已拒绝解压".to_string());
        }
        let target = user_data_dir.join(&path);
        if !target.starts_with(user_data_dir) {
            return Err(format!("快照路径逃逸出目标目录：{path}"));
        }
        let mut buffer = Vec::with_capacity(size.min(4 * 1024 * 1024) as usize);
        entry
            .by_ref()
            .take(size.saturating_add(1))
            .read_to_end(&mut buffer)
            .map_err(|error| format!("读取快照条目失败：{error}"))?;
        if buffer.len() as u64 != size {
            return Err(format!("快照条目长度不一致：{path}"));
        }
        staged_files.push((path, buffer));
    }

    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    let backup = user_data_dir.join(UNPACK_BACKUP_DIR);
    if metadata_if_exists(&stage)
        .map_err(|error| format!("检查解包暂存失败：{error}"))?
        .is_some()
    {
        remove_path(&stage).map_err(|error| format!("清理解包暂存失败：{error}"))?;
    }
    fs::create_dir_all(&stage).map_err(|error| format!("创建解包暂存失败：{error}"))?;
    for dir in &staged_dirs {
        fs::create_dir_all(stage.join(dir))
            .map_err(|error| format!("创建快照目录失败：{error}"))?;
    }
    for (path, buffer) in &staged_files {
        let target = stage.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("创建快照目录失败：{error}"))?;
        }
        fs::write(&target, buffer).map_err(|error| format!("写入会话文件失败：{error}"))?;
    }

    let swapped = (|| {
        fs::create_dir_all(&backup).map_err(|error| format!("创建解包备份失败：{error}"))?;
        move_whitelist_to_backup(user_data_dir, &backup)?;
        backup_local_state(user_data_dir, &backup)?;
        write_backup_ready_marker(&backup)?;
        let written = commit_stage(&stage, user_data_dir)?;
        finalize(user_data_dir, os_key.as_deref())?;
        write_commit_marker(user_data_dir)?;
        Ok(written)
    })();

    match swapped {
        Ok(written) => {
            // 所有关键操作已成功，提交标记已落盘；清理失败时保留标记供下次启动继续清理。
            let _ = cleanup_committed_unpack(user_data_dir);
            Ok(written)
        }
        Err(error) => match recover_interrupted_unpack(user_data_dir) {
            Ok(()) => Err(error),
            Err(recovery_error) => Err(format!(
                "{error}；自动恢复旧会话失败，备份已保留在 {}：{recovery_error}",
                backup.display()
            )),
        },
    }
}

#[cfg(all(test, windows))]
mod os_key_tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    fn write_state(dir: &Path, key: &[u8]) {
        let mut blob = b"DPAPI".to_vec();
        blob.extend(crate::storage::dpapi_protect(key).unwrap());
        let json = serde_json::json!({ "os_crypt": { "encrypted_key": STANDARD.encode(blob) } });
        fs::write(dir.join("Local State"), json.to_string()).unwrap();
    }

    #[test]
    fn snapshot_carries_the_cookie_key_to_another_profile() {
        let root = std::env::temp_dir().join(format!("xiya-oskey-{}", uuid::Uuid::new_v4()));
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("Default/Network")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        fs::write(src.join("Default/Network/Cookies"), b"cookie-db").unwrap();
        let (key_a, key_b) = ([7u8; 32], [9u8; 32]);
        write_state(&src, &key_a);
        write_state(&dst, &key_b);
        assert_eq!(export_os_key(&dst).unwrap(), key_b.to_vec());

        let (bytes, files) = pack_session(&src).unwrap();
        assert!(!files.iter().any(|name| name == OS_KEY_ENTRY));
        unpack_session(&dst, &bytes).unwrap();

        assert_eq!(export_os_key(&dst).unwrap(), key_a.to_vec());
        assert!(!dst.join(OS_KEY_ENTRY).exists());
        assert_eq!(
            fs::read(dst.join("Default/Network/Cookies")).unwrap(),
            b"cookie-db"
        );
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;

    fn test_root(tag: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("xiya-session-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn packed_session(root: &Path, cookies: &[u8], history: Option<&[u8]>) -> Vec<u8> {
        let source = root.join("source");
        fs::create_dir_all(source.join("Default")).unwrap();
        fs::write(source.join("Default/Cookies"), cookies).unwrap();
        if let Some(history) = history {
            fs::write(source.join("Default/History"), history).unwrap();
        }
        pack_session(&source).unwrap().0
    }

    #[test]
    fn unpack_rolls_back_session_and_local_state_when_finalize_fails() {
        let root = test_root("rollback");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", Some(b"fresh-history"));
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"old-local-state").unwrap();

        let error = unpack_session_with(&target, &bytes, |dir, _| {
            fs::write(dir.join("Default/Cookies"), b"new-cookies").unwrap();
            fs::write(dir.join("Default/History"), b"new-history").unwrap();
            fs::write(dir.join(LOCAL_STATE_FILE), b"broken-local-state").unwrap();
            Err("模拟关键恢复步骤失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert!(
            error.contains("模拟关键恢复步骤失败"),
            "unexpected error: {error}"
        );
        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert_eq!(
            fs::read(target.join(LOCAL_STATE_FILE)).unwrap(),
            b"old-local-state"
        );
        assert!(!target.join("Default/History").exists());
        assert!(!target.join(UNPACK_BACKUP_DIR).exists());
        assert!(!target.join(UNPACK_STAGE_DIR).exists());
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rollback_removes_local_state_created_during_failed_unpack() {
        let root = test_root("absent-state");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", None);
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();

        unpack_session_with(&target, &bytes, |dir, _| {
            fs::write(dir.join(LOCAL_STATE_FILE), b"new-local-state").unwrap();
            Err("模拟密钥导入失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert!(!target.join(LOCAL_STATE_FILE).exists());
        assert!(!target.join(UNPACK_BACKUP_DIR).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unpack_keeps_backup_when_rollback_fails() {
        let root = test_root("rollback-failed");
        let target = root.join("target");
        let bytes = packed_session(&root, b"fresh-cookies", None);
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();

        let error = unpack_session_with(&target, &bytes, |dir, _| {
            fs::remove_dir_all(dir.join("Default")).unwrap();
            fs::write(dir.join("Default"), b"block-rollback").unwrap();
            Err("模拟关键恢复步骤失败".to_string())
        })
        .expect_err("finalize failure must fail the unpack");

        assert!(
            error.contains("模拟关键恢复步骤失败"),
            "unexpected error: {error}"
        );
        assert!(
            error.contains("自动恢复旧会话失败"),
            "unexpected error: {error}"
        );
        let backup = target.join(UNPACK_BACKUP_DIR);
        assert!(backup.join(UNPACK_BACKUP_READY).is_file());
        assert_eq!(
            fs::read(backup.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn interrupted_unpack_restores_ready_backup_and_discards_new_files() {
        let root = test_root("recover-ready");
        let target = root.join("target");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"old-local-state").unwrap();

        let backup = target.join(UNPACK_BACKUP_DIR);
        fs::create_dir_all(backup.join("Default")).unwrap();
        fs::rename(
            target.join("Default/Cookies"),
            backup.join("Default/Cookies"),
        )
        .unwrap();
        fs::copy(target.join(LOCAL_STATE_FILE), backup.join(LOCAL_STATE_FILE)).unwrap();
        fs::write(backup.join(UNPACK_BACKUP_READY), b"ready").unwrap();

        fs::write(target.join("Default/Cookies"), b"new-cookies").unwrap();
        fs::write(target.join("Default/History"), b"new-history").unwrap();
        fs::write(target.join(LOCAL_STATE_FILE), b"broken-local-state").unwrap();
        let stage = target.join(UNPACK_STAGE_DIR);
        fs::create_dir_all(stage.join("Default")).unwrap();
        fs::write(stage.join("Default/History"), b"staged-history").unwrap();

        recover_interrupted_unpack(&target).unwrap();

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"old-cookies"
        );
        assert_eq!(
            fs::read(target.join(LOCAL_STATE_FILE)).unwrap(),
            b"old-local-state"
        );
        assert!(!target.join("Default/History").exists());
        assert!(!backup.exists());
        assert!(!stage.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn committed_unpack_discards_backup_instead_of_rolling_back() {
        let root = test_root("committed");
        let target = root.join("target");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default/Cookies"), b"new-cookies").unwrap();
        let backup = target.join(UNPACK_BACKUP_DIR);
        fs::create_dir_all(backup.join("Default")).unwrap();
        fs::write(backup.join("Default/Cookies"), b"old-cookies").unwrap();
        fs::write(backup.join(UNPACK_BACKUP_READY), b"ready").unwrap();
        fs::write(target.join(UNPACK_COMMITTED), b"ok").unwrap();

        recover_interrupted_unpack(&target).unwrap();

        assert_eq!(
            fs::read(target.join("Default/Cookies")).unwrap(),
            b"new-cookies"
        );
        assert!(!backup.exists());
        assert!(!target.join(UNPACK_COMMITTED).exists());
        let _ = fs::remove_dir_all(root);
    }
}
