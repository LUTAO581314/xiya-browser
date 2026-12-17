//! 跨操作系统传递 Chromium Cookie。
//!
//! Windows 用 `Local State` 里的 32 字节密钥 + AES-256-GCM；macOS 用
//! 固定的 mock keychain 派生 AES-128-CBC 密钥；Linux 使用 Secret Service
//! 中 Chromium 的 Safe Storage 密钥。旧 Linux basic-store `v10` 仅用于读取
//! 迁移，绝不用作新的本地加密。
//!
//! 转换通过 SQLite online backup 在内存中完成；遇到未知格式、损坏或错误密钥
//! 会中止整个快照。便携标记只在已端到端加密的快照内存缓冲区中短暂存在，
//! 解包后会先在内存中重新加密，再写入磁盘暂存目录。

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Command, Output, Stdio};
#[cfg(target_os = "linux")]
use std::thread;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{backup::Backup, params, Connection, DatabaseName, OpenFlags};

#[cfg(target_os = "windows")]
use super::export_os_key;

/// 标记前缀。后接标准 base64 编码的原始明文。
pub(super) const PORTABLE_MARKER: &[u8] = b"xiya-portable-v1:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DbKind {
    Cookies,
}

/// 需要做跨系统转换的数据库（均为会话白名单内路径）。
pub(super) const DATABASES: &[(&str, DbKind)] = &[
    ("Default/Network/Cookies", DbKind::Cookies),
    ("Default/Cookies", DbKind::Cookies),
];

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalScheme {
    Windows,
    Macos,
    Linux,
}

#[derive(Clone)]
pub(super) struct SchemeKey {
    scheme: LocalScheme,
    key: Vec<u8>,
}

impl SchemeKey {
    fn local(user_data_dir: &Path) -> Result<Option<Self>, String> {
        #[cfg(target_os = "windows")]
        {
            let Some(key) = export_os_key(user_data_dir) else {
                return Ok(None);
            };
            if key.len() != 32 {
                return Err("Windows Chromium os_crypt 密钥长度无效".to_string());
            }
            Ok(Some(Self {
                scheme: LocalScheme::Windows,
                key,
            }))
        }
        #[cfg(target_os = "macos")]
        {
            let _ = user_data_dir;
            Ok(Some(Self {
                scheme: LocalScheme::Macos,
                key: derive_cbc_key(b"mock_password", 1003).to_vec(),
            }))
        }
        #[cfg(all(target_os = "linux", test))]
        {
            let _ = user_data_dir;
            Ok(Some(Self {
                scheme: LocalScheme::Linux,
                key: derive_cbc_key(b"test-safe-storage", 1).to_vec(),
            }))
        }
        #[cfg(all(target_os = "linux", not(test)))]
        {
            let _ = user_data_dir;
            let Some(secret) = read_chromium_safe_storage_secret()? else {
                return Ok(None);
            };
            Ok(Some(Self {
                scheme: LocalScheme::Linux,
                key: derive_cbc_key(&secret, 1).to_vec(),
            }))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            let _ = user_data_dir;
            Ok(None)
        }
    }

    fn decrypt(&self, blob: &[u8]) -> Option<Vec<u8>> {
        let (version, payload) = if let Some(payload) = blob.strip_prefix(b"v10") {
            (10, payload)
        } else if let Some(payload) = blob.strip_prefix(b"v11") {
            (11, payload)
        } else {
            return None;
        };
        if payload.is_empty() {
            return None;
        }
        match self.scheme {
            LocalScheme::Windows if version == 10 => decrypt_gcm(&self.key, payload),
            LocalScheme::Windows => None,
            LocalScheme::Macos => decrypt_cbc(&self.key, payload),
            LocalScheme::Linux if version == 10 => {
                decrypt_cbc(&derive_cbc_key(b"peanuts", 1), payload)
            }
            LocalScheme::Linux if version == 11 && !self.key.is_empty() => {
                decrypt_cbc(&self.key, payload)
            }
            LocalScheme::Linux => None,
        }
    }

    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        match self.scheme {
            LocalScheme::Windows => encrypt_gcm(&self.key, plain),
            LocalScheme::Macos => encrypt_cbc(b"v10", &self.key, plain),
            LocalScheme::Linux if !self.key.is_empty() => encrypt_cbc(b"v11", &self.key, plain),
            LocalScheme::Linux => None,
        }
    }
}

fn derive_cbc_key(password: &[u8], iterations: u32) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", iterations, &mut key);
    key
}

fn decrypt_gcm(key: &[u8], payload: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
    if key.len() < 32 || payload.len() < 12 + 16 {
        return None;
    }
    let Ok(cipher) = Aes256Gcm::new_from_slice(&key[..32]) else {
        return None;
    };
    cipher
        .decrypt(Nonce::from_slice(&payload[..12]), &payload[12..])
        .ok()
}

fn encrypt_gcm(key: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
    if key.len() < 32 {
        return None;
    }
    let Ok(cipher) = Aes256Gcm::new_from_slice(&key[..32]) else {
        return None;
    };
    let id = uuid::Uuid::new_v4();
    let nonce = &id.as_bytes()[..12];
    let Ok(ciphertext) = cipher.encrypt(Nonce::from_slice(nonce), plain) else {
        return None;
    };
    let mut out = b"v10".to_vec();
    out.extend_from_slice(nonce);
    out.extend_from_slice(&ciphertext);
    Some(out)
}

fn decrypt_cbc(key: &[u8], payload: &[u8]) -> Option<Vec<u8>> {
    use aes::Aes128;
    use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    if key.len() < 16 || payload.is_empty() || payload.len() % 16 != 0 {
        return None;
    }
    let Ok(key): Result<[u8; 16], _> = key[..16].try_into() else {
        return None;
    };
    let iv = [b' '; 16];
    cbc::Decryptor::<Aes128>::new(&key.into(), &iv.into())
        .decrypt_padded_vec_mut::<Pkcs7>(payload)
        .ok()
}

fn encrypt_cbc(version: &[u8], key: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
    use aes::Aes128;
    use cbc::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
    if key.len() < 16 {
        return None;
    }
    let Ok(key): Result<[u8; 16], _> = key[..16].try_into() else {
        return None;
    };
    let iv = [b' '; 16];
    let ciphertext = cbc::Encryptor::<Aes128>::new(&key.into(), &iv.into())
        .encrypt_padded_vec_mut::<Pkcs7>(plain);
    let mut out = version.to_vec();
    out.extend_from_slice(&ciphertext);
    Some(out)
}

fn to_portable(plain: &[u8]) -> Vec<u8> {
    let encoded = STANDARD.encode(plain);
    let mut out = Vec::with_capacity(PORTABLE_MARKER.len() + encoded.len());
    out.extend_from_slice(PORTABLE_MARKER);
    out.extend_from_slice(encoded.as_bytes());
    out
}

#[cfg(test)]
fn from_portable(blob: &[u8]) -> Option<Vec<u8>> {
    let encoded = blob.strip_prefix(PORTABLE_MARKER)?;
    STANDARD.decode(encoded).ok()
}

#[cfg(target_os = "linux")]
const SECRET_TOOL_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(target_os = "linux")]
fn run_secret_tool(args: &[&str], input: Option<&[u8]>) -> Result<Output, String> {
    use std::time::Instant;

    let mut command = Command::new("secret-tool");
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = command
        .spawn()
        .map_err(|error| format!("无法启动 Linux Secret Service 客户端 secret-tool：{error}"))?;
    if let Some(input) = input {
        use std::io::Write;
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法连接 secret-tool 输入流".to_string());
        };
        if let Err(error) = stdin.write_all(input) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("写入 Linux Secret Service 请求失败：{error}"));
        }
    }

    let deadline = Instant::now() + SECRET_TOOL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map_err(|error| format!("读取 Linux Secret Service 响应失败：{error}"));
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("Linux Secret Service 请求超时".to_string());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("检查 Linux Secret Service 请求失败：{error}"));
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn read_chromium_safe_storage_secret() -> Result<Option<Vec<u8>>, String> {
    let output = run_secret_tool(
        &[
            "lookup",
            "xdg:schema",
            "chrome_libsecret_os_crypt_password_v2",
        ],
        None,
    )?;
    if output.status.success() {
        let mut secret = output.stdout.as_slice();
        if let Some(without_newline) = secret.strip_suffix(b"\n") {
            secret = without_newline;
        }
        if let Some(without_carriage_return) = secret.strip_suffix(b"\r") {
            secret = without_carriage_return;
        }
        let secret = secret.to_vec();
        if secret.is_empty() || secret.len() > 1024 {
            return Err("Chromium Safe Storage 密钥为空或超出大小上限".to_string());
        }
        return Ok(Some(secret));
    }
    if output.status.code() == Some(1) {
        return Ok(None);
    }
    Err(format!(
        "Linux Secret Service 查询失败（退出码 {:?}）",
        output.status.code()
    ))
}

#[cfg(target_os = "linux")]
fn ensure_secure_store_available_with(
    mut read_secret: impl FnMut() -> Result<Option<Vec<u8>>, String>,
    mut store_secret: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    if read_secret()?.is_some() {
        return Ok(());
    }
    let secret = uuid::Uuid::new_v4().simple().to_string();
    store_secret(secret.as_bytes())?;
    if read_secret()?.as_deref() != Some(secret.as_bytes()) {
        return Err("Linux Secret Service 未能持久化 Chromium Safe Storage 密钥".to_string());
    }
    Ok(())
}

#[cfg(all(target_os = "linux", not(test)))]
pub(super) fn ensure_secure_store_available() -> Result<(), String> {
    ensure_secure_store_available_with(read_chromium_safe_storage_secret, |secret| {
        let mut input = secret.to_vec();
        input.push(b'\n');
        let output = run_secret_tool(
            &[
                "store",
                "--label=Chromium Safe Storage",
                "xdg:schema",
                "chrome_libsecret_os_crypt_password_v2",
            ],
            Some(&input),
        )?;
        if !output.status.success() {
            return Err(format!(
                "Linux Secret Service 无法创建 Chromium Safe Storage 密钥（退出码 {:?}）",
                output.status.code()
            ));
        }
        Ok(())
    })
}

#[cfg(all(target_os = "linux", test))]
pub(super) fn ensure_secure_store_available() -> Result<(), String> {
    // Keep launch tests independent of the host desktop keyring.
    ensure_secure_store_available_with(
        || Ok(Some(b"test-safe-storage".to_vec())),
        |_| unreachable!("an existing test key must not be stored again"),
    )
}

#[cfg(all(target_os = "linux", test))]
#[test]
fn secure_store_rejects_unavailable_service() {
    let error = ensure_secure_store_available_with(
        || Err("Secret Service unavailable".to_string()),
        |_| unreachable!("store must not run when lookup fails"),
    )
    .expect_err("missing Secret Service must fail closed");
    assert_eq!(error, "Secret Service unavailable");
}

#[cfg(all(target_os = "linux", test))]
#[test]
fn secure_store_rejects_failed_key_persistence() {
    let error =
        ensure_secure_store_available_with(|| Ok(None), |_| Err("keyring is locked".to_string()))
            .expect_err("failed key storage must fail closed");
    assert_eq!(error, "keyring is locked");
}

#[cfg(all(target_os = "linux", test))]
#[test]
fn secure_store_verifies_created_key() {
    use std::cell::RefCell;

    let stored = RefCell::new(None);
    ensure_secure_store_available_with(
        || Ok(stored.borrow().clone()),
        |secret| {
            *stored.borrow_mut() = Some(secret.to_vec());
            Ok(())
        },
    )
    .unwrap();
    assert!(stored.borrow().is_some());
}

fn blob_path(base: &Path, suffix: &str) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn validate_cookie_database_files(source: &Path, relative: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(source)
        .map_err(|error| format!("读取 Cookie 数据库大小失败：{error}"))?;
    if !metadata.is_file() {
        return Err(format!("Cookie 数据库不是普通文件：{}", source.display()));
    }
    let mut total_size = metadata.len();
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = blob_path(source, suffix);
        match fs::symlink_metadata(&sidecar) {
            Ok(metadata) if metadata.is_file() => {
                total_size = total_size.saturating_add(metadata.len());
            }
            Ok(_) => {
                return Err(format!(
                    "Cookie 数据库旁路文件类型无效：{}",
                    sidecar.display()
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("读取 Cookie 数据库旁路文件失败：{error}"));
            }
        }
    }
    if total_size > super::MAX_SINGLE_FILE {
        return Err(format!("Cookie 数据库超出单文件上限：{relative}"));
    }
    Ok(())
}

fn open_database_snapshot(source: &Path) -> Result<Connection, String> {
    let mut header = [0u8; 16];
    fs::File::open(source)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| format!("读取 Chromium Cookie 数据库头失败：{error}"))?;
    if &header != b"SQLite format 3\0" {
        return Err("Chromium Cookie 数据库头无效或数据库已损坏".to_string());
    }
    let source_conn = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("打开 Chromium Cookie 数据库失败：{error}"))?;
    source_conn
        .busy_timeout(Duration::from_secs(3))
        .map_err(|error| format!("设置 Cookie 数据库超时失败：{error}"))?;
    let mut snapshot = Connection::open_in_memory()
        .map_err(|error| format!("创建内存 Cookie 数据库失败：{error}"))?;
    snapshot
        .busy_timeout(Duration::from_secs(3))
        .map_err(|error| format!("设置内存数据库超时失败：{error}"))?;
    let backup = Backup::new(&source_conn, &mut snapshot)
        .map_err(|error| format!("创建 Cookie 数据库内存快照失败：{error}"))?;
    backup
        .run_to_completion(64, Duration::from_millis(25), None)
        .map_err(|error| format!("读取 Cookie 数据库内存快照失败：{error}"))?;
    drop(backup);
    snapshot
        .pragma_update(None, "journal_mode", "DELETE")
        .map_err(|error| format!("规范化内存 Cookie 数据库日志模式失败：{error}"))?;
    Ok(snapshot)
}

fn serialize_database(conn: &mut Connection) -> Result<Vec<u8>, String> {
    conn.pragma_update(None, "journal_mode", "DELETE")
        .map_err(|error| format!("规范化内存 Cookie 数据库日志模式失败：{error}"))?;
    let data = conn
        .serialize(DatabaseName::Main)
        .map_err(|error| format!("序列化内存 Cookie 数据库失败：{error}"))?;
    let mut bytes = data.to_vec();
    if bytes.len() < 100 || !bytes.starts_with(b"SQLite format 3\0") {
        return Err("序列化后的 Cookie 数据库头无效".to_string());
    }
    if !matches!(bytes[18], 1 | 2) || !matches!(bytes[19], 1 | 2) {
        return Err("序列化后的 Cookie 数据库日志版本无效".to_string());
    }
    // The online backup carries committed WAL pages, so the standalone image
    // must not advertise that it still depends on a WAL sidecar.
    bytes[18] = 1;
    bytes[19] = 1;
    Ok(bytes)
}

fn read_credential_rows(
    conn: &Connection,
    kind: DbKind,
) -> Result<Vec<(i64, Option<Vec<u8>>)>, String> {
    let (table, column) = match kind {
        DbKind::Cookies => ("cookies", "encrypted_value"),
    };
    let mut select = conn
        .prepare(&format!("SELECT rowid, {column} FROM {table}"))
        .map_err(|error| format!("Cookie 数据库结构不兼容：{error}"))?;
    let rows = select
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|error| format!("读取 Cookie 数据库凭据失败：{error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("读取 Cookie 数据库凭据失败：{error}"))?;
    Ok(rows)
}

#[cfg(target_os = "linux")]
pub(super) fn has_legacy_linux_cookie_rows(user_data_dir: &Path) -> Result<bool, String> {
    let mut legacy_found = false;
    for (relative, kind) in DATABASES {
        let source = user_data_dir.join(relative);
        match fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => {
                return Err(format!(
                    "Linux Cookie 数据库不是普通文件：{}",
                    source.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(format!("读取 Linux Cookie 数据库失败：{error}"));
            }
        }
        validate_cookie_database_files(&source, relative)?;
        let mut conn = open_database_snapshot(&source)?;
        for (rowid, blob) in read_credential_rows(&conn, *kind)? {
            let Some(blob) = blob.filter(|blob| !blob.is_empty()) else {
                continue;
            };
            if blob.starts_with(PORTABLE_MARKER) {
                return Err(format!(
                    "本地 Cookie 数据库第 {rowid} 行仍含便携凭据标记，拒绝启动迁移"
                ));
            }
            if blob.starts_with(b"v10") {
                legacy_found = true;
            } else if !blob.starts_with(b"v11") {
                return Err(format!(
                    "本地 Cookie 数据库第 {rowid} 行使用未知加密格式，拒绝启动迁移"
                ));
            }
        }
    }
    Ok(legacy_found)
}

fn convert_rows_to_portable(
    conn: &mut Connection,
    kind: DbKind,
    key: &SchemeKey,
) -> Result<usize, String> {
    let (table, column) = match kind {
        DbKind::Cookies => ("cookies", "encrypted_value"),
    };
    let tx = conn
        .transaction()
        .map_err(|error| format!("开启 Cookie 数据库转换事务失败：{error}"))?;
    let rows = read_credential_rows(&tx, kind)?;
    let mut updates = Vec::new();
    for (rowid, blob) in rows {
        let Some(blob) = blob.filter(|blob| !blob.is_empty()) else {
            continue;
        };
        if let Some(encoded) = blob.strip_prefix(PORTABLE_MARKER) {
            if STANDARD.decode(encoded).is_err() {
                return Err(format!("Cookie 数据库第 {rowid} 行的便携凭据标记已损坏"));
            }
            return Err(format!(
                "本地 Cookie 数据库第 {rowid} 行仍含未恢复的便携凭据标记"
            ));
        }
        let version = if blob.starts_with(b"v10") {
            "v10"
        } else if blob.starts_with(b"v11") {
            "v11"
        } else {
            return Err(format!(
                "Cookie 数据库第 {rowid} 行使用未知加密格式，已拒绝部分快照"
            ));
        };
        let plain = key.decrypt(&blob).ok_or_else(|| {
            format!("Cookie 数据库第 {rowid} 行的 {version} 凭据无法解密（密钥错误或数据损坏）")
        })?;
        updates.push((rowid, to_portable(&plain)));
    }
    for (rowid, blob) in &updates {
        tx.execute(
            &format!("UPDATE {table} SET {column}=?1 WHERE rowid=?2"),
            params![blob, rowid],
        )
        .map_err(|error| format!("转换 Cookie 数据库第 {rowid} 行失败：{error}"))?;
    }
    tx.commit()
        .map_err(|error| format!("提交 Cookie 数据库转换失败：{error}"))?;
    Ok(updates.len())
}

/// 将 Cookie 数据库复制到内存并转换便携凭据；不在文件系统创建明文副本。
pub(super) fn make_portable_db(
    user_data_dir: &Path,
    relative: &str,
    kind: DbKind,
) -> Result<Option<Vec<u8>>, String> {
    let source = user_data_dir.join(relative);
    make_portable_db_using_key(&source, relative, kind, None, user_data_dir)
}

fn make_portable_db_using_key(
    source: &Path,
    relative: &str,
    kind: DbKind,
    supplied_key: Option<&SchemeKey>,
    user_data_dir: &Path,
) -> Result<Option<Vec<u8>>, String> {
    if !source.is_file() {
        return Ok(None);
    }
    validate_cookie_database_files(source, relative)?;
    let mut conn = open_database_snapshot(&source)?;
    let rows = read_credential_rows(&conn, kind)?;
    let mut has_encrypted_values = false;
    let mut requires_secure_linux_key = false;
    for (rowid, blob) in rows {
        let Some(blob) = blob.filter(|blob| !blob.is_empty()) else {
            continue;
        };
        if blob.starts_with(PORTABLE_MARKER) {
            return Err(format!("本地 Cookie 数据库第 {rowid} 行仍含便携凭据标记"));
        }
        if !blob.starts_with(b"v10") && !blob.starts_with(b"v11") {
            return Err(format!(
                "Cookie 数据库第 {rowid} 行使用未知加密格式，已拒绝部分快照"
            ));
        }
        requires_secure_linux_key |= blob.starts_with(b"v11");
        has_encrypted_values = true;
    }
    if !has_encrypted_values {
        return Ok(None);
    }
    let local_key;
    let key = if let Some(key) = supplied_key {
        key
    } else if cfg!(target_os = "linux") && !requires_secure_linux_key {
        local_key = SchemeKey {
            scheme: LocalScheme::Linux,
            key: Vec::new(),
        };
        &local_key
    } else {
        local_key = SchemeKey::local(user_data_dir)?.ok_or_else(|| {
            if cfg!(target_os = "linux") {
                "Linux Chromium Safe Storage 密钥不可用，无法迁移 v11 Cookie".to_string()
            } else {
                "无法读取当前平台的 Chromium Cookie 密钥".to_string()
            }
        })?;
        &local_key
    };
    let converted = convert_rows_to_portable(&mut conn, kind, key)?;
    if converted == 0 {
        return Ok(None);
    }
    let bytes = serialize_database(&mut conn)?;
    if bytes.len() as u64 > super::MAX_SINGLE_FILE {
        return Err(format!("转换后的 Cookie 数据库超出单文件上限：{relative}"));
    }
    Ok(Some(bytes))
}

pub(super) fn convert_legacy_windows_database_bytes(
    bytes: &[u8],
    kind: DbKind,
    source_key: &[u8],
) -> Result<Vec<u8>, String> {
    if source_key.len() != 32 {
        return Err("旧快照中的 Windows Chromium 密钥长度无效".to_string());
    }
    let mut conn = deserialize_database(bytes)?;
    let key = SchemeKey {
        scheme: LocalScheme::Windows,
        key: source_key.to_vec(),
    };
    if convert_rows_to_portable(&mut conn, kind, &key)? == 0 {
        return Ok(bytes.to_vec());
    }
    serialize_database(&mut conn)
}

/// Windows 解包后如果目标配置还没有 `os_crypt` 密钥，则生成一把新密钥。
/// 只有不存在任何 Local State 密钥时才会走到这里，不会破坏已有登录态。
pub(super) fn database_kind(path: &str) -> Option<DbKind> {
    DATABASES
        .iter()
        .find_map(|(database, kind)| (*database == path).then_some(*kind))
}

pub(super) fn is_cookie_database_sidecar(path: &str) -> bool {
    ["-wal", "-journal", "-shm"]
        .iter()
        .any(|suffix| path.strip_suffix(suffix).and_then(database_kind).is_some())
}

pub(super) fn contains_marker(bytes: &[u8]) -> bool {
    bytes
        .windows(PORTABLE_MARKER.len())
        .any(|window| window == PORTABLE_MARKER)
}

fn deserialize_database(bytes: &[u8]) -> Result<Connection, String> {
    if bytes.is_empty() || bytes.len() as u64 > super::MAX_SINGLE_FILE {
        return Err("Cookie 数据库字节长度无效".to_string());
    }
    let mut conn = Connection::open_in_memory()
        .map_err(|error| format!("创建内存 Cookie 数据库失败：{error}"))?;
    // SAFETY: SQLite allocated this buffer, it is unique and large enough for the
    // serialized image, and OwnedData takes ownership of that same allocation.
    let data = unsafe {
        let raw = rusqlite::ffi::sqlite3_malloc64(bytes.len() as u64).cast::<u8>();
        let pointer = std::ptr::NonNull::new(raw)
            .ok_or_else(|| "为内存 Cookie 数据库分配空间失败".to_string())?;
        pointer
            .as_ptr()
            .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        rusqlite::serialize::OwnedData::from_raw_nonnull(pointer, bytes.len())
    };
    conn.deserialize(DatabaseName::Main, data, false)
        .map_err(|error| format!("解析内存 Cookie 数据库失败：{error}"))?;
    Ok(conn)
}

fn restore_portable_rows(
    conn: &mut Connection,
    kind: DbKind,
    key: &SchemeKey,
) -> Result<usize, String> {
    let tx = conn
        .transaction()
        .map_err(|error| format!("开启 Cookie 恢复事务失败：{error}"))?;
    let rows = read_credential_rows(&tx, kind)?;
    let mut updates = Vec::new();
    for (rowid, blob) in rows {
        let Some(blob) = blob.filter(|blob| !blob.is_empty()) else {
            continue;
        };
        if let Some(encoded) = blob.strip_prefix(PORTABLE_MARKER) {
            let plain = STANDARD
                .decode(encoded)
                .map_err(|error| format!("快照 Cookie 第 {rowid} 行的便携标记损坏：{error}"))?;
            let encrypted = key
                .encrypt(&plain)
                .ok_or_else(|| "无法使用本机密钥重新加密 Cookie".to_string())?;
            updates.push((rowid, encrypted));
        } else if blob.starts_with(b"v10") || blob.starts_with(b"v11") {
            return Err(format!(
                "快照 Cookie 第 {rowid} 行未转换为便携格式，已拒绝部分恢复"
            ));
        } else {
            return Err(format!("快照 Cookie 第 {rowid} 行使用未知格式，已拒绝恢复"));
        }
    }
    for (rowid, blob) in &updates {
        tx.execute(
            "UPDATE cookies SET encrypted_value=?1, value='' WHERE rowid=?2",
            params![blob, rowid],
        )
        .map_err(|error| format!("重新加密 Cookie 第 {rowid} 行失败：{error}"))?;
    }
    tx.commit()
        .map_err(|error| format!("提交 Cookie 恢复事务失败：{error}"))?;
    Ok(updates.len())
}

pub(super) fn prepare_restore_key(
    user_data_dir: &Path,
) -> Result<(SchemeKey, Option<Vec<u8>>), String> {
    #[cfg(target_os = "windows")]
    {
        if let Some(key) = export_os_key(user_data_dir) {
            return Ok((
                SchemeKey {
                    scheme: LocalScheme::Windows,
                    key,
                },
                None,
            ));
        }
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        return Ok((
            SchemeKey {
                scheme: LocalScheme::Windows,
                key: key.to_vec(),
            },
            Some(key.to_vec()),
        ));
    }
    #[cfg(target_os = "macos")]
    {
        let _ = user_data_dir;
        return Ok((
            SchemeKey {
                scheme: LocalScheme::Macos,
                key: derive_cbc_key(b"mock_password", 1003).to_vec(),
            },
            None,
        ));
    }
    #[cfg(target_os = "linux")]
    {
        let key = SchemeKey::local(user_data_dir)?
            .filter(|key| !key.key.is_empty())
            .ok_or_else(|| {
                "Linux Chromium Safe Storage 密钥不可用；未写入解包暂存目录".to_string()
            })?;
        return Ok((key, None));
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = user_data_dir;
        Err("当前平台不支持恢复 Chromium Cookie".to_string())
    }
}

pub(super) fn restore_portable_db_bytes(
    bytes: &[u8],
    kind: DbKind,
    key: &SchemeKey,
) -> Result<Vec<u8>, String> {
    let mut conn = deserialize_database(bytes)?;
    let rows = read_credential_rows(&conn, kind)?;
    if !rows.iter().any(|(_, blob)| {
        blob.as_deref()
            .map(|blob| blob.starts_with(PORTABLE_MARKER))
            .unwrap_or(false)
    }) {
        return Ok(bytes.to_vec());
    }
    restore_portable_rows(&mut conn, kind, key)?;
    serialize_database(&mut conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xiya-portable-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn windows_key() -> SchemeKey {
        SchemeKey {
            scheme: LocalScheme::Windows,
            key: vec![7u8; 32],
        }
    }

    fn mac_key() -> SchemeKey {
        SchemeKey {
            scheme: LocalScheme::Macos,
            key: derive_cbc_key(b"mock_password", 1003).to_vec(),
        }
    }

    fn linux_key() -> SchemeKey {
        SchemeKey {
            scheme: LocalScheme::Linux,
            key: derive_cbc_key(b"test-safe-storage", 1).to_vec(),
        }
    }

    fn create_cookie_db(path: &Path, rows: &[(&str, Vec<u8>)]) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
        )
        .unwrap();
        for (host, value) in rows {
            conn.execute(
                "INSERT INTO cookies (host_key, value, encrypted_value) VALUES (?1, '', ?2)",
                params![host, value],
            )
            .unwrap();
        }
    }

    fn cookie_bytes(bytes: &[u8]) -> Vec<u8> {
        let conn = deserialize_database(bytes).unwrap();
        let rows = read_credential_rows(&conn, DbKind::Cookies).unwrap();
        let (_, blob) = rows.into_iter().next().unwrap();
        blob.unwrap()
    }

    #[cfg(target_os = "linux")]
    fn write_non_cookie_profile_data(root: &Path) -> Vec<(String, Vec<u8>)> {
        let files: &[(&str, &[u8])] = &[
            ("Local State", b"local-state-data"),
            ("Default/History", b"history-data"),
            ("Default/Bookmarks", b"bookmark-data"),
            (
                "Default/Local Storage/leveldb/000003.log",
                b"local-storage-data",
            ),
            ("Default/Session Storage/Session_1", b"session-storage-data"),
            (
                "Default/IndexedDB/example.test/000003.ldb",
                b"indexed-db-data",
            ),
            ("Default/Preferences", b"preferences-data"),
            (
                "Default/Extension State/000003.log",
                b"extension-state-data",
            ),
        ];
        let mut originals = Vec::new();
        for (relative, bytes) in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            originals.push(((*relative).to_string(), bytes.to_vec()));
        }
        originals
    }

    #[cfg(target_os = "linux")]
    fn assert_profile_data_matches(root: &Path, originals: &[(String, Vec<u8>)]) {
        for (relative, bytes) in originals {
            assert_eq!(fs::read(root.join(relative)).unwrap(), *bytes, "{relative}");
        }
    }

    #[test]
    fn round_trips_supported_windows_mac_and_linux_cookie_formats() {
        let plaintext = b"cookie-value-\x00-\xff".to_vec();
        let windows = windows_key();
        let mac = mac_key();
        let linux = linux_key();
        let linux_basic = SchemeKey {
            scheme: LocalScheme::Linux,
            key: Vec::new(),
        };
        let cases = [
            (windows.clone(), windows.encrypt(&plaintext).unwrap()),
            (mac.clone(), mac.encrypt(&plaintext).unwrap()),
            (
                linux_basic.clone(),
                encrypt_cbc(b"v10", &derive_cbc_key(b"peanuts", 1), &plaintext).unwrap(),
            ),
            (linux.clone(), linux.encrypt(&plaintext).unwrap()),
        ];
        let targets = [windows, mac, linux];
        for (source, encrypted) in cases {
            assert_eq!(source.decrypt(&encrypted).unwrap(), plaintext);
            let portable = to_portable(&plaintext);
            assert_eq!(from_portable(&portable).unwrap(), plaintext);
            for target in &targets {
                let reencrypted = target.encrypt(&plaintext).unwrap();
                assert_eq!(target.decrypt(&reencrypted).unwrap(), plaintext);
            }
        }
    }

    #[test]
    fn converts_in_memory_database_and_restores_with_target_key() {
        let source_key = windows_key();
        let target_key = linux_key();
        let cookie = source_key.encrypt(b"cookie-secret").unwrap();
        let dir = temp_dir("convert");
        let path = dir.join("Cookies");
        create_cookie_db(&path, &[("example.com", cookie)]);
        let original = fs::read(&path).unwrap();
        let portable = make_portable_db_using_key(
            &path,
            "Default/Network/Cookies",
            DbKind::Cookies,
            Some(&source_key),
            &dir,
        )
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        assert!(!portable
            .windows(b"cookie-secret".len())
            .any(|window| window == b"cookie-secret"));
        let portable_blob = cookie_bytes(&portable);
        assert_eq!(from_portable(&portable_blob).unwrap(), b"cookie-secret");
        let restored = restore_portable_db_bytes(&portable, DbKind::Cookies, &target_key).unwrap();
        let encrypted_blob = cookie_bytes(&restored);
        assert_eq!(encrypted_blob.get(..3), Some(b"v11".as_slice()));
        assert_eq!(
            target_key.decrypt(&encrypted_blob).unwrap(),
            b"cookie-secret"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migrates_legacy_linux_basic_cookie_to_secret_service_format_in_memory() {
        let legacy_key = SchemeKey {
            scheme: LocalScheme::Linux,
            key: Vec::new(),
        };
        let target_key = linux_key();
        let v10 = encrypt_cbc(b"v10", &derive_cbc_key(b"peanuts", 1), b"old-basic-cookie").unwrap();
        let dir = temp_dir("legacy-linux");
        let path = dir.join("Cookies");
        create_cookie_db(&path, &[("legacy.test", v10)]);
        let original = fs::read(&path).unwrap();
        let portable = make_portable_db_using_key(
            &path,
            "Default/Network/Cookies",
            DbKind::Cookies,
            Some(&legacy_key),
            &dir,
        )
        .unwrap()
        .unwrap();
        let reencrypted =
            restore_portable_db_bytes(&portable, DbKind::Cookies, &target_key).unwrap();
        let restored_cookie = cookie_bytes(&reencrypted);
        assert_eq!(restored_cookie.get(..3), Some(b"v11".as_slice()));
        assert_eq!(
            target_key.decrypt(&restored_cookie).unwrap(),
            b"old-basic-cookie"
        );
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_linux_migration_preserves_non_cookie_whitelisted_files() {
        let dir = temp_dir("legacy-migration-preserves-profile");
        let cookie_path = dir.join("Default/Network/Cookies");
        fs::create_dir_all(cookie_path.parent().unwrap()).unwrap();
        let legacy_cookie =
            encrypt_cbc(b"v10", &derive_cbc_key(b"peanuts", 1), b"legacy-cookie").unwrap();
        create_cookie_db(&cookie_path, &[("legacy.test", legacy_cookie)]);
        let originals = write_non_cookie_profile_data(&dir);

        super::super::migrate_legacy_linux_cookie_store(&dir).unwrap();

        assert_profile_data_matches(&dir, &originals);
        let conn = Connection::open(&cookie_path).unwrap();
        let encrypted: Vec<u8> = conn
            .query_row(
                "SELECT encrypted_value FROM cookies WHERE host_key='legacy.test'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(encrypted.get(..3), Some(b"v11".as_slice()));
        assert_eq!(linux_key().decrypt(&encrypted).unwrap(), b"legacy-cookie");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn failed_legacy_linux_migration_rolls_back_cookie_and_preserves_profile_files() {
        let dir = temp_dir("legacy-migration-rollback");
        let cookie_path = dir.join("Default/Network/Cookies");
        fs::create_dir_all(cookie_path.parent().unwrap()).unwrap();
        let legacy_cookie =
            encrypt_cbc(b"v10", &derive_cbc_key(b"peanuts", 1), b"legacy-cookie").unwrap();
        create_cookie_db(&cookie_path, &[("legacy.test", legacy_cookie)]);
        let original_cookie = fs::read(&cookie_path).unwrap();
        let originals = write_non_cookie_profile_data(&dir);

        let error = super::super::migrate_legacy_linux_cookie_store_with(&dir, |_, _| {
            Err("模拟迁移提交失败".to_string())
        })
        .expect_err("failed finalization must roll back migration");

        assert!(error.contains("模拟迁移提交失败"));
        assert_eq!(fs::read(&cookie_path).unwrap(), original_cookie);
        assert_profile_data_matches(&dir, &originals);
        assert!(!dir.join(super::super::UNPACK_BACKUP_DIR).exists());
        assert!(!dir.join(super::super::UNPACK_STAGE_DIR).exists());
        assert!(!dir.join(super::super::UNPACK_COMMITTED).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn corrupt_legacy_linux_migration_leaves_profile_unchanged() {
        let dir = temp_dir("legacy-migration-corrupt");
        let cookie_path = dir.join("Default/Network/Cookies");
        fs::create_dir_all(cookie_path.parent().unwrap()).unwrap();
        create_cookie_db(&cookie_path, &[("corrupt.test", b"v10broken".to_vec())]);
        let original_cookie = fs::read(&cookie_path).unwrap();
        let originals = write_non_cookie_profile_data(&dir);

        let error = super::super::migrate_legacy_linux_cookie_store(&dir)
            .expect_err("corrupt legacy credentials must abort migration");

        assert!(error.contains("无法解密"));
        assert_eq!(fs::read(&cookie_path).unwrap(), original_cookie);
        assert_profile_data_matches(&dir, &originals);
        assert!(!dir.join(super::super::UNPACK_BACKUP_DIR).exists());
        assert!(!dir.join(super::super::UNPACK_STAGE_DIR).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn legacy_detection_rejects_symlink_cookie_sidecars() {
        use std::os::unix::fs::symlink;

        let dir = temp_dir("symlink-sidecar");
        let profile = dir.join("profile");
        let path = profile.join("Default/Network/Cookies");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        create_cookie_db(&path, &[]);
        let outside = dir.join("outside-wal");
        fs::write(&outside, b"not a cookie sidecar").unwrap();
        symlink(&outside, blob_path(&path, "-wal")).unwrap();

        let error = has_legacy_linux_cookie_rows(&profile).expect_err("symlink sidecar rejected");
        assert!(error.contains("旁路文件类型无效"));
        assert_eq!(fs::read(&outside).unwrap(), b"not a cookie sidecar");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn conversion_rejects_mixed_unknown_and_corrupt_rows_without_mutating_source() {
        let source_key = windows_key();
        let valid = source_key.encrypt(b"valid-cookie").unwrap();
        let mut corrupted = source_key.encrypt(b"corrupt-cookie").unwrap();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0x80;
        let cases = [
            (
                "mixed",
                vec![
                    ("valid.test", valid),
                    ("unknown.test", b"v99unknown".to_vec()),
                ],
            ),
            ("corrupt", vec![("corrupt.test", corrupted)]),
            (
                "wrong-key",
                vec![("wrong.test", windows_key().encrypt(b"secret").unwrap())],
            ),
        ];
        for (tag, rows) in cases {
            let dir = temp_dir(tag);
            let path = dir.join("Cookies");
            create_cookie_db(&path, &rows);
            let original = fs::read(&path).unwrap();
            let error = make_portable_db_using_key(
                &path,
                "Default/Network/Cookies",
                DbKind::Cookies,
                Some(&SchemeKey {
                    scheme: LocalScheme::Windows,
                    key: vec![8u8; 32],
                }),
                &dir,
            )
            .expect_err("conversion must fail closed");
            assert!(
                error.contains("未知加密格式")
                    || error.contains("无法解密")
                    || error.contains("错误密钥"),
                "unexpected error: {error}"
            );
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn malformed_database_and_invalid_portable_marker_are_rejected() {
        let dir = temp_dir("malformed");
        let path = dir.join("Cookies");
        fs::write(&path, b"not a sqlite database").unwrap();
        assert!(make_portable_db_using_key(
            &path,
            "Default/Network/Cookies",
            DbKind::Cookies,
            Some(&windows_key()),
            &dir
        )
        .is_err());
        fs::remove_file(&path).unwrap();
        create_cookie_db(&path, &[("bad-marker", [PORTABLE_MARKER, b"%%%"].concat())]);
        let portable = fs::read(&path).unwrap();
        let error = restore_portable_db_bytes(&portable, DbKind::Cookies, &windows_key())
            .expect_err("invalid marker must fail");
        assert!(error.contains("损坏"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restore_refuses_missing_linux_safe_storage_key_before_producing_database() {
        let source_key = windows_key();
        let encrypted = source_key.encrypt(b"secret").unwrap();
        let dir = temp_dir("missing-target-key");
        let path = dir.join("Cookies");
        create_cookie_db(&path, &[("example.com", encrypted)]);
        let portable = make_portable_db_using_key(
            &path,
            "Default/Network/Cookies",
            DbKind::Cookies,
            Some(&source_key),
            &dir,
        )
        .unwrap()
        .unwrap();
        let missing_key = SchemeKey {
            scheme: LocalScheme::Linux,
            key: Vec::new(),
        };
        assert!(
            restore_portable_db_bytes(&portable, DbKind::Cookies, &missing_key)
                .unwrap_err()
                .contains("本机密钥")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn online_backup_includes_cookie_rows_still_in_wal() {
        let dir = temp_dir("wal");
        let path = dir.join("Cookies");
        let writer = Connection::open(&path).unwrap();
        writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
             CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
            )
            .unwrap();
        let blob = windows_key().encrypt(b"wal-cookie").unwrap();
        writer
            .execute(
                "INSERT INTO cookies VALUES ('wal.test', '', ?1)",
                params![blob],
            )
            .unwrap();
        let original_wal = blob_path(&path, "-wal");
        assert!(original_wal.is_file());
        let portable = make_portable_db_using_key(
            &path,
            "Default/Network/Cookies",
            DbKind::Cookies,
            Some(&windows_key()),
            &dir,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            from_portable(&cookie_bytes(&portable)).unwrap(),
            b"wal-cookie"
        );
        drop(writer);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn database_paths_and_sidecars_are_exactly_classified() {
        assert_eq!(
            database_kind("Default/Network/Cookies"),
            Some(DbKind::Cookies)
        );
        assert_eq!(database_kind("Default/Login Data"), None);
        assert!(is_cookie_database_sidecar("Default/Network/Cookies-wal"));
        assert!(!is_cookie_database_sidecar("Default/Network/Cookies-old"));
    }
}
