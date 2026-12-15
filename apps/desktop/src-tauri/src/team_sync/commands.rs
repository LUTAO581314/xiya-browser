//! Tauri commands. Behavior lives in the sibling modules; these wrappers keep the IPC names stable.

use super::http::*;
use super::crypto::*;
use super::lease::*;
use super::metadata::*;
use super::snapshot::*;
use super::share::team_share_profiles_in;
use super::*;

#[tauri::command]
pub(crate) async fn team_share_profiles(
    ctx: tauri::State<'_, AppContext>,
    profile_ids: Vec<String>,
    group: Option<String>,
) -> Result<TeamShareResult, String> {
    team_share_profiles_in(&ctx, profile_ids, group).await
}

// ---------------------------------------------------------------------------
// 命令：状态 / 认证 / 密钥 / 同步目录
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn get_team_status(ctx: tauri::State<'_, AppContext>) -> Result<TeamStatus, String> {
    let _ = refresh_self_from_server(&ctx).await;
    let mut cfg = config(&ctx)?;
    if cfg.device_name.trim().is_empty() {
        cfg.device_name = default_device_name();
        let _ = ctx.change(|state| {
            if state.team.device_name.trim().is_empty() {
                state.team.device_name = cfg.device_name.clone();
            }
            Ok(())
        });
    }
    if require_login(&cfg).is_ok() {
        let result = probe_health(cfg.server_url.trim()).await;
        let _ = with_current_team_session(&ctx, &cfg, || match result {
            Ok(health) => ctx.team.set_health(Some(health)),
            Err(error) => ctx.team.set_error(format!("Team Server 不可达：{error}")),
        });
    }
    ctx.read(|state| Ok(build_status(&ctx, &state.team)))
}

/// 探测用户输入框中的 Team Server 地址，仅返回健康信息，不强制写入持久化配置。
#[tauri::command]
pub(crate) async fn team_probe_server(
    _ctx: tauri::State<'_, AppContext>,
    server_url: String,
) -> Result<Health, String> {
    let url = normalize_server_url(&server_url)?;
    probe_health(&url).await
}

#[tauri::command]
pub(crate) async fn team_bootstrap(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    server_url: String,
    username: String,
    password: String,
) -> Result<TeamStatus, String> {
    let server_url = normalize_server_url(&server_url)?;
    let username = username.trim().to_string();
    if username.is_empty() || password.is_empty() {
        return Err("用户名与密码不能为空".to_string());
    }
    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{server_url}/api/v1/auth/bootstrap"))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, server_url, username, auth)?;
    ctx.team.push_event("已完成 Team Server 首次初始化，当前为 owner");
    // 登录态变化后立刻同步反向中继：登录成功即开始外连。
    crate::relay::restart(&app);
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_login(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    server_url: String,
    username: String,
    password: String,
) -> Result<TeamStatus, String> {
    let server_url = normalize_server_url(&server_url)?;
    let username = username.trim().to_string();
    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{server_url}/api/v1/auth/login"))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, server_url, username, auth)?;
    ctx.team.push_event("已登录 Team Server");
    // 登录态变化后立刻同步反向中继：登录成功即开始外连。
    crate::relay::restart(&app);
    Ok(build_status(&ctx, &config(&ctx)?))
}

pub(crate) async fn prepare_logout(ctx: &AppContext) -> Result<(), String> {
    // Active team sessions must be closed before their credentials are discarded.
    // For idle leases, persist an upload marker before dropping the in-memory lease.
    let leases: Vec<String> = {
        let inner = ctx.team.inner.lock().map_err(|_| "无法检查团队租约".to_string())?;
        inner.leases.keys().cloned().collect()
    };
    let registered: std::collections::HashSet<String> = ctx.team.snapshot().profiles
        .into_iter().map(|profile| profile.profile_id).collect();
    {
        let sessions = ctx.sessions.sessions.lock().await;
        if sessions.keys().any(|id| leases.contains(id) || registered.contains(id)) {
            return Err("请先关闭团队浏览器环境并完成会话上传后再退出".to_string());
        }
    }
    for id in &leases {
        let dir = ctx.data_dir.join("profiles").join(id);
        if dir.is_dir() {
            std::fs::write(snapshot_pending_path(&dir), b"pending")
                .map_err(|error| format!("无法保留待上传会话：{error}"))?;
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn team_logout(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
) -> Result<TeamStatus, String> {
    let _lifecycle = ctx.profile_lifecycle.lock().await;
    prepare_logout(&ctx).await?;
    let previous = ctx.change(|state| {
        let cfg = &mut state.team;
        let previous = cfg.clone();
        cfg.enabled = false;
        cfg.session_token.clear();
        cfg.username.clear();
        cfg.user_id.clear();
        cfg.role.clear();
        cfg.allowed_groups.clear();
        Ok(previous)
    })?;
    ctx.team.reset();
    ctx.team.push_event("已退出团队模式，回到单机模式");
    // 登出后立即断开反向中继，避免使用失效 Token 继续重连。
    crate::relay::restart(&app);
    if require_login(&previous).is_ok() {
        if let Ok(client) = http_for_cfg(&previous, 3) {
            let _ = client
                .post(format!("{}/api/v1/auth/logout", base_url(&previous.server_url)))
                .header("authorization", auth_header(&previous))
                .send()
                .await;
        }
    }
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_generate_vault_key(ctx: tauri::State<'_, AppContext>) -> Result<String, String> {
    let mut cfg = config(&ctx)?;
    if cfg.enabled {
        cfg = ensure_can_register_profile_async(&ctx, "仅 Owner 或 Admin 可以生成新的团队密钥").await?;
    }
    let key = generate_vault_key();
    cfg.vault_key_base64 = key.clone();
    cfg.vault_key_server_url = cfg.server_url.clone();
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已生成新的 Team Vault Key（仅保存在本机）");
    Ok(key)
}

#[tauri::command]
pub(crate) async fn team_set_vault_key(
    ctx: tauri::State<'_, AppContext>,
    vault_key: String,
) -> Result<TeamStatus, String> {
    let trimmed = vault_key.trim().to_string();
    decode_key(&trimmed)?;
    let mut cfg = config(&ctx)?;
    cfg.vault_key_base64 = trimmed;
    cfg.vault_key_server_url = cfg.server_url.clone();
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已导入 Team Vault Key");
    Ok(build_status(&ctx, &config(&ctx)?))
}

#[tauri::command]
pub(crate) async fn team_sync_pull(ctx: tauri::State<'_, AppContext>) -> Result<TeamStatus, String> {
    let _ = refresh_self_from_server(&ctx).await;
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let (profiles, locks) = tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg));
    let profiles = profiles?;
    let locks = locks?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_sync(profiles.clone(), locks.clone()))?;
    let running_ids: HashSet<String> = crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .into_iter()
        .map(|s| s.profile_id)
        .collect();
    let (merged, _diags) = merge_remote_metadata(&ctx, &cfg, &profiles, &running_ids);
    ctx.team.push_event(format!(
        "同步完成：{} 个团队环境（其中 {merged} 个配置已解密合并到本机），{} 个活跃独占锁",
        profiles.len(),
        locks.len()
    ));
    Ok(build_status(&ctx, &config(&ctx)?))
}

// ---------------------------------------------------------------------------
// 命令：成员 / 独占锁 / 审计日志
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn team_list_members(ctx: tauri::State<'_, AppContext>) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    fetch_members(&http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_create_member(
    ctx: tauri::State<'_, AppContext>,
    input: CreateMemberInput,
) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let resp = client
        .post(format!("{}/api/v1/members", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg))
        .json(&json!({
            "username": input.username,
            "password": input.password,
            "role": input.role,
            "allowedGroups": input.allowed_groups,
        }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    ensure_ok(resp).await?;
    ctx.team.push_event(format!("已创建成员「{}」", input.username));
    fetch_members(&client, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_update_member(
    ctx: tauri::State<'_, AppContext>,
    member_id: String,
    input: UpdateMemberInput,
) -> Result<Vec<TeamUser>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let resp = client
        .patch(format!("{}/api/v1/members/{member_id}", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg))
        .json(&input)
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    ensure_ok(resp).await?;
    ctx.team.push_event("已更新成员权限");
    fetch_members(&client, &cfg).await
}

#[tauri::command]
pub(crate) async fn team_list_locks(ctx: tauri::State<'_, AppContext>) -> Result<Vec<Lease>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let locks = fetch_locks(&http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?, &cfg).await?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_locks(locks.clone()))?;
    Ok(locks)
}

#[tauri::command]
pub(crate) async fn team_force_unlock(
    ctx: tauri::State<'_, AppContext>,
    profile_id: String,
) -> Result<Vec<Lease>, String> {
    let cfg = ensure_admin_role_async(&ctx, "只有 owner / admin 可以强制解锁").await?;
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    release_lock(&client, &cfg, &profile_id, "", true).await?;
    ctx.team.push_event(format!("已强制解锁环境 {profile_id}"));
    let locks = fetch_locks(&client, &cfg).await?;
    with_current_team_session(&ctx, &cfg, || ctx.team.set_locks(locks.clone()))?;
    Ok(locks)
}

#[tauri::command]
pub(crate) async fn team_list_audit_logs(
    ctx: tauri::State<'_, AppContext>,
    action: Option<String>,
    target_id: Option<String>,
    actor: Option<String>,
    limit: Option<u32>,
) -> Result<Vec<AuditLog>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let mut request = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?
        .get(format!("{}/api/v1/audit-logs", base_url(&cfg.server_url)))
        .header("authorization", auth_header(&cfg));
    if let Some(action) = action.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("action", action.trim().to_string())]);
    }
    if let Some(target_id) = target_id.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("targetId", target_id.trim().to_string())]);
    }
    if let Some(actor) = actor.filter(|value| !value.trim().is_empty()) {
        request = request.query(&[("actor", actor.trim().to_string())]);
    }
    request = request.query(&[("limit", limit.unwrap_or(100).clamp(1, 500).to_string())]);
    let resp = request
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let response: AuditLogsResponse = decode(resp).await?;
    Ok(response.logs.into_iter().map(AuditLog::from).collect())
}

// ---------------------------------------------------------------------------
// 命令：快照推送
// ---------------------------------------------------------------------------

#[tauri::command]
pub(crate) async fn team_push_profile(
    ctx: tauri::State<'_, AppContext>,
    profile_id: String,
) -> Result<String, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    push_profile_snapshot(&ctx, &cfg, &profile_id).await
}

#[tauri::command]
pub(crate) async fn team_create_invite_code(
    ctx: tauri::State<'_, AppContext>,
    username: Option<String>,
    password: Option<String>,
    server_url_override: Option<String>,
) -> Result<TeamInviteBundle, String> {
    let mut cfg = ensure_can_register_profile_async(&ctx, "仅 Owner 或 Admin 可以生成团队接入码").await?;
    ensure_vault_key_for_admin(&ctx, &mut cfg)?;

    let resolved_server_url = if let Some(override_url) = server_url_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        normalize_server_url(&override_url)?
    } else if is_localhost_url(&cfg.server_url) {
        let local_cfg = ctx.read(|state| Ok(state.local_team_server.clone()))?;
        let local_status = ctx.local_team_server.status(&ctx.data_dir, &local_cfg);
        local_status
            .lan_urls
            .into_iter()
            .next()
            .unwrap_or_else(|| cfg.server_url.clone())
    } else {
        cfg.server_url.clone()
    };

    let target_username = username
        .map(|u| u.trim().to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| cfg.username.clone());
    let target_password = password.unwrap_or_default();
    let has_password = !target_password.is_empty();

    let payload = InvitePayload {
        server_url: resolved_server_url.clone(),
        username: target_username.clone(),
        password: target_password.clone(),
        vault_key: cfg.vault_key_base64.trim().to_string(),
    };
    let invite_code = encode_invite_code(&payload)?;
    let mut lines = vec![
        "【Xiya Browser 团队接入邀请】".to_string(),
        format!("服务器：{resolved_server_url}"),
        format!("账号：{target_username}"),
    ];
    if has_password {
        lines.push(format!("密码：{target_password}"));
    } else {
        lines.push("密码：请联系管理员单独获取".to_string());
    }
    lines.push(format!("接入码：{invite_code}"));
    lines.push("复制整段消息 → 打开 Xiya Browser「团队管理」→ 一键粘贴即可加入并同步全部环境".to_string());

    Ok(TeamInviteBundle {
        invite_code,
        server_url: resolved_server_url,
        username: target_username,
        has_password,
        message_text: lines.join("\n"),
    })
}

#[tauri::command]
pub(crate) async fn team_accept_invite_code(
    app: tauri::AppHandle,
    ctx: tauri::State<'_, AppContext>,
    invite_code: String,
    username_override: Option<String>,
    password_override: Option<String>,
) -> Result<TeamSyncAllResult, String> {
    let payload = parse_invite_code(&invite_code)?;
    let username = username_override
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| payload.username.trim().to_string());
    let password = password_override
        .filter(|s| !s.is_empty())
        .unwrap_or(payload.password);
    if username.is_empty() {
        return Err("接入码未包含账号，请填写成员账号".to_string());
    }
    if password.is_empty() {
        return Err("接入码未包含密码，请填写成员密码".to_string());
    }

    let device_name = config(&ctx)
        .ok()
        .map(|c| c.device_name)
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(default_device_name);
    let resp = http_with_device(&payload.server_url, DEFAULT_TIMEOUT_SECS, &device_name)?
        .post(format!("{}/api/v1/auth/login", payload.server_url))
        .json(&json!({ "username": username.clone(), "password": password }))
        .send()
        .await
        .map_err(|error| format!("连接 Team Server 失败：{error}"))?;
    let auth: AuthResponse = decode(resp).await?;
    apply_auth(&ctx, payload.server_url.clone(), username, auth)?;
    let mut cfg = config(&ctx)?;
    cfg.vault_key_base64 = payload.vault_key.trim().to_string();
    cfg.vault_key_server_url = payload.server_url;
    save_config(&ctx, cfg)?;
    ctx.team.push_event("已通过团队接入码登录并配置密钥");
    crate::relay::restart(&app);
    team_sync_all_in(&ctx).await
}

#[tauri::command]
pub(crate) async fn team_unshare_resource(
    ctx: tauri::State<'_, AppContext>,
    kind: String,
    resource_id: String,
) -> Result<(), String> {
    let cfg = ensure_admin_role_async(&ctx, "仅 Owner 或 Admin 可以取消团队共享").await?;
    let kind_trimmed = kind.trim();
    let id_trimmed = resource_id.trim();
    if id_trimmed.is_empty() {
        return Err("资源 ID 不能为空".into());
    }
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    if kind_trimmed == "stateful_profile" {
        let resp = client
            .delete(format!(
                "{}/api/v1/sync/profiles/{id_trimmed}",
                base_url(&cfg.server_url)
            ))
            .header("authorization", auth_header(&cfg))
            .send()
            .await
            .map_err(|error| format!("取消共享环境失败：{error}"))?;
        ensure_ok(resp).await?;
        ctx.team.forget_lease(id_trimmed);
        if let Ok((profiles, locks)) =
            tokio::join!(fetch_profiles(&client, &cfg), fetch_locks(&client, &cfg)).pipe_or_split()
        {
            let _ = with_current_team_session(&ctx, &cfg, || ctx.team.set_sync(profiles, locks));
        }
        ctx.team.push_event(format!("已取消共享团队环境 {id_trimmed}"));
        Ok(())
    } else if matches!(kind_trimmed, "profile" | "proxy" | "extension") {
        let resp = client
            .delete(format!(
                "{}/api/v1/sync/resources/{kind_trimmed}/{id_trimmed}",
                base_url(&cfg.server_url)
            ))
            .header("authorization", auth_header(&cfg))
            .send()
            .await
            .map_err(|error| format!("取消共享团队资源失败：{error}"))?;
        ensure_ok(resp).await?;
        let _ = ctx.change(|state| {
            resources::remove_resource_revision(state, &cfg.server_url, kind_trimmed, id_trimmed);
            Ok(())
        });
        ctx.team
            .push_event(format!("已从团队目录取消共享 {kind_trimmed} {id_trimmed}"));
        Ok(())
    } else {
        Err(format!("不支持的团队资源类型：{kind_trimmed}"))
    }
}

#[tauri::command]
pub(crate) async fn team_sync_all(
    ctx: tauri::State<'_, AppContext>,
) -> Result<TeamSyncAllResult, String> {
    team_sync_all_in(&ctx).await
}

// ---------------------------------------------------------------------------
// 待处理会话冲突：本机有未上传成功的团队会话时，由用户明确选择保留哪一份。
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotConflictItem {
    profile_id: String,
    profile_name: String,
    /// `conflict`：云端已有更新版本；`pending`：只是尚未上传成功。
    kind: String,
    local_revision: u64,
    remote_revision: u64,
    remote_updated_by: String,
    remote_updated_at: String,
}

fn pending_dirs(ctx: &AppContext) -> Vec<(String, String)> {
    ctx.read(|state| {
        Ok(state
            .profiles
            .iter()
            .filter(|profile| {
                has_pending_snapshot(&ctx.data_dir.join("profiles").join(&profile.id))
            })
            .map(|profile| (profile.id.clone(), profile.name.clone()))
            .collect::<Vec<_>>())
    })
    .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn team_snapshot_conflicts(
    ctx: tauri::State<'_, AppContext>,
) -> Result<Vec<SnapshotConflictItem>, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    let items = pending_dirs(&ctx);
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
    let remote = fetch_profiles(&client, &cfg).await.unwrap_or_default();
    Ok(items
        .into_iter()
        .map(|(profile_id, profile_name)| {
            let dir = ctx.data_dir.join("profiles").join(&profile_id);
            let local_revision = applied_snapshot_revision(&dir).unwrap_or(0);
            let remote_revision = remote
                .iter()
                .find(|meta| meta.profile_id == profile_id)
                .map(|meta| meta.snapshot_revision)
                .unwrap_or(0);
            let (remote_updated_by, remote_updated_at) = remote
                .iter()
                .find(|meta| meta.profile_id == profile_id)
                .map(|meta| (meta.updated_by.clone(), meta.updated_at.clone()))
                .unwrap_or_default();
            let kind = if is_snapshot_conflict_marked(&dir) || local_revision != remote_revision {
                "conflict"
            } else {
                "pending"
            };
            SnapshotConflictItem {
                profile_id,
                profile_name,
                kind: kind.to_string(),
                local_revision,
                remote_revision,
                remote_updated_by,
                remote_updated_at,
            }
        })
        .collect())
}

/// `strategy`：`use_team` 先把本地会话改名备份，再在下次启动时下载云端版本；
/// `keep_local` 以本地会话覆盖云端（云端更新的内容会丢失）。
#[tauri::command]
pub(crate) async fn team_resolve_snapshot_conflict(
    ctx: tauri::State<'_, AppContext>,
    profile_id: String,
    strategy: String,
) -> Result<String, String> {
    let cfg = config(&ctx)?;
    require_login(&cfg)?;
    if crate::launcher::list_running_sessions(&ctx.sessions)
        .await
        .iter()
        .any(|session| session.profile_id == profile_id)
    {
        return Err("环境正在运行，请先关闭浏览器再处理会话冲突".into());
    }
    let dir = ctx.data_dir.join("profiles").join(&profile_id);
    if !has_pending_snapshot(&dir) {
        return Err("该环境没有待处理的会话冲突".into());
    }
    match strategy.as_str() {
        "use_team" => {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let backup_root = ctx.data_dir.join("conflict-backups");
            std::fs::create_dir_all(&backup_root).map_err(|e| format!("创建备份目录失败：{e}"))?;
            let backup = backup_root.join(format!("{profile_id}-{stamp}"));
            std::fs::rename(&dir, &backup).map_err(|e| format!("备份本地会话失败：{e}"))?;
            ctx.team.forget_lease(&profile_id);
            ctx.team.push_event(format!(
                "环境 {profile_id} 已改用云端会话，本地版本备份在 {}",
                backup.display()
            ));
            Ok(format!(
                "已改用云端版本。本地会话已备份到 {}，下次启动该环境会自动下载云端会话",
                backup.display()
            ))
        }
        "keep_local" => {
            let client = http_for_cfg(&cfg, DEFAULT_TIMEOUT_SECS)?;
            let remote = fetch_profiles(&client, &cfg)
                .await?
                .into_iter()
                .find(|meta| meta.profile_id == profile_id)
                .ok_or_else(|| "团队目录中找不到该环境".to_string())?;
            let previous = applied_snapshot_revision(&dir);
            record_applied_snapshot(&dir, remote.snapshot_revision);
            clear_snapshot_pending(&dir);
            match push_profile_snapshot(&ctx, &cfg, &profile_id).await {
                Ok(message) => Ok(format!("已用本地会话覆盖云端：{message}")),
                Err(error) => {
                    match previous {
                        Some(revision) => record_applied_snapshot(&dir, revision),
                        None => clear_applied_snapshot(&dir),
                    }
                    mark_snapshot_conflict(&dir);
                    Err(error)
                }
            }
        }
        _ => Err("未知的处理方式".into()),
    }
}
