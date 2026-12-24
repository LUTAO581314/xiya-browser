use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;

use crate::auth::User;
use crate::config::MAX_METADATA_BYTES;
use crate::error::AppError;
use crate::locks::{self, LeaseDto};
use crate::state;

const PROFILE_COLUMNS: &str = "profile_id, group_name, revision, encrypted_metadata,
    snapshot_revision, snapshot_sha256, snapshot_size, updated_by, updated_at, created_by";

#[derive(Debug, Clone)]
pub struct Profile {
    pub profile_id: String,
    pub group_name: String,
    pub revision: i64,
    pub encrypted_metadata: String,
    pub snapshot_revision: i64,
    pub snapshot_sha256: Option<String>,
    pub snapshot_size: i64,
    pub updated_by: String,
    pub updated_at: String,
    pub created_by: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileMeta {
    pub profile_id: String,
    pub group: String,
    pub revision: i64,
    pub encrypted_metadata: String,
    pub snapshot_revision: i64,
    pub snapshot_size: i64,
    pub updated_at: String,
    pub updated_by: String,
    pub created_by: String,
    pub active_lock: Option<LeaseDto>,
}

fn map_profile(row: &rusqlite::Row<'_>) -> rusqlite::Result<Profile> {
    Ok(Profile {
        profile_id: row.get(0)?,
        group_name: row.get(1)?,
        revision: row.get(2)?,
        encrypted_metadata: row.get(3)?,
        snapshot_revision: row.get(4)?,
        snapshot_sha256: row.get(5)?,
        snapshot_size: row.get(6)?,
        updated_by: row.get(7)?,
        updated_at: row.get(8)?,
        created_by: row.get(9)?,
    })
}

pub fn get(conn: &Connection, profile_id: &str) -> Result<Option<Profile>, AppError> {
    let sql = format!("SELECT {PROFILE_COLUMNS} FROM profiles WHERE profile_id = ?1");
    let profile = conn.query_row(&sql, [profile_id], map_profile).optional()?;
    Ok(profile)
}

pub fn list(conn: &Connection) -> Result<Vec<Profile>, AppError> {
    let sql = format!("SELECT {PROFILE_COLUMNS} FROM profiles ORDER BY profile_id ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_profile)?;
    let mut profiles = Vec::new();
    for row in rows {
        profiles.push(row?);
    }
    Ok(profiles)
}

/// Create or update a profile with optimistic concurrency control.
pub fn upsert(
    conn: &Connection,
    profile_id: &str,
    expected_revision: i64,
    group_name: &str,
    encrypted_metadata: &str,
    actor: &User,
) -> Result<Profile, AppError> {
    if encrypted_metadata.len() > MAX_METADATA_BYTES {
        return Err(AppError::bad_request(
            "metadata_too_large",
            "加密元数据超过 256 KiB 上限",
        ));
    }
    if expected_revision < 0 {
        return Err(AppError::bad_request(
            "invalid_request",
            "expectedRevision 不能为负数",
        ));
    }

    let now = state::now_string();
    match get(conn, profile_id)? {
        Some(current) => {
            if expected_revision != current.revision {
                return Err(revision_conflict(current.revision));
            }
            let next_revision = current.revision + 1;
            conn.execute(
                "UPDATE profiles
                 SET group_name = ?1, revision = ?2, encrypted_metadata = ?3,
                     updated_by = ?4, updated_at = ?5
                 WHERE profile_id = ?6 AND revision = ?7",
                params![
                    group_name,
                    next_revision,
                    encrypted_metadata,
                    actor.id,
                    now,
                    profile_id,
                    current.revision
                ],
            )?;
        }
        None => {
            if expected_revision != 0 {
                return Err(revision_conflict(0));
            }
            conn.execute(
                "INSERT INTO profiles (
                    profile_id, group_name, revision, encrypted_metadata, snapshot_revision,
                    snapshot_sha256, snapshot_size, created_by, updated_by, updated_at
                 ) VALUES (?1, ?2, 1, ?3, 0, NULL, 0, ?4, ?5, ?6)",
                params![
                    profile_id,
                    group_name,
                    encrypted_metadata,
                    actor.id,
                    actor.id,
                    now
                ],
            )?;
        }
    }

    get(conn, profile_id)?.ok_or_else(|| AppError::internal("档案写入后读取失败"))
}

pub fn revision_conflict(current_revision: i64) -> AppError {
    AppError::conflict("revision_conflict", "档案版本冲突，请刷新后重试").with_extra(json!({
        "currentRevision": current_revision,
    }))
}

pub fn delete(conn: &Connection, profile_id: &str) -> Result<Option<Profile>, AppError> {
    let Some(profile) = get(conn, profile_id)? else {
        return Ok(None);
    };
    conn.execute("DELETE FROM profiles WHERE profile_id = ?1", [profile_id])?;
    Ok(Some(profile))
}

pub fn meta(conn: &Connection, profile: &Profile) -> Result<ProfileMeta, AppError> {
    let active_lock = locks::get_active(conn, &profile.profile_id)?.map(|lease| lease.dto());
    Ok(ProfileMeta {
        profile_id: profile.profile_id.clone(),
        group: profile.group_name.clone(),
        revision: profile.revision,
        encrypted_metadata: profile.encrypted_metadata.clone(),
        snapshot_revision: profile.snapshot_revision,
        snapshot_size: profile.snapshot_size,
        updated_at: profile.updated_at.clone(),
        updated_by: profile.updated_by.clone(),
        created_by: profile.created_by.clone(),
        active_lock,
    })
}
