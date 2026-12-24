//! Share local profiles into the team directory.

use std::collections::HashSet;
use std::path::Path;

use super::crypto::decode_key;
use super::http::{fetch_locks, fetch_profiles, http_for_cfg, TeamRequestError};
use super::metadata::register_profile_metadata;
use super::resources;
use super::snapshot::{push_profile_snapshot_outcome, PushSnapshotOutcome};
use super::{
    build_status, config, ensure_can_upload_own_async, ensure_vault_key_for_publisher,
    group_allowed, has_allowed_group, is_team_admin, profile_owned_by, team_action_error,
    with_current_team_session, JoinResultsExt, TeamConfig, TeamShareResult,
};
use crate::models::Profile;
use crate::AppContext;

pub(super) fn collect_applicable_extension_ids(
    profile: &Profile,
    target_group: &str,
    all_extensions: &[crate::models::ExtensionItem],
) -> (Vec<String>, Vec<String>) {
    let mut ids = Vec::new();
    let mut warnings = Vec::new();
    let mut warned_ids = HashSet::new();
    let mut check_ext = |ext: &crate::models::ExtensionItem| {
        if ids.contains(&ext.id) {
            return;
        }
        if Path::new(&ext.path).join("manifest.json").is_file() {
            ids.push(ext.id.clone());
        } else if warned_ids.insert(ext.id.clone()) {
            warnings.push(format!(
                "已跳过扩展「{}」：本地目录或 manifest.json 不存在（{}）",
                ext.name, ext.path
            ));
        }
    };
    for id in &profile.extension_ids {
        if let Some(ext) = all_extensions.iter().find(|ext| &ext.id == id) {
            check_ext(ext);
        }
    }
    for ext in all_extensions {
        if !ext.enabled {
            continue;
        }
        let matches_scope = ext.scope.eq_ignore_ascii_case("ALL")
            || ext
                .scope
                .strip_prefix("GROUP:")
                .is_some_and(|g| !target_group.is_empty() && g == target_group)
            || (!profile.platform.is_empty()
                && !ext.scope.eq_ignore_ascii_case("MANUAL")
                && ext.scope.eq_ignore_ascii_case(&profile.platform));
        if matches_scope {
            check_ext(ext);
        }
    }
    (ids, warnings)
}

/// Publish a proxy or extension once per share batch. `Ok(true)` means it was uploaded now.
async fn publish_new_dependency(
    ctx: &AppContext,
    cfg: &TeamConfig,
    client: &reqwest::Client,
    catalog: &mut Vec<resources::ResourceMeta>,
    published: &mut HashSet<(resources::ResourceKind, String)>,
    kind: resources::ResourceKind,
    local_id: &str,
    group: &str,
) -> Result<bool, String> {
    let scoped_id = resources::scoped_resource_id(local_id, group, catalog, kind);
    if published.contains(&(kind, scoped_id.clone())) {
        return Ok(false);
    }
    let meta =
        resources::publish_scoped_resource(ctx, cfg, client, kind, &scoped_id, group).await?;
    published.insert((kind, scoped_id));
    if let Some(slot) = catalog
        .iter_mut()
        .find(|item| item.kind == meta.kind && item.resource_id == meta.resource_id)
    {
        *slot = meta;
    } else {
        catalog.push(meta);
    }
    Ok(true)
}

pub(crate) async fn team_share_profiles_in(
    ctx: &AppContext,
    profile_ids: Vec<String>,
    group: Option<String>,
) -> Result<TeamShareResult, String> {
    let mut cfg = ensure_can_upload_own_async(ctx, "当前团队角色无权共享环境到团队").await?;
    if profile_ids.is_empty() {
        return Err("请至少选择一个要共享的环境".into());
    }
    let group_override = group
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty());
    if let Some(ref g) = group_override {
        if g == "*" || g.len() > 128 || g.chars().any(char::is_control) {
            return Err("目标分组名称无效（不能为 * 或包含控制字符）".into());
        }
    }
    ensure_vault_key_for_publisher(ctx, &mut cfg)?;
    let is_admin = is_team_admin(&cfg.role);
    if !is_admin {
        if !has_allowed_group(&cfg) {
            return Err(team_action_error(
                "group_not_allowed",
                "当前账号未授权任何团队分组，请联系管理员分配分组",
            ));
        }
        if let Some(ref g) = group_override {
            if !group_allowed(&cfg, g) {
                return Err(team_action_error(
                    "group_not_allowed",
                    "无权上传到未授权分组",
                ));
            }
        }
    }

    crate::reap_and_finalize_sessions(ctx).await;
    let running = crate::launcher::list_running_sessions(&ctx.sessions).await;

    let client = http_for_cfg(&cfg, 120)?;
    let mut catalog = resources::list_resources(&client, &cfg).await?;
    let known_profiles = if is_admin {
        Vec::new()
    } else {
        let profiles = fetch_profiles(&client, &cfg).await?;
        let _ = with_current_team_session(ctx, &cfg, || {
            ctx.team
                .set_sync(profiles.clone(), ctx.team.snapshot().locks)
        });
        profiles
    };
    let mut published_deps: HashSet<(resources::ResourceKind, String)> = HashSet::new();
    let mut profiles_shared = 0usize;
    let mut proxies_shared = 0usize;
    let mut extensions_shared = 0usize;
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for profile_id in profile_ids {
        let local = match ctx.read(|state| {
            state
                .profiles
                .iter()
                .find(|p| p.id == profile_id)
                .cloned()
                .ok_or_else(|| format!("找不到环境: {profile_id}"))
        }) {
            Ok(profile) => profile,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let profile_name = local.name.clone();
        let target_group = group_override
            .clone()
            .or_else(|| {
                let g = local.group.trim();
                if g.is_empty() || g == "*" {
                    None
                } else {
                    Some(g.to_string())
                }
            })
            .unwrap_or_else(|| "default".to_string());
        let known = known_profiles
            .iter()
            .find(|meta| meta.profile_id == profile_id)
            .cloned();
        let owns_profile = is_admin || profile_owned_by(&cfg, known.as_ref());
        if !owns_profile {
            // 他人创建的环境：不修改本地配置、不发布依赖、不覆盖元数据，仅回传最新快照。
            if running.iter().any(|session| session.profile_id == profile_id) {
                skipped.push(format!(
                    "环境「{}」由他人创建且正在运行，未修改团队配置；关闭浏览器后将回传最新快照",
                    profile_name
                ));
                continue;
            }
            match push_profile_snapshot_outcome(ctx, &cfg, &profile_id).await {
                Ok(PushSnapshotOutcome::Full { message, .. }) => {
                    profiles_shared += 1;
                    skipped.push(format!(
                        "环境「{}」已回传最新快照（未修改他人环境配置）：{message}",
                        profile_name
                    ));
                }
                Ok(PushSnapshotOutcome::UploadedWithWarning { warning }) => {
                    profiles_shared += 1;
                    errors.push(warning);
                }
                Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning }) => {
                    profiles_shared += 1;
                    errors.push(warning);
                }
                Err(err) => errors.push(format!("环境「{profile_name}」快照回传失败：{err}")),
            }
            continue;
        }
        if !is_admin && !group_allowed(&cfg, &target_group) {
            errors.push(format!(
                "环境「{profile_name}」共享失败：{}",
                team_action_error("group_not_allowed", "无权上传到未授权分组")
            ));
            continue;
        }
        let all_extensions = match ctx.read(|state| Ok(state.extensions.clone())) {
            Ok(extensions) => extensions,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let (mut ext_ids_out, ext_warnings) =
            collect_applicable_extension_ids(&local, &target_group, &all_extensions);
        let mut ext_warnings = ext_warnings;
        if !is_admin {
            let mut allowed_ext_ids = Vec::new();
            for ext_id in ext_ids_out {
                let scoped = resources::scoped_resource_id(
                    &ext_id,
                    &target_group,
                    &catalog,
                    resources::ResourceKind::Extension,
                );
                let already_shared = catalog.iter().any(|meta| {
                    meta.kind == resources::ResourceKind::Extension
                        && meta.resource_id == scoped
                        && meta.group == target_group
                });
                if already_shared {
                    allowed_ext_ids.push(ext_id);
                } else {
                    let ext_name = all_extensions
                        .iter()
                        .find(|ext| ext.id == ext_id)
                        .map(|ext| ext.name.clone())
                        .unwrap_or_else(|| ext_id.clone());
                    ext_warnings.push(format!(
                        "已跳过扩展「{ext_name}」：扩展需由 Owner/Admin 统一共享到团队"
                    ));
                }
            }
            ext_ids_out = allowed_ext_ids;
        }
        let prepared = ctx.change(|state| {
            let Some(pos) = state.profiles.iter().position(|p| p.id == profile_id) else {
                return Err(format!("找不到环境: {profile_id}"));
            };
            let profile = &mut state.profiles[pos];
            let proxy_id = profile.proxy_id.clone();
            profile.group = target_group.clone();
            profile.extension_ids = ext_ids_out.clone();
            if !state.groups.iter().any(|g| g == &target_group) {
                state.groups.push(target_group.clone());
                state.groups.sort();
            }
            resources::clear_profile_template_revision(state, &cfg.server_url, &profile_id);
            Ok(proxy_id)
        });
        let proxy_id_opt = match prepared {
            Ok(proxy_id) => proxy_id,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let ext_ids = ext_ids_out;
        skipped.extend(ext_warnings);

        let mut dep_failed = false;
        if let Some(ref proxy_id) = proxy_id_opt {
            let already_shared = catalog.iter().any(|meta| {
                meta.kind == resources::ResourceKind::Proxy
                    && resources::canonical_local_id(&meta.resource_id) == proxy_id
                    && meta.group == target_group
            });
            if is_admin || !already_shared {
                match publish_new_dependency(
                    ctx,
                    &cfg,
                    &client,
                    &mut catalog,
                    &mut published_deps,
                    resources::ResourceKind::Proxy,
                    proxy_id,
                    &target_group,
                )
                .await
                {
                    Ok(true) => proxies_shared += 1,
                    Ok(false) => {}
                    Err(err) => {
                        errors.push(format!("环境「{profile_name}」依赖代理发布失败：{err}"));
                        dep_failed = true;
                    }
                }
            }
        }

        if dep_failed {
            continue;
        }

        if is_admin {
            for ext_id in &ext_ids {
                match publish_new_dependency(
                    ctx,
                    &cfg,
                    &client,
                    &mut catalog,
                    &mut published_deps,
                    resources::ResourceKind::Extension,
                    ext_id,
                    &target_group,
                )
                .await
                {
                    Ok(true) => extensions_shared += 1,
                    Ok(false) => {}
                    Err(err) => {
                        let mut msg = format!("环境「{profile_name}」依赖扩展发布失败：{err}");
                        if TeamRequestError::text_is_payload_too_large(&err) {
                            msg.push_str("（检测到服务端 Nginx/反代限制上传大小 HTTP 413，请在 Nginx 配置中添加 client_max_body_size 128m;，已继续共享环境与代理）");
                        }
                        errors.push(msg);
                    }
                }
            }
        }

        if let Some(running_sess) = running.iter().find(|s| s.profile_id == profile_id) {
            let key = match decode_key(&cfg.vault_key_base64) {
                Ok(key) => key,
                Err(err) => {
                    errors.push(format!("环境「{profile_name}」共享失败：{err}"));
                    continue;
                }
            };
            let mut live_profile = match ctx.read(|state| {
                state
                    .profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .cloned()
                    .ok_or_else(|| format!("找不到环境: {profile_id}"))
            }) {
                Ok(p) => p,
                Err(err) => {
                    errors.push(err);
                    continue;
                }
            };
            if running_sess.mode.eq_ignore_ascii_case("agent") {
                if let Some(port) = running_sess.cdp_port {
                    if let Ok(cookies_json) = crate::cdp::export_cookies(port).await {
                        if !cookies_json.trim().is_empty()
                            && crate::cdp::count_exported_cookies(&cookies_json) > 0
                        {
                            live_profile.cookies = cookies_json;
                        }
                    }
                }
            }
            if let Ok(server_profiles) = fetch_profiles(&client, &cfg).await {
                let _ = with_current_team_session(ctx, &cfg, || {
                    ctx.team.set_sync(server_profiles, ctx.team.snapshot().locks)
                });
            }
            let known = ctx
                .team
                .snapshot()
                .profiles
                .into_iter()
                .find(|meta| meta.profile_id == profile_id);
            match register_profile_metadata(
                ctx,
                &client,
                &cfg,
                &key,
                &live_profile,
                known.as_ref(),
            )
            .await
            {
                Ok(_) => {
                    profiles_shared += 1;
                    skipped.push(format!(
                        "环境「{profile_name}」正在运行，已即时共享环境配置与 Cookie；完整磁盘历史快照将在关闭浏览器后自动上传"
                    ));
                }
                Err(err) => errors.push(format!("环境「{profile_name}」共享失败：{err}")),
            }
        } else {
            match push_profile_snapshot_outcome(ctx, &cfg, &profile_id).await {
                Ok(PushSnapshotOutcome::Full {
                    message: msg,
                    metadata_only,
                }) => {
                    profiles_shared += 1;
                    if metadata_only {
                        skipped.push(format!(
                            "环境「{profile_name}」已共享完整配置（尚无本地会话目录，启动并关闭一次后自动上传 Cookie/历史快照）"
                        ));
                    } else {
                        let _ = msg;
                    }
                }
                Ok(PushSnapshotOutcome::UploadedWithWarning { warning }) => {
                    profiles_shared += 1;
                    errors.push(warning);
                }
                Ok(PushSnapshotOutcome::MetadataOnlyWithWarning { warning }) => {
                    profiles_shared += 1;
                    errors.push(warning);
                }
                Err(err) => errors.push(format!("环境「{profile_name}」共享失败：{err}")),
            }
        }
    }

    if let Ok((profiles, locks)) =
        tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg))
            .pipe_or_split()
    {
        let _ = with_current_team_session(ctx, &cfg, || ctx.team.set_sync(profiles, locks));
    }
    let latest_cfg = config(ctx)?;
    Ok(TeamShareResult {
        profiles_shared,
        proxies_shared,
        extensions_shared,
        skipped,
        errors,
        status: build_status(ctx, &latest_cfg),
    })
}
