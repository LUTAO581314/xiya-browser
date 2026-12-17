//! 跨操作系统传递 Chromium 登录态。
//!
//! Chromium 在不同系统上用不同的主密钥加密 Cookie 与保存的密码：
//! Windows 用 `Local State` 里的 32 字节密钥 + AES-256-GCM；macOS 用
//! Keychain（我们固定 `--use-mock-keychain`，派生密钥为 "mock_password" +
//! PBKDF2-HMAC-SHA1/1003）或 Linux 的 "peanuts"（`--password-store=basic`）
//! + AES-128-CBC。直接拷贝 Cookie 数据库到另一个系统是解不开的。
//!
//! 打包时把能解开的行替换为 `xiya-portable-v1:` + base64 的明文标记，
//! 解包时再用目标系统自己的密钥重新加密。快照本身仍然端到端加密，
//! 标记只在快照内部出现。解不开的行保持原样，不会破坏用户已有的数据。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection};

#[cfg(target_os = "windows")]
use super::{export_os_key, import_os_key};

/// 标记前缀。后接标准 base64 编码的原始明文。
pub(super) const PORTABLE_MARKER: &[u8] = b"xiya-portable-v1:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DbKind {
    Cookies,
    Logins,
}

/// 需要做跨系统转换的数据库（均为会话白名单内路径）。
pub(super) const DATABASES: &[(&str, DbKind)] = &[
    ("Default/Network/Cookies", DbKind::Cookies),
    ("Default/Cookies", DbKind::Cookies),
    ("Default/Login Data", DbKind::Logins),
    ("Default/Login Data For Account", DbKind::Logins),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LocalScheme {
    Windows,
    Macos,
    Linux,
}

struct SchemeKey {
    scheme: LocalScheme,
    key: Vec<u8>,
}

impl SchemeKey {
    fn local(user_data_dir: &Path) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            let key = export_os_key(user_data_dir)?;
            if key.len() != 32 {
                return None;
            }
            Some(Self {
                scheme: LocalScheme::Windows,
                key,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let _ = user_data_dir;
            Some(Self {
                scheme: LocalScheme::Macos,
                key: derive_cbc_key(b"mock_password", 1003).to_vec(),
            })
        }
        #[cfg(target_os = "linux")]
        {
            let _ = user_data_dir;
            Some(Self {
                scheme: LocalScheme::Linux,
                key: derive_cbc_key(b"peanuts", 1).to_vec(),
            })
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            let _ = user_data_dir;
            None
        }
    }

    fn decrypt(&self, blob: &[u8]) -> Option<Vec<u8>> {
        let payload = blob
            .strip_prefix(b"v10")
            .or_else(|| blob.strip_prefix(b"v11"))?;
        if payload.is_empty() {
            return None;
        }
        match self.scheme {
            LocalScheme::Windows => decrypt_gcm(&self.key, payload),
            LocalScheme::Macos | LocalScheme::Linux => decrypt_cbc(&self.key, payload),
        }
    }

    fn encrypt(&self, plain: &[u8]) -> Option<Vec<u8>> {
        match self.scheme {
            LocalScheme::Windows => encrypt_gcm(&self.key, plain),
            LocalScheme::Macos | LocalScheme::Linux => encrypt_cbc(&self.key, plain),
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

fn encrypt_cbc(key: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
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
    let mut out = b"v10".to_vec();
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

fn from_portable(blob: &[u8]) -> Option<Vec<u8>> {
    let encoded = blob.strip_prefix(PORTABLE_MARKER)?;
    STANDARD.decode(encoded).ok()
}

fn blob_path(base: &Path, suffix: &str) -> PathBuf {
    let mut name = base.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn copy_database_files(source: &Path, copy: &Path) -> Option<()> {
    if fs::copy(source, copy).is_err() {
        return None;
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        let from = blob_path(source, suffix);
        if from.is_file() && fs::copy(&from, blob_path(copy, suffix)).is_err() {
            return None;
        }
    }
    Some(())
}

fn convert_rows_to_portable(
    conn: &Connection,
    kind: DbKind,
    key: &SchemeKey,
) -> Option<bool> {
    let (table, column) = match kind {
        DbKind::Cookies => ("cookies", "encrypted_value"),
        DbKind::Logins => ("logins", "password_value"),
    };
    let Ok(mut select) = conn.prepare(&format!("SELECT rowid, {column} FROM {table}")) else {
        return None;
    };
    let Ok(mapped) = select.query_map([], |row| Ok((row.get(0)?, row.get(1)?))) else {
        return None;
    };
    let rows: Vec<(i64, Option<Vec<u8>>)> = mapped.filter_map(Result::ok).collect();
    drop(select);
    let mut updates = Vec::new();
    for (rowid, blob) in rows {
        let Some(blob) = blob else { continue };
        if blob.is_empty() || blob.starts_with(PORTABLE_MARKER) {
            continue;
        }
        if let Some(plain) = key.decrypt(&blob) {
            updates.push((rowid, to_portable(&plain)));
        }
    }
    if updates.is_empty() {
        return Some(false);
    }
    let Ok(mut update) = conn.prepare(&format!("UPDATE {table} SET {column}=?1 WHERE rowid=?2")) else {
        return None;
    };
    for (rowid, blob) in &updates {
        if update.execute(params![blob, rowid]).is_err() {
            return None;
        }
    }
    Some(true)
}

/// 把一个 Chromium 登录数据库转换为便携标记版本，返回转换后的主数据库字节。
/// 无法解密任何行、数据库结构不符或转换失败时返回 None，调用方应保留原始文件。
pub(super) fn make_portable_db(
    user_data_dir: &Path,
    relative: &str,
    kind: DbKind,
) -> Option<Vec<u8>> {
    let key = SchemeKey::local(user_data_dir)?;
    let source = user_data_dir.join(relative);
    if !source.is_file() {
        return None;
    }
    let temp = std::env::temp_dir().join(format!("xiya-portable-{}", uuid::Uuid::new_v4()));
    if fs::create_dir_all(&temp).is_err() {
        return None;
    }
    let result = (|| -> Option<Vec<u8>> {
        let name = Path::new(relative).file_name()?;
        let copy = temp.join(name);
        copy_database_files(&source, &copy)?;
        let Ok(conn) = Connection::open(&copy) else {
            return None;
        };
        if conn.busy_timeout(Duration::from_secs(3)).is_err() {
            return None;
        }
        if !convert_rows_to_portable(&conn, kind, &key)? {
            return None;
        }
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let _ = conn.pragma_update(None, "journal_mode", "DELETE");
        drop(conn);
        let wal = blob_path(&copy, "-wal");
        if fs::metadata(&wal).map(|meta| meta.len() > 0).unwrap_or(false) {
            return None;
        }
        fs::read(&copy).ok()
    })();
    let _ = fs::remove_dir_all(&temp);
    result
}

/// Windows 解包后如果目标配置还没有 `os_crypt` 密钥，则生成一把新密钥。
/// 只有不存在任何 Local State 密钥时才会走到这里，不会破坏已有登录态。
fn ensure_host_key(user_data_dir: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if export_os_key(user_data_dir).is_some() {
            return Ok(());
        }
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        key[16..].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
        import_os_key(user_data_dir, &key)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = user_data_dir;
        Ok(())
    }
}

fn contains_marker(bytes: &[u8]) -> bool {
    bytes
        .windows(PORTABLE_MARKER.len())
        .any(|window| window == PORTABLE_MARKER)
}

fn database_has_marker(path: &Path) -> Result<bool, String> {
    let main = fs::read(path).map_err(|error| format!("读取会话数据库失败：{error}"))?;
    if contains_marker(&main) {
        return Ok(true);
    }
    for suffix in ["-wal", "-journal"] {
        let sidecar = blob_path(path, suffix);
        if let Ok(bytes) = fs::read(&sidecar) {
            if contains_marker(&bytes) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn restore_db(path: &Path, kind: DbKind, key: &SchemeKey) -> Result<(), String> {
    let (table, column) = match kind {
        DbKind::Cookies => ("cookies", "encrypted_value"),
        DbKind::Logins => ("logins", "password_value"),
    };
    let mut conn = Connection::open(path).map_err(|error| error.to_string())?;
    conn.busy_timeout(Duration::from_secs(3))
        .map_err(|error| error.to_string())?;
    {
        let tx = conn.transaction().map_err(|error| error.to_string())?;
        let mut updates = Vec::new();
        {
            let mut select = tx
                .prepare(&format!("SELECT rowid, {column} FROM {table}"))
                .map_err(|error| error.to_string())?;
            let rows = select
                .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<Vec<u8>>>(1)?)))
                .map_err(|error| error.to_string())?;
            for row in rows {
                let (rowid, blob) = row.map_err(|error| error.to_string())?;
                let Some(blob) = blob else { continue };
                let Some(plain) = from_portable(&blob) else {
                    continue;
                };
                let encrypted = key
                    .encrypt(&plain)
                    .ok_or_else(|| "无法用本机密钥加密登录态".to_string())?;
                updates.push((rowid, encrypted));
            }
        }
        for (rowid, blob) in updates {
            match kind {
                DbKind::Cookies => {
                    tx.execute(
                        "UPDATE cookies SET encrypted_value=?1, value='' WHERE rowid=?2",
                        params![blob, rowid],
                    )
                    .map_err(|error| error.to_string())?;
                }
                DbKind::Logins => {
                    tx.execute(
                        "UPDATE logins SET password_value=?1 WHERE rowid=?2",
                        params![blob, rowid],
                    )
                    .map_err(|error| error.to_string())?;
                }
            }
        }
        tx.commit().map_err(|error| error.to_string())?;
    }
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    Ok(())
}

/// 解包后把快照里的便携登录态重新加密为本机格式。
pub(super) fn restore_portable_credentials(user_data_dir: &Path) -> Result<(), String> {
    let mut key: Option<SchemeKey> = None;
    for (relative, kind) in DATABASES {
        let path = user_data_dir.join(relative);
        if !path.is_file() {
            continue;
        }
        if !database_has_marker(&path)? {
            continue;
        }
        if key.is_none() {
            ensure_host_key(user_data_dir)?;
            key = SchemeKey::local(user_data_dir);
            if key.is_none() {
                return Ok(());
            }
        }
        let Some(local_key) = key.as_ref() else {
            continue;
        };
        restore_db(&path, *kind, local_key)
            .map_err(|error| format!("恢复登录态失败（{relative}）：{error}"))?;
    }
    Ok(())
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
            key: derive_cbc_key(b"peanuts", 1).to_vec(),
        }
    }

    #[test]
    fn round_trips_credentials_across_windows_macos_and_linux() {
        let plaintext = b"cookie-value-\x00-\xff".to_vec();
        for source in [windows_key(), mac_key(), linux_key()] {
            let blob = source.encrypt(&plaintext).unwrap();
            assert_eq!(source.decrypt(&blob).unwrap(), plaintext);
            let portable = to_portable(&plaintext);
            assert_eq!(from_portable(&portable).unwrap(), plaintext);
            for target in [windows_key(), mac_key(), linux_key()] {
                let reencrypted = target.encrypt(&from_portable(&portable).unwrap()).unwrap();
                assert_eq!(target.decrypt(&reencrypted).unwrap(), plaintext);
            }
        }
    }

    #[test]
    fn converts_cookie_and_login_rows_and_restores_with_another_platform_key() {
        let dir = temp_dir("db");
        let path = dir.join("Cookies");
        let windows = windows_key();
        let mac = mac_key();
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);
                 CREATE TABLE logins (origin_url TEXT, password_value BLOB);",
            )
            .unwrap();
            let cookie = windows.encrypt(b"cookie-secret").unwrap();
            let password = windows.encrypt(b"password-secret").unwrap();
            conn.execute(
                "INSERT INTO cookies (host_key, value, encrypted_value) VALUES ('example.com', '', ?1)",
                params![cookie],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO logins (origin_url, password_value) VALUES ('https://example.com', ?1)",
                params![password],
            )
            .unwrap();
        }
        {
            let conn = Connection::open(&path).unwrap();
            let changed = convert_rows_to_portable(&conn, DbKind::Cookies, &windows).unwrap();
            assert!(changed);
        }
        {
            let conn = Connection::open(&path).unwrap();
            let changed = convert_rows_to_portable(&conn, DbKind::Logins, &windows).unwrap();
            assert!(changed);
        }
        assert!(database_has_marker(&path).unwrap());
        restore_db(&path, DbKind::Cookies, &mac).unwrap();
        restore_db(&path, DbKind::Logins, &mac).unwrap();
        assert!(!database_has_marker(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        let cookie: Vec<u8> = conn
            .query_row("SELECT encrypted_value FROM cookies", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mac.decrypt(&cookie).unwrap(), b"cookie-secret");
        let password: Vec<u8> = conn
            .query_row("SELECT password_value FROM logins", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mac.decrypt(&password).unwrap(), b"password-secret");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaves_plain_and_unreadable_rows_untouched() {
        let dir = temp_dir("raw");
        let path = dir.join("Cookies");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO cookies VALUES ('a', 'plain', X'010203')",
                [],
            )
            .unwrap();
        }
        {
            let conn = Connection::open(&path).unwrap();
            let changed = convert_rows_to_portable(&conn, DbKind::Cookies, &mac_key()).unwrap();
            assert!(!changed);
        }
        assert!(!database_has_marker(&path).unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_without_markers_keeps_local_state_and_databases_untouched() {
        let dir = temp_dir("no-marker");
        fs::create_dir_all(dir.join("Default/Network")).unwrap();
        fs::write(dir.join("Local State"), b"local-state").unwrap();
        fs::write(dir.join("Default/Network/Cookies"), b"cloud-v5").unwrap();
        restore_portable_credentials(&dir).unwrap();
        assert_eq!(fs::read(dir.join("Local State")).unwrap(), b"local-state");
        assert_eq!(
            fs::read(dir.join("Default/Network/Cookies")).unwrap(),
            b"cloud-v5"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn packs_a_real_cookie_database_into_portable_markers() {
        let dir = temp_dir("pack");
        let db = dir.join("Default/Network/Cookies");
        fs::create_dir_all(db.parent().unwrap()).unwrap();
        let key = SchemeKey::local(&dir).unwrap();
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);",
            )
            .unwrap();
            let cookie = key.encrypt(b"secret").unwrap();
            conn.execute(
                "INSERT INTO cookies VALUES ('example.com', '', ?1)",
                params![cookie],
            )
            .unwrap();
        }
        assert!(!database_has_marker(&db).unwrap());
        let portable = make_portable_db(&dir, "Default/Network/Cookies", DbKind::Cookies).unwrap();
        let copy = dir.join("portable.db");
        fs::write(&copy, portable).unwrap();
        let conn = Connection::open(&copy).unwrap();
        let blob: Vec<u8> = conn
            .query_row("SELECT encrypted_value FROM cookies", [], |row| row.get(0))
            .unwrap();
        assert_eq!(from_portable(&blob).unwrap(), b"secret");
        let _ = fs::remove_dir_all(&dir);
    }
}
