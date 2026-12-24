use std::collections::HashMap;
use std::fs;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, patch, post, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use rusqlite::params_from_iter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::auth::{self, AuthedUser, User};
use crate::config::{Config, MAX_METADATA_BYTES};
use crate::devices;
use crate::error::AppError;
use crate::hub;
use crate::locks::{self, AcquireOutcome, Lease};
use crate::rbac;
use crate::relay;
use crate::relay_edge;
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

    let media_upload_router = Router::new()
        .route("/api/v1/hub/media", post(hub::upload_media))
        .layer(DefaultBodyLimit::disable());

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
            get(resources::download)
                .put(resources::upload)
                .delete(resources::delete),
        )
        .route("/api/v1/audit-logs", get(list_audit_logs))
        .route("/api/v1/audit-logs/events", post(record_client_event))
        // Team Communication & AI Video/Post Dispatch Hub (v0.5.0).
        .route(
            "/api/v1/hub/messages",
            get(hub::list_messages).post(hub::create_message),
        )
        .route(
            "/api/v1/hub/posts",
            get(hub::list_posts).post(hub::create_post),
        )
        .route("/api/v1/hub/posts/:id/status", patch(hub::update_post_status))
        .route("/api/v1/hub/posts/:id", delete(hub::delete_post))
        .route("/api/v1/hub/media/:id", get(hub::download_media))
        .route("/api/v1/hub/stats", get(hub::get_stats))
        .route("/api/v1/hub/purge-published", post(hub::purge_published))
        // Reverse relay: host tunnel + public HTTP/WebSocket entry points.
        .route("/api/v1/relay/host", get(relay::host_ws))
        .route("/api/v1/relay/edge/hosts", get(relay_edge::relay_edge_hosts))
        .route(
            "/api/v1/relay/edge/:relay_host_id/ws/*rest",
            get(relay_edge::relay_edge_ws),
        )
        .route(
            "/api/v1/relay/edge/:relay_host_id/*rest",
            axum::routing::any(relay_edge::relay_edge_http),
        )
        .route("/relay/:host_id/remote", any(relay::relay_http))
        .route(
            "/relay/:host_id/remote/ws/*path",
            get(relay::relay_ws),
        )
        .route("/relay/:host_id/remote/*path", any(relay::relay_http))
        .layer(DefaultBodyLimit::max(body_limit))
        .merge(media_upload_router)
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

#[derive(Debug, Clone, Default)]
pub struct ClientMeta {
    pub actor_ip: Option<String>,
    pub device_name: Option<String>,
}

impl ClientMeta {
    pub fn context(&self) -> audit::RequestContext {
        audit::RequestContext {
            actor_ip: self.actor_ip.clone(),
            device_name: self.device_name.clone(),
        }
    }
}

#[axum::async_trait]
impl<S> FromRequestParts<S> for ClientMeta
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self {
            actor_ip: extract_actor_ip(parts),
            device_name: extract_device_name(&parts.headers),
        })
    }
}

pub(crate) fn extract_actor_ip_from_headers(
    headers: &HeaderMap,
    peer: Option<IpAddr>,
) -> Option<String> {
    let trust_proxy = peer.is_none()
        || peer.is_some_and(|ip| ip.is_loopback())
        || std::env::var("XIYA_TRUST_PROXY_HEADERS")
            .ok()
            .as_deref()
            == Some("1");
    if trust_proxy {
        for value in headers.get_all("x-forwarded-for") {
            if let Ok(raw) = value.to_str() {
                for part in raw.split(',') {
                    if let Ok(ip) = part.trim().parse::<IpAddr>() {
                        return Some(ip.to_string());
                    }
                }
            }
        }
        for value in headers.get_all("x-real-ip") {
            if let Ok(raw) = value.to_str() {
                if let Ok(ip) = raw.trim().parse::<IpAddr>() {
                    return Some(ip.to_string());
                }
            }
        }
    }
    peer.map(|ip| ip.to_string())
}

fn extract_actor_ip(parts: &Parts) -> Option<String> {
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip());
    extract_actor_ip_from_headers(&parts.headers, peer)
}

fn extract_device_name(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get("x-xiya-device")?.as_bytes();
    let decoded = percent_decode_utf8(raw);
    let cleaned: String = decoded.chars().filter(|ch| !ch.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(128).collect())
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuditLogQuery {
    action: Option<String>,
    target_id: Option<String>,
    actor: Option<String>,
    limit: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientAuditEventRequest {
    action: String,
    target_id: Option<String>,
    detail: Option<Value>,
}

const ALLOWED_CLIENT_AUDIT_ACTIONS: &[&str] = &[
    "session_opened",
    "session_closed",
    "cookie_exported",
    "cookie_injected",
    "profile_credentials_updated",
    "remote_takeover_toggled",
];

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
    meta: ClientMeta,
    Json(request): Json<Credentials>,
) -> Result<Response, AppError> {
    validate_username(&request.username)?;
    validate_password(&request.password)?;

    let password_hash = auth::hash_password_async(&state, &request.password).await?;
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
    audit::record_ctx(
        &conn,
        "auth_bootstrap",
        Some(&user),
        Some(&user.id),
        Some(json!({ "username": &user.username })),
        &meta.context(),
    )?;

    Ok((StatusCode::CREATED, Json(AuthResponse { token, user })).into_response())
}

async fn login(
    State(state): State<AppState>,
    meta: ClientMeta,
    Json(request): Json<Credentials>,
) -> Result<Json<AuthResponse>, AppError> {
    let ctx = meta.context();
    let actor_key = ctx.actor_ip.as_deref().unwrap_or("unknown");
    if let Err(retry_secs) = state.login_limiter.check(actor_key, &request.username) {
        return Err(AppError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            format!("登录尝试过于频繁，请 {retry_secs} 秒后再试"),
        ));
    }
    let found = {
        let conn = state.conn()?;
        auth::find_user_by_username(&conn, &request.username)?
    };
    let Some((user, password_hash)) = found else {
        // Constant-work verification on missing username to mitigate timing enumeration.
        let _ = auth::verify_password_async(&state, &request.password, auth::dummy_password_hash())
            .await?;
        state
            .login_limiter
            .record_failure(actor_key, &request.username);
        let conn = state.conn()?;
        audit::record_ctx(
            &conn,
            "auth_login_failed",
            None,
            None,
            Some(json!({ "username": &request.username, "reason": "invalid_credentials" })),
            &ctx,
        )?;
        return Err(AppError::unauthorized(
            "invalid_credentials",
            "用户名或密码错误",
        ));
    };

    let verified = auth::verify_password_async(&state, &request.password, &password_hash).await?;

    let conn = state.conn()?;
    if !verified {
        state
            .login_limiter
            .record_failure(actor_key, &request.username);
        audit::record_ctx(
            &conn,
            "auth_login_failed",
            Some(&user),
            None,
            Some(json!({ "username": &request.username, "reason": "invalid_credentials" })),
            &ctx,
        )?;
        return Err(AppError::unauthorized(
            "invalid_credentials",
            "用户名或密码错误",
        ));
    }
    if user.disabled {
        audit::record_ctx(
            &conn,
            "auth_login_failed",
            Some(&user),
            None,
            Some(json!({ "username": &request.username, "reason": "account_disabled" })),
            &ctx,
        )?;
        return Err(AppError::forbidden("account_disabled", "账号已被停用"));
    }

    state
        .login_limiter
        .record_success(actor_key, &request.username);
    let token = auth::create_session(&conn, &user.id)?;
    audit::record_ctx(
        &conn,
        "auth_login",
        Some(&user),
        None,
        Some(json!({ "username": &user.username })),
        &ctx,
    )?;
    Ok(Json(AuthResponse { token, user }))
}

async fn logout(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
) -> Result<StatusCode, AppError> {
    let conn = state.conn()?;
    auth::revoke_session(&conn, &authed.token_hash)?;
    audit::record_ctx(
        &conn,
        "auth_logout",
        Some(&authed.user),
        None,
        Some(json!({ "username": &authed.user.username })),
        &meta.context(),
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
    meta: ClientMeta,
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

    {
        let conn = state.conn()?;
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            [&request.username],
            |row| row.get(0),
        )?;
        if exists > 0 {
            return Err(AppError::conflict("username_exists", "用户名已存在"));
        }
    }

    let password_hash = auth::hash_password_async(&state, &request.password).await?;

    let conn = state.conn()?;
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE username = ?1",
        [&request.username],
        |row| row.get(0),
    )?;
    if exists > 0 {
        return Err(AppError::conflict("username_exists", "用户名已存在"));
    }

    let user = auth::create_user(
        &conn,
        &request.username,
        &password_hash,
        &request.role,
        &request.allowed_groups,
        false,
    )?;
    audit::record_ctx(
        &conn,
        "member_created",
        Some(&authed.user),
        Some(&user.id),
        Some(json!({
            "username": &user.username,
            "role": &user.role,
            "allowedGroups": &user.allowed_groups,
        })),
        &meta.context(),
    )?;

    Ok((StatusCode::CREATED, Json(user)).into_response())
}

fn validate_member_update(
    conn: &rusqlite::Connection,
    actor: &User,
    member_id: &str,
    request: &UpdateMemberRequest,
) -> Result<User, AppError> {
    let target = auth::get_user(conn, member_id)?
        .ok_or_else(|| AppError::not_found("member_not_found", "成员不存在"))?;

    if !rbac::is_owner(actor) && target.role == rbac::ROLE_OWNER {
        return Err(AppError::forbidden("forbidden", "admin 不能修改 owner"));
    }

    if let Some(role) = &request.role {
        validate_role(role)?;
        if !rbac::is_owner(actor) && role == rbac::ROLE_OWNER {
            return Err(AppError::forbidden(
                "forbidden",
                "admin 不能把成员提升为 owner",
            ));
        }
    }

    if request.disabled == Some(true) && target.id == actor.id {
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

    Ok(target)
}

async fn update_member(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(member_id): Path<String>,
    Json(request): Json<UpdateMemberRequest>,
) -> Result<Json<User>, AppError> {
    rbac::require_admin(&authed.user)?;

    let password_hash = match &request.password {
        Some(password) => {
            validate_password(password)?;
            {
                let conn = state.conn()?;
                validate_member_update(&conn, &authed.user, &member_id, &request)?;
            }
            Some(auth::hash_password_async(&state, password).await?)
        }
        None => None,
    };

    let conn = state.conn()?;
    let target = validate_member_update(&conn, &authed.user, &member_id, &request)?;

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
        audit::record_ctx(
            &conn,
            "member_updated",
            Some(&authed.user),
            Some(&target.id),
            Some(serde_json::Value::Object(detail)),
            &meta.context(),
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
    meta: ClientMeta,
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
            let mut ctx = meta.context();
            if ctx.device_name.as_deref().map(str::is_empty).unwrap_or(true) {
                ctx.device_name = Some(lease.device_name.clone());
            }
            audit::record_ctx(
                &conn,
                "lock_acquired",
                Some(&authed.user),
                Some(&profile_id),
                Some(json!({ "deviceName": &lease.device_name })),
                &ctx,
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
    meta: ClientMeta,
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
            audit::record_ctx(
                &conn,
                "lock_force_released",
                Some(&authed.user),
                Some(&profile_id),
                Some(json!({
                    "holderUserId": &lease.holder_user_id,
                    "holderUsername": &lease.holder_username,
                    "deviceName": &lease.device_name,
                })),
                &meta.context(),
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
    audit::record_ctx(
        &conn,
        "lock_released",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({ "deviceName": &lease.device_name })),
        &meta.context(),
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
    meta: ClientMeta,
    Path(profile_id): Path<String>,
    Json(request): Json<UpsertProfileRequest>,
) -> Result<Json<sync::ProfileMeta>, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能上传团队环境"));
    }
    rbac::validate_profile_id(&profile_id)?;
    if request.encrypted_metadata.len() > MAX_METADATA_BYTES {
        return Err(AppError::bad_request(
            "metadata_too_large",
            "加密元数据超过 256 KiB 上限",
        ));
    }
    if !rbac::is_admin(&authed.user) {
        let group = request.group.as_str();
        let valid_group = group == group.trim()
            && !group.is_empty()
            && group != "*"
            && group.len() <= 128
            && !group.chars().any(char::is_control);
        if !valid_group || !rbac::can_view_group(&authed.user, group) {
            return Err(AppError::forbidden(
                "forbidden",
                "无权上传到未授权分组",
            ));
        }
    }

    let conn = state.conn()?;
    if !rbac::is_admin(&authed.user) {
        if let Some(existing) = sync::get(&conn, &profile_id)? {
            if existing.created_by != authed.user.id {
                return Err(AppError::forbidden(
                    "profile_not_owned",
                    "无权修改他人创建的团队环境配置",
                ));
            }
            if !rbac::can_view_group(&authed.user, &existing.group_name) {
                return Err(AppError::forbidden(
                    "forbidden",
                    "无权访问该团队环境的原分组",
                ));
            }
        }
    }
    let profile = sync::upsert(
        &conn,
        &profile_id,
        request.expected_revision,
        &request.group,
        &request.encrypted_metadata,
        &authed.user,
    )?;
    audit::record_ctx(
        &conn,
        "profile_upserted",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({
            "revision": profile.revision,
            "group": &profile.group_name,
            "createdBy": &profile.created_by,
            "actorRole": &authed.user.role,
        })),
        &meta.context(),
    )?;
    Ok(Json(sync::meta(&conn, &profile)?))
}

async fn delete_profile(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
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

    audit::record_ctx(
        &conn,
        "profile_deleted",
        Some(&authed.user),
        Some(&profile_id),
        Some(json!({ "group": &profile.group_name })),
        &meta.context(),
    )?;
    Ok(StatusCode::NO_CONTENT)
}

const SNAPSHOT_IO_BUFFER_BYTES: usize = 64 * 1024;

async fn verify_file_sha256_streaming(
    file: &mut tokio::fs::File,
    expected_sha256: &str,
) -> Result<u64, AppError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; SNAPSHOT_IO_BUFFER_BYTES];
    let mut total_size: u64 = 0;

    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total_size = total_size.saturating_add(n as u64);
    }

    if hex::encode(hasher.finalize()) != expected_sha256 {
        return Err(AppError::internal("已提交快照的校验值不匹配"));
    }

    file.seek(io::SeekFrom::Start(0)).await?;
    Ok(total_size)
}

async fn download_snapshot(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(profile_id): Path<String>,
) -> Result<Response, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能读取快照"));
    }
    rbac::validate_profile_id(&profile_id)?;

    let (revision, sha256) = {
        let conn = state.conn()?;
        let profile = sync::get(&conn, &profile_id)?
            .ok_or_else(|| AppError::not_found("profile_not_found", "档案不存在"))?;
        if !rbac::can_view_group(&authed.user, &profile.group_name) {
            return Err(AppError::forbidden("forbidden", "无权访问该档案"));
        }
        if profile.snapshot_revision <= 0 {
            return Err(snapshot_missing());
        }
        (
            profile.snapshot_revision,
            profile.snapshot_sha256.clone().unwrap_or_default(),
        )
    };

    let permit = state
        .snapshot_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| AppError::internal("快照并发控制不可用"))?;

    let staged = staged_snapshot_path(&state.config, &profile_id, revision);
    let (file, file_size) = match tokio::fs::File::open(&staged).await {
        Ok(mut file) => {
            let size = verify_file_sha256_streaming(&mut file, &sha256).await?;
            (file, size)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match tokio::fs::File::open(state.config.snapshot_path(&profile_id)).await {
                Ok(file) => {
                    let size = file.metadata().await?.len();
                    (file, size)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(snapshot_missing());
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(error) => return Err(error.into()),
    };

    {
        let conn = state.conn()?;
        audit::record_ctx(
            &conn,
            "snapshot_downloaded",
            Some(&authed.user),
            Some(&profile_id),
            Some(json!({
                "snapshotRevision": revision,
                "size": file_size,
            })),
            &meta.context(),
        )?;
    }

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&file_size.to_string())
            .map_err(|_| AppError::internal("生成响应头失败"))?,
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

    let stream = futures_util::stream::unfold(
        Some((file, vec![0u8; SNAPSHOT_IO_BUFFER_BYTES], permit)),
        |state| async move {
            let (mut file, mut buf, permit) = state?;
            match file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    let chunk = Bytes::copy_from_slice(&buf[..n]);
                    Some((Ok::<Bytes, io::Error>(chunk), Some((file, buf, permit))))
                }
                Err(err) => Some((Err(err), None)),
            }
        },
    );

    Ok((StatusCode::OK, headers, Body::from_stream(stream)).into_response())
}

async fn upload_snapshot(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(profile_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    request: Request,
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

    let snapshot_revision = expected_revision
        .checked_add(1)
        .ok_or_else(|| AppError::internal("快照版本号超出范围"))?;

    {
        let conn = state.conn()?;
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
    }

    let max_bytes = state.config.max_snapshot_bytes;
    if let Some(content_length) = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        if content_length > max_bytes as u64 {
            return Err(AppError::payload_too_large(
                "snapshot_too_large",
                "快照超过服务端大小上限",
            ));
        }
    }

    let _permit = state
        .snapshot_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| AppError::internal("快照并发控制不可用"))?;

    // Keep the old canonical file while committing the new revision. The staged file
    // remains readable by revision if we stop between the database commit and rename.
    let staged = staged_snapshot_path(&state.config, &profile_id, snapshot_revision);
    let (sha256, snapshot_size) =
        stream_request_to_staged_file(request, &staged, max_bytes).await?;

    let updated_at = state::now_string();
    {
        let mut conn = state.conn()?;
        let profile = sync::get(&conn, &profile_id)?
            .ok_or_else(|| {
                let _ = remove_snapshot_file(&staged);
                AppError::not_found("profile_not_found", "档案不存在")
            })?;
        if let Err(error) = locks::verify_holder(&conn, &profile_id, &authed.user.id, &lease_id) {
            let _ = remove_snapshot_file(&staged);
            return Err(if error.code == "lease_lost" {
                AppError::conflict("lock_lost", "独占锁已失效，请重新获取")
            } else {
                error
            });
        }
        if expected_revision != profile.snapshot_revision {
            let _ = remove_snapshot_file(&staged);
            return Err(sync::revision_conflict(profile.snapshot_revision));
        }

        let transaction = conn.transaction().inspect_err(|_| {
            let _ = remove_snapshot_file(&staged);
        })?;
        let update = (|| -> Result<(), AppError> {
            transaction.execute(
                "UPDATE profiles
                 SET snapshot_revision = ?1, snapshot_sha256 = ?2, snapshot_size = ?3, updated_at = ?4
                 WHERE profile_id = ?5",
                rusqlite::params![snapshot_revision, sha256, snapshot_size, updated_at, profile_id],
            )?;
            audit::record_ctx(
                &transaction,
                "snapshot_uploaded",
                Some(&authed.user),
                Some(&profile_id),
                Some(json!({"snapshotRevision": snapshot_revision, "size": snapshot_size})),
                &meta.context(),
            )
        })();
        if let Err(error) = update {
            let _ = remove_snapshot_file(&staged);
            return Err(error);
        }
        // Preserve the staged file if the commit outcome is uncertain.
        transaction.commit()?;
    }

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

async fn stream_request_to_staged_file(
    request: Request,
    staged: &FsPath,
    max_bytes: usize,
) -> Result<(String, i64), AppError> {
    let file = tokio::fs::File::create(staged).await?;
    let mut writer = tokio::io::BufWriter::with_capacity(SNAPSHOT_IO_BUFFER_BYTES, file);
    let mut hasher = Sha256::new();
    let mut total_bytes: usize = 0;
    let mut stream = request.into_body().into_data_stream();

    while let Some(chunk_result) = stream.next().await {
        let chunk = match chunk_result {
            Ok(chunk) => chunk,
            Err(error) => {
                drop(writer);
                let _ = remove_snapshot_file(staged);
                eprintln!("[team-server] snapshot upload stream error: {error}");
                return Err(AppError::bad_request(
                    "upload_aborted",
                    "读取快照请求体失败",
                ));
            }
        };

        if total_bytes.saturating_add(chunk.len()) > max_bytes {
            drop(writer);
            let _ = remove_snapshot_file(staged);
            return Err(AppError::payload_too_large(
                "snapshot_too_large",
                "快照超过服务端大小上限",
            ));
        }

        if let Err(error) = writer.write_all(&chunk).await {
            drop(writer);
            let _ = remove_snapshot_file(staged);
            return Err(error.into());
        }
        hasher.update(&chunk);
        total_bytes += chunk.len();
    }

    if let Err(error) = writer.flush().await {
        drop(writer);
        let _ = remove_snapshot_file(staged);
        return Err(error.into());
    }
    let file = writer.into_inner();
    if let Err(error) = file.sync_all().await {
        drop(file);
        let _ = remove_snapshot_file(staged);
        return Err(error.into());
    }
    drop(file);

    #[cfg(unix)]
    if let Some(directory) = staged.parent() {
        if let Err(error) = async {
            let dir = tokio::fs::File::open(directory).await?;
            dir.sync_all().await
        }
        .await
        {
            let _ = remove_snapshot_file(staged);
            return Err(error.into());
        }
    }

    let snapshot_size = i64::try_from(total_bytes)
        .map_err(|_| AppError::payload_too_large("snapshot_too_large", "快照超过服务端大小上限"))?;
    Ok((hex::encode(hasher.finalize()), snapshot_size))
}

fn staged_snapshot_path(config: &Config, profile_id: &str, revision: i64) -> PathBuf {
    config.blobs_dir().join(format!(".upload-{profile_id}.{revision}.pending"))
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
    rbac::require_admin(&authed.user)?;
    let action = query
        .action
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let target_id = query
        .target_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let actor = query
        .actor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let limit = query
        .limit
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(100)
        .clamp(1, 500);

    let conn = state.conn()?;
    let logs = audit::list(&conn, &authed.user, action, target_id, actor, limit)?;
    Ok(Json(AuditLogsResponse { logs }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[tokio::test]
    async fn client_meta_handles_absent_connect_info_and_decodes_headers() {
        let req = Request::builder().uri("/").body(()).unwrap();
        let (mut parts, _) = req.into_parts();
        let meta = ClientMeta::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(meta.actor_ip, None);
        assert_eq!(meta.device_name, None);

        let req = Request::builder()
            .uri("/")
            .header("x-forwarded-for", "bad-ip, 203.0.113.9, 10.0.0.1")
            .header("x-real-ip", "198.51.100.2")
            .header(
                "x-xiya-device",
                "%E5%BC%A0%E4%B8%89%E7%9A%84%E7%94%B5%E8%84%91%0A%07",
            )
            .body(())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let meta = ClientMeta::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(meta.actor_ip.as_deref(), Some("203.0.113.9"));
        assert_eq!(meta.device_name.as_deref(), Some("张三的电脑"));

        let long_chinese = "%E8%AE%BE".repeat(140);
        let req = Request::builder()
            .uri("/")
            .header("x-real-ip", " 198.51.100.2 ")
            .header("x-xiya-device", long_chinese.as_str())
            .body(())
            .unwrap();
        let (mut parts, _) = req.into_parts();
        let meta = ClientMeta::from_request_parts(&mut parts, &()).await.unwrap();
        assert_eq!(meta.actor_ip.as_deref(), Some("198.51.100.2"));
        assert_eq!(meta.device_name.as_deref().map(|s| s.chars().count()), Some(128));
        assert!(meta.device_name.as_deref().unwrap().chars().all(|c| c == '设'));
    }
}

async fn record_client_event(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Json(request): Json<ClientAuditEventRequest>,
) -> Result<Response, AppError> {
    if !ALLOWED_CLIENT_AUDIT_ACTIONS.contains(&request.action.as_str()) {
        return Err(AppError::bad_request(
            "invalid_audit_action",
            "不支持的审计事件类型",
        ));
    }
    let target_id = match request.target_id.as_deref() {
        Some(value) => {
            if value.len() > 128 || value.chars().any(char::is_control) {
                return Err(AppError::bad_request(
                    "invalid_request",
                    "targetId 长度不能超过 128 且不能包含控制字符",
                ));
            }
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        }
        None => None,
    };
    if let Some(detail) = &request.detail {
        if !detail.is_null() && detail.to_string().len() > 4096 {
            return Err(AppError::bad_request(
                "invalid_request",
                "detail 序列化大小不能超过 4096 字节",
            ));
        }
    }

    let conn = state.conn()?;
    audit::record_ctx(
        &conn,
        &request.action,
        Some(&authed.user),
        target_id,
        request.detail,
        &meta.context(),
    )?;
    Ok((StatusCode::CREATED, Json(json!({ "ok": true }))).into_response())
}
