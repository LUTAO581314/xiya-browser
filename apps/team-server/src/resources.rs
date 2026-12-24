use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::ClientMeta;
use crate::auth::AuthedUser;
use crate::config::MAX_METADATA_BYTES;
use crate::error::AppError;
use crate::state::{now_string, AppState};
use crate::{audit, rbac, sync};

const META_COLUMNS: &str =
    "kind, resource_id, group_name, revision, created_by, updated_by, updated_at";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ResourceMeta {
    kind: String,
    resource_id: String,
    group: String,
    revision: i64,
    created_by: String,
    updated_by: String,
    updated_at: String,
}

#[derive(Serialize)]
struct ResourceCatalog {
    resources: Vec<ResourceMeta>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct UploadQuery {
    expected_revision: i64,
    group: String,
}

fn map_meta(row: &Row<'_>) -> rusqlite::Result<ResourceMeta> {
    Ok(ResourceMeta {
        kind: row.get(0)?,
        resource_id: row.get(1)?,
        group: row.get(2)?,
        revision: row.get(3)?,
        created_by: row.get(4)?,
        updated_by: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn find_meta(
    conn: &Connection,
    kind: &str,
    resource_id: &str,
) -> Result<Option<ResourceMeta>, AppError> {
    let sql =
        format!("SELECT {META_COLUMNS} FROM team_resources WHERE kind = ?1 AND resource_id = ?2");
    Ok(conn
        .query_row(&sql, params![kind, resource_id], map_meta)
        .optional()?)
}

fn resource_missing() -> AppError {
    AppError::not_found("resource_not_found", "资源不存在")
}

fn validate_resource(kind: &str, resource_id: &str) -> Result<(), AppError> {
    if !matches!(kind, "profile" | "proxy" | "extension") {
        return Err(AppError::bad_request(
            "invalid_resource_kind",
            "资源类型无效",
        ));
    }
    rbac::validate_profile_id(resource_id).map_err(|_| {
        AppError::bad_request(
            "invalid_resource_id",
            "资源 ID 只能包含字母、数字、- 和 _，且长度不超过 128",
        )
    })
}

pub(crate) async fn list(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Response, AppError> {
    let conn = state.conn()?;
    let sql = format!("SELECT {META_COLUMNS} FROM team_resources ORDER BY kind, resource_id");
    let mut statement = conn.prepare(&sql)?;
    let mut resources = Vec::new();
    for row in statement.query_map([], map_meta)? {
        let meta = row?;
        if rbac::can_view_group(&authed.user, &meta.group) {
            resources.push(meta);
        }
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(ResourceCatalog { resources }),
    )
        .into_response())
}

pub(crate) async fn download(
    State(state): State<AppState>,
    authed: AuthedUser,
    client_meta: ClientMeta,
    Path((kind, resource_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    validate_resource(&kind, &resource_id)?;
    let _permit = state
        .snapshot_semaphore
        .acquire()
        .await
        .map_err(|_| AppError::internal("资源并发控制不可用"))?;
    let conn = state.conn()?;
    let meta = find_meta(&conn, &kind, &resource_id)?
        .filter(|entry| rbac::can_view_group(&authed.user, &entry.group))
        .ok_or_else(resource_missing)?;
    let payload: Vec<u8> = conn.query_row(
        "SELECT encrypted_payload FROM team_resources WHERE kind = ?1 AND resource_id = ?2",
        params![kind, resource_id],
        |row| row.get(0),
    )?;
    audit::record_ctx(
        &conn,
        "team_resource_downloaded",
        Some(&authed.user),
        Some(&meta.resource_id),
        Some(json!({"kind": meta.kind, "group": meta.group, "revision": meta.revision})),
        &client_meta.context(),
    )?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-resource-revision",
        HeaderValue::from_str(&meta.revision.to_string())
            .map_err(|_| AppError::internal("生成资源版本响应头失败"))?,
    );
    Ok((headers, payload).into_response())
}

pub(crate) async fn upload(
    State(state): State<AppState>,
    authed: AuthedUser,
    client_meta: ClientMeta,
    Path((kind, resource_id)): Path<(String, String)>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<Response, AppError> {
    if rbac::is_viewer(&authed.user) {
        return Err(AppError::forbidden("forbidden", "viewer 不能上传团队资源"));
    }
    validate_resource(&kind, &resource_id)?;
    if kind == "extension" {
        rbac::require_admin(&authed.user)?;
    }
    if query.expected_revision < 0 {
        return Err(AppError::bad_request(
            "invalid_request",
            "expectedRevision 不能为负数",
        ));
    }
    let group = query.group.trim();
    if group != query.group
        || group.is_empty()
        || group == "*"
        || group.len() > 128
        || group.chars().any(char::is_control)
    {
        return Err(AppError::bad_request(
            "invalid_group",
            "请选择具体的团队分组",
        ));
    }
    if !rbac::is_admin(&authed.user) && !rbac::can_view_group(&authed.user, group) {
        return Err(AppError::forbidden(
            "forbidden",
            "无权上传到未授权分组",
        ));
    }

    // Bound buffering using the requested kind, even for chunked uploads.
    let _permit = state
        .snapshot_semaphore
        .acquire()
        .await
        .map_err(|_| AppError::internal("资源并发控制不可用"))?;
    let limit = if kind == "extension" {
        state.config.max_snapshot_bytes
    } else {
        MAX_METADATA_BYTES
    };
    let mut chunks = request.into_body().into_data_stream();
    let mut payload = Vec::new();
    while let Some(chunk) = chunks.next().await {
        let chunk =
            chunk.map_err(|_| AppError::bad_request("invalid_request", "无法读取资源请求体"))?;
        if chunk.len() > limit - payload.len() {
            return Err(AppError::payload_too_large(
                "resource_too_large",
                "密文资源超过大小上限",
            ));
        }
        payload.extend_from_slice(&chunk);
    }
    if payload.is_empty() {
        return Err(AppError::bad_request("invalid_request", "密文资源不能为空"));
    }

    let mut conn = state.conn()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let prior = find_meta(&tx, &kind, &resource_id)?;
    if !rbac::is_admin(&authed.user) {
        if let Some(entry) = &prior {
            if entry.created_by != authed.user.id {
                return Err(AppError::forbidden(
                    "resource_not_owned",
                    "无权修改他人创建的团队资源",
                ));
            }
            if !rbac::can_view_group(&authed.user, &entry.group) {
                return Err(AppError::forbidden(
                    "resource_not_owned",
                    "无权访问或修改该团队资源的原分组",
                ));
            }
        }
    }
    let current_revision = prior.as_ref().map_or(0, |meta| meta.revision);
    if query.expected_revision != current_revision {
        return Err(sync::revision_conflict(current_revision));
    }
    if prior.as_ref().is_some_and(|entry| entry.group != group) {
        return Err(AppError::conflict(
            "resource_group_conflict",
            "已发布资源的授权分组保持不变",
        ));
    }
    let revision = current_revision
        .checked_add(1)
        .ok_or_else(|| AppError::internal("资源版本号超出范围"))?;
    let username = authed.user.username.clone();
    let creator_id = authed.user.id.clone();
    let meta = ResourceMeta {
        kind,
        resource_id,
        group: group.to_owned(),
        revision,
        created_by: prior.map_or_else(|| creator_id, |entry| entry.created_by),
        updated_by: username,
        updated_at: now_string(),
    };
    tx.execute(
        "INSERT INTO team_resources
           (kind, resource_id, group_name, revision, created_by, updated_by, updated_at, encrypted_payload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(kind, resource_id) DO UPDATE SET revision = excluded.revision, updated_by = excluded.updated_by,
           updated_at = excluded.updated_at, encrypted_payload = excluded.encrypted_payload",
        params![meta.kind, meta.resource_id, meta.group, meta.revision, meta.created_by,
                meta.updated_by, meta.updated_at, payload],
    )?;
    audit::record_ctx(
        &tx,
        "team_resource_published",
        Some(&authed.user),
        Some(&meta.resource_id),
        Some(json!({"kind": meta.kind, "group": meta.group, "revision": meta.revision})),
        &client_meta.context(),
    )?;
    tx.commit()?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(meta)).into_response())
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    authed: AuthedUser,
    client_meta: ClientMeta,
    Path((kind, resource_id)): Path<(String, String)>,
) -> Result<StatusCode, AppError> {
    rbac::require_admin(&authed.user)?;
    validate_resource(&kind, &resource_id)?;

    let mut conn = state.conn()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(prior) = find_meta(&tx, &kind, &resource_id)? else {
        return Err(resource_missing());
    };
    let deleted = tx.execute(
        "DELETE FROM team_resources WHERE kind = ?1 AND resource_id = ?2",
        params![&kind, &resource_id],
    )?;
    if deleted == 0 {
        return Err(resource_missing());
    }
    audit::record_ctx(
        &tx,
        "team_resource_deleted",
        Some(&authed.user),
        Some(&resource_id),
        Some(json!({
            "kind": kind,
            "group": prior.group,
            "revision": prior.revision,
        })),
        &client_meta.context(),
    )?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}
