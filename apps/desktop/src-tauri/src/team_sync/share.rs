//! Share local profiles into the team directory.

use std::collections::HashSet;
use std::path::Path;

use super::crypto::decode_key;
use super::http::{fetch_locks, fetch_profiles, http_for_cfg, TeamRequestError};
use super::metadata::register_profile_metadata;
use super::resources;
use super::snapshot::{push_profile_snapshot_outcome, PushSnapshotOutcome};
use super::{
    build_status, config, ensure_can_register_profile_async, ensure_vault_key_for_admin,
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
    let mut cfg = ensure_can_register_profile_async(ctx, "仅 Owner 或 Admin 可以共享环境到团队").await?;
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

    ensure_vault_key_for_admin(ctx, &mut cfg)?;
    crate::reap_and_finalize_sessions(ctx).await;
    let running = crate::launcher::list_running_sessions(&ctx.sessions).await;

    let client = http_for_cfg(&cfg, 120)?;
    let mut catalog = resources::list_resources(&client, &cfg).await?;
    let mut published_deps: HashSet<(resources::ResourceKind, String)> = HashSet::new();
    let mut profiles_shared = 0usize;
    let mut proxies_shared = 0usize;
    let mut extensions_shared = 0usize;
    let mut skipped = Vec::new();
    let mut errors = Vec::new();

    for profile_id in profile_ids {
        let prepared = ctx.change(|state| {
            let Some(pos) = state.profiles.iter().position(|p| p.id == profile_id) else {
                return Err(format!("找不到环境: {profile_id}"));
            };
            let existing = state.profiles[pos].clone();
            let profile_name = existing.name.clone();
            let target_group = group_override
                .clone()
                .or_else(|| {
                    let g = existing.group.trim();
                    if g.is_empty() || g == "*" {
                        None
                    } else {
                        Some(g.to_string())
                    }
                })
                .unwrap_or_else(|| "default".to_string());
            let (ext_ids_out, ext_warnings) =
                collect_applicable_extension_ids(&existing, &target_group, &state.extensions);
            let proxy_id_out = existing.proxy_id.clone();

            let profile = &mut state.profiles[pos];
            profile.group = target_group.clone();
            profile.extension_ids = ext_ids_out.clone();
            if !state.groups.iter().any(|g| g == &target_group) {
                state.groups.push(target_group.clone());
                state.groups.sort();
            }
            resources::clear_profile_template_revision(state, &cfg.server_url, &profile_id);
            Ok((profile_name, target_group, proxy_id_out, ext_ids_out, ext_warnings))
        });

        let (profile_name, target_group, proxy_id_opt, ext_ids, ext_warnings) = match prepared {
            Ok(v) => v,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        skipped.extend(ext_warnings);

        let mut dep_failed = false;
        if let Some(ref proxy_id) = proxy_id_opt {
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

        if dep_failed {
            continue;
        }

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
                Ok(PushSnapshotOutcome::Full(msg)) => {
                    profiles_shared += 1;
                    if msg.contains("尚未启动") {
                        skipped.push(format!(
                            "环境「{profile_name}」已共享完整配置（尚无本地会话目录，启动并关闭一次后自动上传 Cookie/历史快照）"
                        ));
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
