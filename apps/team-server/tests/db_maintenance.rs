use std::time::Duration;

use rusqlite::Connection;
use tempfile::TempDir;
use xiya_team_server::{db, Config};

fn read_auto_vacuum(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .expect("read auto_vacuum")
}

fn integrity_ok(conn: &Connection) -> bool {
    let result: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    result == "ok"
}

#[test]
fn new_database_uses_incremental_auto_vacuum_and_wal() {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_test(dir.path(), 30, 1024 * 1024);
    let conn = db::open(&config).expect("open new database");

    assert_eq!(read_auto_vacuum(&conn), 2, "new DB must use INCREMENTAL auto_vacuum");
    let journal_mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .expect("read journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert!(integrity_ok(&conn));

    conn.execute(
        "INSERT INTO audit_logs (action, created_at) VALUES ('keep', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("insert data");
    assert!(
        db::best_effort_maintenance(&conn),
        "idle database maintenance should complete cleanly"
    );
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE action = 'keep'",
            [],
            |row| row.get(0),
        )
        .expect("count rows");
    assert_eq!(count, 1);
    assert!(integrity_ok(&conn));
}

#[test]
fn existing_database_is_migrated_to_incremental_auto_vacuum_preserving_data() {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_test(dir.path(), 30, 1024 * 1024);
    std::fs::create_dir_all(dir.path()).expect("create data dir");
    {
        let raw = Connection::open(config.db_path()).expect("create legacy db");
        // Simulate a pre-existing database created before auto_vacuum was configured.
        raw.execute_batch(
            "CREATE TABLE legacy_items (id INTEGER PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO legacy_items (value) VALUES ('keep-me');
             CREATE TABLE audit_logs (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 action TEXT NOT NULL,
                 actor_id TEXT,
                 actor_username TEXT,
                 target_id TEXT,
                 detail TEXT,
                 created_at TEXT NOT NULL
             );
             INSERT INTO audit_logs (action, created_at) VALUES ('legacy', '2026-01-01T00:00:00Z');",
        )
        .expect("seed legacy schema");
        assert_eq!(read_auto_vacuum(&raw), 0, "legacy DB starts with auto_vacuum=0");
    }

    let conn = db::open(&config).expect("open legacy database");
    assert_eq!(
        read_auto_vacuum(&conn),
        2,
        "existing database must migrate to INCREMENTAL auto_vacuum"
    );
    let legacy_value: String = conn
        .query_row("SELECT value FROM legacy_items WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("legacy row preserved");
    assert_eq!(legacy_value, "keep-me");
    let audit_value: String = conn
        .query_row(
            "SELECT action FROM audit_logs WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .expect("audit row preserved");
    assert_eq!(audit_value, "legacy");
    assert!(integrity_ok(&conn));
    drop(conn);

    // Re-opening a migrated database is idempotent and keeps the data intact.
    let reopened = db::open(&config).expect("reopen migrated database");
    assert_eq!(read_auto_vacuum(&reopened), 2);
    let legacy_value: String = reopened
        .query_row("SELECT value FROM legacy_items WHERE id = 1", [], |row| {
            row.get(0)
        })
        .expect("legacy row preserved after reopen");
    assert_eq!(legacy_value, "keep-me");
    assert!(integrity_ok(&reopened));
}

#[test]
fn maintenance_skips_busy_database_without_corrupting_data() {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_test(dir.path(), 30, 1024 * 1024);
    let conn = db::open(&config).expect("open database");
    conn.execute(
        "INSERT INTO audit_logs (action, created_at) VALUES ('keep', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("insert data");
    // Keep the test fast: only wait briefly when the other connection holds the write lock.
    conn.busy_timeout(Duration::from_millis(50)).expect("set busy timeout");

    let blocker = Connection::open(config.db_path()).expect("open blocker connection");
    blocker
        .execute_batch(
            "BEGIN IMMEDIATE;
             INSERT INTO audit_logs (action, created_at) VALUES ('blocker', '2026-01-01T00:00:00Z');",
        )
        .expect("hold write lock");

    let clean = db::best_effort_maintenance(&conn);
    assert!(
        !clean,
        "busy database should be reported as skipped, not as an error"
    );

    blocker.execute_batch("ROLLBACK;").expect("release write lock");
    drop(blocker);

    // Business writes still succeed after the skipped maintenance.
    conn.execute(
        "INSERT INTO audit_logs (action, created_at) VALUES ('after', '2026-01-01T00:00:00Z')",
        [],
    )
    .expect("insert after maintenance");
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE action IN ('keep', 'after')",
            [],
            |row| row.get(0),
        )
        .expect("count rows");
    assert_eq!(count, 2);
    assert!(db::best_effort_maintenance(&conn));
    assert!(integrity_ok(&conn));
}

#[test]
fn sweep_media_cleanup_runs_maintenance_and_preserves_data() {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_test(dir.path(), 30, 1024 * 1024);
    let state = xiya_team_server::AppState::new(config).expect("create app state");
    {
        let conn = state.conn().expect("db connection");
        conn.execute(
            "INSERT INTO audit_logs (action, created_at) VALUES ('keep', '2026-01-01T00:00:00Z')",
            [],
        )
        .expect("insert data");
    }

    let outcome = xiya_team_server::hub::sweep_media(&state, 0).expect("sweep media");
    assert_eq!(outcome.purged_files, 0);
    let conn = state.conn().expect("db connection");
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM audit_logs WHERE action = 'keep'",
            [],
            |row| row.get(0),
        )
        .expect("count rows");
    assert_eq!(count, 1);
    assert_eq!(read_auto_vacuum(&conn), 2);
    assert!(integrity_ok(&conn));
}
