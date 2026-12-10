use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use hpke::{
    aead::AesGcm256, kdf::HkdfSha256, kem::X25519HkdfSha256 as Kem, Deserializable,
    Kem as KemTrait, OpModeR, OpModeS, PskBundle, Serializable,
};
use rand_core::{OsRng, RngCore};
use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{
    auth_header, base_url, can_register_profile, config, decode, decode_key, http, require_login,
    same_team_session, TeamConfig,
};
use crate::AppContext;

const CONTEXT: &[u8] = b"xiya-team-device-key-v1";
type DevicePublicKey = <Kem as KemTrait>::PublicKey;
type DevicePrivateKey = <Kem as KemTrait>::PrivateKey;
type EncapsulatedKey = <Kem as KemTrait>::EncappedKey;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceIdentity {
    server_url: String,
    user_id: String,
    id: String,
    private_key: String,
    pairing_code: String,
    applied_revision: u64,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceIdentity")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    fn matches(&self, cfg: &TeamConfig) -> bool {
        self.server_url == cfg.server_url && self.user_id == cfg.user_id
    }

    fn private_key(&self) -> Result<DevicePrivateKey, String> {
        let bytes = STANDARD
            .decode(&self.private_key)
            .map_err(|_| "本机设备私钥格式无效")?;
        DevicePrivateKey::from_bytes(&bytes).map_err(|_| "本机设备私钥格式无效".into())
    }

    fn public_key(&self) -> Result<String, String> {
        Ok(STANDARD.encode(Kem::sk_to_pk(&self.private_key()?).to_bytes()))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    id: String,
    user_id: String,
    username: String,
    label: String,
    public_key: String,
    requested_at: String,
    revision: u64,
    approved_by: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceStatus {
    device: Option<Device>,
    pairing_code: String,
    applied_revision: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delivery {
    encapsulated_key: String,
    ciphertext: String,
}

#[derive(Deserialize)]
struct DeviceResponse {
    device: Device,
    delivery: Option<Delivery>,
}

#[derive(Deserialize)]
struct DeviceList {
    devices: Vec<Device>,
}

fn check_session(current: &TeamConfig, expected: &TeamConfig) -> Result<(), String> {
    if same_team_session(current, expected) {
        Ok(())
    } else {
        Err("团队登录状态已变化，请重试".into())
    }
}

pub(super) fn team_key(cfg: &TeamConfig) -> Result<[u8; 32], String> {
    if !cfg.vault_key_server_url.is_empty() && cfg.vault_key_server_url != cfg.server_url {
        return Err("现有密钥关联另一台团队服务器，请先在此团队获取密钥".into());
    }
    decode_key(&cfg.vault_key_base64)
}

fn pairing_key(code: &str) -> Result<[u8; 32], String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(code.trim())
        .map_err(|_| "请输入设备上显示的完整配对码")?;
    if bytes.len() != 16 {
        return Err("请输入设备上显示的完整配对码".into());
    }
    let mut hash = Sha256::new();
    hash.update(b"xiya-team-device-pairing-psk-v1");
    hash.update(bytes);
    Ok(hash.finalize().into())
}

fn binding(device: &Device, revision: u64) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&(&device.id, &device.user_id, &device.public_key, revision))
        .map_err(|_| "序列化设备授权信息失败".into())
}

fn seal(device: &Device, revision: u64, code: &str, key: &[u8; 32]) -> Result<Delivery, String> {
    let public = STANDARD
        .decode(&device.public_key)
        .map_err(|_| "成员设备公钥格式无效")?;
    let public = DevicePublicKey::from_bytes(&public).map_err(|_| "成员设备公钥格式无效")?;
    let psk = pairing_key(code)?;
    let mode = OpModeS::Psk(PskBundle {
        psk: &psk,
        psk_id: device.id.as_bytes(),
    });
    let (encapsulated, mut sender) =
        hpke::setup_sender::<AesGcm256, HkdfSha256, Kem, _>(&mode, &public, CONTEXT, &mut OsRng)
            .map_err(|_| "无法与此设备建立密钥交付通道")?;
    let ciphertext = sender
        .seal(key, &binding(device, revision)?)
        .map_err(|_| "设备授权加密失败")?;
    Ok(Delivery {
        encapsulated_key: STANDARD.encode(encapsulated.to_bytes()),
        ciphertext: STANDARD.encode(ciphertext),
    })
}

fn open(local: &DeviceIdentity, device: &Device, delivery: Delivery) -> Result<String, String> {
    let encapsulated = STANDARD
        .decode(delivery.encapsulated_key)
        .map_err(|_| "设备授权密文格式无效")?;
    let encapsulated =
        EncapsulatedKey::from_bytes(&encapsulated).map_err(|_| "设备授权密文格式无效")?;
    let ciphertext = STANDARD
        .decode(delivery.ciphertext)
        .map_err(|_| "设备授权密文格式无效")?;
    let psk = pairing_key(&local.pairing_code)?;
    let mode = OpModeR::Psk(PskBundle {
        psk: &psk,
        psk_id: device.id.as_bytes(),
    });
    let mut recipient = hpke::setup_receiver::<AesGcm256, HkdfSha256, Kem>(
        &mode,
        &local.private_key()?,
        &encapsulated,
        CONTEXT,
    )
    .map_err(|_| "设备授权校验失败")?;
    let key = recipient
        .open(&ciphertext, &binding(device, device.revision)?)
        .map_err(|_| "设备授权校验失败，请管理员核对本机配对码后重新批准")?;
    if key.len() != 32 {
        return Err("设备授权密钥长度无效".into());
    }
    Ok(STANDARD.encode(key))
}

fn url(cfg: &TeamConfig) -> String {
    format!("{}/api/v1/team/devices", base_url(&cfg.server_url))
}

async fn own_device(
    client: &Client,
    cfg: &TeamConfig,
    id: &str,
) -> Result<Option<DeviceResponse>, String> {
    let response = client
        .get(format!("{}/{id}", url(cfg)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|e| format!("读取本机设备授权失败：{e}"))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    decode(response).await.map(Some)
}

fn verify_identity(
    cfg: &TeamConfig,
    local: &DeviceIdentity,
    remote: &Device,
) -> Result<(), String> {
    if remote.id != local.id
        || remote.user_id != cfg.user_id
        || remote.public_key != local.public_key()?
    {
        return Err("团队服务器返回的设备与本机不符".into());
    }
    Ok(())
}

async fn list(client: &Client, cfg: &TeamConfig) -> Result<Vec<Device>, String> {
    let response = client
        .get(url(cfg))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|e| format!("读取团队设备失败：{e}"))?;
    let list: DeviceList = decode_device_response(response).await?;
    Ok(list.devices)
}

async fn decode_device_response<T: serde::de::DeserializeOwned>(
    response: Response,
) -> Result<T, String> {
    if response.status() == StatusCode::NOT_FOUND {
        return Err("设备授权不可用，请确认 Team Server 已升级并刷新列表".into());
    }
    decode(response).await
}

pub(super) async fn request_in(ctx: &AppContext) -> Result<DeviceStatus, String> {
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    let client = http(&cfg.server_url, 20)?;
    let local = ctx.change(|state| {
        check_session(&state.team, &cfg)?;
        if let Some(identity) = state
            .team_devices
            .iter()
            .find(|identity| identity.matches(&cfg))
        {
            return Ok(identity.clone());
        }
        let (private_key, _) = Kem::gen_keypair(&mut OsRng);
        let mut pairing = [0_u8; 16];
        OsRng
            .try_fill_bytes(&mut pairing)
            .map_err(|_| "系统随机源不可用")?;
        let identity = DeviceIdentity {
            id: uuid::Uuid::new_v4().to_string(),
            user_id: cfg.user_id.clone(),
            server_url: cfg.server_url.clone(),
            private_key: STANDARD.encode(private_key.to_bytes()),
            pairing_code: URL_SAFE_NO_PAD.encode(pairing),
            applied_revision: 0,
        };
        state.team_devices.push(identity.clone());
        Ok(identity)
    })?;
    let label: String = cfg
        .device_name
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(30)
        .collect();
    let response = client.put(format!("{}/{}", url(&cfg), local.id))
        .header("authorization", auth_header(&cfg))
        .json(&json!({"label": if label.is_empty() { "Xiya" } else { &label }, "publicKey": local.public_key()?}))
        .send().await.map_err(|e| format!("发送设备申请失败：{e}"))?;
    let device = decode_device_response(response).await?;
    verify_identity(&cfg, &local, &device)?;
    ctx.read(|state| check_session(&state.team, &cfg))?;
    Ok(DeviceStatus {
        device: Some(device),
        pairing_code: local.pairing_code,
        applied_revision: local.applied_revision,
    })
}

#[tauri::command]
pub(crate) async fn team_request_device(
    ctx: tauri::State<'_, AppContext>,
) -> Result<DeviceStatus, String> {
    request_in(&ctx).await
}

fn local_identity(ctx: &AppContext, cfg: &TeamConfig) -> Result<Option<DeviceIdentity>, String> {
    ctx.read(|state| {
        Ok(state
            .team_devices
            .iter()
            .find(|item| item.matches(cfg))
            .cloned())
    })
}

#[tauri::command]
pub(crate) async fn team_get_own_device(
    ctx: tauri::State<'_, AppContext>,
) -> Result<Option<DeviceStatus>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let Some(local) = local_identity(&ctx, &cfg)? else {
        return Ok(None);
    };
    let client = http(&cfg.server_url, 20)?;
    let device = own_device(&client, &cfg, &local.id)
        .await?
        .map(|response| response.device);
    if let Some(device) = &device {
        verify_identity(&cfg, &local, device)?;
    }
    ctx.read(|state| check_session(&state.team, &cfg))?;
    Ok(Some(DeviceStatus {
        device,
        pairing_code: local.pairing_code,
        applied_revision: local.applied_revision,
    }))
}

#[tauri::command]
pub(crate) async fn team_list_devices(
    ctx: tauri::State<'_, AppContext>,
) -> Result<Vec<Device>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let devices = list(&http(&cfg.server_url, 20)?, &cfg).await?;
    ctx.read(|state| check_session(&state.team, &cfg))?;
    Ok(devices)
}

pub(super) async fn approve_in(
    ctx: &AppContext,
    device_id: String,
    expected_revision: u64,
    pairing_code: String,
) -> Result<Device, String> {
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    if !can_register_profile(&cfg.role) {
        return Err("仅 Owner 或 Admin 可以批准成员设备".into());
    }
    let key = team_key(&cfg)?;
    let client = http(&cfg.server_url, 20)?;
    let device = list(&client, &cfg)
        .await?
        .into_iter()
        .find(|device| device.id == device_id && device.revision == expected_revision)
        .ok_or_else(|| "设备状态已变化，请刷新设备列表".to_string())?;
    if !uuid::Uuid::parse_str(&device.id).is_ok_and(|id| id.hyphenated().to_string() == device.id) {
        return Err("设备 ID 格式无效".into());
    }
    let revision = expected_revision
        .checked_add(1)
        .ok_or("设备授权版本超出范围")?;
    let delivery = seal(&device, revision, &pairing_code, &key)?;
    ctx.read(|state| {
        check_session(&state.team, &cfg)?;
        if team_key(&state.team)? != key {
            return Err("团队密钥已变化，请重新批准".into());
        }
        Ok(())
    })?;
    let response = client.put(format!("{}/{}/approval", url(&cfg), device.id))
        .header("authorization", auth_header(&cfg))
        .json(&json!({"expectedRevision": expected_revision, "publicKey": device.public_key, "delivery": delivery}))
        .send().await.map_err(|e| format!("批准设备失败：{e}"))?;
    let approved: Device = decode_device_response(response).await?;
    if approved.id != device.id
        || approved.user_id != device.user_id
        || approved.public_key != device.public_key
        || approved.revision != revision
    {
        return Err("服务端返回的设备授权与请求不符".into());
    }
    Ok(approved)
}

#[tauri::command]
pub(crate) async fn team_approve_device(
    ctx: tauri::State<'_, AppContext>,
    device_id: String,
    expected_revision: u64,
    pairing_code: String,
) -> Result<Device, String> {
    approve_in(&ctx, device_id, expected_revision, pairing_code).await
}

pub(super) async fn sync_device_key(
    ctx: &AppContext,
    cfg: &TeamConfig,
) -> Result<TeamConfig, String> {
    let Some(local) = local_identity(ctx, cfg)? else {
        return Ok(cfg.clone());
    };
    let client = http(&cfg.server_url, 20)?;
    let Some(remote) = own_device(&client, cfg, &local.id).await? else {
        return Ok(cfg.clone());
    };
    verify_identity(cfg, &local, &remote.device)?;
    if remote.device.revision <= local.applied_revision {
        if remote.device.revision == 0 && team_key(cfg).is_err() {
            return Err("本机设备正在等待管理员批准".into());
        }
        return Ok(cfg.clone());
    }
    let delivery = remote.delivery.ok_or("此设备的授权缺少密钥密文")?;
    let key = open(&local, &remote.device, delivery)?;
    let updated = ctx.change(|state| {
        check_session(&state.team, cfg)?;
        let identity = state
            .team_devices
            .iter_mut()
            .find(|item| item.matches(cfg) && item.id == local.id)
            .ok_or_else(|| "本机设备已变更，请重试".to_string())?;
        if identity.applied_revision >= remote.device.revision {
            return Ok(state.team.clone());
        }
        if state.team.vault_key_base64 != cfg.vault_key_base64 {
            return Err("本机团队密钥正在更新，请重试".into());
        }
        state.team.vault_key_base64 = key;
        state.team.vault_key_server_url = cfg.server_url.clone();
        identity.applied_revision = remote.device.revision;
        Ok(state.team.clone())
    })?;
    ctx.team.push_event("已从批准的设备授权取得团队密钥");
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivery_requires_the_correct_device_pairing_code_and_revision() {
        let (private, public) = Kem::gen_keypair(&mut OsRng);
        let local = DeviceIdentity {
            server_url: "http://example.test".into(),
            user_id: "member".into(),
            id: uuid::Uuid::new_v4().to_string(),
            private_key: STANDARD.encode(private.to_bytes()),
            pairing_code: URL_SAFE_NO_PAD.encode([6_u8; 16]),
            applied_revision: 0,
        };
        let mut device = Device {
            id: local.id.clone(),
            user_id: local.user_id.clone(),
            username: "member".into(),
            label: "Desktop".into(),
            public_key: STANDARD.encode(public.to_bytes()),
            requested_at: String::new(),
            revision: 1,
            approved_by: None,
        };
        let key = [25; 32];
        let deliver = || seal(&device, 1, &local.pairing_code, &key).unwrap();
        assert_eq!(
            open(&local, &device, deliver()).unwrap(),
            STANDARD.encode(key)
        );
        let mut wrong = local.clone();
        wrong.pairing_code = URL_SAFE_NO_PAD.encode([9_u8; 16]);
        assert!(open(&wrong, &device, deliver()).is_err());
        let (priv_other, _) = Kem::gen_keypair(&mut OsRng);
        wrong.pairing_code.clone_from(&local.pairing_code);
        wrong.private_key = STANDARD.encode(priv_other.to_bytes());
        assert!(open(&wrong, &device, deliver()).is_err());
        let original = deliver();
        device.revision = 2;
        assert!(open(&local, &device, original).is_err());
    }
}
