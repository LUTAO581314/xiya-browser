use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::Duration as ChronoDuration;
use futures_util::StreamExt;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row, ToSql};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use uuid::Uuid;

use crate::api::ClientMeta;
use crate::audit;
use crate::auth::{AuthedUser, User};
use crate::config::Config;
use crate::error::AppError;
use crate::rbac;
use crate::state::{self, AppState};

const MEDIA_IO_BUFFER_BYTES: usize = 64 * 1024;
const MAX_MESSAGE_CHARS: usize = 4000;
const ORPHAN_MEDIA_RETENTION_HOURS: i64 = 24;
const SWEEP_INTERVAL_SECS: u64 = 15 * 60;

// 与桌面端 `team_hub.rs` 统一的团队作品/媒体错误码与文案。
pub(crate) const HUB_POST_NOT_FOUND_CODE: &str = "post_not_found";
pub(crate) const HUB_POST_NOT_FOUND_MESSAGE: &str = "作品不存在";
pub(crate) const HUB_MEDIA_NOT_FOUND_CODE: &str = "media_not_found";
pub(crate) const HUB_MEDIA_NOT_FOUND_MESSAGE: &str = "媒体文件不存在";
pub(crate) const HUB_MEDIA_PURGED_CODE: &str = "media_purged";
pub(crate) const HUB_MEDIA_PURGED_MESSAGE: &str = "该视频已发布并完成自动空间清理";

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubMessage {
    pub id: i64,
    pub channel_group: String,
    pub sender_id: String,
    pub sender_username: String,
    pub kind: String,
    pub body: String,
    pub post_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaMeta {
    pub id: String,
    pub post_id: Option<String>,
    pub group: String,
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub uploaded_by_id: String,
    pub uploaded_by_username: String,
    pub created_at: String,
    pub purged: bool,
    pub purged_reason: Option<String>,
    pub purged_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubPost {
    pub id: String,
    pub group: String,
    pub platform: String,
    pub title: String,
    pub body: String,
    pub hashtags: String,
    pub status: String,
    pub target_profile_id: Option<String>,
    pub target_profile_name: Option<String>,
    pub external_media_url: Option<String>,
    pub scheduled_at: Option<String>,
    pub claimed_by: Option<String>,
    pub claimed_profile_id: Option<String>,
    pub claimed_at: Option<String>,
    pub published_url: Option<String>,
    pub published_at: Option<String>,
    pub note: Option<String>,
    pub created_by_id: String,
    pub created_by_username: String,
    pub created_at: String,
    pub updated_at: String,
    pub media: Vec<MediaMeta>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStats {
    pub active_media_bytes: u64,
    pub active_media_count: i64,
    pub pending_media_bytes: u64,
    pub published_media_bytes: u64,
    pub purged_media_count: i64,
    pub media_pool_max_bytes: u64,
    pub max_media_bytes: usize,
    pub media_retention_hours: u64,
    pub pending_post_count: i64,
    pub claimed_post_count: i64,
    pub published_post_count: i64,
    pub needs_review_post_count: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessagesResponse {
    pub messages: Vec<HubMessage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostsResponse {
    pub posts: Vec<HubPost>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgePublishedResponse {
    pub purged_files: usize,
    pub freed_bytes: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListMessagesQuery {
    pub group: Option<String>,
    pub since_id: Option<i64>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMessageRequest {
    #[serde(default = "default_wildcard_group")]
    pub channel_group: String,
    pub body: String,
    pub post_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListPostsQuery {
    pub group: Option<String>,
    pub status: Option<String>,
    pub profile_id: Option<String>,
    pub platform: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePostRequest {
    #[serde(default = "default_wildcard_group")]
    pub group: String,
    pub platform: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub hashtags: String,
    pub target_profile_id: Option<String>,
    pub target_profile_name: Option<String>,
    pub external_media_url: Option<String>,
    pub scheduled_at: Option<String>,
    #[serde(default)]
    pub media_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePostStatusRequest {
    pub status: String,
    pub profile_id: Option<String>,
    pub published_url: Option<String>,
    pub note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadMediaQuery {
    #[serde(default = "default_wildcard_group")]
    pub group: String,
    pub file_name: String,
    pub mime_type: Option<String>,
}

fn default_wildcard_group() -> String {
    "*".to_string()
}

// ---------------------------------------------------------------------------
// RBAC & Validation
// ---------------------------------------------------------------------------

fn can_access_group(user: &User, group: &str) -> bool {
    if group == "*" {
        true
    } else {
        rbac::can_view_group(user, group)
    }
}

fn require_write_permission(user: &User) -> Result<(), AppError> {
    if rbac::is_viewer(user) {
        Err(AppError::forbidden(
            "forbidden",
            "viewer 不能执行团队协同写入操作",
        ))
    } else {
        Ok(())
    }
}

fn validate_group(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 || trimmed.chars().any(char::is_control) {
        return Err(AppError::bad_request("invalid_group", "团队分组名称无效"));
    }
    Ok(trimmed.to_string())
}

fn validate_id(id: &str, code: &str) -> Result<(), AppError> {
    let valid_len = !id.is_empty() && id.len() <= 128;
    let valid_chars = id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if valid_len && valid_chars {
        Ok(())
    } else {
        Err(AppError::bad_request(code, "标识符格式无效"))
    }
}

fn validate_post_status(status: &str) -> Result<&'static str, AppError> {
    match status {
        "pending" => Ok("pending"),
        "claimed" => Ok("claimed"),
        "published" => Ok("published"),
        "needs_review" => Ok("needs_review"),
        _ => Err(AppError::bad_request(
            "invalid_status",
            "状态必须是 pending/claimed/published/needs_review 之一",
        )),
    }
}

fn status_display_label(status: &str) -> &'static str {
    match status {
        "pending" => "待发布",
        "claimed" => "发布中",
        "published" => "已发布",
        "needs_review" => "需复核",
        _ => "未知",
    }
}

fn clean_optional_text(value: Option<String>, max_chars: usize, field: &str) -> Result<Option<String>, AppError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(AppError::bad_request(
            "invalid_request",
            format!("{field} 长度不能超过 {max_chars} 个字符"),
        ));
    }
    Ok(Some(trimmed.to_string()))
}

fn sanitize_file_name(raw: &str) -> Result<String, AppError> {
    let base = raw
        .trim()
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.chars().count() > 255 {
        return Err(AppError::bad_request("invalid_file_name", "文件名无效"));
    }
    Ok(trimmed.to_string())
}

fn sanitize_mime_type(raw: Option<String>) -> Result<String, AppError> {
    let Some(raw) = raw else {
        return Ok("application/octet-stream".to_string());
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("application/octet-stream".to_string());
    }
    if trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return Err(AppError::bad_request("invalid_mime_type", "MIME 类型无效"));
    }
    Ok(trimmed.to_string())
}

// ---------------------------------------------------------------------------
// Row Mappers & Helpers
// ---------------------------------------------------------------------------

const MESSAGE_COLUMNS: &str =
    "id, channel_group, sender_id, sender_username, kind, body, post_id, created_at";

fn map_message(row: &Row<'_>) -> rusqlite::Result<HubMessage> {
    Ok(HubMessage {
        id: row.get(0)?,
        channel_group: row.get(1)?,
        sender_id: row.get(2)?,
        sender_username: row.get(3)?,
        kind: row.get(4)?,
        body: row.get(5)?,
        post_id: row.get(6)?,
        created_at: row.get(7)?,
    })
}

const MEDIA_COLUMNS: &str =
    "id, post_id, group_name, file_name, mime_type, size_bytes, sha256, uploaded_by_id, uploaded_by_username, created_at, purged, purged_reason, purged_at";

fn map_media(row: &Row<'_>) -> rusqlite::Result<MediaMeta> {
    let purged: i64 = row.get(10)?;
    Ok(MediaMeta {
        id: row.get(0)?,
        post_id: row.get(1)?,
        group: row.get(2)?,
        file_name: row.get(3)?,
        mime_type: row.get(4)?,
        size_bytes: row.get(5)?,
        sha256: row.get(6)?,
        uploaded_by_id: row.get(7)?,
        uploaded_by_username: row.get(8)?,
        created_at: row.get(9)?,
        purged: purged != 0,
        purged_reason: row.get(11)?,
        purged_at: row.get(12)?,
    })
}

const POST_COLUMNS: &str =
    "id, group_name, platform, title, body, hashtags, status, target_profile_id, target_profile_name, external_media_url, scheduled_at, claimed_by, claimed_profile_id, claimed_at, published_url, published_at, note, created_by_id, created_by_username, created_at, updated_at";

fn map_post_without_media(row: &Row<'_>) -> rusqlite::Result<HubPost> {
    Ok(HubPost {
        id: row.get(0)?,
        group: row.get(1)?,
        platform: row.get(2)?,
        title: row.get(3)?,
        body: row.get(4)?,
        hashtags: row.get(5)?,
        status: row.get(6)?,
        target_profile_id: row.get(7)?,
        target_profile_name: row.get(8)?,
        external_media_url: row.get(9)?,
        scheduled_at: row.get(10)?,
        claimed_by: row.get(11)?,
        claimed_profile_id: row.get(12)?,
        claimed_at: row.get(13)?,
        published_url: row.get(14)?,
        published_at: row.get(15)?,
        note: row.get(16)?,
        created_by_id: row.get(17)?,
        created_by_username: row.get(18)?,
        created_at: row.get(19)?,
        updated_at: row.get(20)?,
        media: Vec::new(),
    })
}

fn list_media_for_post(conn: &Connection, post_id: &str) -> Result<Vec<MediaMeta>, AppError> {
    let sql = format!(
        "SELECT {MEDIA_COLUMNS} FROM team_media WHERE post_id = ?1 ORDER BY created_at ASC, id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([post_id], map_media)?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    Ok(items)
}

fn find_media_meta(conn: &Connection, media_id: &str) -> Result<Option<MediaMeta>, AppError> {
    let sql = format!("SELECT {MEDIA_COLUMNS} FROM team_media WHERE id = ?1");
    Ok(conn.query_row(&sql, [media_id], map_media).optional()?)
}

fn find_post(conn: &Connection, post_id: &str) -> Result<Option<HubPost>, AppError> {
    let sql = format!("SELECT {POST_COLUMNS} FROM team_posts WHERE id = ?1");
    let Some(mut post) = conn
        .query_row(&sql, [post_id], map_post_without_media)
        .optional()?
    else {
        return Ok(None);
    };
    post.media = list_media_for_post(conn, post_id)?;
    Ok(Some(post))
}

fn insert_notice_message(
    conn: &Connection,
    channel_group: &str,
    actor: &User,
    body: &str,
    post_id: Option<&str>,
    created_at: &str,
) -> Result<HubMessage, AppError> {
    conn.execute(
        "INSERT INTO team_messages (channel_group, sender_id, sender_username, kind, body, post_id, created_at)
         VALUES (?1, ?2, ?3, 'post_notice', ?4, ?5, ?6)",
        params![
            channel_group,
            actor.id,
            actor.username,
            body,
            post_id,
            created_at
        ],
    )?;
    let id = conn.last_insert_rowid();
    Ok(HubMessage {
        id,
        channel_group: channel_group.to_string(),
        sender_id: actor.id.clone(),
        sender_username: actor.username.clone(),
        kind: "post_notice".to_string(),
        body: body.to_string(),
        post_id: post_id.map(str::to_string),
        created_at: created_at.to_string(),
    })
}

fn remove_file_if_exists(path: &FsPath) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn staged_media_path(config: &Config, media_id: &str) -> PathBuf {
    config.media_dir().join(format!(".upload-{media_id}.pending"))
}

// ---------------------------------------------------------------------------
// Auto-Cleanup & Periodic Sweep
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, Copy)]
pub struct SweepOutcome {
    pub purged_files: usize,
    pub freed_bytes: u64,
}

/// Automatically purge expired published/orphan media and enforce the 1H1G
/// media pool quota (`media_pool_max_bytes`) by evicting oldest published blobs.
pub fn sweep_media(state: &AppState, incoming_bytes: u64) -> Result<SweepOutcome, AppError> {
    let conn = state.conn()?;
    let now = state::now();
    let now_str = state::format_time(now);
    let retention_hours = i64::try_from(state.config.media_retention_hours).unwrap_or(72);
    let published_cutoff = state::format_time(now - ChronoDuration::hours(retention_hours));
    let orphan_cutoff = state::format_time(now - ChronoDuration::hours(ORPHAN_MEDIA_RETENTION_HOURS));

    let mut outcome = SweepOutcome::default();

    // 1a) Purge non-purged media linked to `published` posts older than `media_retention_hours`.
    let expired_published: Vec<(String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.size_bytes
             FROM team_media m
             JOIN team_posts p ON p.id = m.post_id
             WHERE m.purged = 0
               AND p.status = 'published'
               AND COALESCE(p.published_at, p.updated_at, m.created_at) < ?1",
        )?;
        let rows = stmt.query_map([&published_cutoff], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    for (media_id, size_bytes) in expired_published {
        if let Err(err) = remove_file_if_exists(&state.config.media_path(&media_id)) {
            eprintln!("[team-server] failed to delete expired media {media_id}: {err}");
        }
        conn.execute(
            "UPDATE team_media
             SET purged = 1, purged_reason = '已发布超期自动清理', purged_at = ?1
             WHERE id = ?2",
            params![&now_str, &media_id],
        )?;
        outcome.purged_files += 1;
        outcome.freed_bytes = outcome.freed_bytes.saturating_add(size_bytes.max(0) as u64);
    }

    // 1b) Purge unlinked orphan media older than 24h.
    let expired_orphans: Vec<(String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, size_bytes
             FROM team_media
             WHERE purged = 0
               AND post_id IS NULL
               AND created_at < ?1",
        )?;
        let rows = stmt.query_map([&orphan_cutoff], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    for (media_id, size_bytes) in expired_orphans {
        if let Err(err) = remove_file_if_exists(&state.config.media_path(&media_id)) {
            eprintln!("[team-server] failed to delete orphan media {media_id}: {err}");
        }
        conn.execute(
            "UPDATE team_media
             SET purged = 1, purged_reason = '已发布超期自动清理', purged_at = ?1
             WHERE id = ?2",
            params![&now_str, &media_id],
        )?;
        outcome.purged_files += 1;
        outcome.freed_bytes = outcome.freed_bytes.saturating_add(size_bytes.max(0) as u64);
    }

    // 2) Enforce 1H1G pool quota by evicting oldest `published` media first.
    let mut active_bytes: u64 = conn
        .query_row(
            "SELECT COALESCE(SUM(size_bytes), 0) FROM team_media WHERE purged = 0",
            [],
            |row| row.get::<_, i64>(0),
        )?
        .max(0) as u64;

    while active_bytes.saturating_add(incoming_bytes) > state.config.media_pool_max_bytes {
        let next_published: Option<(String, i64)> = conn
            .query_row(
                "SELECT m.id, m.size_bytes
                 FROM team_media m
                 JOIN team_posts p ON p.id = m.post_id
                 WHERE m.purged = 0 AND p.status = 'published'
                 ORDER BY COALESCE(p.published_at, p.updated_at) ASC, m.created_at ASC
                 LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let Some((media_id, size_bytes)) = next_published else {
            return Err(AppError::payload_too_large(
                "media_pool_full",
                "服务端媒体池待发布素材已满，请先完成发布或清理已发布视频",
            ));
        };

        if let Err(err) = remove_file_if_exists(&state.config.media_path(&media_id)) {
            eprintln!("[team-server] failed to evict media {media_id}: {err}");
        }
        conn.execute(
            "UPDATE team_media
             SET purged = 1, purged_reason = '1H1G 媒体池配额循环淘汰', purged_at = ?1
             WHERE id = ?2",
            params![&now_str, &media_id],
        )?;
        let freed = size_bytes.max(0) as u64;
        active_bytes = active_bytes.saturating_sub(freed);
        outcome.purged_files += 1;
        outcome.freed_bytes = outcome.freed_bytes.saturating_add(freed);
    }

    // 3) Reclaim expired/revoked auth sessions so SQLite stays compact on 1C1G hosts.
    let _ = conn.execute(
        "DELETE FROM sessions WHERE revoked = 1 OR expires_at <= ?1",
        [&now_str],
    )?;

    // 4) Best-effort SQLite maintenance after each sweep: truncate the `-wal` file
    //    (auto-checkpoint reuses it but never shrinks it) and reclaim free pages via
    //    incremental auto_vacuum. Busy/locked conditions are logged and skipped.
    let _ = crate::db::best_effort_maintenance(&conn);

    Ok(outcome)
}

pub fn spawn_media_sweep_task(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(SWEEP_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        loop {
            interval.tick().await;
            if let Err(error) = sweep_media(&state, 0) {
                if error.code != "media_pool_full" {
                    eprintln!("[team-server] periodic media sweep failed: {}", error.message);
                }
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Messages Handlers
// ---------------------------------------------------------------------------

pub(crate) async fn list_messages(
    State(state): State<AppState>,
    authed: AuthedUser,
    Query(query): Query<ListMessagesQuery>,
) -> Result<Json<MessagesResponse>, AppError> {
    let group = validate_group(query.group.as_deref().unwrap_or("*"))?;
    if !can_access_group(&authed.user, &group) {
        return Err(AppError::forbidden("forbidden", "无权访问该频道消息"));
    }

    let since_id = query.since_id.unwrap_or(0).max(0);
    let limit = query.limit.unwrap_or(100).clamp(1, 500) as i64;

    let conn = state.conn()?;
    let messages = if since_id > 0 {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS}
             FROM team_messages
             WHERE channel_group = ?1 AND id > ?2
             ORDER BY id ASC
             LIMIT ?3"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![group, since_id, limit], map_message)?;
        rows.collect::<Result<Vec<_>, _>>()?
    } else {
        let sql = format!(
            "SELECT {MESSAGE_COLUMNS} FROM (
                SELECT {MESSAGE_COLUMNS}
                FROM team_messages
                WHERE channel_group = ?1
                ORDER BY id DESC
                LIMIT ?2
             ) ORDER BY id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![group, limit], map_message)?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    Ok(Json(MessagesResponse { messages }))
}

pub(crate) async fn create_message(
    State(state): State<AppState>,
    authed: AuthedUser,
    Json(request): Json<CreateMessageRequest>,
) -> Result<Response, AppError> {
    require_write_permission(&authed.user)?;
    let channel_group = validate_group(&request.channel_group)?;
    if !can_access_group(&authed.user, &channel_group) {
        return Err(AppError::forbidden("forbidden", "无权在该频道发言"));
    }

    let body = request.body.trim();
    if body.is_empty() || body.chars().count() > MAX_MESSAGE_CHARS {
        return Err(AppError::bad_request(
            "invalid_message",
            "消息内容不能为空且不超过 4000 个字符",
        ));
    }

    let post_id = clean_optional_text(request.post_id, 128, "postId")?;
    if let Some(ref pid) = post_id {
        validate_id(pid, "invalid_post_id")?;
    }

    let created_at = state::now_string();
    let conn = state.conn()?;
    if let Some(ref pid) = post_id {
        let post = find_post(&conn, pid)?.ok_or_else(|| {
            AppError::not_found(HUB_POST_NOT_FOUND_CODE, HUB_POST_NOT_FOUND_MESSAGE)
        })?;
        if !can_access_group(&authed.user, &post.group) {
            return Err(AppError::forbidden("forbidden", "无权关联该作品"));
        }
    }

    conn.execute(
        "INSERT INTO team_messages (channel_group, sender_id, sender_username, kind, body, post_id, created_at)
         VALUES (?1, ?2, ?3, 'chat', ?4, ?5, ?6)",
        params![
            &channel_group,
            &authed.user.id,
            &authed.user.username,
            body,
            &post_id,
            &created_at
        ],
    )?;
    let id = conn.last_insert_rowid();
    let msg = HubMessage {
        id,
        channel_group,
        sender_id: authed.user.id,
        sender_username: authed.user.username,
        kind: "chat".to_string(),
        body: body.to_string(),
        post_id,
        created_at,
    };

    Ok((StatusCode::CREATED, Json(msg)).into_response())
}

// ---------------------------------------------------------------------------
// Posts Handlers
// ---------------------------------------------------------------------------

pub(crate) async fn list_posts(
    State(state): State<AppState>,
    authed: AuthedUser,
    Query(query): Query<ListPostsQuery>,
) -> Result<Json<PostsResponse>, AppError> {
    let group_filter = match query.group.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let group = validate_group(raw)?;
            if !can_access_group(&authed.user, &group) {
                return Err(AppError::forbidden("forbidden", "无权访问该分组作品"));
            }
            Some(group)
        }
        None => None,
    };

    let status_filter = match query.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(validate_post_status(raw)?.to_string()),
        None => None,
    };
    let profile_filter = query
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let platform_filter = query
        .platform
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let limit = query.limit.unwrap_or(100).clamp(1, 500);

    let mut sql = format!("SELECT {POST_COLUMNS} FROM team_posts WHERE 1 = 1");
    let mut query_params: Vec<Box<dyn ToSql>> = Vec::new();

    if let Some(group) = &group_filter {
        sql.push_str(" AND group_name = ?");
        query_params.push(Box::new(group.clone()));
    }
    if let Some(status) = &status_filter {
        sql.push_str(" AND status = ?");
        query_params.push(Box::new(status.clone()));
    }
    if let Some(profile_id) = &profile_filter {
        sql.push_str(" AND (target_profile_id = ? OR claimed_profile_id = ?)");
        query_params.push(Box::new(profile_id.clone()));
        query_params.push(Box::new(profile_id.clone()));
    }
    if let Some(platform) = &platform_filter {
        sql.push_str(" AND LOWER(platform) = LOWER(?)");
        query_params.push(Box::new(platform.clone()));
    }

    sql.push_str(" ORDER BY created_at DESC, id DESC");

    let conn = state.conn()?;
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(query_params.iter()))?;
    let mut posts = Vec::new();
    while let Some(row) = rows.next()? {
        let mut post = map_post_without_media(row)?;
        if can_access_group(&authed.user, &post.group) {
            post.media = list_media_for_post(&conn, &post.id)?;
            posts.push(post);
            if posts.len() >= limit {
                break;
            }
        }
    }

    Ok(Json(PostsResponse { posts }))
}

pub(crate) async fn create_post(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Json(request): Json<CreatePostRequest>,
) -> Result<Response, AppError> {
    require_write_permission(&authed.user)?;
    let group = validate_group(&request.group)?;
    if !can_access_group(&authed.user, &group) {
        return Err(AppError::forbidden("forbidden", "无权在该分组创建作品"));
    }

    let platform = request.platform.trim();
    if platform.is_empty() || platform.chars().count() > 64 || platform.chars().any(char::is_control) {
        return Err(AppError::bad_request("invalid_platform", "平台名称无效"));
    }
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 256 {
        return Err(AppError::bad_request(
            "invalid_title",
            "标题不能为空且不超过 256 个字符",
        ));
    }
    let body = request.body.trim();
    if body.chars().count() > 10_000 {
        return Err(AppError::bad_request(
            "invalid_body",
            "正文不能超过 10000 个字符",
        ));
    }
    let hashtags = request.hashtags.trim();
    if hashtags.chars().count() > 1000 {
        return Err(AppError::bad_request(
            "invalid_hashtags",
            "标签不能超过 1000 个字符",
        ));
    }

    let target_profile_id = clean_optional_text(request.target_profile_id, 128, "targetProfileId")?;
    let target_profile_name =
        clean_optional_text(request.target_profile_name, 128, "targetProfileName")?;
    let external_media_url =
        clean_optional_text(request.external_media_url, 2048, "externalMediaUrl")?;
    if let Some(ref url) = external_media_url {
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return Err(AppError::bad_request(
                "invalid_url",
                "externalMediaUrl 必须以 http:// 或 https:// 开头",
            ));
        }
    }
    let scheduled_at = clean_optional_text(request.scheduled_at, 64, "scheduledAt")?;

    let mut unique_media_ids = Vec::new();
    let mut seen_media = HashSet::new();
    for raw_id in &request.media_ids {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            continue;
        }
        validate_id(trimmed, "invalid_media_id")?;
        if seen_media.insert(trimmed.to_string()) {
            unique_media_ids.push(trimmed.to_string());
        }
    }

    let post_id = Uuid::new_v4().to_string();
    let now = state::now_string();

    let mut conn = state.conn()?;
    let tx = conn.transaction()?;

    for media_id in &unique_media_ids {
        let media = find_media_meta(&tx, media_id)?.ok_or_else(|| {
            AppError::not_found(HUB_MEDIA_NOT_FOUND_CODE, HUB_MEDIA_NOT_FOUND_MESSAGE)
        })?;
        if !can_access_group(&authed.user, &media.group) {
            return Err(AppError::forbidden("forbidden", "无权关联该媒体素材"));
        }
        if media.group != group {
            return Err(AppError::bad_request(
                "media_group_mismatch",
                "媒体素材与作品分组不一致",
            ));
        }
        if media.post_id.is_some() {
            return Err(AppError::conflict(
                "media_already_linked",
                "媒体素材已关联其他作品",
            ));
        }
        if media.purged {
            return Err(AppError::new(
                StatusCode::GONE,
                HUB_MEDIA_PURGED_CODE,
                HUB_MEDIA_PURGED_MESSAGE,
            ));
        }
    }

    tx.execute(
        "INSERT INTO team_posts (
            id, group_name, platform, title, body, hashtags, status,
            target_profile_id, target_profile_name, external_media_url, scheduled_at,
            created_by_id, created_by_username, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            &post_id,
            &group,
            platform,
            title,
            body,
            hashtags,
            &target_profile_id,
            &target_profile_name,
            &external_media_url,
            &scheduled_at,
            &authed.user.id,
            &authed.user.username,
            &now,
            &now,
        ],
    )?;

    for media_id in &unique_media_ids {
        tx.execute(
            "UPDATE team_media SET post_id = ?1 WHERE id = ?2",
            params![&post_id, media_id],
        )?;
    }

    audit::record_ctx(
        &tx,
        "hub_post_created",
        Some(&authed.user),
        Some(&post_id),
        Some(json!({
            "group": &group,
            "platform": platform,
            "title": title,
            "mediaCount": unique_media_ids.len(),
        })),
        &meta.context(),
    )?;

    let notice_body = format!("发布了新作品【{}】：{}", platform, title);
    insert_notice_message(
        &tx,
        &group,
        &authed.user,
        &notice_body,
        Some(&post_id),
        &now,
    )?;

    tx.commit()?;

    let created = find_post(&conn, &post_id)?
        .ok_or_else(|| AppError::internal("读取新建作品失败"))?;
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

pub(crate) async fn update_post_status(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(post_id): Path<String>,
    Json(request): Json<UpdatePostStatusRequest>,
) -> Result<Json<HubPost>, AppError> {
    require_write_permission(&authed.user)?;
    validate_id(&post_id, "invalid_post_id")?;
    let next_status = validate_post_status(request.status.trim())?;
    let profile_id = clean_optional_text(request.profile_id, 128, "profileId")?;
    let published_url = clean_optional_text(request.published_url, 2048, "publishedUrl")?;
    if let Some(ref url) = published_url {
        let lower = url.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return Err(AppError::bad_request(
                "invalid_url",
                "publishedUrl 必须以 http:// 或 https:// 开头",
            ));
        }
    }
    let note = clean_optional_text(request.note, 2000, "note")?;

    let mut conn = state.conn()?;
    let existing = find_post(&conn, &post_id)?.ok_or_else(|| {
        AppError::not_found(HUB_POST_NOT_FOUND_CODE, HUB_POST_NOT_FOUND_MESSAGE)
    })?;
    if !can_access_group(&authed.user, &existing.group) {
        return Err(AppError::forbidden("forbidden", "无权操作该作品"));
    }

    let now = state::now_string();
    let mut claimed_by = existing.claimed_by.clone();
    let mut claimed_profile_id = existing.claimed_profile_id.clone();
    let mut claimed_at = existing.claimed_at.clone();
    let mut next_published_url = existing.published_url.clone();
    let mut published_at = existing.published_at.clone();
    let mut next_note = existing.note.clone();

    match next_status {
        "claimed" => {
            claimed_by = Some(authed.user.username.clone());
            claimed_at = Some(now.clone());
            if let Some(pid) = profile_id.clone() {
                claimed_profile_id = Some(pid);
            }
        }
        "published" => {
            published_at = Some(now.clone());
            if claimed_by.is_none() {
                claimed_by = Some(authed.user.username.clone());
            }
            if let Some(pid) = profile_id.clone() {
                claimed_profile_id = Some(pid);
            }
            if let Some(url) = published_url.clone() {
                next_published_url = Some(url);
            }
        }
        "pending" => {
            claimed_by = None;
            claimed_profile_id = profile_id.clone();
            claimed_at = None;
            published_at = None;
            if let Some(url) = published_url.clone() {
                next_published_url = Some(url);
            }
        }
        "needs_review" => {
            if let Some(pid) = profile_id.clone() {
                claimed_profile_id = Some(pid);
            }
            if let Some(url) = published_url.clone() {
                next_published_url = Some(url);
            }
        }
        _ => {}
    }

    if let Some(note_val) = note.clone() {
        next_note = Some(note_val);
    }

    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE team_posts
         SET status = ?1,
             claimed_by = ?2,
             claimed_profile_id = ?3,
             claimed_at = ?4,
             published_url = ?5,
             published_at = ?6,
             note = ?7,
             updated_at = ?8
         WHERE id = ?9",
        params![
            next_status,
            &claimed_by,
            &claimed_profile_id,
            &claimed_at,
            &next_published_url,
            &published_at,
            &next_note,
            &now,
            &post_id,
        ],
    )?;

    audit::record_ctx(
        &tx,
        "hub_post_status_changed",
        Some(&authed.user),
        Some(&post_id),
        Some(json!({
            "group": &existing.group,
            "fromStatus": &existing.status,
            "toStatus": next_status,
            "profileId": &claimed_profile_id,
            "publishedUrl": &next_published_url,
            "note": &next_note,
        })),
        &meta.context(),
    )?;

    let mut notice_body = format!(
        "作品《{}》状态更新为「{}」",
        existing.title,
        status_display_label(next_status)
    );
    if let Some(ref url) = next_published_url {
        if next_status == "published" {
            notice_body.push_str(&format!("：{url}"));
        }
    } else if let Some(ref n) = note {
        notice_body.push_str(&format!("（{n}）"));
    }

    insert_notice_message(
        &tx,
        &existing.group,
        &authed.user,
        &notice_body,
        Some(&post_id),
        &now,
    )?;

    tx.commit()?;

    let updated = find_post(&conn, &post_id)?
        .ok_or_else(|| AppError::internal("读取更新后作品失败"))?;
    Ok(Json(updated))
}

pub(crate) async fn delete_post(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(post_id): Path<String>,
) -> Result<StatusCode, AppError> {
    validate_id(&post_id, "invalid_post_id")?;

    let mut conn = state.conn()?;
    let post = find_post(&conn, &post_id)?.ok_or_else(|| {
        AppError::not_found(HUB_POST_NOT_FOUND_CODE, HUB_POST_NOT_FOUND_MESSAGE)
    })?;

    let is_creator = !rbac::is_viewer(&authed.user) && post.created_by_id == authed.user.id;
    if !rbac::is_admin(&authed.user) && !is_creator {
        return Err(AppError::forbidden(
            "forbidden",
            "只有作品创建者或管理员可以删除作品",
        ));
    }
    if !can_access_group(&authed.user, &post.group) {
        return Err(AppError::forbidden("forbidden", "无权删除该分组作品"));
    }

    for media in &post.media {
        if let Err(err) = remove_file_if_exists(&state.config.media_path(&media.id)) {
            eprintln!("[team-server] failed to delete post media {}: {err}", media.id);
        }
    }

    let tx = conn.transaction()?;
    tx.execute("DELETE FROM team_media WHERE post_id = ?1", [&post_id])?;
    tx.execute("DELETE FROM team_posts WHERE id = ?1", [&post_id])?;
    audit::record_ctx(
        &tx,
        "hub_post_deleted",
        Some(&authed.user),
        Some(&post_id),
        Some(json!({
            "group": &post.group,
            "title": &post.title,
            "mediaCount": post.media.len(),
        })),
        &meta.context(),
    )?;
    tx.commit()?;

    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Media Streaming Upload & Range Download
// ---------------------------------------------------------------------------

pub(crate) async fn upload_media(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Query(query): Query<UploadMediaQuery>,
    request: Request,
) -> Result<Response, AppError> {
    require_write_permission(&authed.user)?;
    let group = validate_group(&query.group)?;
    if !can_access_group(&authed.user, &group) {
        return Err(AppError::forbidden("forbidden", "无权在该分组上传媒体"));
    }
    let file_name = sanitize_file_name(&query.file_name)?;
    let mime_type = sanitize_mime_type(query.mime_type)?;

    let max_bytes = state.config.max_media_bytes;
    let content_length = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());

    if let Some(len) = content_length {
        if len > max_bytes as u64 {
            return Err(AppError::payload_too_large(
                "media_too_large",
                "媒体文件超过服务端单文件大小上限",
            ));
        }
    }

    let _permit = state
        .media_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| AppError::internal("媒体并发控制不可用"))?;

    sweep_media(&state, content_length.unwrap_or(0))?;

    let media_id = Uuid::new_v4().to_string();
    let staged = staged_media_path(&state.config, &media_id);
    let (sha256, size_bytes) = stream_request_to_staged_media(request, &staged, max_bytes).await?;

    if size_bytes == 0 {
        let _ = remove_file_if_exists(&staged);
        return Err(AppError::bad_request("invalid_request", "媒体文件不能为空"));
    }

    if content_length.is_none_or(|declared| (size_bytes as u64) > declared) {
        if let Err(err) = sweep_media(&state, size_bytes as u64) {
            let _ = remove_file_if_exists(&staged);
            return Err(err);
        }
    }

    let final_path = state.config.media_path(&media_id);
    if let Err(err) = fs::rename(&staged, &final_path) {
        let _ = remove_file_if_exists(&staged);
        return Err(err.into());
    }

    let created_at = state::now_string();
    let conn = state.conn()?;
    let insert_result = (|| -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO team_media (
                id, post_id, group_name, file_name, mime_type, size_bytes, sha256,
                uploaded_by_id, uploaded_by_username, created_at, purged
             ) VALUES (?1, NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0)",
            params![
                &media_id,
                &group,
                &file_name,
                &mime_type,
                size_bytes,
                &sha256,
                &authed.user.id,
                &authed.user.username,
                &created_at,
            ],
        )?;
        audit::record_ctx(
            &conn,
            "hub_media_uploaded",
            Some(&authed.user),
            Some(&media_id),
            Some(json!({
                "group": &group,
                "fileName": &file_name,
                "mimeType": &mime_type,
                "sizeBytes": size_bytes,
            })),
            &meta.context(),
        )?;
        Ok(())
    })();

    if let Err(err) = insert_result {
        let _ = remove_file_if_exists(&final_path);
        return Err(err);
    }

    let media_meta = MediaMeta {
        id: media_id,
        post_id: None,
        group,
        file_name,
        mime_type,
        size_bytes,
        sha256,
        uploaded_by_id: authed.user.id,
        uploaded_by_username: authed.user.username,
        created_at,
        purged: false,
        purged_reason: None,
        purged_at: None,
    };

    Ok((StatusCode::CREATED, Json(media_meta)).into_response())
}

async fn stream_request_to_staged_media(
    request: Request,
    staged: &FsPath,
    max_bytes: usize,
) -> Result<(String, i64), AppError> {
    let file = tokio::fs::File::create(staged).await?;
    let mut writer = tokio::io::BufWriter::with_capacity(MEDIA_IO_BUFFER_BYTES, file);
    let mut hasher = Sha256::new();
    let mut total_bytes: usize = 0;
    let mut stream = request.into_body().into_data_stream();

    while let Some(chunk_result) = stream.next().await {
        let chunk = match chunk_result {
            Ok(chunk) => chunk,
            Err(error) => {
                drop(writer);
                let _ = remove_file_if_exists(staged);
                eprintln!("[team-server] media upload stream error: {error}");
                return Err(AppError::bad_request(
                    "upload_aborted",
                    "读取媒体上传流失败",
                ));
            }
        };

        if total_bytes.saturating_add(chunk.len()) > max_bytes {
            drop(writer);
            let _ = remove_file_if_exists(staged);
            return Err(AppError::payload_too_large(
                "media_too_large",
                "媒体文件超过服务端单文件大小上限",
            ));
        }

        if let Err(error) = writer.write_all(&chunk).await {
            drop(writer);
            let _ = remove_file_if_exists(staged);
            return Err(error.into());
        }
        hasher.update(&chunk);
        total_bytes += chunk.len();
    }

    if let Err(error) = writer.flush().await {
        drop(writer);
        let _ = remove_file_if_exists(staged);
        return Err(error.into());
    }
    let file = writer.into_inner();
    if let Err(error) = file.sync_all().await {
        drop(file);
        let _ = remove_file_if_exists(staged);
        return Err(error.into());
    }
    drop(file);

    let size_bytes = i64::try_from(total_bytes).map_err(|_| {
        AppError::payload_too_large("media_too_large", "媒体文件超过服务端单文件大小上限")
    })?;
    Ok((hex::encode(hasher.finalize()), size_bytes))
}

#[derive(Debug, Clone, Copy)]
struct ByteRange {
    start: u64,
    end: u64,
}

fn parse_single_range(range_header: &str, file_size: u64) -> Option<ByteRange> {
    if file_size == 0 {
        return None;
    }
    let spec = range_header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_part, end_part) = spec.split_once('-')?;
    let start_part = start_part.trim();
    let end_part = end_part.trim();

    if start_part.is_empty() {
        let suffix_len = end_part.parse::<u64>().ok()?;
        if suffix_len == 0 {
            return None;
        }
        let start = file_size.saturating_sub(suffix_len);
        let end = file_size - 1;
        return Some(ByteRange { start, end });
    }

    let start = start_part.parse::<u64>().ok()?;
    if start >= file_size {
        return None;
    }
    let end = if end_part.is_empty() {
        file_size - 1
    } else {
        let parsed_end = end_part.parse::<u64>().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end.min(file_size - 1)
    };
    Some(ByteRange { start, end })
}

pub(crate) async fn download_media(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(media_id): Path<String>,
    req_headers: HeaderMap,
) -> Result<Response, AppError> {
    validate_id(&media_id, "invalid_media_id")?;

    let media = {
        let conn = state.conn()?;
        find_media_meta(&conn, &media_id)?.ok_or_else(|| {
            AppError::not_found(HUB_MEDIA_NOT_FOUND_CODE, HUB_MEDIA_NOT_FOUND_MESSAGE)
        })?
    };

    if !can_access_group(&authed.user, &media.group) {
        return Err(AppError::forbidden("forbidden", "无权下载该媒体文件"));
    }

    if media.purged {
        return Err(AppError::new(
            StatusCode::GONE,
            HUB_MEDIA_PURGED_CODE,
            HUB_MEDIA_PURGED_MESSAGE,
        ));
    }

    let path = state.config.media_path(&media_id);
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(AppError::not_found("media_missing", "媒体文件实体已丢失"));
        }
        Err(error) => return Err(error.into()),
    };

    let file_size = file.metadata().await?.len();

    let (status, start, remaining) = if let Some(raw_range) = req_headers.get(header::RANGE) {
        let raw_range = raw_range.to_str().unwrap_or_default();
        let Some(range) = parse_single_range(raw_range, file_size) else {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{file_size}"))
                    .map_err(|_| AppError::internal("生成响应头失败"))?,
            );
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response());
        };
        file.seek(io::SeekFrom::Start(range.start)).await?;
        (
            StatusCode::PARTIAL_CONTENT,
            range.start,
            range.end - range.start + 1,
        )
    } else {
        (StatusCode::OK, 0, file_size)
    };

    let mut headers = HeaderMap::new();
    let content_type = HeaderValue::from_str(&media.mime_type)
        .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&remaining.to_string())
            .map_err(|_| AppError::internal("生成响应头失败"))?,
    );
    headers.insert(
        HeaderName::from_static("x-media-sha256"),
        HeaderValue::from_str(&media.sha256).map_err(|_| AppError::internal("生成响应头失败"))?,
    );

    if status == StatusCode::PARTIAL_CONTENT {
        let end = start + remaining - 1;
        headers.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{file_size}"))
                .map_err(|_| AppError::internal("生成响应头失败"))?,
        );
    }

    let stream = futures_util::stream::unfold(
        Some((file, vec![0u8; MEDIA_IO_BUFFER_BYTES], remaining)),
        |state| async move {
            let (mut file, mut buf, left) = state?;
            if left == 0 {
                return None;
            }
            let max_read = (buf.len() as u64).min(left) as usize;
            match file.read(&mut buf[..max_read]).await {
                Ok(0) => None,
                Ok(n) => {
                    let chunk = Bytes::copy_from_slice(&buf[..n]);
                    let next_left = left - (n as u64);
                    Some((Ok::<Bytes, io::Error>(chunk), Some((file, buf, next_left))))
                }
                Err(err) => Some((Err(err), None)),
            }
        },
    );

    Ok((status, headers, Body::from_stream(stream)).into_response())
}

// ---------------------------------------------------------------------------
// Stats & Manual Purge
// ---------------------------------------------------------------------------

pub(crate) async fn get_stats(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Json<HubStats>, AppError> {
    let conn = state.conn()?;

    let active_media_bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(size_bytes), 0) FROM team_media WHERE purged = 0",
        [],
        |row| row.get(0),
    )?;
    let active_media_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM team_media WHERE purged = 0",
        [],
        |row| row.get(0),
    )?;
    let purged_media_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM team_media WHERE purged != 0",
        [],
        |row| row.get(0),
    )?;
    let published_media_bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(m.size_bytes), 0)
         FROM team_media m
         JOIN team_posts p ON p.id = m.post_id
         WHERE m.purged = 0 AND p.status = 'published'",
        [],
        |row| row.get(0),
    )?;
    let pending_media_bytes = (active_media_bytes - published_media_bytes).max(0) as u64;

    let mut pending_post_count = 0i64;
    let mut claimed_post_count = 0i64;
    let mut published_post_count = 0i64;
    let mut needs_review_post_count = 0i64;

    {
        let mut stmt = conn.prepare("SELECT group_name, status FROM team_posts")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let group_name: String = row.get(0)?;
            let status: String = row.get(1)?;
            if !can_access_group(&authed.user, &group_name) {
                continue;
            }
            match status.as_str() {
                "pending" => pending_post_count += 1,
                "claimed" => claimed_post_count += 1,
                "published" => published_post_count += 1,
                "needs_review" => needs_review_post_count += 1,
                _ => {}
            }
        }
    }

    Ok(Json(HubStats {
        active_media_bytes: active_media_bytes.max(0) as u64,
        active_media_count,
        pending_media_bytes,
        published_media_bytes: published_media_bytes.max(0) as u64,
        purged_media_count,
        media_pool_max_bytes: state.config.media_pool_max_bytes,
        max_media_bytes: state.config.max_media_bytes,
        media_retention_hours: state.config.media_retention_hours,
        pending_post_count,
        claimed_post_count,
        published_post_count,
        needs_review_post_count,
    }))
}

pub(crate) async fn purge_published(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
) -> Result<Json<PurgePublishedResponse>, AppError> {
    rbac::require_admin(&authed.user)?;

    let mut conn = state.conn()?;
    let now = state::now_string();
    let targets: Vec<(String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.size_bytes
             FROM team_media m
             JOIN team_posts p ON p.id = m.post_id
             WHERE m.purged = 0 AND p.status = 'published'",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let mut purged_files = 0usize;
    let mut freed_bytes = 0u64;

    let tx = conn.transaction()?;
    for (media_id, size_bytes) in targets {
        if let Err(err) = remove_file_if_exists(&state.config.media_path(&media_id)) {
            eprintln!("[team-server] failed to purge published media {media_id}: {err}");
        }
        tx.execute(
            "UPDATE team_media
             SET purged = 1, purged_reason = '管理员手动清理已发布媒体', purged_at = ?1
             WHERE id = ?2",
            params![&now, &media_id],
        )?;
        purged_files += 1;
        freed_bytes = freed_bytes.saturating_add(size_bytes.max(0) as u64);
    }

    audit::record_ctx(
        &tx,
        "hub_media_purged",
        Some(&authed.user),
        None,
        Some(json!({
            "purgedFiles": purged_files,
            "freedBytes": freed_bytes,
        })),
        &meta.context(),
    )?;
    tx.commit()?;

    Ok(Json(PurgePublishedResponse {
        purged_files,
        freed_bytes,
    }))
}
