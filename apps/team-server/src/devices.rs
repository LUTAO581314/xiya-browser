use axum::{
    extract::{Path, State},
    http::header,
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    api::ClientMeta,
    audit,
    auth::{self, AuthedUser},
    error::AppError,
    rbac,
    state::{self, AppState},
};

const DEVICE_COLUMNS: &str =
    "d.id, d.user_id, u.username, d.label, d.public_key, d.requested_at, d.revision, d.approved_by";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    user_id: String,
    username: String,
    label: String,
    public_key: String,
    requested_at: String,
    revision: i64,
    approved_by: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RequestInput {
    label: String,
    public_key: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Delivery {
    encapsulated_key: String,
    ciphertext: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Approval {
    expected_revision: i64,
    public_key: String,
    delivery: Delivery,
}

#[derive(Serialize)]
struct OwnDevice {
    device: Device,
    delivery: Option<Delivery>,
}

fn row_to_device(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: row.get(0)?,
        user_id: row.get(1)?,
        username: row.get(2)?,
        label: row.get(3)?,
        public_key: row.get(4)?,
        requested_at: row.get(5)?,
        revision: row.get(6)?,
        approved_by: row.get(7)?,
    })
}

fn find(conn: &Connection, id: &str) -> Result<Option<Device>, AppError> {
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM team_devices d JOIN users u ON u.id=d.user_id WHERE d.id=?1 AND u.disabled=0");
    Ok(conn.query_row(&sql, [id], row_to_device).optional()?)
}

fn validate_id(id: &str) -> Result<(), AppError> {
    if uuid::Uuid::parse_str(id).is_ok_and(|value| value.hyphenated().to_string() == id) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "invalid_device_id",
            "设备 ID 格式无效",
        ))
    }
}

fn valid_bytes(value: &str, length: usize) -> bool {
    STANDARD
        .decode(value)
        .is_ok_and(|bytes| bytes.len() == length && STANDARD.encode(bytes) == value)
}

fn missing() -> AppError {
    AppError::not_found("device_not_found", "设备不存在")
}

fn no_store(value: impl Serialize) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

pub(crate) async fn request(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(id): Path<String>,
    Json(input): Json<RequestInput>,
) -> Result<Response, AppError> {
    validate_id(&id)?;
    let label = input.label.trim();
    if label.is_empty()
        || label.len() > 120
        || label.chars().any(char::is_control)
        || !valid_bytes(&input.public_key, 32)
    {
        return Err(AppError::bad_request(
            "invalid_device",
            "设备名称或公钥格式无效",
        ));
    }
    let mut conn = state.conn()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO team_devices (id,user_id,label,public_key,requested_at) VALUES (?1,?2,?3,?4,?5)",
        params![id, authed.user.id, label, input.public_key, state::now_string()],
    )?;
    let row = find(&tx, &id)?
        .filter(|row| row.user_id == authed.user.id && row.public_key == input.public_key)
        .ok_or_else(|| AppError::conflict("device_conflict", "设备已绑定到其他账号或公钥"))?;
    if inserted != 0 {
        audit::record_ctx(
            &tx,
            "device_requested",
            Some(&authed.user),
            Some(&id),
            Some(json!({ "deviceId": &id, "label": label })),
            &meta.context(),
        )?;
    }
    tx.commit()?;
    Ok(no_store(row))
}

pub(crate) async fn list(
    State(state): State<AppState>,
    authed: AuthedUser,
) -> Result<Response, AppError> {
    rbac::require_admin(&authed.user)?;
    let conn = state.conn()?;
    let sql = format!("SELECT {DEVICE_COLUMNS} FROM team_devices d JOIN users u ON u.id=d.user_id WHERE u.disabled=0 ORDER BY d.revision=0 DESC, d.requested_at DESC");
    let mut statement = conn.prepare(&sql)?;
    let devices = statement
        .query_map([], row_to_device)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(no_store(json!({ "devices": devices })))
}

pub(crate) async fn get_own(
    State(state): State<AppState>,
    authed: AuthedUser,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    validate_id(&id)?;
    let conn = state.conn()?;
    let device = find(&conn, &id)?
        .filter(|row| row.user_id == authed.user.id)
        .ok_or_else(missing)?;
    let delivery = if device.revision > 0 {
        Some(conn.query_row(
            "SELECT encapsulated_key,ciphertext FROM team_devices WHERE id=?1 AND user_id=?2",
            params![id, authed.user.id],
            |row| {
                Ok(Delivery {
                    encapsulated_key: row.get(0)?,
                    ciphertext: row.get(1)?,
                })
            },
        )?)
    } else {
        None
    };
    Ok(no_store(OwnDevice { device, delivery }))
}

pub(crate) async fn approve(
    State(state): State<AppState>,
    authed: AuthedUser,
    meta: ClientMeta,
    Path(id): Path<String>,
    Json(input): Json<Approval>,
) -> Result<Response, AppError> {
    rbac::require_admin(&authed.user)?;
    validate_id(&id)?;
    if input.expected_revision < 0
        || !valid_bytes(&input.public_key, 32)
        || !valid_bytes(&input.delivery.encapsulated_key, 32)
        || !valid_bytes(&input.delivery.ciphertext, 48)
    {
        return Err(AppError::bad_request(
            "invalid_device_approval",
            "设备授权数据格式无效",
        ));
    }
    let mut conn = state.conn()?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let requester = auth::get_user(&tx, &authed.user.id)?
        .filter(|user| !user.disabled)
        .ok_or_else(|| AppError::forbidden("forbidden", "管理员账号已停用"))?;
    rbac::require_admin(&requester)?;
    let mut device = find(&tx, &id)?.ok_or_else(missing)?;
    if device.public_key != input.public_key || device.revision != input.expected_revision {
        return Err(AppError::conflict(
            "device_changed",
            "请刷新设备列表并重新核对配对码",
        ));
    }
    device.revision = device
        .revision
        .checked_add(1)
        .ok_or_else(|| AppError::internal("设备授权版本超出范围"))?;
    device.approved_by = Some(requester.username.clone());
    tx.execute(
        "UPDATE team_devices SET revision=?1,approved_by=?2,encapsulated_key=?3,ciphertext=?4 WHERE id=?5",
        params![device.revision, device.approved_by, input.delivery.encapsulated_key, input.delivery.ciphertext, id],
    )?;
    audit::record_ctx(
        &tx,
        "device_approved",
        Some(&requester),
        Some(&id),
        Some(json!({
            "deviceId": &id,
            "targetUsername": &device.username,
            "label": &device.label,
            "revision": device.revision,
        })),
        &meta.context(),
    )?;
    tx.commit()?;
    Ok(no_store(device))
}
