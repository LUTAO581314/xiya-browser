//! Vault key and AES-256-GCM envelopes. The server only ever sees ciphertext.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use super::Envelope;

// ---------------------------------------------------------------------------
// 端到端加密（AES-256-GCM）
// ---------------------------------------------------------------------------

pub(crate) fn generate_vault_key() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn decode_key(raw: &str) -> Result<[u8; 32], String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("尚未配置 Team Vault Key，请先生成或导入密钥".to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(trimmed)
        .map_err(|_| "Team Vault Key 不是合法的 Base64 字符串".to_string())?;
    if bytes.len() != 32 {
        return Err(format!("Team Vault Key 必须是 32 字节，当前为 {} 字节", bytes.len()));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}

pub(crate) fn snapshot_aad(profile_id: &str, revision: u64) -> String {
    format!("xiya-team:snapshot:{profile_id}:{revision}")
}

pub(super) fn metadata_aad(profile_id: &str, revision: u64) -> String {
    format!("xiya-team:meta:{profile_id}:{revision}")
}

pub(crate) fn encrypt_payload(key: &[u8; 32], aad: &str, plaintext: &[u8]) -> Result<Envelope, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "初始化 AES-256-GCM 失败".to_string())?;
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce_bytes),
            aes_gcm::aead::Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "加密载荷失败".to_string())?;
    Ok(Envelope {
        nonce: base64::engine::general_purpose::STANDARD.encode(nonce_bytes),
        ciphertext: base64::engine::general_purpose::STANDARD.encode(&ciphertext),
        aad: aad.to_string(),
        sha256: hex::encode(Sha256::digest(&ciphertext)),
    })
}

pub(crate) fn decrypt_payload(key: &[u8; 32], expected_aad: &str, envelope: &Envelope) -> Result<Vec<u8>, String> {
    if envelope.aad != expected_aad {
        return Err("快照 AAD 与预期不一致，已拒绝解密（可能是旧版本或密文被替换）".to_string());
    }
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(&envelope.ciphertext)
        .map_err(|_| "密文不是合法的 Base64".to_string())?;
    let digest = hex::encode(Sha256::digest(&ciphertext));
    if !envelope.sha256.trim().is_empty() && !digest.eq_ignore_ascii_case(envelope.sha256.trim()) {
        return Err("密文完整性校验失败（SHA-256 不一致）".to_string());
    }
    let nonce_bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.nonce)
        .map_err(|_| "Nonce 不是合法的 Base64".to_string())?;
    if nonce_bytes.len() != 12 {
        return Err("Nonce 长度必须为 12 字节".to_string());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "初始化 AES-256-GCM 失败".to_string())?;
    cipher
        .decrypt(
            Nonce::from_slice(&nonce_bytes),
            aes_gcm::aead::Payload {
                msg: &ciphertext,
                aad: expected_aad.as_bytes(),
            },
        )
        .map_err(|_| "解密失败：密钥不匹配或密文被篡改".to_string())
}
