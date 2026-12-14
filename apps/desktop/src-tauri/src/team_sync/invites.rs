//! Team invite codes (`xiya-team://v1/...`).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};

use super::{decode_key, normalize_server_url};

const INVITE_PREFIX: &str = "xiya-team://v1/";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InvitePayload {
    pub(crate) server_url: String,
    #[serde(default)]
    pub(crate) username: String,
    #[serde(default)]
    pub(crate) password: String,
    pub(crate) vault_key: String,
}

pub(crate) fn encode_invite_code(payload: &InvitePayload) -> Result<String, String> {
    let bytes =
        serde_json::to_vec(payload).map_err(|e| format!("序列化团队接入码失败：{e}"))?;
    Ok(format!("{INVITE_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

pub(crate) fn parse_invite_code(raw: &str) -> Result<InvitePayload, String> {
    let Some(start) = raw.find(INVITE_PREFIX) else {
        return Err("未在粘贴内容中找到有效的团队接入码（xiya-team://v1/...）".to_string());
    };
    let rest = &raw[start + INVITE_PREFIX.len()..];
    let token: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    if token.is_empty() {
        return Err("团队接入码内容为空".to_string());
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(token.as_bytes())
        .map_err(|_| "团队接入码格式无效（Base64 解码失败）".to_string())?;
    let mut payload: InvitePayload = serde_json::from_slice(&decoded)
        .map_err(|_| "团队接入码格式无效（JSON 解析失败）".to_string())?;
    payload.server_url = normalize_server_url(&payload.server_url)?;
    decode_key(&payload.vault_key)?;
    Ok(payload)
}
