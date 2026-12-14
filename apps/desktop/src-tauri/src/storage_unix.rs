use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::models::PersistedState;

const FORMAT: &str = "unix-aes256-gcm-v1";
const KEY_FILE: &str = "state.key";

#[derive(Serialize, Deserialize)]
struct EncryptedState {
    format: String,
    nonce: String,
    ciphertext: String,
}

pub(super) fn protect_directories(data_dir: &Path) -> Result<(), String> {
    for path in [
        data_dir.to_path_buf(),
        data_dir.join("profiles"),
        data_dir.join("extensions"),
        data_dir.join("logs"),
    ] {
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("无法保护数据目录 {}：{e}", path.display()))?;
    }
    Ok(())
}

fn read_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let path = data_dir.join(KEY_FILE);
    let metadata = fs::symlink_metadata(&path).map_err(|e| format!("无法读取配置密钥：{e}"))?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
        return Err("配置密钥必须是仅供当前用户访问的普通文件。".to_string());
    }
    let bytes = fs::read(path).map_err(|e| format!("无法读取配置密钥：{e}"))?;
    bytes.try_into().map_err(|_| "配置密钥无效。".to_string())
}

fn create_or_read_key(data_dir: &Path) -> Result<[u8; 32], String> {
    let path = data_dir.join(KEY_FILE);
    match fs::symlink_metadata(&path) {
        Ok(_) => return read_key(data_dir),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(format!("无法检查配置密钥：{e}")),
    }
    let mut key = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut key)
        .map_err(|e| format!("无法生成配置密钥：{e}"))?;
    let tmp = data_dir.join(format!("state.key.{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| format!("无法创建配置密钥：{e}"))?;
        file.write_all(&key)
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("无法保存配置密钥：{e}"))?;
        match fs::hard_link(&tmp, &path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(format!("无法安装配置密钥：{e}")),
        }
    })();
    let _ = fs::remove_file(tmp);
    result?;
    read_key(data_dir)
}

pub(super) fn encode_state(data_dir: &Path, state: &PersistedState) -> Result<Vec<u8>, String> {
    let key = create_or_read_key(data_dir)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "配置密钥无效。".to_string())?;
    let mut nonce = [0u8; 12];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|e| format!("无法生成加密随机数：{e}"))?;
    let plaintext = serde_json::to_vec(state).map_err(|e| format!("无法序列化应用配置：{e}"))?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce), plaintext.as_ref())
        .map_err(|_| "无法加密应用配置。".to_string())?;
    serde_json::to_vec_pretty(&EncryptedState {
        format: FORMAT.to_string(),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(ciphertext),
    })
    .map_err(|e| format!("无法序列化加密配置：{e}"))
}

pub(super) fn decode_state(
    data_dir: &Path,
    value: serde_json::Value,
) -> Result<PersistedState, String> {
    let payload: EncryptedState =
        serde_json::from_value(value).map_err(|_| "加密配置文件不完整。".to_string())?;
    if payload.format != FORMAT {
        return Err("当前平台不支持此配置文件的加密格式。".to_string());
    }
    let nonce = STANDARD
        .decode(payload.nonce)
        .map_err(|_| "配置随机数无效。".to_string())?;
    if nonce.len() != 12 {
        return Err("配置随机数无效。".to_string());
    }
    let ciphertext = STANDARD
        .decode(payload.ciphertext)
        .map_err(|_| "配置加密数据无效。".to_string())?;
    let key = read_key(data_dir)?;
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "配置密钥无效。".to_string())?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce), ciphertext.as_ref())
        .map_err(|_| "无法解密配置，密钥缺失或配置已损坏。".to_string())?;
    serde_json::from_slice(&plaintext).map_err(|_| "解密后的配置数据无效。".to_string())
}
