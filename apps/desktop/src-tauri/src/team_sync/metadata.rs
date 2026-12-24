//! Encrypted profile metadata: register and merge without clobbering device-local fields.

use std::collections::HashSet;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::crypto::{decode_key, decrypt_payload, encrypt_payload, metadata_aad};
use super::AppliedProfileMetadata;
use super::http::{auth_header, base_url, ensure_ok};
use super::resources;
use super::{
    same_team_session, with_current_team_session, Envelope, ProfileMeta, TeamConfig,
};
use crate::models::Profile;
use crate::AppContext;

/// 云端元数据是整份 Profile。合并时保留本机运行时字段，避免 30 秒同步把
/// 启动次数、运行时长、活动记录和本机操作台账盖掉。
pub(super) fn preserve_device_local_fields(remote: &mut Profile, existing: &Profile) {
    remote.last_launch = existing.last_launch.clone();
    remote.sessions = existing.sessions;
    remote.runtime_min = existing.runtime_min;
    remote.recent_events = existing.recent_events.clone();
    remote.action_ledger = existing.action_ledger.clone();
    remote.disk_encrypted = existing.disk_encrypted;
}

/// 合并单条远端环境配置：同 id 覆盖，否则新增；非空分组写入本机分组列表。
pub(super) fn merge_profile_into(profiles: &mut Vec<Profile>, groups: &mut Vec<String>, profile: Profile) {
    let group = profile.group.trim().to_string();
    if let Some(existing) = profiles.iter_mut().find(|item| item.id == profile.id) {
        let mut profile = profile;
        preserve_device_local_fields(&mut profile, existing);
        *existing = profile;
    } else {
        profiles.push(profile);
    }
    if !group.is_empty() && !groups.iter().any(|item| item == &group) {
        groups.push(group);
        groups.sort();
    }
}

/// 用 Vault Key 解密团队目录中的环境配置并合并到本机状态。
/// 返回成功合并的条数及诊断提示列表；无密钥或单条解密失败不中断列表刷新。
pub(super) fn merge_remote_metadata(
    ctx: &AppContext,
    cfg: &TeamConfig,
    profiles: &[ProfileMeta],
    running_ids: &HashSet<String>,
) -> (usize, Vec<String>) {
    if profiles.iter().all(|meta| meta.encrypted_metadata.trim().is_empty()) {
        return (0, Vec::new());
    }
    let key = match decode_key(&cfg.vault_key_base64) {
        Ok(key) => key,
        Err(_) => {
            let msg = format!(
                "已拉取 {} 个团队环境，但本机尚未导入 Team Vault Key，导入后即可解密并合并环境配置",
                profiles.len()
            );
            ctx.team.push_event(&msg);
            return (0, vec![msg]);
        }
    };
    let mut merged = 0usize;
    let mut failed = 0usize;
    let mut diags = Vec::new();
    let mut pending = Vec::new();
    for meta in profiles {
        if meta.encrypted_metadata.trim().is_empty() || running_ids.contains(&meta.profile_id) {
            continue;
        }
        let content_sha = hex::encode(Sha256::digest(meta.encrypted_metadata.as_bytes()));
        if ctx
            .team
            .applied_metadata_matches(&meta.profile_id, meta.revision, &content_sha)
        {
            continue;
        }
        let envelope: Envelope = match serde_json::from_str(&meta.encrypted_metadata) {
            Ok(envelope) => envelope,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的加密元数据无法解析：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        let plain = match decrypt_payload(
            &key,
            &metadata_aad(&meta.profile_id, meta.revision),
            &envelope,
        ) {
            Ok(plain) => plain,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的配置解密失败（可能 Vault Key 不一致）：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        let mut profile: Profile = match serde_json::from_slice(&plain) {
            Ok(profile) => profile,
            Err(error) => {
                failed += 1;
                let msg = format!(
                    "环境 {} 的配置不是合法 Profile：{error}",
                    meta.profile_id
                );
                ctx.team.push_event(&msg);
                diags.push(msg);
                continue;
            }
        };
        profile.id = meta.profile_id.clone();
        if profile.group.trim().is_empty() {
            profile.group = meta.group.clone();
        }
        let name = profile.name.clone();
        if ctx.team.is_metadata_dirty(&profile.id) {
            let msg = format!("环境「{name}」有尚未共享的本地修改，已跳过云端覆盖");
            ctx.team.push_event(&msg);
            diags.push(msg);
            continue;
        }
        pending.push((profile, name, meta.profile_id.clone(), meta.revision, content_sha));
    }
    if !pending.is_empty() {
        let pending_count = pending.len();
        match ctx.change(|state| {
            if !same_team_session(&state.team, cfg) {
                return Err("团队登录状态已变化，请重试".to_string());
            }
            let mut applied_now = Vec::new();
            for (profile, name, id, revision, sha) in pending {
                let shared = resources::is_shared_configuration(state, &profile.id);
                if !shared {
                    merge_profile_into(&mut state.profiles, &mut state.groups, profile);
                }
                state
                    .team
                    .applied_profile_metadata
                    .retain(|row| row.profile_id != id);
                state.team.applied_profile_metadata.push(AppliedProfileMetadata {
                    profile_id: id.clone(),
                    revision,
                    content_sha256: sha.clone(),
                });
                applied_now.push((id, revision, sha, name, !shared));
            }
            Ok(applied_now)
        }) {
            Ok(rows) => {
                for (id, revision, sha, name, did_merge) in rows {
                    ctx.team.note_applied_metadata(&id, revision, sha);
                    if did_merge {
                        merged += 1;
                        ctx.team.push_event(format!("已从云端解密并合并环境「{name}」"));
                    }
                }
            }
            Err(error) => {
                failed += pending_count;
                let msg = format!("合并团队环境配置失败：{error}");
                ctx.team.push_event(&msg);
                diags.push(msg);
            }
        }
    }
    if failed > 0 {
        ctx.team.push_event(format!("{failed} 个团队环境配置同步失败，详见上方日志"));
    }
    (merged, diags)
}

/// 把完整 `Profile` 配置（指纹、语言/时区、启动参数、标签、备注等）序列化后加密，
/// 作为团队环境元数据上传；服务端只看到密文。
pub(super) fn profile_metadata_envelope(
    key: &[u8; 32],
    profile: &Profile,
    revision: u64,
) -> Result<String, String> {
    let plaintext =
        serde_json::to_vec(profile).map_err(|error| format!("序列化环境配置失败：{error}"))?;
    let envelope = encrypt_payload(key, &metadata_aad(&profile.id, revision), &plaintext)?;
    serde_json::to_string(&envelope).map_err(|error| format!("序列化加密元数据失败：{error}"))
}

/// 登记或更新团队环境元数据，并刷新本地团队目录缓存。
/// owner/admin 可更新任意环境；operator 仅可登记自己创建的环境。
pub(super) async fn register_profile_metadata(
    ctx: &AppContext,
    client: &reqwest::Client,
    cfg: &TeamConfig,
    key: &[u8; 32],
    profile: &Profile,
    known: Option<&ProfileMeta>,
) -> Result<ProfileMeta, String> {
    if !super::can_upsert_profile_metadata(cfg, known) {
        return Err(super::team_action_error(
            "profile_not_owned",
            "无权修改他人创建的团队环境配置",
        ));
    }
    let revision = known.map(|meta| meta.revision).unwrap_or(0) + 1;
    let mut group = if !profile.group.trim().is_empty() {
        profile.group.trim().to_string()
    } else {
        known
            .map(|meta| meta.group.trim().to_string())
            .unwrap_or_default()
    };
    if group.is_empty() || group == "*" {
        group = "default".to_string();
    }
    let meta_body = profile_metadata_envelope(key, profile, revision)?;
    let resp = client
        .put(format!(
            "{}/api/v1/sync/profiles/{}",
            base_url(&cfg.server_url),
            profile.id
        ))
        .header("authorization", auth_header(cfg))
        .json(&json!({
            "expectedRevision": revision.saturating_sub(1),
            "group": group,
            "encryptedMetadata": meta_body,
        }))
        .send()
        .await
        .map_err(|error| format!("登记环境元数据失败：{error}"))?;
    ensure_ok(resp).await?;
    let meta = ProfileMeta {
        profile_id: profile.id.clone(),
        group,
        revision,
        encrypted_metadata: String::new(),
        snapshot_revision: known.map(|meta| meta.snapshot_revision).unwrap_or(0),
        snapshot_size: known.map(|meta| meta.snapshot_size).unwrap_or(0),
        updated_at: chrono::Local::now().to_rfc3339(),
        updated_by: cfg.username.clone(),
        created_by: known
            .map(|meta| meta.created_by.clone())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| cfg.user_id.clone()),
        active_lock: None,
    };
    with_current_team_session(ctx, cfg, || ctx.team.upsert_profile(meta.clone()))?;
    super::persist_metadata_clean(ctx, &profile.id);
    ctx.team.push_event(format!(
        "已加密登记环境「{}」完整配置（revision {}）",
        profile.name, revision
    ));
    Ok(meta)
}
