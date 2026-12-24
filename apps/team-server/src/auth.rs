use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::config::SESSION_TTL_DAYS;
use crate::error::AppError;
use crate::state::{self, AppState};

pub const USER_COLUMNS: &str = "id, username, role, allowed_groups, disabled, created_at";

/// Public member representation. Never contains the password hash.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub id: String,
    pub username: String,
    pub role: String,
    pub allowed_groups: Vec<String>,
    pub disabled: bool,
    pub created_at: String,
}

pub fn map_user(row: &rusqlite::Row<'_>) -> rusqlite::Result<User> {
    let allowed_groups_raw: String = row.get(3)?;
    let allowed_groups = serde_json::from_str::<Vec<String>>(&allowed_groups_raw).unwrap_or_default();
    let disabled: i64 = row.get(4)?;
    Ok(User {
        id: row.get(0)?,
        username: row.get(1)?,
        role: row.get(2)?,
        allowed_groups,
        disabled: disabled != 0,
        created_at: row.get(5)?,
    })
}

pub fn get_user(conn: &Connection, id: &str) -> Result<Option<User>, AppError> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE id = ?1");
    let user = conn
        .query_row(&sql, [id], map_user)
        .optional()?;
    Ok(user)
}

pub fn list_users(conn: &Connection) -> Result<Vec<User>, AppError> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users ORDER BY created_at ASC, id ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_user)?;
    let mut users = Vec::new();
    for row in rows {
        users.push(row?);
    }
    Ok(users)
}

/// Returns the user plus its Argon2 password hash.
pub fn find_user_by_username(
    conn: &Connection,
    username: &str,
) -> Result<Option<(User, String)>, AppError> {
    let sql = format!("SELECT {USER_COLUMNS}, password_hash FROM users WHERE username = ?1");
    let found = conn
        .query_row(&sql, [username], |row| {
            let user = map_user(row)?;
            let hash: String = row.get(6)?;
            Ok((user, hash))
        })
        .optional()?;
    Ok(found)
}

pub fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(|error| {
            eprintln!("[team-server] password hash error: {error}");
            AppError::internal("密码哈希失败")
        })
}

pub fn verify_password(password: &str, password_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(password_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

const MAX_AUTH_WAITERS: usize = 16;

struct AuthWaiterGuard {
    counter: std::sync::Arc<AtomicUsize>,
}

impl AuthWaiterGuard {
    fn try_enter(counter: std::sync::Arc<AtomicUsize>) -> Result<Self, AppError> {
        let prev = counter.fetch_add(1, Ordering::AcqRel);
        let guard = Self { counter };
        if prev >= MAX_AUTH_WAITERS {
            return Err(AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                "认证请求繁忙，请稍后重试",
            ));
        }
        Ok(guard)
    }
}

impl Drop for AuthWaiterGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn dummy_password_hash() -> &'static str {
    static DUMMY: OnceLock<String> = OnceLock::new();
    DUMMY.get_or_init(|| {
        hash_password("xiya-dummy-timing-guard").expect("dummy argon2 password hash")
    })
}

pub async fn hash_password_async(state: &AppState, password: &str) -> Result<String, AppError> {
    let _waiter = AuthWaiterGuard::try_enter(state.auth_waiters.clone())?;
    let _permit = state
        .auth_semaphore
        .acquire()
        .await
        .map_err(|_| AppError::internal("认证并发控制不可用"))?;
    let password = password.to_string();
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|error| {
            eprintln!("[team-server] password hash task error: {error}");
            AppError::internal("密码哈希失败")
        })?
}

pub async fn verify_password_async(
    state: &AppState,
    password: &str,
    password_hash: &str,
) -> Result<bool, AppError> {
    let _waiter = AuthWaiterGuard::try_enter(state.auth_waiters.clone())?;
    let _permit = state
        .auth_semaphore
        .acquire()
        .await
        .map_err(|_| AppError::internal("认证并发控制不可用"))?;
    let password = password.to_string();
    let password_hash = password_hash.to_string();
    tokio::task::spawn_blocking(move || verify_password(&password, &password_hash))
        .await
        .map_err(|error| {
            eprintln!("[team-server] password verify task error: {error}");
            AppError::internal("密码校验失败")
        })
}

/// 32 random bytes rendered as 64 lowercase hex characters.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    let mut rng = rand::rngs::OsRng;
    rng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn sha256_hex(input: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input);
    hex::encode(hasher.finalize())
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Create a session for `user_id`; returns the raw token (only the hash is stored).
pub fn create_session(conn: &Connection, user_id: &str) -> Result<String, AppError> {
    let token = generate_token();
    let token_hash = hash_token(&token);
    let created_at = state::now_string();
    let expires_at = state::plus_days(SESSION_TTL_DAYS);
    conn.execute(
        "INSERT INTO sessions (token_hash, user_id, created_at, expires_at, revoked) VALUES (?1, ?2, ?3, ?4, 0)",
        params![token_hash, user_id, created_at, expires_at],
    )?;
    Ok(token)
}

pub fn revoke_session(conn: &Connection, token_hash: &str) -> Result<usize, AppError> {
    let updated = conn.execute(
        "UPDATE sessions SET revoked = 1 WHERE token_hash = ?1",
        [token_hash],
    )?;
    Ok(updated)
}

pub fn create_user(
    conn: &Connection,
    username: &str,
    password_hash: &str,
    role: &str,
    allowed_groups: &[String],
    disabled: bool,
) -> Result<User, AppError> {
    let id = Uuid::new_v4().to_string();
    let created_at = state::now_string();
    let groups_json = serde_json::to_string(allowed_groups)
        .map_err(|_| AppError::internal("分组序列化失败"))?;
    conn.execute(
        "INSERT INTO users (id, username, password_hash, role, allowed_groups, disabled, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            username,
            password_hash,
            role,
            groups_json,
            if disabled { 1 } else { 0 },
            created_at
        ],
    )?;
    get_user(conn, &id)?.ok_or_else(|| AppError::internal("创建成员失败"))
}

/// Authenticated request context, extracted from the `Authorization: Bearer` header.
pub struct AuthedUser {
    pub user: User,
    pub token_hash: String,
}

/// Authenticate a request using the `Authorization: Bearer <token>` header.
pub fn authenticate_headers(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<AuthedUser, AppError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| AppError::unauthorized("unauthorized", "缺少或无效的认证令牌"))?;

    let token_hash = hash_token(token);
    let conn = state.conn()?;
    let now = state::now_string();
    let sql = "SELECT u.id, u.username, u.role, u.allowed_groups, u.disabled, u.created_at
         FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = ?1 AND s.revoked = 0 AND s.expires_at > ?2";
    let user = conn
        .query_row(sql, params![token_hash, now], map_user)
        .optional()?
        .ok_or_else(|| AppError::unauthorized("unauthorized", "会话不存在或已过期"))?;

    if user.disabled {
        return Err(AppError::forbidden("account_disabled", "账号已被停用"));
    }

    Ok(AuthedUser { user, token_hash })
}

#[axum::async_trait]
impl FromRequestParts<AppState> for AuthedUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        authenticate_headers(state, &parts.headers)
    }
}
