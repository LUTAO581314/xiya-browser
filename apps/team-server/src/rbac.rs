use crate::auth::User;
use crate::error::AppError;

pub const ROLE_OWNER: &str = "owner";
pub const ROLE_ADMIN: &str = "admin";
pub const ROLE_OPERATOR: &str = "operator";
pub const ROLE_VIEWER: &str = "viewer";

pub fn is_valid_role(role: &str) -> bool {
    matches!(role, ROLE_OWNER | ROLE_ADMIN | ROLE_OPERATOR | ROLE_VIEWER)
}

pub fn is_owner(user: &User) -> bool {
    user.role == ROLE_OWNER
}

pub fn is_admin(user: &User) -> bool {
    matches!(user.role.as_str(), ROLE_OWNER | ROLE_ADMIN)
}

pub fn is_viewer(user: &User) -> bool {
    user.role == ROLE_VIEWER
}

pub fn require_admin(user: &User) -> Result<(), AppError> {
    if is_admin(user) {
        Ok(())
    } else {
        Err(AppError::forbidden("forbidden", "需要 owner 或 admin 权限"))
    }
}

/// Group visibility for profiles.
///
/// owner/admin see everything. For operator/viewer an empty `allowedGroups`
/// means nothing is visible, `"*"` means everything, otherwise membership.
pub fn can_view_group(user: &User, group: &str) -> bool {
    if is_admin(user) {
        return true;
    }
    if user.allowed_groups.is_empty() {
        return false;
    }
    if user.allowed_groups.iter().any(|entry| entry == "*") {
        return true;
    }
    user.allowed_groups.iter().any(|entry| entry == group)
}

/// Profile ids become file names (`blobs/<id>.bin`), so restrict them to a safe charset.
pub fn validate_profile_id(profile_id: &str) -> Result<(), AppError> {
    let valid_length = !profile_id.is_empty() && profile_id.len() <= 128;
    let valid_chars = profile_id
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if valid_length && valid_chars {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "invalid_profile_id",
            "档案 ID 只能包含字母、数字、- 和 _，且长度不超过 128",
        ))
    }
}
