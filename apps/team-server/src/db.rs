use std::time::Duration;

use rusqlite::Connection;

use crate::config::Config;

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
    let _journal_mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    conn.execute_batch(
        "PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -4096;
         PRAGMA temp_store = FILE;
         PRAGMA journal_size_limit = 16777216;
         PRAGMA mmap_size = 0;",
    )?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.execute_batch(SCHEMA)?;
    migrate_audit_logs(&conn)?;
    Ok(conn)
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
