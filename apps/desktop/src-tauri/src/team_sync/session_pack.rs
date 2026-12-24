//! 会话白名单打包与崩溃安全解包。
//!
//! 只同步登录态、历史、书签与扩展设置，不打包浏览器缓存。
//! 解包先把新文件写入暂存目录，再把旧白名单挪到备份目录，最后改名落入目标路径。
//! 中途崩溃时，下次解包会从备份恢复，避免「先删后写」留下空会话。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
#[cfg(test)]
use flate2::write::GzEncoder;
#[cfg(test)]
use flate2::Compression;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const GZIP_MAGIC: [u8; 2] = [0x1F, 0x8B];
const ZSTD_LEVEL: i32 = 3;

fn open_snapshot_decoder<'a>(bytes: &'a [u8]) -> Result<Box<dyn Read + 'a>, String> {
    if bytes.starts_with(&ZSTD_MAGIC) {
        let decoder = zstd::stream::Decoder::new(bytes)
            .map_err(|error| format!("初始化 zstd 快照解压器失败：{error}"))?;
        Ok(Box::new(decoder))
    } else if bytes.starts_with(&GZIP_MAGIC) {
        Ok(Box::new(GzDecoder::new(bytes)))
    } else {
        Err("无法识别的快照压缩格式（仅支持 zstd / gzip）".to_string())
    }
}

/// 会话快照白名单只包含运行会话所需数据，不包含 Chromium 保存的密码库。
pub(crate) const SESSION_WHITELIST: &[&str] = &[
    "Default/Network/Cookies",
    "Default/Network/Cookies-journal",
    "Default/Network/Cookies-wal",
    "Default/Network/Cookies-shm",
    "Default/Cookies",
    "Default/Cookies-journal",
    "Default/Cookies-wal",
    "Default/Cookies-shm",
    "Default/History",
    "Default/History-journal",
    "Default/History-wal",
    "Default/Bookmarks",
    "Default/Bookmarks.bak",
    "Default/Visited Links",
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
const LOCAL_STATE_FILE: &str = "Local State";
const LOCAL_STATE_TMP_FILE: &str = "Local State.xiya-tmp";

#[derive(Clone, Copy)]
enum UnpackMode {
    FullSession,
    #[cfg(target_os = "linux")]
    CookieDatabasesOnly,
}

impl UnpackMode {
    fn allows_path(self, relative: &str) -> bool {
        match self {
            Self::FullSession => allowed_session_path(relative),
            #[cfg(target_os = "linux")]
            Self::CookieDatabasesOnly => {
                portable::database_kind(relative).is_some()
                    || portable::is_cookie_database_sidecar(relative)
            }
        }
    }

    fn is_cookie_only(self) -> bool {
        #[cfg(target_os = "linux")]
        {
            matches!(self, Self::CookieDatabasesOnly)
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum UnpackScope {
    FullSession,
    CookieDatabases(Vec<String>),
}

impl UnpackScope {
    pub(super) fn paths(&self) -> Vec<String> {
        match self {
            Self::FullSession => SESSION_WHITELIST
                .iter()
                .map(|path| (*path).to_string())
                .collect(),
            Self::CookieDatabases(databases) => databases
                .iter()
                .flat_map(|database| {
                    [
                        database.clone(),
                        format!("{database}-journal"),
                        format!("{database}-wal"),
                        format!("{database}-shm"),
                    ]
                })
                .collect(),
        }
    }

    #[cfg(target_os = "linux")]
    fn from_staged_cookie_databases(staged_files: &[(String, Vec<u8>)]) -> Result<Self, String> {
        let mut databases: Vec<String> = staged_files
            .iter()
            .filter_map(|(path, _)| portable::database_kind(path).map(|_| path.clone()))
            .collect();
        databases.sort();
        databases.dedup();
        if databases.is_empty() {
            return Err("旧版 Linux Cookie 迁移快照不包含 Cookie 数据库".to_string());
        }
        for (path, _) in staged_files {
            let belongs_to_database = databases.iter().any(|database| {
                path == database
                    || ["-journal", "-wal", "-shm"]
                        .iter()
                        .any(|suffix| path == &format!("{database}{suffix}"))
            });
            if !belongs_to_database {
                return Err(format!("Cookie-only 快照包含无关路径：{path}"));
            }
        }
        Ok(Self::CookieDatabases(databases))
    }

    pub(super) fn from_backup_marker(contents: &[u8]) -> Result<Self, String> {
        let text = std::str::from_utf8(contents)
            .map_err(|error| format!("解包备份范围标记无效：{error}"))?;
        let mut lines = text.lines();
        if lines.next() != Some("cookie-db-v1") {
            return Err("解包备份范围标记版本无效".to_string());
        }
        let mut databases = Vec::new();
        for database in lines {
            if portable::database_kind(database).is_none()
                || databases.iter().any(|existing| existing == database)
            {
                return Err("解包备份范围包含无效或重复的 Cookie 数据库".to_string());
            }
            databases.push(database.to_string());
        }
        if databases.is_empty() {
            return Err("解包备份范围未指定 Cookie 数据库".to_string());
        }
        databases.sort();
        Ok(Self::CookieDatabases(databases))
    }
}

mod portable;
mod recovery;

#[cfg(target_os = "linux")]
pub(crate) fn ensure_secure_store_available() -> Result<(), String> {
    portable::ensure_secure_store_available()
}

#[cfg(target_os = "linux")]
pub(crate) fn migrate_legacy_linux_cookie_store(user_data_dir: &Path) -> Result<(), String> {
    migrate_legacy_linux_cookie_store_with(user_data_dir, |_, _| Ok(()))
}

#[cfg(target_os = "linux")]
fn migrate_legacy_linux_cookie_store_with<F>(
    user_data_dir: &Path,
    finalize: F,
) -> Result<(), String>
where
    F: FnOnce(&Path, Option<&[u8]>) -> Result<(), String>,
{
    if !portable::has_legacy_linux_cookie_rows(user_data_dir)? {
        return Ok(());
    }

    let encoder = zstd::stream::Encoder::new(Vec::new(), ZSTD_LEVEL)
        .map_err(|error| format!("初始化 zstd 快照压缩器失败：{error}"))?;
    let mut builder = tar::Builder::new(encoder);
    for (relative, kind) in portable::DATABASES {
        if let Some(bytes) = portable::make_portable_db(user_data_dir, relative, *kind)? {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder
                .append_data(&mut header, relative, bytes.as_slice())
                .map_err(|error| format!("暂存旧版 Linux Cookie 迁移失败：{error}"))?;
        }
    }
    let encoder = builder
        .into_inner()
        .map_err(|error| format!("生成旧版 Linux Cookie 迁移快照失败：{error}"))?;
    let bytes = encoder
        .finish()
        .map_err(|error| format!("压缩旧版 Linux Cookie 迁移快照失败：{error}"))?;
    unpack_cookie_databases_with(user_data_dir, &bytes, finalize)
        .map_err(|error| format!("迁移旧版 Linux Cookie 失败，本地原始数据已保留：{error}"))?;
    Ok(())
}

/// 旧版快照曾携带 Windows `os_crypt` 密钥。只用于内存转换旧版 Cookie，
/// 绝不写入接收端 `Local State`，避免影响本机密码库。
const LEGACY_OS_KEY_ENTRY: &str = ".xiya-os-crypt-key";

#[cfg(windows)]
fn export_os_key(user_data_dir: &Path) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let text = match fs::read_to_string(user_data_dir.join(LOCAL_STATE_FILE)) {
        Ok(value) => value,
        Err(err) => {
            if err.kind() != std::io::ErrorKind::NotFound {
                eprintln!("[session_pack] 读取 Local State 失败: {err}");
            }
            return None;
        }
    };
    let json: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("[session_pack] 解析 Local State JSON 失败: {err}");
            return None;
        }
    };
    let encoded = json["os_crypt"]["encrypted_key"].as_str()?;
    let raw = match STANDARD.decode(encoded) {
        Ok(value) => value,
        Err(_) => {
            eprintln!("[session_pack] 解码 os_crypt 密钥条目失败（内容已隐藏）");
            return None;
        }
    };
    let prefixed = raw.strip_prefix(b"DPAPI")?;
    let key = match crate::storage::dpapi_unprotect(prefixed) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("[session_pack] DPAPI 解密 os_crypt 密钥失败: {err}");
            return None;
        }
    };
    (key.len() == 32).then_some(key)
}

#[cfg(not(windows))]
fn export_os_key(_user_data_dir: &Path) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
fn persist_generated_os_key(user_data_dir: &Path, key: &[u8]) -> Result<(), String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    if key.len() != 32 {
        return Err("新生成的 Windows Chromium 密钥长度无效".to_string());
    }
    let path = user_data_dir.join(LOCAL_STATE_FILE);
    let mut json = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {
            let text = fs::read_to_string(&path)
                .map_err(|error| format!("读取 Local State 失败：{error}"))?;
            let value: serde_json::Value = serde_json::from_str(&text)
                .map_err(|error| format!("解析 Local State 失败：{error}"))?;
            if !value.is_object() {
                return Err("Local State 根节点不是对象，未覆盖本机数据".to_string());
            }
            value
        }
        Ok(_) => return Err("Local State 不是普通文件，未覆盖本机数据".to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(error) => return Err(format!("检查 Local State 失败：{error}")),
    };
    if !json["os_crypt"].is_object() {
        json["os_crypt"] = serde_json::json!({});
    }
    let mut blob = b"DPAPI".to_vec();
    blob.extend(crate::storage::dpapi_protect(key)?);
    json["os_crypt"]["encrypted_key"] = serde_json::Value::String(STANDARD.encode(blob));
    let bytes =
        serde_json::to_vec(&json).map_err(|error| format!("序列化 Local State 失败：{error}"))?;
    let tmp = user_data_dir.join(LOCAL_STATE_TMP_FILE);
    fs::write(&tmp, bytes).map_err(|error| format!("写入 Local State 失败：{error}"))?;
    if path.exists() {
        fs::remove_file(&path).map_err(|error| format!("替换 Local State 失败：{error}"))?;
    }
    fs::rename(&tmp, &path).map_err(|error| format!("提交 Local State 失败：{error}"))
}

#[cfg(not(windows))]
fn persist_generated_os_key(_user_data_dir: &Path, _key: &[u8]) -> Result<(), String> {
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

fn legacy_password_database(relative: &str) -> bool {
    matches!(
        relative,
        "Default/Login Data"
            | "Default/Login Data-journal"
            | "Default/Login Data-wal"
            | "Default/Login Data For Account"
            | "Default/Login Data For Account-journal"
            | "Default/Login Data For Account-wal"
    )
}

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

    // Cookie 数据库在内存中转换；任何有效凭据解密失败都会中止整个快照。
    let mut overrides: std::collections::HashMap<String, Vec<u8>> =
        std::collections::HashMap::new();
    let mut skipped: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (relative, _) in portable::DATABASES {
        skipped.insert(format!("{relative}-shm"));
    }
    for (relative, kind) in portable::DATABASES {
        if !user_data_dir.join(relative).is_file() {
            continue;
        }
        if let Some(bytes) = portable::make_portable_db(user_data_dir, relative, *kind)? {
            overrides.insert((*relative).to_string(), bytes);
            skipped.insert(format!("{relative}-wal"));
            skipped.insert(format!("{relative}-journal"));
            skipped.insert(format!("{relative}-shm"));
        }
    }

    let encoder = zstd::stream::Encoder::new(Vec::new(), ZSTD_LEVEL)
        .map_err(|error| format!("初始化 zstd 快照压缩器失败：{error}"))?;
    let mut builder = tar::Builder::new(encoder);
    let mut packed_paths: Vec<String> = Vec::new();
    for (full, relative) in &files {
        if skipped.contains(relative) {
            continue;
        }
        let meta = fs::metadata(full).map_err(|error| format!("读取会话文件失败：{error}"))?;
        if meta.len() > MAX_SINGLE_FILE {
            return Err(format!("会话文件超出单文件上限：{relative}"));
        }
        let data = if let Some(portable) = overrides.get(relative) {
            portable.clone()
        } else {
            let mut attempt = 0;
            loop {
                match fs::File::open(full).and_then(|mut file| {
                    let mut buf = Vec::with_capacity(meta.len().min(4 * 1024 * 1024) as usize);
                    file.read_to_end(&mut buf)?;
                    Ok(buf)
                }) {
                    Ok(buf) => break buf,
                    Err(error) if error.raw_os_error() == Some(32) && attempt < 4 => {
                        attempt += 1;
                        std::thread::sleep(std::time::Duration::from_millis(120));
                    }
                    Err(error) => return Err(format!("读取会话文件失败：{error}")),
                }
            }
        };
        let mut header = tar::Header::new_gnu();
        header.set_metadata(&meta);
        header.set_size(data.len() as u64);
        header.set_cksum();
        builder
            .append_data(&mut header, relative, data.as_slice())
            .map_err(|error| format!("写入快照失败：{error}"))?;
        packed_paths.push(relative.clone());
    }
    let encoder = builder
        .into_inner()
        .map_err(|error| format!("生成快照失败：{error}"))?;
    let bytes = encoder
        .finish()
        .map_err(|error| format!("压缩快照失败：{error}"))?;
    Ok((bytes, packed_paths))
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

/// 严格校验并解压快照到用户数据目录，返回写入的文件列表。
/// 防御：绝对路径、`..` 穿越、Windows 盘符、符号链接、非白名单路径、超大体积。
/// 落盘使用暂存目录 + 备份改名，崩溃后可由 `recovery::recover_interrupted_unpack` 还原旧会话。
pub(crate) fn unpack_session(user_data_dir: &Path, bytes: &[u8]) -> Result<Vec<String>, String> {
    unpack_session_with(user_data_dir, bytes, |dir, local_key| {
        if let Some(key) = local_key {
            persist_generated_os_key(dir, key)?;
        }
        Ok(())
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
    unpack_session_with_mode(user_data_dir, bytes, UnpackMode::FullSession, finalize)
}

#[cfg(target_os = "linux")]
fn unpack_cookie_databases_with<F>(
    user_data_dir: &Path,
    bytes: &[u8],
    finalize: F,
) -> Result<Vec<String>, String>
where
    F: FnOnce(&Path, Option<&[u8]>) -> Result<(), String>,
{
    unpack_session_with_mode(
        user_data_dir,
        bytes,
        UnpackMode::CookieDatabasesOnly,
        finalize,
    )
}

fn unpack_session_with_mode<F>(
    user_data_dir: &Path,
    bytes: &[u8],
    mode: UnpackMode,
    finalize: F,
) -> Result<Vec<String>, String>
where
    F: FnOnce(&Path, Option<&[u8]>) -> Result<(), String>,
{
    recovery::recover_interrupted_unpack(user_data_dir)
        .map_err(|error| format!("恢复上次中断的解包失败：{error}"))?;
    let decoder = open_snapshot_decoder(bytes)?;
    let mut archive = tar::Archive::new(decoder);
    archive.set_ignore_zeros(true);
    let mut staged_dirs: Vec<String> = Vec::new();
    let mut staged_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total: u64 = 0;
    let mut local_os_key: Option<Vec<u8>> = None;
    let mut legacy_os_key: Option<Vec<u8>> = None;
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
        if legacy_password_database(&path) {
            continue;
        }
        if path == LEGACY_OS_KEY_ENTRY {
            if mode.is_cookie_only() {
                return Err("Cookie-only 快照不允许包含 Windows 密钥条目".to_string());
            }
            if legacy_os_key.is_some() {
                return Err("旧快照包含重复的 Windows 密钥条目，已拒绝解包".to_string());
            }
            let size = entry.size();
            if size > 256 {
                return Err("旧快照中的 Windows 密钥条目长度无效，已拒绝解包".to_string());
            }
            let mut key = Vec::with_capacity(size as usize);
            entry
                .by_ref()
                .take(size.saturating_add(1))
                .read_to_end(&mut key)
                .map_err(|error| format!("读取旧快照密钥条目失败：{error}"))?;
            if key.len() as u64 != size {
                return Err("旧快照中的 Windows 密钥条目长度不一致，已拒绝解包".to_string());
            }
            legacy_os_key = Some(key);
            continue;
        }
        if !mode.allows_path(&path) {
            return Err(format!("快照包含白名单之外的路径，已拒绝解压：{path}"));
        }
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            if mode.is_cookie_only() {
                return Err(format!("Cookie-only 快照不允许包含目录条目：{path}"));
            }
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

    let scope = match mode {
        UnpackMode::FullSession => UnpackScope::FullSession,
        #[cfg(target_os = "linux")]
        UnpackMode::CookieDatabasesOnly => {
            UnpackScope::from_staged_cookie_databases(&staged_files)?
        }
    };

    if let Some(source_key) = legacy_os_key.as_deref() {
        for (path, bytes) in &mut staged_files {
            if let Some(kind) = portable::database_kind(path) {
                if !portable::contains_marker(bytes) {
                    *bytes =
                        portable::convert_legacy_windows_database_bytes(bytes, kind, source_key)?;
                }
            }
        }
    }
    let has_portable_database = staged_files.iter().any(|(path, bytes)| {
        portable::database_kind(path).is_some() && portable::contains_marker(bytes)
    });
    if has_portable_database {
        let (key, generated_key) = portable::prepare_restore_key(user_data_dir)?;
        local_os_key = generated_key;
        for (path, bytes) in &mut staged_files {
            if let Some(kind) = portable::database_kind(path) {
                *bytes = portable::restore_portable_db_bytes(bytes, kind, &key)?;
            } else if portable::is_cookie_database_sidecar(path) && portable::contains_marker(bytes)
            {
                return Err(format!(
                    "快照 Cookie 数据库旁路文件仍含便携凭据，已拒绝写入：{path}"
                ));
            }
        }
    }

    let stage = user_data_dir.join(UNPACK_STAGE_DIR);
    if recovery::metadata_if_exists(&stage)
        .map_err(|error| format!("检查解包暂存失败：{error}"))?
        .is_some()
    {
        recovery::remove_path(&stage).map_err(|error| format!("清理解包暂存失败：{error}"))?;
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

    recovery::apply_staged_session(
        user_data_dir,
        &stage,
        &scope,
        local_os_key.as_deref(),
        finalize,
    )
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

    fn legacy_key_archive(key: &[u8]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(key.len() as u64);
        header.set_mode(0o600);
        header.set_cksum();
        builder
            .append_data(&mut header, LEGACY_OS_KEY_ENTRY, key)
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn legacy_cookie_archive(key: &[u8], cookies: &[u8]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        for (path, data) in [
            (LEGACY_OS_KEY_ENTRY, key),
            ("Default/Network/Cookies", cookies),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o600);
            header.set_cksum();
            builder.append_data(&mut header, path, data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    fn encrypt_windows_cookie(key: &[u8; 32], value: &[u8]) -> Vec<u8> {
        use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
        let cipher = Aes256Gcm::new_from_slice(key).unwrap();
        let nonce = [3u8; 12];
        let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce), value).unwrap();
        let mut blob = b"v10".to_vec();
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&ciphertext);
        blob
    }

    fn legacy_cookie_db_bytes(key: &[u8; 32], value: &[u8]) -> Vec<u8> {
        let root =
            std::env::temp_dir().join(format!("xiya-legacy-cookie-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("Cookies");
        let source = rusqlite::Connection::open(&path).unwrap();
        source
            .execute_batch(
                "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
            )
            .unwrap();
        source
            .execute(
                "INSERT INTO cookies (host_key, value, encrypted_value) \
                 VALUES ('legacy.test', '', ?1)",
                [encrypt_windows_cookie(key, value)],
            )
            .unwrap();
        drop(source);
        let bytes = fs::read(path).unwrap();
        let _ = fs::remove_dir_all(root);
        bytes
    }

    fn has_legacy_key_entry(bytes: &[u8]) -> bool {
        let decoder = open_snapshot_decoder(bytes).expect("snapshot decoder");
        let mut archive = tar::Archive::new(decoder);
        archive
            .entries()
            .unwrap()
            .any(|entry| entry.unwrap().path().unwrap().to_string_lossy() == LEGACY_OS_KEY_ENTRY)
    }

    #[test]
    fn new_snapshot_keeps_the_receivers_local_os_key() {
        let root = std::env::temp_dir().join(format!("xiya-oskey-{}", uuid::Uuid::new_v4()));
        let src = root.join("src");
        let dst = root.join("dst");
        fs::create_dir_all(src.join("Default/Network")).unwrap();
        fs::create_dir_all(&dst).unwrap();
        let cookies = rusqlite::Connection::open(src.join("Default/Network/Cookies")).unwrap();
        cookies
            .execute_batch(
                "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
            )
            .unwrap();
        drop(cookies);
        let (key_a, key_b) = ([7u8; 32], [9u8; 32]);
        write_state(&src, &key_a);
        write_state(&dst, &key_b);
        assert_eq!(export_os_key(&dst).unwrap(), key_b.to_vec());

        let (bytes, files) = pack_session(&src).unwrap();
        assert!(files.iter().any(|name| name == "Default/Network/Cookies"));
        assert!(!has_legacy_key_entry(&bytes));
        unpack_session(&dst, &bytes).unwrap();

        assert_eq!(export_os_key(&dst).unwrap(), key_b.to_vec());
        let restored = rusqlite::Connection::open(dst.join("Default/Network/Cookies")).unwrap();
        let cookie_count: i64 = restored
            .query_row("SELECT COUNT(*) FROM cookies", [], |row| row.get(0))
            .unwrap();
        assert_eq!(cookie_count, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_snapshot_key_does_not_replace_local_password_key_or_database() {
        let root = std::env::temp_dir().join(format!("xiya-oskey-legacy-{}", uuid::Uuid::new_v4()));
        let dst = root.join("dst");
        fs::create_dir_all(dst.join("Default")).unwrap();
        let (key_a, key_b) = ([7u8; 32], [9u8; 32]);
        write_state(&dst, &key_b);
        fs::write(dst.join("Default/Login Data"), b"local-password-database").unwrap();

        unpack_session(&dst, &legacy_key_archive(&key_a)).unwrap();

        assert_eq!(export_os_key(&dst).unwrap(), key_b.to_vec());
        assert_eq!(
            fs::read(dst.join("Default/Login Data")).unwrap(),
            b"local-password-database"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn legacy_windows_cookie_snapshot_uses_source_key_only_for_in_memory_conversion() {
        let root = std::env::temp_dir().join(format!("xiya-oskey-cookie-{}", uuid::Uuid::new_v4()));
        let dst = root.join("dst");
        fs::create_dir_all(dst.join("Default/Network")).unwrap();
        let (key_a, key_b) = ([7u8; 32], [9u8; 32]);
        write_state(&dst, &key_b);
        fs::write(dst.join("Default/Login Data"), b"local-password-database").unwrap();

        let bytes = legacy_cookie_archive(
            &key_a,
            &legacy_cookie_db_bytes(&key_a, b"legacy-cookie"),
        );

        unpack_session(&dst, &bytes).unwrap();

        assert_eq!(export_os_key(&dst).unwrap(), key_b.to_vec());
        assert_eq!(
            fs::read(dst.join("Default/Login Data")).unwrap(),
            b"local-password-database"
        );
        let portable =
            portable::make_portable_db(&dst, "Default/Network/Cookies", portable::DbKind::Cookies)
                .unwrap()
                .unwrap();
        let expected = [
            portable::PORTABLE_MARKER,
            STANDARD.encode(b"legacy-cookie").as_bytes(),
        ]
        .concat();
        assert!(portable
            .windows(expected.len())
            .any(|window| window == expected));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_local_key_persistence_rolls_back_cookie_and_preserves_local_state() {
        let root =
            std::env::temp_dir().join(format!("xiya-oskey-rollback-{}", uuid::Uuid::new_v4()));
        let dst = root.join("dst");
        fs::create_dir_all(dst.join("Default/Network")).unwrap();
        let local_state = b"not-json";
        fs::write(dst.join(LOCAL_STATE_FILE), local_state).unwrap();
        let key_a = [7u8; 32];
        let bytes = legacy_cookie_archive(
            &key_a,
            &legacy_cookie_db_bytes(&key_a, b"legacy-cookie"),
        );

        let error =
            unpack_session(&dst, &bytes).expect_err("invalid Local State must abort restore");

        assert!(error.contains("解析 Local State 失败"));
        assert_eq!(fs::read(dst.join(LOCAL_STATE_FILE)).unwrap(), local_state);
        assert!(!dst.join("Default/Network/Cookies").exists());
        assert!(!dst.join(UNPACK_BACKUP_DIR).exists());
        assert!(!dst.join(UNPACK_STAGE_DIR).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pack_uses_zstd_and_unpack_supports_both_zstd_and_legacy_gzip() {
        let root = std::env::temp_dir().join(format!("xiya-zstd-{}", uuid::Uuid::new_v4()));
        let src = root.join("src");
        let dst_zstd = root.join("dst_zstd");
        let dst_gzip = root.join("dst_gzip");
        fs::create_dir_all(src.join("Default/Local Storage/leveldb")).unwrap();
        fs::create_dir_all(&dst_zstd).unwrap();
        fs::create_dir_all(&dst_gzip).unwrap();
        // Create synthetic repetitive session payload to verify round-trip and compare ratios.
        let synthetic = serde_json::json!({
            "entries": (0..1200).map(|i| format!("session-token-entry-{i:04}-abcdefghijklmnopqrstuvwxyz")).collect::<Vec<_>>()
        })
        .to_string()
        .into_bytes();
        fs::write(src.join("Default/Preferences"), &synthetic).unwrap();
        fs::write(src.join("Default/Local Storage/leveldb/000003.log"), &synthetic).unwrap();

        let zstd_start = std::time::Instant::now();
        let (zstd_bytes, files) = pack_session(&src).expect("pack zstd");
        let zstd_ms = zstd_start.elapsed().as_secs_f64() * 1000.0;
        assert!(zstd_bytes.starts_with(&ZSTD_MAGIC), "pack_session must emit zstd magic");
        assert!(files.iter().any(|p| p == "Default/Preferences"));

        let gzip_start = std::time::Instant::now();
        let gzip_bytes = {
            let encoder = GzEncoder::new(Vec::new(), Compression::default());
            let mut builder = tar::Builder::new(encoder);
            for rel in ["Default/Preferences", "Default/Local Storage/leveldb/000003.log"] {
                let mut header = tar::Header::new_gnu();
                header.set_size(synthetic.len() as u64);
                header.set_mode(0o600);
                header.set_cksum();
                builder.append_data(&mut header, rel, synthetic.as_slice()).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap()
        };
        let gzip_ms = gzip_start.elapsed().as_secs_f64() * 1000.0;
        println!(
            "snapshot compression benchmark: raw={}B zstd={}B ({zstd_ms:.2}ms) gzip={}B ({gzip_ms:.2}ms)",
            synthetic.len() * 2,
            zstd_bytes.len(),
            gzip_bytes.len()
        );

        unpack_session(&dst_zstd, &zstd_bytes).expect("unpack zstd");
        assert_eq!(fs::read(dst_zstd.join("Default/Preferences")).unwrap(), synthetic);

        unpack_session(&dst_gzip, &gzip_bytes).expect("unpack legacy gzip");
        assert_eq!(fs::read(dst_gzip.join("Default/Preferences")).unwrap(), synthetic);

        let err = unpack_session(&dst_zstd, b"not-a-snapshot").expect_err("reject unknown magic");
        assert!(err.contains("压缩格式"), "unexpected error: {err}");

        let _ = fs::remove_dir_all(&root);
    }
}
