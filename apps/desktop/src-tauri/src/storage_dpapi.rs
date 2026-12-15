use std::ptr::{null, null_mut};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
};

use crate::models::PersistedState;

const STATE_FORMAT: &str = "windows-dpapi-v1";

#[derive(Serialize, Deserialize)]
struct EncryptedState {
    format: String,
    ciphertext: String,
}

pub(super) fn encode_state(state: &PersistedState) -> Result<Vec<u8>, String> {
    let plaintext = serde_json::to_vec(state).map_err(|e| format!("无法序列化应用配置：{e}"))?;
    let encrypted = dpapi(&plaintext, true).map_err(|e| format!("Windows 无法加密应用配置：{e}"))?;
    let payload = EncryptedState {
        format: STATE_FORMAT.to_string(),
        ciphertext: STANDARD.encode(encrypted),
    };
    serde_json::to_vec_pretty(&payload).map_err(|e| format!("无法序列化加密配置：{e}"))
}

pub(super) fn decode_state(value: serde_json::Value) -> Result<PersistedState, String> {
    let payload = serde_json::from_value::<EncryptedState>(value)
        .map_err(|_| "加密配置文件不完整。".to_string())?;
    if payload.format != STATE_FORMAT {
        return Err("当前版本不支持此配置文件的加密格式。".to_string());
    }
    let encrypted = STANDARD
        .decode(payload.ciphertext)
        .map_err(|_| "配置文件的加密数据无效。".to_string())?;
    let plaintext = dpapi(&encrypted, false).map_err(|e| {
        format!("Windows 无法解密应用配置，请使用原 Windows 账户或检查文件是否损坏：{e}")
    })?;
    serde_json::from_slice(&plaintext).map_err(|_| "解密后的配置数据无效。".to_string())
}

#[derive(Default)]
struct OutputBlob(CRYPT_INTEGER_BLOB);

impl Drop for OutputBlob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // DPAPI allocates its output with LocalAlloc and transfers ownership to the caller.
            unsafe { LocalFree(self.0.pbData.cast()) };
        }
    }
}

fn dpapi(data: &[u8], encrypt: bool) -> std::io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = OutputBlob::default();
    // These functions do not mutate pDataIn, despite the mutable byte pointer in DATA_BLOB.
    // Omitting CRYPTPROTECT_LOCAL_MACHINE keeps protection bound to the current Windows user.
    let success = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        }
    };
    if success == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if output.0.pbData.is_null() || output.0.cbData == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "DPAPI returned an empty blob",
        ));
    }
    // Windows returned this allocation and byte count. Keep it alive until the copy completes.
    let bytes = unsafe { std::slice::from_raw_parts(output.0.pbData, output.0.cbData as usize) };
    Ok(bytes.to_vec())
}


pub(super) fn protect_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(data, true).map_err(|e| e.to_string())
}

pub(super) fn unprotect_bytes(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi(data, false).map_err(|e| e.to_string())
}
