use std::time::Duration;

use rusqlite::Connection;

use crate::config::Config;

/// SQLite `PRAGMA auto_vacuum` 取值：2 = INCREMENTAL（增量回收空闲页）。
const AUTO_VACUUM_INCREMENTAL: i64 = 2;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT UNIQUE NOT NULL,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL,
    allowed_groups TEXT NOT NULL,
    disabled INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS locks (
    profile_id TEXT PRIMARY KEY,
    lease_id TEXT UNIQUE NOT NULL,
    holder_user_id TEXT NOT NULL,
    device_name TEXT NOT NULL,
    acquired_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS profiles (
    profile_id TEXT PRIMARY KEY,
    group_name TEXT NOT NULL,
    revision INTEGER NOT NULL,
    encrypted_metadata TEXT NOT NULL,
    snapshot_revision INTEGER NOT NULL DEFAULT 0,
    snapshot_sha256 TEXT,
    snapshot_size INTEGER NOT NULL DEFAULT 0,
    created_by TEXT NOT NULL DEFAULT '',
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS team_resources (
    kind TEXT NOT NULL CHECK(kind IN ('profile', 'proxy', 'extension')),
    resource_id TEXT NOT NULL,
    group_name TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_by TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    encrypted_payload BLOB NOT NULL,
    PRIMARY KEY (kind, resource_id)
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    action TEXT NOT NULL,
    actor_id TEXT,
    actor_username TEXT,
    target_id TEXT,
    detail TEXT,
    actor_ip TEXT,
    device_name TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS team_devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    label TEXT NOT NULL,
    public_key TEXT NOT NULL,
    requested_at TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    approved_by TEXT,
    encapsulated_key TEXT,
    ciphertext TEXT
);
CREATE INDEX IF NOT EXISTS idx_team_devices_user ON team_devices(user_id);

CREATE TABLE IF NOT EXISTS team_messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    channel_group TEXT NOT NULL,
    sender_id TEXT NOT NULL,
    sender_username TEXT NOT NULL,
    kind TEXT NOT NULL DEFAULT 'chat',
    body TEXT NOT NULL,
    post_id TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS team_posts (
    id TEXT PRIMARY KEY,
    group_name TEXT NOT NULL,
    platform TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    hashtags TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'pending',
    target_profile_id TEXT,
    target_profile_name TEXT,
    external_media_url TEXT,
    scheduled_at TEXT,
    claimed_by TEXT,
    claimed_profile_id TEXT,
    claimed_at TEXT,
    published_url TEXT,
    published_at TEXT,
    note TEXT,
    created_by_id TEXT NOT NULL,
    created_by_username TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS team_media (
    id TEXT PRIMARY KEY,
    post_id TEXT,
    group_name TEXT NOT NULL,
    file_name TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    uploaded_by_id TEXT NOT NULL,
    uploaded_by_username TEXT NOT NULL,
    created_at TEXT NOT NULL,
    purged INTEGER NOT NULL DEFAULT 0,
    purged_reason TEXT,
    purged_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_locks_expires ON locks(expires_at);
CREATE INDEX IF NOT EXISTS idx_audit_action ON audit_logs(action);
CREATE INDEX IF NOT EXISTS idx_audit_target ON audit_logs(target_id);
CREATE INDEX IF NOT EXISTS idx_team_messages_group_id ON team_messages(channel_group, id);
CREATE INDEX IF NOT EXISTS idx_team_posts_status ON team_posts(status, created_at);
CREATE INDEX IF NOT EXISTS idx_team_media_post ON team_media(post_id);
"#;

/// Open (and initialize) the embedded SQLite database under `config.data_dir`.
pub fn open(config: &Config) -> Result<Connection, Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(&config.data_dir)?;
    std::fs::create_dir_all(config.blobs_dir())?;
    std::fs::create_dir_all(config.media_dir())?;

    let conn = Connection::open(config.db_path())?;
    // 先设置 busy_timeout，保证后续 VACUUM / PRAGMA 在短时锁竞争下等待而非直接失败。
    conn.busy_timeout(Duration::from_millis(5000))?;
    ensure_incremental_auto_vacuum(&conn)?;
    let _journal_mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -4096;
         PRAGMA temp_store = FILE;
         PRAGMA journal_size_limit = 16777216;
         PRAGMA mmap_size = 0;",
    )?;
    conn.execute_batch(SCHEMA)?;
    migrate_audit_logs(&conn)?;
    migrate_profiles_created_by(&conn)?;
    // 启动时做一次 best-effort 清理：截断 WAL 并回收空闲页；被占用时仅告警，不阻止启动。
    best_effort_maintenance(&conn);
    Ok(conn)
}

/// 将数据库配置为 `auto_vacuum = INCREMENTAL`。
///
/// - 新库：必须在建表前设置 PRAGMA，随后创建的页即按增量回收模式分配。
/// - 旧库（已存在用户表且仍为 NONE/FULL）：必须执行
///   `PRAGMA auto_vacuum = INCREMENTAL; VACUUM;` 重写数据库文件才会生效；
///   VACUUM 会短暂占用写锁并临时占用额外磁盘空间。
///
/// 旧库迁移失败（例如被其他进程占用或磁盘空间不足）时保留原模式与全部数据并输出告警，
/// 不阻止 Team Server 启动；下次启动会再次尝试迁移。
fn ensure_incremental_auto_vacuum(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    if mode == AUTO_VACUUM_INCREMENTAL {
        return Ok(());
    }
    let has_user_tables: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%')",
        [],
        |row| row.get(0),
    )?;
    if has_user_tables {
        if let Err(error) = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;") {
            eprintln!(
                "[team-server] auto_vacuum migration to INCREMENTAL skipped (existing database): {error}"
            );
        }
    } else {
        conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")?;
    }
    let updated: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    if updated != AUTO_VACUUM_INCREMENTAL {
        eprintln!(
            "[team-server] SQLite auto_vacuum is {updated}, expected INCREMENTAL ({AUTO_VACUUM_INCREMENTAL})"
        );
    }
    Ok(())
}

/// 启动与周期清理共用的 SQLite 维护：截断 WAL 文件并按增量模式回收空闲页。
///
/// 这是 best-effort 清理：数据库被占用、处于只读状态或 SQLITE_BUSY 时只记录告警并跳过，
/// 不返回错误、不影响业务事务与数据一致性。仅在所有步骤都未被阻塞时返回 `true`。
pub fn best_effort_maintenance(conn: &Connection) -> bool {
    let mut clean = true;
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    }) {
        Ok((0, _log, _checkpointed)) => {}
        Ok((busy, log, checkpointed)) => {
            clean = false;
            eprintln!(
                "[team-server] wal_checkpoint(TRUNCATE) skipped: busy={busy} log={log} checkpointed={checkpointed}"
            );
        }
        Err(error) => {
            clean = false;
            eprintln!("[team-server] wal_checkpoint(TRUNCATE) skipped: {error}");
        }
    }
    if let Err(error) = conn.execute_batch("PRAGMA incremental_vacuum;") {
        clean = false;
        eprintln!("[team-server] incremental_vacuum skipped: {error}");
    }
    clean
}

fn migrate_audit_logs(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare("PRAGMA table_info(audit_logs)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;

    if !columns.iter().any(|col| col == "actor_ip") {
        conn.execute("ALTER TABLE audit_logs ADD COLUMN actor_ip TEXT", [])?;
    }
    if !columns.iter().any(|col| col == "device_name") {
        conn.execute("ALTER TABLE audit_logs ADD COLUMN device_name TEXT", [])?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_audit_actor ON audit_logs(actor_username)",
        [],
    )?;
    Ok(())
}

/// Add `profiles.created_by` for existing databases and backfill legacy rows from
/// `updated_by`, preserving the original creator attribution for existing assets.
/// Idempotent: safe to run on every startup.
fn migrate_profiles_created_by(conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut stmt = conn.prepare("PRAGMA table_info(profiles)")?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    if !columns.iter().any(|col| col == "created_by") {
        conn.execute(
            "ALTER TABLE profiles ADD COLUMN created_by TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    conn.execute(
        "UPDATE profiles SET created_by = updated_by WHERE created_by = ''",
        [],
    )?;
    Ok(())
}
