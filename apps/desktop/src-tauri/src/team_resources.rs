use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use reqwest::{Client, Response, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::{ExtensionItem, PersistedState, Profile, ProxyConfig};
use crate::{extensions, team_extension_archive, AppContext, CreateProxyInput};

use super::{
    auth_header, base_url, can_register_profile, config, decode, decrypt_payload, devices,
    encrypt_payload, fetch_profiles, group_allowed, has_allowed_group, http_for_cfg,
    is_team_admin, merge_profile_into, require_login, same_team_session, team_action_error,
    vault_key_missing_error, Envelope, TeamConfig,
};

#[cfg(test)]
#[path = "team_resources_tests.rs"]
mod tests;

const RESOURCE_PATH: &str = "/api/v1/sync/resources";
const CONFIG_LIMIT: usize = 256 * 1024;
const EXTENSION_LIMIT: usize = 44 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceKind {
    Profile,
    Proxy,
    Extension,
}

impl ResourceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Proxy => "proxy",
            Self::Extension => "extension",
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::Profile | Self::Proxy => CONFIG_LIMIT,
            Self::Extension => EXTENSION_LIMIT,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceMeta {
    pub(crate) kind: ResourceKind,
    pub(crate) resource_id: String,
    pub(crate) group: String,
    pub(crate) revision: u64,
    pub(crate) created_by: String,
    pub(crate) updated_by: String,
    pub(crate) updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalResourceRevision {
    pub(super) server_url: String,
    pub(super) kind: ResourceKind,
    pub(super) resource_id: String,
    pub(super) revision: u64,
    /// Hash of the last payload this device published; identical content is never republished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) content_hash: Option<String>,
}

fn payload_hash(group: &str, payload: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(group.as_bytes());
    hasher.update([0u8]);
    hasher.update(payload);
    hex::encode(hasher.finalize())
}

#[derive(Deserialize)]
struct ResourceList {
    resources: Vec<ResourceMeta>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncResult {
    pub(crate) resources: Vec<ResourceMeta>,
    pub(crate) imported: usize,
    pub(crate) skipped: usize,
    pub(crate) errors: Vec<String>,
}

pub(crate) fn canonical_local_id(resource_id: &str) -> &str {
    match resource_id.split_once("__g_") {
        Some((local, _)) if !local.is_empty() => local,
        _ => resource_id,
    }
}

pub(crate) fn scoped_resource_id(
    local_id: &str,
    group: &str,
    catalog: &[ResourceMeta],
    kind: ResourceKind,
) -> String {
    if let Some(existing) = catalog.iter().find(|meta| {
        meta.kind == kind
            && canonical_local_id(&meta.resource_id) == local_id
            && meta.group == group
    }) {
        return existing.resource_id.clone();
    }
    let has_other_group = catalog.iter().any(|meta| {
        meta.kind == kind
            && canonical_local_id(&meta.resource_id) == local_id
            && meta.group != group
    });
    if has_other_group {
        let mut hasher = Sha256::new();
        hasher.update(group.as_bytes());
        let digest = hex::encode(hasher.finalize());
        format!("{local_id}__g_{}", &digest[..12])
    } else {
        local_id.to_string()
    }
}

fn validate_id(id: &str) -> Result<(), String> {
    if (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
    {
        Ok(())
    } else {
        Err("团队资源 ID 格式无效".into())
    }
}

fn valid_group(group: &str) -> bool {
    !group.is_empty() && group != "*" && group.len() <= 128 && !group.chars().any(char::is_control)
}

fn resource_url(cfg: &TeamConfig, kind: ResourceKind, id: &str) -> String {
    format!(
        "{}{RESOURCE_PATH}/{}/{id}",
        base_url(&cfg.server_url),
        kind.as_str()
    )
}

fn aad(kind: ResourceKind, id: &str, revision: u64, group: &str) -> String {
    format!(
        "xiya-team:resource:{}:{id}:{revision}:{group}",
        kind.as_str()
    )
}

fn active_session(state: &PersistedState, cfg: &TeamConfig) -> Result<(), String> {
    if same_team_session(&state.team, cfg) && state.team.vault_key_base64 == cfg.vault_key_base64 {
        Ok(())
    } else {
        Err("团队登录状态或 Vault Key 已变化，请重试".into())
    }
}

pub(super) async fn list_resources(client: &Client, cfg: &TeamConfig) -> Result<Vec<ResourceMeta>, String> {
    let response = client
        .get(format!("{}{RESOURCE_PATH}", base_url(&cfg.server_url)))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|e| format!("读取团队资源失败：{e}"))?;
    if response.status() == StatusCode::NOT_FOUND {
        return Err("当前 Team Server 尚未支持团队资源，请先升级服务端".into());
    }
    let list: ResourceList = decode(response).await?;
    Ok(list.resources)
}

#[tauri::command]
pub(crate) async fn team_list_resources(
    ctx: tauri::State<'_, AppContext>,
) -> Result<Vec<ResourceMeta>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, 20)?;
    let resources = list_resources(&client, &cfg).await?;
    ctx.read(|state| active_session(state, &cfg))?;
    Ok(resources)
}

fn sanitize_profile(profile: &mut Profile, group: &str) {
    profile.group = group.into();
    profile.account_username.clear();
    profile.account_password.clear();
    profile.cookies.clear();
    profile.totp_secret = None;
    profile.custom_args.clear();
    profile.last_launch = None;
    profile.sessions = 0;
    profile.runtime_min = 0;
    profile.recent_events.clear();
    profile.disk_encrypted = false;
}

fn matching_revision<'a>(
    state: &'a PersistedState,
    cfg: &TeamConfig,
    meta: &ResourceMeta,
) -> Option<&'a LocalResourceRevision> {
    state.team_resource_revisions.iter().find(|origin| {
        origin.server_url == cfg.server_url
            && origin.kind == meta.kind
            && origin.resource_id == meta.resource_id
    })
}

fn record_revision(state: &mut PersistedState, cfg: &TeamConfig, meta: &ResourceMeta) {
    if let Some(origin) = state.team_resource_revisions.iter_mut().find(|origin| {
        origin.server_url == cfg.server_url
            && origin.kind == meta.kind
            && origin.resource_id == meta.resource_id
    }) {
        if meta.revision > origin.revision {
            origin.content_hash = None;
        }
        origin.revision = origin.revision.max(meta.revision);
    } else {
        state.team_resource_revisions.push(LocalResourceRevision {
            server_url: cfg.server_url.clone(),
            kind: meta.kind,
            resource_id: meta.resource_id.clone(),
            revision: meta.revision,
            content_hash: None,
        });
    }
}

fn resource_exists(state: &PersistedState, meta: &ResourceMeta) -> bool {
    let local_id = canonical_local_id(&meta.resource_id);
    match meta.kind {
        ResourceKind::Profile => state.profiles.iter().any(|item| item.id == local_id),
        ResourceKind::Proxy => state.proxies.iter().any(|item| item.id == local_id),
        ResourceKind::Extension => state.extensions.iter().any(|item| item.id == local_id),
    }
}

fn skip_or_conflict(
    state: &PersistedState,
    cfg: &TeamConfig,
    meta: &ResourceMeta,
) -> Result<bool, String> {
    active_session(state, cfg)?;
    let origin = matching_revision(state, cfg, meta);
    let exists = resource_exists(state, meta);
    if exists && origin.is_none() {
        let local_id = canonical_local_id(&meta.resource_id);
        let synced_from_other_group = local_id != meta.resource_id
            && state.team_resource_revisions.iter().any(|item| {
                item.server_url == cfg.server_url
                    && item.kind == meta.kind
                    && canonical_local_id(&item.resource_id) == local_id
            });
        if synced_from_other_group {
            return Ok(true);
        }
        return Err("本机已有同 ID 的独立资源，请保留本地资源或由原创建者发布更新".into());
    }
    Ok(exists && origin.is_some_and(|origin| origin.revision >= meta.revision))
}

fn check_shared_dependencies(
    profile: &Profile,
    group: &str,
    resources: &[ResourceMeta],
) -> Result<(), String> {
    let includes = |kind, id: &str| {
        resources.iter().any(|meta| {
            meta.kind == kind
                && canonical_local_id(&meta.resource_id) == id
                && meta.group == group
        })
    };
    if profile
        .proxy_id
        .as_ref()
        .is_some_and(|id| !includes(ResourceKind::Proxy, id))
    {
        return Err("请先发布该环境绑定的代理到同一分组".into());
    }
    if profile
        .extension_ids
        .iter()
        .any(|id| !includes(ResourceKind::Extension, id))
    {
        return Err("请先发布该环境手动绑定的扩展到同一分组".into());
    }
    Ok(())
}

async fn publish_payload(
    ctx: &AppContext,
    cfg: &TeamConfig,
    kind: ResourceKind,
    id: &str,
    group: &str,
    resources: &[ResourceMeta],
) -> Result<Vec<u8>, String> {
    let local_id = canonical_local_id(id);
    match kind {
        ResourceKind::Profile => {
            let mut profile = ctx.read(|state| {
                active_session(state, cfg)?;
                state
                    .profiles
                    .iter()
                    .find(|item| item.id == local_id)
                    .cloned()
                    .ok_or_else(|| "找不到要发布的本地环境".to_string())
            })?;
            if !is_team_admin(&cfg.role) {
                profile.extension_ids.retain(|id| {
                    resources.iter().any(|meta| {
                        meta.kind == ResourceKind::Extension
                            && canonical_local_id(&meta.resource_id) == id
                            && meta.group == group
                    })
                });
            }
            check_shared_dependencies(&profile, group, resources)?;
            sanitize_profile(&mut profile, group);
            serde_json::to_vec(&profile).map_err(|e| format!("序列化环境配置失败：{e}"))
        }
        ResourceKind::Proxy => ctx.read(|state| {
            active_session(state, cfg)?;
            let mut proxy = state
                .proxies
                .iter()
                .find(|item| item.id == local_id)
                .cloned()
                .ok_or_else(|| "找不到要发布的本地代理".to_string())?;
            proxy.last_check = None;
            serde_json::to_vec(&proxy).map_err(|e| format!("序列化代理配置失败：{e}"))
        }),
        ResourceKind::Extension => {
            let path = ctx.read(|state| {
                active_session(state, cfg)?;
                state
                    .extensions
                    .iter()
                    .find(|item| item.id == local_id)
                    .map(|item| PathBuf::from(&item.path))
                    .ok_or_else(|| "找不到要发布的本地扩展".to_string())
            })?;
            tokio::task::spawn_blocking(move || team_extension_archive::pack_extension(&path))
                .await
                .map_err(|e| format!("打包扩展失败：{e}"))?
        }
    }
}

#[tauri::command]
pub(crate) async fn team_publish_resource(
    ctx: tauri::State<'_, AppContext>,
    kind: ResourceKind,
    resource_id: String,
    group: String,
) -> Result<ResourceMeta, String> {
    publish_resource_in(&ctx, kind, resource_id, group).await
}

async fn publish_resource_in(
    ctx: &AppContext,
    kind: ResourceKind,
    resource_id: String,
    group: String,
) -> Result<ResourceMeta, String> {
    let cfg = super::ensure_can_upload_own_async(ctx, "当前团队角色无权发布团队资源").await?;
    let group = group.trim();
    if !is_team_admin(&cfg.role) {
        if kind == ResourceKind::Extension {
            return Err(team_action_error(
                "resource_kind_forbidden",
                "扩展需由 Owner/Admin 统一共享到团队",
            ));
        }
        if cfg.vault_key_base64.trim().is_empty() {
            return Err(vault_key_missing_error(&cfg.role));
        }
        if !has_allowed_group(&cfg) {
            return Err(team_action_error(
                "group_not_allowed",
                "当前账号未授权任何团队分组，请联系管理员分配分组",
            ));
        }
        if !group_allowed(&cfg, group) {
            return Err(team_action_error(
                "group_not_allowed",
                "无权上传到未授权分组",
            ));
        }
    }
    let client = http_for_cfg(&cfg, 120)?;
    let meta = publish_one(ctx, &cfg, &client, kind, &resource_id, group, None).await?;
    align_other_groups(ctx, &cfg, &client, &meta).await;
    Ok(meta)
}

/// 同一个代理/扩展已经发布到其它分组时，一并更新那些分组的副本，
/// 否则各分组成员会拿到不同版本的同一资源。内容未变化的副本会被跳过。
async fn align_other_groups(ctx: &AppContext, cfg: &TeamConfig, client: &Client, published: &ResourceMeta) {
    if published.kind == ResourceKind::Profile || !is_team_admin(&cfg.role) {
        return;
    }
    let Ok(resources) = list_resources(client, cfg).await else {
        return;
    };
    let local_id = canonical_local_id(&published.resource_id).to_string();
    for other in resources.iter().filter(|item| {
        item.kind == published.kind
            && item.group != published.group
            && canonical_local_id(&item.resource_id) == local_id
    }) {
        if let Err(error) = publish_one(ctx, cfg, client, other.kind, &other.resource_id, &other.group, None).await {
            ctx.team.push_event(format!(
                "同步更新分组「{}」中的 {} 失败：{error}",
                other.group, other.resource_id
            ));
        }
    }
}

pub(super) async fn publish_scoped_resource(
    ctx: &AppContext,
    cfg: &TeamConfig,
    client: &Client,
    kind: ResourceKind,
    resource_id: &str,
    group: &str,
) -> Result<ResourceMeta, String> {
    publish_one(ctx, cfg, client, kind, resource_id, group, None).await
}

pub(super) fn clear_profile_template_revision(
    state: &mut PersistedState,
    server_url: &str,
    profile_id: &str,
) {
    state.team_resource_revisions.retain(|origin| {
        !(origin.server_url == server_url
            && origin.kind == ResourceKind::Profile
            && canonical_local_id(&origin.resource_id) == profile_id)
    });
}

pub(super) fn remove_resource_revision(
    state: &mut PersistedState,
    server_url: &str,
    kind_str: &str,
    resource_id: &str,
) {
    state.team_resource_revisions.retain(|origin| {
        !(origin.server_url == server_url
            && origin.kind.as_str() == kind_str
            && origin.resource_id == resource_id)
    });
}

async fn publish_one(
    ctx: &AppContext,
    cfg: &TeamConfig,
    client: &Client,
    kind: ResourceKind,
    resource_id: &str,
    group: &str,
    refreshed: Option<&[ResourceMeta]>,
) -> Result<ResourceMeta, String> {
    validate_id(resource_id)?;
    if !valid_group(group) {
        return Err("请选择具体的团队分组".into());
    }
    let key = devices::team_key(cfg)?;
    let resources = list_resources(client, cfg).await?;
    let existing = resources
        .iter()
        .find(|meta| meta.kind == kind && meta.resource_id == resource_id);
    if !is_team_admin(&cfg.role) {
        if !group_allowed(cfg, group) {
            return Err(team_action_error(
                "group_not_allowed",
                "无权上传到未授权分组",
            ));
        }
        if kind == ResourceKind::Extension {
            return Err(team_action_error(
                "resource_kind_forbidden",
                "扩展需由 Owner/Admin 统一共享到团队",
            ));
        }
        if let Some(meta) = existing {
            if meta.created_by != cfg.user_id {
                return Err(team_action_error(
                    "resource_not_owned",
                    "无权修改他人创建的团队资源",
                ));
            }
        }
    }
    if existing.is_some_and(|meta| meta.group != group) {
        return Err("已发布资源的授权分组保持不变".into());
    }
    if kind == ResourceKind::Profile
        && fetch_profiles(client, cfg)
            .await?
            .iter()
            .any(|meta| meta.profile_id == resource_id)
    {
        return Err("该环境已使用旧版团队会话同步，请使用独立的本地环境发布配置".into());
    }
    let previous = existing.map_or(0, |meta| meta.revision);
    let revision = previous.checked_add(1).ok_or("团队资源版本号超出范围")?;
    // 依赖检查要同时看服务器上已发布的资源和本批刚发布的资源；
    // 只看本批会把“已在同一分组发布过的扩展/代理”误判为缺失。
    let mut merged: Vec<ResourceMeta> = resources.clone();
    for fresh in refreshed.unwrap_or(&[]) {
        match merged
            .iter_mut()
            .find(|item| item.kind == fresh.kind && item.resource_id == fresh.resource_id)
        {
            Some(slot) => *slot = fresh.clone(),
            None => merged.push(fresh.clone()),
        }
    }
    let dependencies: &[ResourceMeta] = &merged;
    let payload = publish_payload(ctx, cfg, kind, resource_id, group, dependencies).await?;
    let hash = payload_hash(group, &payload);
    if let Some(existing) = existing {
        let unchanged = ctx.read(|state| {
            Ok(matching_revision(state, cfg, existing).is_some_and(|origin| {
                origin.revision == existing.revision
                    && origin.content_hash.as_deref() == Some(hash.as_str())
            }))
        })?;
        if unchanged {
            return Ok(existing.clone());
        }
    }
    let envelope = encrypt_payload(&key, &aad(kind, resource_id, revision, group), &payload)?;
    let bytes = serde_json::to_vec(&envelope).map_err(|e| format!("序列化资源密文失败：{e}"))?;
    if bytes.len() > kind.limit() {
        return Err("团队资源超过发布大小上限".into());
    }
    ctx.read(|state| active_session(state, cfg))?;
    let response = client
        .put(resource_url(cfg, kind, resource_id))
        .header("authorization", auth_header(cfg))
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .query(&[
            ("expectedRevision", previous.to_string()),
            ("group", group.to_string()),
        ])
        .body(bytes)
        .send()
        .await
        .map_err(|e| format!("发布团队资源失败：{e}"))?;
    let meta: ResourceMeta = decode(response).await?;
    if meta.kind != kind
        || meta.resource_id != resource_id
        || meta.group != group
        || meta.revision != revision
    {
        return Err("服务端返回的团队资源与发布内容不符".into());
    }
    ctx.change(|state| {
        active_session(state, cfg)?;
        record_revision(state, cfg, &meta);
        if let Some(origin) = state.team_resource_revisions.iter_mut().find(|origin| {
            origin.server_url == cfg.server_url
                && origin.kind == meta.kind
                && origin.resource_id == meta.resource_id
        }) {
            origin.content_hash = Some(hash.clone());
        }
        Ok(())
    })?;
    Ok(meta)
}

async fn bounded_body(mut response: Response, limit: usize) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("团队资源超过同步大小上限".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("读取团队资源失败：{e}"))?
    {
        if body.len().saturating_add(chunk.len()) > limit {
            return Err("团队资源超过同步大小上限".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

async fn fetch_payload(
    client: &Client,
    cfg: &TeamConfig,
    key: &[u8; 32],
    meta: &ResourceMeta,
) -> Result<Vec<u8>, String> {
    validate_id(&meta.resource_id)?;
    if !valid_group(&meta.group) || meta.revision == 0 {
        return Err("团队资源目录内容无效".into());
    }
    let response = client
        .get(resource_url(cfg, meta.kind, &meta.resource_id))
        .header("authorization", auth_header(cfg))
        .send()
        .await
        .map_err(|e| format!("下载团队资源失败：{e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "下载团队资源失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let revision = response
        .headers()
        .get("x-resource-revision")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if revision != Some(meta.revision) {
        return Err("资源版本已变化，请重新同步".into());
    }
    let body = bounded_body(response, meta.kind.limit()).await?;
    let envelope: Envelope = serde_json::from_slice(&body).map_err(|_| "团队资源密文格式无效")?;
    decrypt_payload(
        key,
        &aad(meta.kind, &meta.resource_id, meta.revision, &meta.group),
        &envelope,
    )
}

fn preserve_local_profile_fields(profile: &mut Profile, previous: &Profile) {
    profile
        .account_username
        .clone_from(&previous.account_username);
    profile
        .account_password
        .clone_from(&previous.account_password);
    profile.cookies.clone_from(&previous.cookies);
    profile.totp_secret.clone_from(&previous.totp_secret);
    profile.custom_args.clone_from(&previous.custom_args);
    profile.last_launch.clone_from(&previous.last_launch);
    profile.sessions = previous.sessions;
    profile.runtime_min = previous.runtime_min;
    profile.recent_events.clone_from(&previous.recent_events);
}

fn decode_proxy(id: &str, payload: &[u8]) -> Result<ProxyConfig, String> {
    let shared: ProxyConfig = serde_json::from_slice(payload).map_err(|_| "代理配置格式无效")?;
    if shared.relay.is_some() {
        return Err("含 Relay 配置的代理暂不支持团队共享".to_string());
    }
    crate::proxy_from_input(
        id.to_string(),
        CreateProxyInput {
            label: shared.label,
            proxy_type: shared.proxy_type,
            host: shared.host,
            port: shared.port,
            username: Some(shared.username),
            password: Some(shared.password),
            expected_country: Some(shared.expected_country),
            relay: None,
            remove_relay: None,
        },
        None,
    )
}

fn replace_item<T>(items: &mut Vec<T>, item: T, matches: impl FnMut(&T) -> bool) {
    if let Some(index) = items.iter().position(matches) {
        items[index] = item;
    } else {
        items.push(item);
    }
}

fn stage_extension(data_dir: &Path, id: &str, payload: &[u8]) -> Result<ExtensionItem, String> {
    let extension_root = data_dir.join("team-extensions");
    fs::create_dir_all(&extension_root).map_err(|e| format!("创建团队扩展目录失败：{e}"))?;
    let root =
        fs::canonicalize(&extension_root).map_err(|e| format!("读取团队扩展目录失败：{e}"))?;
    let parent = fs::canonicalize(data_dir).map_err(|e| format!("读取应用数据目录失败：{e}"))?;
    if root.parent() != Some(parent.as_path())
        || root.file_name() != Some(std::ffi::OsStr::new("team-extensions"))
    {
        return Err("团队扩展目录必须位于本机应用数据目录下".into());
    }
    let path = extension_root.join(uuid::Uuid::new_v4().to_string());
    team_extension_archive::unpack_extension(payload, &path)?;
    match extensions::inspect_extension_dir(&path) {
        Ok((name, version, description)) => Ok(ExtensionItem {
            id: id.into(),
            name,
            version,
            description,
            path: path.to_string_lossy().into_owned(),
            scope: "MANUAL".into(),
            enabled: false,
        }),
        Err(error) => {
            let _ = fs::remove_dir_all(&path);
            Err(error)
        }
    }
}

/// 只删除 `team-extensions` 下被替换掉的旧解包目录，绝不碰其它路径。
fn remove_team_extension_dir(data_dir: &Path, old: &Path, keep: &Path) {
    let Ok(root) = fs::canonicalize(data_dir.join("team-extensions")) else {
        return;
    };
    let Ok(old) = fs::canonicalize(old) else {
        return;
    };
    let keep = fs::canonicalize(keep).unwrap_or_else(|_| keep.to_path_buf());
    if old != keep && old.parent() == Some(root.as_path()) {
        let _ = fs::remove_dir_all(old);
    }
}

/// 清理 `team-extensions` 下没有任何扩展记录引用的遗留解包目录。
/// 有环境正在运行时跳过，避免删到正在被浏览器加载的目录。
async fn sweep_team_extension_orphans(ctx: &AppContext) -> usize {
    if !crate::launcher::list_running_sessions(&ctx.sessions).await.is_empty() {
        return 0;
    }
    let root = ctx.data_dir.join("team-extensions");
    let Ok(entries) = fs::read_dir(&root) else {
        return 0;
    };
    let referenced: HashSet<PathBuf> = ctx
        .read(|state| {
            Ok(state
                .extensions
                .iter()
                .filter_map(|item| fs::canonicalize(&item.path).ok())
                .collect())
        })
        .unwrap_or_default();
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        let recent = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age < std::time::Duration::from_secs(600));
        if path.is_dir()
            && !referenced.contains(&canonical)
            && !recent
            && fs::remove_dir_all(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

async fn apply_resource(
    ctx: &AppContext,
    cfg: &TeamConfig,
    meta: &ResourceMeta,
    payload: Vec<u8>,
) -> Result<bool, String> {
    let local_id = canonical_local_id(&meta.resource_id);
    match meta.kind {
        ResourceKind::Profile => {
            let mut profile: Profile =
                serde_json::from_slice(&payload).map_err(|_| "环境配置格式无效")?;
            profile.id = local_id.to_string();
            sanitize_profile(&mut profile, &meta.group);
            let _lifecycle = ctx.profile_lifecycle.lock().await;
            if crate::launcher::list_running_sessions(&ctx.sessions)
                .await
                .iter()
                .any(|session| session.profile_id == local_id)
            {
                return Err("环境正在运行，关闭窗口后重新同步".into());
            }
            ctx.change(|state| {
                if skip_or_conflict(state, cfg, meta)? {
                    return Ok(false);
                }
                if let Some(previous) = state
                    .profiles
                    .iter()
                    .find(|item| item.id == local_id)
                {
                    preserve_local_profile_fields(&mut profile, previous);
                }
                merge_profile_into(&mut state.profiles, &mut state.groups, profile);
                record_revision(state, cfg, meta);
                Ok(true)
            })
        }
        ResourceKind::Proxy => {
            let proxy = decode_proxy(local_id, &payload)?;
            ctx.change(|state| {
                if skip_or_conflict(state, cfg, meta)? {
                    return Ok(false);
                }
                replace_item(&mut state.proxies, proxy, |item| item.id == local_id);
                record_revision(state, cfg, meta);
                Ok(true)
            })
        }
        ResourceKind::Extension => {
            let parent = ctx.data_dir.clone();
            let id = local_id.to_string();
            let extension =
                tokio::task::spawn_blocking(move || stage_extension(&parent, &id, &payload))
                    .await
                    .map_err(|e| format!("解包团队扩展失败：{e}"))??;
            let staged_dir = PathBuf::from(&extension.path);
            let mut previous_path: Option<String> = None;
            let result = ctx.change(|state| {
                if skip_or_conflict(state, cfg, meta)? {
                    return Ok(false);
                }
                previous_path = state
                    .extensions
                    .iter()
                    .find(|item| item.id == local_id)
                    .map(|item| item.path.clone());
                replace_item(&mut state.extensions, extension, |item| item.id == local_id);
                record_revision(state, cfg, meta);
                Ok(true)
            });
            if !matches!(&result, Ok(true)) {
                let _ = fs::remove_dir_all(&staged_dir);
            } else if let Some(previous) = previous_path {
                remove_team_extension_dir(&ctx.data_dir, Path::new(&previous), &staged_dir);
            }
            result
        }
    }
}

pub(crate) fn is_shared_configuration(state: &PersistedState, id: &str) -> bool {
    state.team_resource_revisions.iter().any(|origin| {
        origin.kind == ResourceKind::Profile && canonical_local_id(&origin.resource_id) == id
    })
}

pub(crate) fn check_launch_dependencies(
    state: &PersistedState,
    profile: &Profile,
) -> Result<(), String> {
    if !is_shared_configuration(state, &profile.id) {
        return Ok(());
    }
    if profile
        .proxy_id
        .as_ref()
        .is_some_and(|id| !state.proxies.iter().any(|proxy| &proxy.id == id))
    {
        return Err("该团队环境绑定的代理尚未同步，请先同步团队资源".into());
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn team_sync_resources(
    ctx: tauri::State<'_, AppContext>,
) -> Result<SyncResult, String> {
    sync_resources_in(&ctx).await
}

type FailureMap = std::collections::HashMap<String, (u32, std::time::Instant)>;

fn sync_failures() -> &'static std::sync::Mutex<FailureMap> {
    static FAILURES: std::sync::OnceLock<std::sync::Mutex<FailureMap>> = std::sync::OnceLock::new();
    FAILURES.get_or_init(Default::default)
}

fn sync_failure_blocked(key: &str) -> bool {
    sync_failures().lock().is_ok_and(|map| {
        map.get(key)
            .is_some_and(|(count, at)| *count >= 3 && at.elapsed() < std::time::Duration::from_secs(600))
    })
}

fn sync_failure_record(key: &str) {
    if let Ok(mut map) = sync_failures().lock() {
        let entry = map.entry(key.to_string()).or_insert((0, std::time::Instant::now()));
        if entry.1.elapsed() >= std::time::Duration::from_secs(600) {
            entry.0 = 0;
        }
        entry.0 += 1;
        entry.1 = std::time::Instant::now();
    }
}

fn sync_failure_clear(key: &str) {
    if let Ok(mut map) = sync_failures().lock() {
        map.remove(key);
    }
}

pub(super) async fn sync_resources_in(ctx: &AppContext) -> Result<SyncResult, String> {
    let cfg = config(ctx)?;
    require_login(&cfg)?;
    let cfg = devices::sync_device_key(ctx, &cfg).await?;
    let key = devices::team_key(&cfg).map_err(|error| {
        if cfg.vault_key_base64.trim().is_empty() {
            "请先申请本机设备授权，管理员批准后即可同步".into()
        } else {
            error
        }
    })?;
    let client = http_for_cfg(&cfg, 120)?;
    let mut resources = list_resources(&client, &cfg).await?;
    resources.sort_by_key(|meta| meta.kind == ResourceKind::Profile);
    let mut result = SyncResult {
        resources,
        imported: 0,
        skipped: 0,
        errors: Vec::new(),
    };
    for meta in &result.resources {
        let failure_key = format!(
            "{}|{}|{}|{}",
            cfg.server_url,
            meta.kind.as_str(),
            meta.resource_id,
            meta.revision
        );
        if sync_failure_blocked(&failure_key) {
            // 同一版本连续失败 3 次后退避 10 分钟，避免每 30 秒重复下载同一份密文。
            result.skipped += 1;
            continue;
        }
        let outcome = async {
            if ctx.read(|state| skip_or_conflict(state, &cfg, meta))? {
                return Ok::<bool, String>(false);
            }
            let bytes = fetch_payload(&client, &cfg, &key, meta).await?;
            apply_resource(ctx, &cfg, meta, bytes).await
        }
        .await;
        match outcome {
            Ok(true) => {
                sync_failure_clear(&failure_key);
                result.imported += 1
            }
            Ok(false) => {
                sync_failure_clear(&failure_key);
                result.skipped += 1
            }
            Err(error) => {
                sync_failure_record(&failure_key);
                result.errors.push(format!(
                    "{} {}：{error}",
                    meta.kind.as_str(),
                    meta.resource_id
                ))
            }
        }
    }
    ctx.read(|state| active_session(state, &cfg))?;
    let _ = sweep_team_extension_orphans(ctx).await;
    Ok(result)
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchSelection {
    kind: ResourceKind,
    resource_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchRow {
    #[serde(flatten)]
    item: BatchSelection,
    name: String,
    selected: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchResult {
    published: Vec<ResourceMeta>,
    errors: Vec<String>,
}

fn batch_rows(state: &PersistedState, catalog: &[ResourceMeta], group: &str) -> Vec<BatchRow> {
    let assigned_group = |kind, id: &str| {
        catalog
            .iter()
            .find(|meta| meta.kind == kind && meta.resource_id == id)
            .map(|meta| meta.group.as_str())
    };
    let group_profiles: Vec<_> = state
        .profiles
        .iter()
        .filter(|profile| {
            assigned_group(ResourceKind::Profile, &profile.id).unwrap_or(profile.group.as_str())
                == group
        })
        .collect();
    let mut rows = Vec::new();
    for proxy in &state.proxies {
        let assigned = assigned_group(ResourceKind::Proxy, &proxy.id);
        if assigned.is_none_or(|assigned| assigned == group) {
            let bound = group_profiles
                .iter()
                .any(|profile| profile.proxy_id.as_deref() == Some(proxy.id.as_str()));
            rows.push(BatchRow {
                item: BatchSelection {
                    kind: ResourceKind::Proxy,
                    resource_id: proxy.id.clone(),
                },
                name: proxy.label.clone(),
                selected: assigned.is_some() || bound,
            });
        }
    }
    for extension in &state.extensions {
        let assigned = assigned_group(ResourceKind::Extension, &extension.id);
        if assigned.is_none_or(|assigned| assigned == group) {
            let bound = group_profiles
                .iter()
                .any(|profile| profile.extension_ids.contains(&extension.id));
            rows.push(BatchRow {
                item: BatchSelection {
                    kind: ResourceKind::Extension,
                    resource_id: extension.id.clone(),
                },
                name: extension.name.clone(),
                selected: assigned.is_some()
                    || bound
                    || extension.scope.strip_prefix("GROUP:") == Some(group),
            });
        }
    }
    rows.extend(group_profiles.into_iter().map(|profile| BatchRow {
        item: BatchSelection {
            kind: ResourceKind::Profile,
            resource_id: profile.id.clone(),
        },
        name: profile.name.clone(),
        selected: true,
    }));
    rows
}

async fn batch_preview(
    ctx: &AppContext,
    cfg: &TeamConfig,
    client: &Client,
    group: &str,
) -> Result<Vec<BatchRow>, String> {
    require_login(cfg)?;
    if !can_register_profile(&cfg.role) {
        return Err("仅 Owner 或 Admin 可以批量发布团队资源".into());
    }
    if !valid_group(group) {
        return Err("请选择具体的团队分组".into());
    }
    let catalog = list_resources(client, cfg).await?;
    ctx.read(|state| {
        active_session(state, cfg)?;
        Ok(batch_rows(state, &catalog, group))
    })
}

#[tauri::command]
pub(crate) async fn team_preview_batch(
    ctx: tauri::State<'_, AppContext>,
    group: String,
) -> Result<Vec<BatchRow>, String> {
    let cfg = config(&ctx)?;
    batch_preview(&ctx, &cfg, &http_for_cfg(&cfg, 20)?, group.trim()).await
}

async fn republish_group_in(
    ctx: &AppContext,
    group: String,
    selected: Vec<BatchSelection>,
) -> Result<BatchResult, String> {
    let cfg = config(ctx)?;
    devices::team_key(&cfg)?;
    let client = http_for_cfg(&cfg, 120)?;
    let group = group.trim();
    let rows = batch_preview(ctx, &cfg, &client, group).await?;
    let selected: HashSet<_> = selected.into_iter().collect();
    if selected.is_empty()
        || selected
            .iter()
            .any(|entry| !rows.iter().any(|row| &row.item == entry))
    {
        return Err("请选择预览中的资源，分组或本机列表变化后请重新预览".into());
    }
    let mut result = BatchResult {
        published: Vec::new(),
        errors: Vec::new(),
    };
    for row in rows.into_iter().filter(|row| selected.contains(&row.item)) {
        match publish_one(
            ctx,
            &cfg,
            &client,
            row.item.kind,
            &row.item.resource_id,
            group,
            Some(&result.published),
        )
        .await
        {
            Ok(meta) => result.published.push(meta),
            Err(error) => result.errors.push(format!("{}：{error}", row.name)),
        }
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn team_republish_group(
    ctx: tauri::State<'_, AppContext>,
    group: String,
    selected: Vec<BatchSelection>,
) -> Result<BatchResult, String> {
    republish_group_in(&ctx, group, selected).await
}
