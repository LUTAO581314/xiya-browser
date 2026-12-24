//! Role checks for cookie export, proxy management, and profile/resource publishing.

use super::{config, refresh_self_from_server, require_login, TeamConfig};
use crate::AppContext;

pub(crate) fn can_register_profile(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

pub(crate) fn is_team_admin(role: &str) -> bool {
    can_register_profile(role)
}

/// Roles that may publish their own profiles and profile/proxy resources.
pub(crate) fn can_upload_own(role: &str) -> bool {
    matches!(role, "owner" | "admin" | "operator")
}

pub(crate) fn has_allowed_group(cfg: &TeamConfig) -> bool {
    is_team_admin(&cfg.role) || !cfg.allowed_groups.is_empty()
}

pub(crate) fn group_allowed(cfg: &TeamConfig, group: &str) -> bool {
    if is_team_admin(&cfg.role) {
        return true;
    }
    if group.trim().is_empty() {
        return false;
    }
    cfg.allowed_groups
        .iter()
        .any(|entry| entry == "*" || entry == group)
}

pub(crate) fn team_action_error(code: &str, message: &str) -> String {
    serde_json::json!({ "code": code, "message": message }).to_string()
}

pub(crate) fn vault_key_missing_error(role: &str) -> String {
    if is_team_admin(role) {
        team_action_error("vault_key_missing", "团队尚未初始化加密密钥，请先由 Owner/Admin 初始化团队加密密钥")
    } else {
        team_action_error(
            "vault_key_missing",
            "当前账号尚未获得团队加密密钥，请联系 Owner/Admin 先初始化团队加密密钥或通过团队接入码/设备授权获取密钥",
        )
    }
}

/// 是否禁止导出 Cookie：operator 与 viewer 同样受限。
pub(crate) fn cookie_export_denied(role: &str) -> bool {
    matches!(role, "operator" | "viewer")
}

/// 是否禁止管理/修改代理配置：operator 与 viewer 同样受限。
pub(crate) fn proxy_manage_denied(role: &str) -> bool {
    matches!(role, "operator" | "viewer")
}

/// 团队模式下限制 operator 与 viewer 导出 Cookie（代理管理同样受限）。
pub(crate) fn ensure_cookie_export_allowed(ctx: &AppContext) -> Result<(), String> {
    let cfg = config(ctx)?;
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止导出 Cookie", cfg.role));
    }
    Ok(())
}


pub(crate) async fn ensure_cookie_export_allowed_async(ctx: &AppContext) -> Result<(), String> {
    let mut cfg = config(ctx)?;
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
    }
    if cfg.enabled && cookie_export_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止导出 Cookie", cfg.role));
    }
    Ok(())
}

pub(crate) async fn ensure_proxy_manage_allowed_async(ctx: &AppContext) -> Result<(), String> {
    let mut cfg = config(ctx)?;
    if cfg.enabled && proxy_manage_denied(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
    }
    if cfg.enabled && proxy_manage_denied(&cfg.role) {
        return Err(format!("当前团队角色为 {}，禁止管理或修改代理配置", cfg.role));
    }
    Ok(())
}

pub(crate) async fn ensure_admin_role_async(
    ctx: &AppContext,
    err_msg: &str,
) -> Result<TeamConfig, String> {
    let mut cfg = config(ctx)?;
    require_login(&cfg)?;
    if !can_register_profile(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
        require_login(&cfg)?;
    }
    if !can_register_profile(&cfg.role) {
        return Err(err_msg.to_string());
    }
    Ok(cfg)
}

pub(crate) async fn ensure_can_register_profile_async(
    ctx: &AppContext,
    err_msg: &str,
) -> Result<TeamConfig, String> {
    ensure_admin_role_async(ctx, err_msg).await
}

pub(crate) async fn ensure_can_upload_own_async(
    ctx: &AppContext,
    err_msg: &str,
) -> Result<TeamConfig, String> {
    let mut cfg = config(ctx)?;
    require_login(&cfg)?;
    if !can_upload_own(&cfg.role) {
        cfg = refresh_self_from_server(ctx).await?;
        require_login(&cfg)?;
    }
    if !can_upload_own(&cfg.role) {
        return Err(err_msg.to_string());
    }
    Ok(cfg)
}
