use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use uuid::Uuid;

use crate::auth::User;
use crate::error::AppError;
use crate::state;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseDto {
    pub lease_id: String,
    pub profile_id: String,
    pub holder_user_id: String,
    pub holder_username: String,
    pub device_name: String,
    pub acquired_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone)]
pub struct Lease {
    pub lease_id: String,
    pub profile_id: String,
    pub holder_user_id: String,
    pub holder_username: String,
    pub device_name: String,
    pub acquired_at: String,
    pub expires_at: String,
}

impl Lease {
    pub fn dto(&self) -> LeaseDto {
        LeaseDto {
            lease_id: self.lease_id.clone(),
            profile_id: self.profile_id.clone(),
            holder_user_id: self.holder_user_id.clone(),
            holder_username: self.holder_username.clone(),
            device_name: self.device_name.clone(),
            acquired_at: self.acquired_at.clone(),
            expires_at: self.expires_at.clone(),
        }
    }
}

pub fn cleanup_expired(conn: &Connection) -> Result<usize, AppError> {
    let now = state::now_string();
    let removed = conn.execute("DELETE FROM locks WHERE expires_at <= ?1", [now])?;
    Ok(removed)
}

pub fn get_active(conn: &Connection, profile_id: &str) -> Result<Option<Lease>, AppError> {
    let now = state::now_string();
    let lease = conn
        .query_row(
            "SELECT l.lease_id, l.profile_id, l.holder_user_id, l.device_name,
                    l.acquired_at, l.expires_at, u.username
             FROM locks l LEFT JOIN users u ON u.id = l.holder_user_id
             WHERE l.profile_id = ?1 AND l.expires_at > ?2",
            params![profile_id, now],
            map_lease,
        )
        .optional()?;
    Ok(lease)
}

pub fn list_active(conn: &Connection) -> Result<Vec<Lease>, AppError> {
    let now = state::now_string();
    let mut stmt = conn.prepare(
        "SELECT l.lease_id, l.profile_id, l.holder_user_id, l.device_name,
                l.acquired_at, l.expires_at, u.username
         FROM locks l LEFT JOIN users u ON u.id = l.holder_user_id
         WHERE l.expires_at > ?1
         ORDER BY l.acquired_at DESC, l.lease_id ASC",
    )?;
    let rows = stmt.query_map([now], map_lease)?;
    let mut leases = Vec::new();
    for row in rows {
        leases.push(row?);
    }
    Ok(leases)
}

fn map_lease(row: &rusqlite::Row<'_>) -> rusqlite::Result<Lease> {
    let holder_username: Option<String> = row.get(6)?;
    Ok(Lease {
        lease_id: row.get(0)?,
        profile_id: row.get(1)?,
        holder_user_id: row.get(2)?,
        device_name: row.get(3)?,
        acquired_at: row.get(4)?,
        expires_at: row.get(5)?,
        holder_username: holder_username.unwrap_or_default(),
    })
}

pub enum AcquireOutcome {
    Acquired(Lease),
    Renewed(Lease),
    Conflict {
        holder: Lease,
        remaining_seconds: i64,
    },
}

/// Acquire or renew the exclusive lock for a profile.
///
/// The caller is responsible for role / group-visibility checks.
pub fn acquire(
    conn: &Connection,
    profile_id: &str,
    user: &User,
    device_name: &str,
    ttl_secs: u64,
) -> Result<AcquireOutcome, AppError> {
    cleanup_expired(conn)?;

    if let Some(holder) = get_active(conn, profile_id)? {
        if holder.holder_user_id == user.id && holder.device_name == device_name {
            let now = Utc::now();
            let expires_at = state::format_time(now + Duration::seconds(ttl_secs as i64));
            conn.execute(
                "UPDATE locks SET expires_at = ?1 WHERE lease_id = ?2",
                params![expires_at, holder.lease_id],
            )?;
            let mut renewed = holder;
            renewed.expires_at = expires_at;
            return Ok(AcquireOutcome::Renewed(renewed));
        }
        let remaining_seconds = state::remaining_seconds(&holder.expires_at);
        return Ok(AcquireOutcome::Conflict {
            holder,
            remaining_seconds,
        });
    }

    let lease_id = Uuid::new_v4().to_string();
    let now = Utc::now();
    let acquired_at = state::format_time(now);
    let expires_at = state::format_time(now + Duration::seconds(ttl_secs as i64));
    conn.execute(
        "INSERT INTO locks (profile_id, lease_id, holder_user_id, device_name, acquired_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            profile_id,
            lease_id,
            user.id,
            device_name,
            acquired_at,
            expires_at
        ],
    )?;

    Ok(AcquireOutcome::Acquired(Lease {
        lease_id,
        profile_id: profile_id.to_string(),
        holder_user_id: user.id.clone(),
        holder_username: user.username.clone(),
        device_name: device_name.to_string(),
        acquired_at,
        expires_at,
    }))
}

pub fn heartbeat(
    conn: &Connection,
    profile_id: &str,
    user: &User,
    lease_id: &str,
    ttl_secs: u64,
) -> Result<Lease, AppError> {
    cleanup_expired(conn)?;
    let Some(mut lease) = get_active(conn, profile_id)? else {
        return Err(AppError::conflict("lease_lost", "独占锁已失效，请重新获取"));
    };
    if lease.holder_user_id != user.id {
        return Err(AppError::forbidden("forbidden", "独占锁不属于当前用户"));
    }
    if lease.lease_id != lease_id {
        return Err(AppError::conflict("lease_lost", "独占锁已失效，请重新获取"));
    }

    let now = Utc::now();
    let expires_at = state::format_time(now + Duration::seconds(ttl_secs as i64));
    conn.execute(
        "UPDATE locks SET expires_at = ?1 WHERE lease_id = ?2",
        params![expires_at, lease.lease_id],
    )?;
    lease.expires_at = expires_at;
    Ok(lease)
}

/// Verify that `user_id` currently owns `lease_id` for `profile_id`.
pub fn verify_holder(
    conn: &Connection,
    profile_id: &str,
    user_id: &str,
    lease_id: &str,
) -> Result<Lease, AppError> {
    cleanup_expired(conn)?;
    match get_active(conn, profile_id)? {
        Some(lease) if lease.lease_id == lease_id && lease.holder_user_id == user_id => Ok(lease),
        _ => Err(AppError::conflict("lease_lost", "独占锁已失效，请重新获取")),
    }
}

pub fn release(
    conn: &Connection,
    profile_id: &str,
    user: &User,
    lease_id: &str,
) -> Result<Lease, AppError> {
    cleanup_expired(conn)?;
    let Some(lease) = get_active(conn, profile_id)? else {
        return Err(AppError::conflict("lease_lost", "独占锁已失效"));
    };
    if lease.holder_user_id != user.id {
        return Err(AppError::forbidden("forbidden", "独占锁不属于当前用户"));
    }
    if lease.lease_id != lease_id {
        return Err(AppError::conflict("lease_lost", "独占锁已失效"));
    }
    conn.execute("DELETE FROM locks WHERE lease_id = ?1", [&lease.lease_id])?;
    Ok(lease)
}

/// Force-remove a lock. Returns the removed lease, if any.
pub fn force_release(conn: &Connection, profile_id: &str) -> Result<Option<Lease>, AppError> {
    cleanup_expired(conn)?;
    let Some(lease) = get_active(conn, profile_id)? else {
        return Ok(None);
    };
    conn.execute("DELETE FROM locks WHERE lease_id = ?1", [&lease.lease_id])?;
    Ok(Some(lease))
}
