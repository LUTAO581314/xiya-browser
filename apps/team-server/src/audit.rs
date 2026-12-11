use std::collections::BTreeSet;

use rusqlite::{params, params_from_iter, Connection, ToSql};
use serde::Serialize;
use serde_json::Value;

use crate::auth::User;
use crate::error::AppError;
use crate::rbac;
use crate::state;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLog {
    pub id: i64,
    pub action: String,
    pub actor_id: Option<String>,
    pub actor_username: Option<String>,
    pub target_id: Option<String>,
    pub detail: Option<String>,
    pub actor_ip: Option<String>,
    pub device_name: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct RequestContext {
    pub actor_ip: Option<String>,
    pub device_name: Option<String>,
}

/// Append an audit record with request metadata. `detail` is serialized JSON;
/// it must never contain passwords, tokens, encrypted metadata or snapshot bytes.
pub fn record_ctx(
    conn: &Connection,
    action: &str,
    actor: Option<&User>,
    target_id: Option<&str>,
    detail: Option<Value>,
    ctx: &RequestContext,
) -> Result<(), AppError> {
    let detail = detail.and_then(|value| {
        if value.is_null() {
            None
        } else {
            Some(value.to_string())
        }
    });
    let actor_ip = ctx
        .actor_ip
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let device_name = ctx
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    conn.execute(
        "INSERT INTO audit_logs (action, actor_id, actor_username, target_id, detail, actor_ip, device_name, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            action,
            actor.map(|user| user.id.as_str()),
            actor.map(|user| user.username.as_str()),
            target_id,
            detail,
            actor_ip,
            device_name,
            state::now_string()
        ],
    )?;
    Ok(())
}

/// Append an audit record without request metadata.
pub fn record(
    conn: &Connection,
    action: &str,
    actor: Option<&User>,
    target_id: Option<&str>,
    detail: Option<Value>,
) -> Result<(), AppError> {
    record_ctx(
        conn,
        action,
        actor,
        target_id,
        detail,
        &RequestContext::default(),
    )
}

/// List audit logs for `viewer` with optional action / target / actor filters.
///
/// owner/admin see everything. operator/viewer only see records they performed
/// themselves or records targeting a profile or team resource visible to them.
pub fn list(
    conn: &Connection,
    viewer: &User,
    action: Option<&str>,
    target_id: Option<&str>,
    actor: Option<&str>,
    limit: usize,
) -> Result<Vec<AuditLog>, AppError> {
    let limit = limit.clamp(1, 500);
    let mut sql = String::from(
        "SELECT id, action, actor_id, actor_username, target_id, detail, actor_ip, device_name, created_at
         FROM audit_logs WHERE 1 = 1",
    );
    let mut query_params: Vec<Box<dyn ToSql>> = Vec::new();

    if let Some(action) = action {
        sql.push_str(" AND action = ?");
        query_params.push(Box::new(action.to_string()));
    }
    if let Some(target_id) = target_id {
        sql.push_str(" AND target_id = ?");
        query_params.push(Box::new(target_id.to_string()));
    }
    if let Some(actor) = actor {
        sql.push_str(" AND (actor_username = ? OR actor_id = ?)");
        query_params.push(Box::new(actor.to_string()));
        query_params.push(Box::new(actor.to_string()));
    }

    if !rbac::is_admin(viewer) {
        sql.push_str(" AND (actor_id = ?");
        query_params.push(Box::new(viewer.id.clone()));
        let visible_ids = visible_target_ids(conn, viewer)?;
        if !visible_ids.is_empty() {
            sql.push_str(" OR target_id IN (");
            for (index, id) in visible_ids.iter().enumerate() {
                if index > 0 {
                    sql.push(',');
                }
                sql.push('?');
                query_params.push(Box::new(id.clone()));
            }
            sql.push(')');
        }
        sql.push(')');
    }

    sql.push_str(" ORDER BY id DESC LIMIT ?");
    query_params.push(Box::new(limit as i64));

    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(query_params.iter()))?;
    let mut logs = Vec::new();
    while let Some(row) = rows.next()? {
        logs.push(AuditLog {
            id: row.get(0)?,
            action: row.get(1)?,
            actor_id: row.get(2)?,
            actor_username: row.get(3)?,
            target_id: row.get(4)?,
            detail: row.get(5)?,
            actor_ip: row.get(6)?,
            device_name: row.get(7)?,
            created_at: row.get(8)?,
        });
    }
    Ok(logs)
}

fn visible_target_ids(conn: &Connection, viewer: &User) -> Result<Vec<String>, AppError> {
    let mut ids = BTreeSet::new();
    for sql in [
        "SELECT profile_id, group_name FROM profiles",
        "SELECT resource_id, group_name FROM team_resources",
        "SELECT id, group_name FROM team_posts",
        "SELECT id, group_name FROM team_media",
    ] {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let group_name: String = row.get(1)?;
            if group_name == "*" || rbac::can_view_group(viewer, &group_name) {
                ids.insert(id);
            }
        }
    }
    Ok(ids.into_iter().collect())
}
