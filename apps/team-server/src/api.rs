use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path as FsPath, PathBuf};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, patch, post, put};
use axum::{Json, Router};
use rusqlite::params_from_iter;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth::{self, AuthedUser, User};
use crate::config::{Config, MAX_METADATA_BYTES};
use crate::devices;
use crate::error::AppError;
use crate::locks::{self, AcquireOutcome, Lease};
use crate::rbac;
use crate::relay;
use crate::resources;
use crate::state::{self, AppState};
use crate::sync;
use crate::audit;

pub fn build_router(state: AppState) -> Router {
    let body_limit = state
        .config
        .max_snapshot_bytes
        .saturating_add(1024 * 1024)
        .max(2 * 1024 * 1024);

    Router::new()
        .route("/health", get(health))
        .route("/api/v1/auth/bootstrap", post(bootstrap))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/me", get(me))
        .route("/api/v1/members", get(list_members).post(create_member))
        .route("/api/v1/members/:id", patch(update_member))
        .route("/api/v1/team/devices", get(devices::list))
        .route(
            "/api/v1/team/devices/:id",
            get(devices::get_own).put(devices::request).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/v1/team/devices/:id/approval",
            put(devices::approve).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/v1/locks", get(list_locks))
        .route(
            "/api/v1/profiles/:id/lock",
            post(acquire_lock).delete(release_lock),
        )
        .route("/api/v1/profiles/:id/lock/heartbeat", post(lock_heartbeat))
        .route("/api/v1/sync/profiles", get(list_profiles))
        .route(
            "/api/v1/sync/profiles/:id",
            put(upsert_profile).delete(delete_profile),
        )
        .route(
            "/api/v1/sync/profiles/:id/snapshot",
            get(download_snapshot).put(upload_snapshot),
        )
        .route("/api/v1/sync/resources", get(resources::list))
        .route(
            "/api/v1/sync/resources/:kind/:id",
            get(resources::download).put(resources::upload),
        )
        .route("/api/v1/audit-logs", get(list_audit_logs))
        // Reverse relay: host tunnel + public HTTP/WebSocket entry points.
        .route("/api/v1/relay/host", get(relay::host_ws))
        .route("/relay/:host_id/remote", any(relay::relay_http))
        .route(
            "/relay/:host_id/remote/ws/*path",
            get(relay::relay_ws),
        )
        .route("/relay/:host_id/remote/*path", any(relay::relay_http))
        .layer(DefaultBodyLimit::max(body_limit))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct HealthResponse {
    version: String,
    bootstrapped: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthResponse {
    token: String,
    user: User,
}

#[derive(Deserialize)]
struct Credentials {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateMemberRequest {
    username: String,
    password: String,
    role: String,
    #[serde(default)]
    allowed_groups: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateMemberRequest {
    #[serde(default)]
    role: Option<String>,
    #[serde(default)]
    allowed_groups: Option<Vec<String>>,
    #[serde(default)]
    disabled: Option<bool>,
    #[serde(default)]
    password: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MembersResponse {
    members: Vec<User>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockRequest {
    device_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeartbeatRequest {
    lease_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseRequest {
    lease_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocksResponse {
    locks: Vec<locks::LeaseDto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpsertProfileRequest {
    expected_revision: i64,
    group: String,
    encrypted_metadata: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesResponse {
    profiles: Vec<sync::ProfileMeta>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotUploadResponse {
    profile_id: String,
    snapshot_revision: i64,
    snapshot_size: i64,
    sha256: String,
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuditLogQuery {
    action: Option<String>,
    target_id: Option<String>,
    limit: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditLogsResponse {
    logs: Vec<audit::AuditLog>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn validate_username(username: &str) -> Result<(), AppError> {
    let length = username.chars().count();
    if (3..=64).contains(&length) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "invalid_username",
            "用户名长度需为 3-64 个字符",
        ))
    }
}

fn validate_password(password: &str) -> Result<(), AppError> {
    if password.chars().count() >= 8 {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "invalid_password",
            "密码至少需要 8 个字符",
        ))
    }
}

fn validate_role(role: &str) -> Result<(), AppError> {
    if rbac::is_valid_role(role) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "invalid_role",
            "角色必须是 owner/admin/operator/viewer 之一",
        ))
    }
}

fn snapshot_missing() -> AppError {
    AppError::not_found("snapshot_missing", "档案尚无快照")
}

fn lock_conflict(holder: Lease, remaining_seconds: i64) -> AppError {
    AppError::conflict("lock_conflict", "档案正被其他设备锁定").with_extra(json!({
        "holder": {
            "holderUserId": holder.holder_user_id,
            "holderUsername": holder.holder_username,
            "deviceName": holder.device_name,
        },
        "remainingSeconds": remaining_seconds,
    }))
}

fn parse_query_map(query: &HashMap<String, String>) -> HashMap<String, String> {
    query.clone()
}

// ---------------------------------------------------------------------------
// Health & auth
// ---------------------------------------------------------------------------

async fn health(State(state): State<AppState>) -> Result<Json<HealthResponse>, AppError> {
    let conn = state.conn()?;
    let users: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
    Ok(Json(HealthResponse {
        version: env!("CARGO_PKG_VERSION").to_string(),
        bootstrapped: users > 0,
    }))
}

async fn bootstrap(
    State(state): State<AppState>,
    Json(request): Json<Credentials>,
) -> Result<Response, AppError> {
    validate_username(&request.username)?;
    validate_password(&request.password)?;

    let password_hash = auth::hash_password(&request.password)?;
    let conn = state.conn()?;
    let users: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))?;
    if users > 0 {
        return Err(AppError::conflict(
            "already_bootstrapped",
            "服务已完成初始化",
        ));
    }

    let user = auth::create_user(
        &conn,
        &request.username,
        &password_hash,
        rbac::ROLE_OWNER,
        &[],
        false,
    )?;
    let token = auth::create_session(&conn, &user.id)?;
    audit::record(
        &conn,
        "auth_bootstrap",
        Some(&user),
        Some(&user.id),
        Some(json!({ "username": &user.username })),
    )?;

    Ok((StatusCode::CREATED, Json(AuthResponse { token, user })).into_response())
}

async fn login(
    State(state): State<AppState>,
    Json(request): Json<Credentials>,
) -> Result<Json<AuthResponse>, AppError> {
    let conn = state.conn()?;
    let found = auth::find_user_by_username(&conn, &request.username)?;
    let Some((user, password_hash)) = found else {
        return Err(AppError::unauthorized(
            "invalid_credentials",
            "用户名或密码错误",
        ));
    };
    if !auth::verify_password(&request.password, &password_hash) {
        return Err(AppError::unauthorized(
            "invalid_credentials",
            "用户名或密码错误",
        ));
    }
    if user.disabled {
        return Err(AppError::forbidden("account_disabled", "账号已被停用"));
    }

    let token = auth::create_session(&conn, &user.id)?;
    audit::record(
        &conn,
        "auth_login",
        Some(&user),
        None,
        Some(json!({ "username": &user.username })),
    )?;
    Ok(Json(AuthResponse { token, user }))
}

async fn logout(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<StatusCode, AppError> {
    let conn = state.conn()?;
    auth::revoke_session(&conn, &authed.token_hash)?;
    audit::record(
        &conn,
        "auth_logout",
        Some(&authed.user),
        None,
        Some(json!({ "username": &authed.user.username })),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(authed: AuthedUser) -> Json<User> {
    Json(authed.user)
}

// ---------------------------------------------------------------------------
// Members
// ---------------------------------------------------------------------------

async fn list_members(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Json<MembersResponse>, AppError> {
    rbac::require_admin(&authed.user)?;
    let conn = state.conn()?;
    Ok(Json(MembersResponse {
        members: auth::list_users(&conn)?,
    }))
}

async fn create_member(
    State(state): State<AppState>,
    authed: AuthedUser,
    Json(request): Json<CreateMemberRequest>,
) -> Result<Response, AppError> {
    rbac::require_admin(&authed.user)?;
    validate_username(&request.username)?;
    validate_password(&request.password)?;
    validate_role(&request.role)?;

    if !rbac::is_owner(&authed.user) && request.role == rbac::ROLE_OWNER {
        return Err(AppError::forbidden(
            "forbidden",
            "admin 不能创建 owner 角色成员",
        ));
    }

    let conn = state.conn()?;
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE username = ?1",
        [&request.username],
        |row| row.get(0),
    )?;
    if exists > 0 {
        return Err(AppError::conflict("username_exists", "用户名已存在"));
    }

    let password_hash = auth::hash_password(&request.password)?;
    let user = auth::create_user(
        &conn,
        &request.username,
        &password_hash,
        &request.role,
        &request.allowed_groups,
        false,
    )?;
    audit::record(
        &conn,
        "member_created",
        Some(&authed.user),
        Some(&user.id),
        Some(json!({
            "username": &user.username,
            "role": &user.role,
            "allowedGroups": &user.allowed_groups,
        })),
    )?;

    Ok((StatusCode::CREATED, Json(user)).into_response())
}

async fn update_member(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(member_id): Path<String>,
    Json(request): Json<UpdateMemberRequest>,
) -> Result<Json<User>, AppError> {
    rbac::require_admin(&authed.user)?;

    let conn = state.conn()?;
    let target = auth::get_user(&conn, &member_id)?
        .ok_or_else(|| AppError::not_found("member_not_found", "成员不存在"))?;

    if !rbac::is_owner(&authed.user) && target.role == rbac::ROLE_OWNER {
        return Err(AppError::forbidden("forbidden", "admin 不能修改 owner"));
    }

    if let Some(role) = &request.role {
        validate_role(role)?;
        if !rbac::is_owner(&authed.user) && role == rbac::ROLE_OWNER {
            return Err(AppError::forbidden(
                "forbidden",
                "admin 不能把成员提升为 owner",
            ));
        }
    }

    if request.disabled == Some(true) && target.id == authed.user.id {
        return Err(AppError::bad_request("invalid_request", "不能停用自己"));
    }

    if let Some(role) = &request.role {
        if target.role == rbac::ROLE_OWNER && role != rbac::ROLE_OWNER {
            let owners: i64 =
                conn.query_row("SELECT COUNT(*) FROM users WHERE role = 'owner'", [], |row| {
                    row.get(0)
                })?;
            if owners <= 1 {
                return Err(AppError::bad_request(
                    "last_owner",
                    "不能降级最后一个 owner",
                ));
            }
        }
    }

    let password_hash = match &request.password {
        Some(password) => {
            validate_password(password)?;
            Some(auth::hash_password(password)?)
        }
        None => None,
    };

    let mut sets: Vec<&str> = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(role) = &request.role {
        sets.push("role = ?");
        values.push(Box::new(role.clone()));
    }
    if let Some(groups) = &request.allowed_groups {
        let groups_json = serde_json::to_string(groups)
            .map_err(|_| AppError::internal("分组序列化失败"))?;
        sets.push("allowed_groups = ?");
        values.push(Box::new(groups_json));
    }
    if let Some(disabled) = request.disabled {
        sets.push("disabled = ?");
        values.push(Box::new(if disabled { 1i64 } else { 0i64 }));
    }
    if let Some(hash) = &password_hash {
        sets.push("password_hash = ?");
        values.push(Box::new(hash.clone()));
    }

    if !sets.is_empty() {
        let sql = format!("UPDATE users SET {} WHERE id = ?", sets.join(", "));
        values.push(Box::new(target.id.clone()));
        conn.execute(&sql, params_from_iter(values.iter()))?;

        let mut detail = serde_json::Map::new();
        if let Some(role) = &request.role {
            detail.insert("role".to_string(), json!(role));
        }
        if let Some(groups) = &request.allowed_groups {
            detail.insert("allowedGroups".to_string(), json!(groups));
        }
        if let Some(disabled) = request.disabled {
            detail.insert("disabled".to_string(), json!(disabled));
        }
        if password_hash.is_some() {
            detail.insert("passwordChanged".to_string(), json!(true));
        }
        audit::record(
            &conn,
            "member_updated",
            Some(&authed.user),
            Some(&target.id),
            Some(serde_json::Value::Object(detail)),
        )?;
    }

    let updated = auth::get_user(&conn, &member_id)?
        .ok_or_else(|| AppError::internal("读取成员失败"))?;
    Ok(Json(updated))
}

// ---------------------------------------------------------------------------
// Locks
// ---------------------------------------------------------------------------

async fn list_locks(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Json<LocksResponse>, AppError> {
    let conn = state.conn()?;
    locks::cleanup_expired(&conn)?;
    let leases = locks::list_active(&conn)?;
    let mut visible = Vec::new();
    for lease in leases {
        let is_visible = match sync::get(&conn, &lease.profile_id)? {
            Some(profile) => rbac::can_view_group(&authed.user, &profile.group_name),
            None => rbac::is_admin(&authed.user),
        };
        if is_visible {
            visible.push(lease.dto());
        }
    }
    Ok(Json(LocksResponse { locks: visible }))
}

async fn acquire_lock(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
    Json(request): Json<LockRequest>,
) -> Result<Json<locks::LeaseDto>, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能申请独占锁"));
    }
    rbac::validate_profile_id(&profile_id)?;
    let device_name = request.device_name.trim().to_string();
    if device_name.is_empty() || device_name.chars().count() > 128 {
        return Err(AppError::bad_request(
            "invalid_device_name",
            "deviceName 不能为空且不超过 128 个字符",
        ));
    }

    let conn = state.conn()?;
    match sync::get(&conn, &profile_id)? {
        Some(profile) => {
            if !rbac::can_view_group(&authed.user, &profile.group_name) {
                return Err(AppError::forbidden("forbidden", "无权访问该档案"));
            }
        }
        None => {
            if !rbac::is_admin(&authed.user) {
                return Err(AppError::forbidden("forbidden", "无权访问该档案"));
            }
        }
    }

    match locks::acquire(
        &conn,
        &profile_id,
        &authed.user,
        &device_name,
        state.config.lock_ttl,
    )? {
        AcquireOutcome::Acquired(lease) => {
            audit::record(
                &conn,
                "lock_acquired",
                Some(&authed.user),
                Some(&profile_id),
                Some(json!({ "deviceName": &lease.device_name })),
            )?;
            Ok(Json(lease.dto()))
        }
        AcquireOutcome::Renewed(lease) => Ok(Json(lease.dto())),
        AcquireOutcome::Conflict {
            holder,
            remaining_seconds,
        } => Err(lock_conflict(holder, remaining_seconds)),
    }
}

async fn lock_heartbeat(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
    Json(request): Json<HeartbeatRequest>,
) -> Result<Json<locks::LeaseDto>, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能持有独占锁"));
    }
    rbac::validate_profile_id(&profile_id)?;
    let conn = state.conn()?;
    let lease = locks::heartbeat(
        &conn,
        &profile_id,
        &authed.user,
        &request.lease_id,
        state.config.lock_ttl,
    )?;
    Ok(Json(lease.dto()))
}

async fn release_lock(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<StatusCode, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能操作独占锁"));
    }
    rbac::validate_profile_id(&profile_id)?;
    let force = query
        .get("force")
        .map(|value| value == "true" || value == "1")
        .unwrap_or(false);

    let conn = state.conn()?;
    if force {
        rbac::require_admin(&authed.user)?;
        if let Some(lease) = locks::force_release(&conn, &profile_id)? {
            audit::record(
                &conn,
                "lock_force_released",
                Some(&authed.user),
                Some(&profile_id),
                Some(json!({
                    "holderUserId": &lease.holder_user_id,
                    "holderUsername": &lease.holder_username,
                    "deviceName": &lease.device_name,
                })),
            )?;
        }
        return Ok(StatusCode::NO_CONTENT);
    }

    if body.is_empty() {
        return Err(AppError::bad_request(
            "invalid_request",
            "缺少 leaseId 请求体",
        ));
    }
    let request: ReleaseRequest = serde_json::from_slice(&body).map_err(|_| {
        AppError::bad_request("invalid_request", "请求体必须是合法的 leaseId JSON")
    })?;
    if request.lease_id.trim().is_empty() {
        return Err(AppError::bad_request("invalid_request", "leaseId 不能为空"));
    }

    let lease = locks::release(&conn, &profile_id, &authed.user, &request.lease_id)?;
    audit::record(
        &conn,
        "lock_released",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({ "deviceName": &lease.device_name })),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Profiles & snapshots
// ---------------------------------------------------------------------------

async fn list_profiles(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Json<ProfilesResponse>, AppError> {
    let conn = state.conn()?;
    let mut profiles = Vec::new();
    for profile in sync::list(&conn)? {
        if rbac::can_view_group(&authed.user, &profile.group_name) {
            profiles.push(sync::meta(&conn, &profile)?);
        }
    }
    Ok(Json(ProfilesResponse { profiles }))
}

async fn upsert_profile(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
    Json(request): Json<UpsertProfileRequest>,
) -> Result<Json<sync::ProfileMeta>, AppError> {
    rbac::require_admin(&authed.user)?;
    rbac::validate_profile_id(&profile_id)?;
    if request.encrypted_metadata.len() > MAX_METADATA_BYTES {
        return Err(AppError::bad_request(
            "metadata_too_large",
            "加密元数据超过 256 KiB 上限",
        ));
    }

    let conn = state.conn()?;
    let profile = sync::upsert(
        &conn,
        &profile_id,
        request.expected_revision,
        &request.group,
        &request.encrypted_metadata,
        &authed.user,
    )?;
    audit::record(
        &conn,
        "profile_upserted",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({
            "revision": profile.revision,
            "group": &profile.group_name,
        })),
    )?;
    Ok(Json(sync::meta(&conn, &profile)?))
}

async fn delete_profile(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
) -> Result<StatusCode, AppError> {
    rbac::require_admin(&authed.user)?;
    rbac::validate_profile_id(&profile_id)?;

    let conn = state.conn()?;
    locks::cleanup_expired(&conn)?;
    if locks::get_active(&conn, &profile_id)?.is_some() {
        return Err(AppError::conflict("lock_active", "档案存在活跃独占锁"));
    }
    let profile = sync::delete(&conn, &profile_id)?
        .ok_or_else(|| AppError::not_found("profile_not_found", "档案不存在"))?;

    remove_snapshot_file(&state.config.snapshot_path(&profile_id))?;
    let revision = profile.snapshot_revision;
    for revision in [revision, revision.saturating_add(1)] {
        remove_snapshot_file(&staged_snapshot_path(&state.config, &profile_id, revision))?;
    }

    audit::record(
        &conn,
        "profile_deleted",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({ "group": &profile.group_name })),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

async fn download_snapshot(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
) -> Result<Response, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能读取快照"));
    }
    rbac::validate_profile_id(&profile_id)?;

    let conn = state.conn()?;
    let profile = sync::get(&conn, &profile_id)?
        .ok_or_else(|| AppError::not_found("profile_not_found", "档案不存在"))?;
    if !rbac::can_view_group(&authed.user, &profile.group_name) {
        return Err(AppError::forbidden("forbidden", "无权访问该档案"));
    }
    if profile.snapshot_revision <= 0 {
        return Err(snapshot_missing());
    }
    let revision = profile.snapshot_revision;
    let sha256 = profile.snapshot_sha256.clone().unwrap_or_default();
    let staged = staged_snapshot_path(&state.config, &profile_id, revision);
    let bytes = match fs::read(staged) {
        Ok(bytes) => {
            if auth::sha256_hex(&bytes) != sha256 {
                return Err(AppError::internal("已提交快照的校验值不匹配"));
            }
            bytes
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match fs::read(state.config.snapshot_path(&profile_id)) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(snapshot_missing()),
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    };
    audit::record(
        &conn,
        "snapshot_downloaded",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({
            "snapshotRevision": revision,
            "size": bytes.len(),
        })),
    )?;

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        HeaderName::from_static("x-snapshot-revision"),
        HeaderValue::from_str(&revision.to_string())
            .map_err(|_| AppError::internal("生成响应头失败"))?,
    );
    headers.insert(
        HeaderName::from_static("x-snapshot-sha256"),
        HeaderValue::from_str(&sha256).map_err(|_| AppError::internal("生成响应头失败"))?,
    );
    Ok((StatusCode::OK, headers, bytes).into_response())
}

async fn upload_snapshot(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(profile_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Result<Json<SnapshotUploadResponse>, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能上传快照"));
    }
    rbac::validate_profile_id(&profile_id)?;
    let query = parse_query_map(&query);
    let expected_revision = query
        .get("expectedRevision")
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|value| *value >= 0)
        .ok_or_else(|| {
            AppError::bad_request("invalid_request", "缺少或非法的 expectedRevision")
        })?;
    let lease_id = query
        .get("leaseId")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppError::bad_request("invalid_request", "缺少 leaseId"))?;

    let mut conn = state.conn()?;
    let profile = sync::get(&conn, &profile_id)?
        .ok_or_else(|| AppError::not_found("profile_not_found", "档案不存在"))?;
    if !rbac::can_view_group(&authed.user, &profile.group_name) {
        return Err(AppError::forbidden("forbidden", "无权访问该档案"));
    }
    locks::verify_holder(&conn, &profile_id, &authed.user.id, &lease_id).map_err(|error| {
        if error.code == "lease_lost" {
            AppError::conflict("lock_lost", "独占锁已失效，请重新获取")
        } else {
            error
        }
    })?;

    if expected_revision != profile.snapshot_revision {
        return Err(sync::revision_conflict(profile.snapshot_revision));
    }
    if body.len() > state.config.max_snapshot_bytes {
        return Err(AppError::payload_too_large(
            "snapshot_too_large",
            "快照超过服务端大小上限",
        ));
    }

    let sha256 = auth::sha256_hex(&body);
    let snapshot_revision = expected_revision.checked_add(1)
        .ok_or_else(|| AppError::internal("快照版本号超出范围"))?;
    let snapshot_size = body.len() as i64;
    let updated_at = state::now_string();

    // Keep the old canonical file while committing the new revision. The staged file
    // remains readable by revision if we stop between the database commit and rename.
    let staged = staged_snapshot_path(&state.config, &profile_id, snapshot_revision);
    let transaction = conn.transaction()?;
    if let Err(error) = persist_staged_snapshot(&staged, &body) {
        let _ = remove_snapshot_file(&staged);
        return Err(error.into());
    }
    let update = (|| -> Result<(), AppError> {
        transaction.execute(
            "UPDATE profiles
             SET snapshot_revision = ?1, snapshot_sha256 = ?2, snapshot_size = ?3, updated_at = ?4
             WHERE profile_id = ?5",
            rusqlite::params![snapshot_revision, sha256, snapshot_size, updated_at, profile_id],
        )?;
        audit::record(
            &transaction,
            "snapshot_uploaded",
            Some(&authed.user),
            Some(&profile_id),
            Some(json!({"snapshotRevision": snapshot_revision, "size": snapshot_size})),
        )
    })();
    if let Err(error) = update {
        let _ = remove_snapshot_file(&staged);
        return Err(error);
    }
    // Preserve the staged file if the commit outcome is uncertain.
    transaction.commit()?;

    let final_path = state.config.snapshot_path(&profile_id);
    if let Err(error) = fs::rename(&staged, final_path) {
        eprintln!("[team-server] snapshot revision {snapshot_revision} will be served from staging: {error}");
    }
    let previous = staged_snapshot_path(&state.config, &profile_id, expected_revision);
    if let Err(error) = remove_snapshot_file(&previous) {
        eprintln!("[team-server] obsolete snapshot staging cleanup failed: {error}");
    }

    Ok(Json(SnapshotUploadResponse {
        profile_id,
        snapshot_revision,
        snapshot_size,
        sha256,
        updated_at,
    }))
}

fn staged_snapshot_path(config: &Config, profile_id: &str, revision: i64) -> PathBuf {
    config.blobs_dir().join(format!(".upload-{profile_id}.{revision}.pending"))
}

fn persist_staged_snapshot(path: &FsPath, body: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(body)?;
    file.sync_all()?;
    #[cfg(unix)]
    if let Some(directory) = path.parent() {
        fs::File::open(directory)?.sync_all()?;
    }
    Ok(())
}

fn remove_snapshot_file(path: &FsPath) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

// ---------------------------------------------------------------------------
// Audit logs
// ---------------------------------------------------------------------------

async fn list_audit_logs(
    State(state): State<AppState>,
    authed: AuthedUser,
    Query(query): Query<AuditLogQuery>,
) -> Result<Json<AuditLogsResponse>, AppError> {
    let action = query.action.as_deref().filter(|value| !value.is_empty());
    let target_id = query
        .target_id
        .as_deref()
        .filter(|value| !value.is_empty());
    let limit = query
        .limit
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 200);

    let conn = state.conn()?;
    let logs = audit::list(&conn, &authed.user, action, target_id, limit)?;
    Ok(Json(AuditLogsResponse { logs }))
}
