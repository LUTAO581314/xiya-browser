use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::Connection;
use tokio::sync::Semaphore;

use crate::relay::RelayHub;
use crate::{config::Config, db, error::AppError};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Arc<Mutex<Connection>>,
    pub relay: Arc<RelayHub>,
    pub auth_semaphore: Arc<Semaphore>,
    pub snapshot_semaphore: Arc<Semaphore>,
    pub media_semaphore: Arc<Semaphore>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let conn = db::open(&config)?;
        Ok(Self {
            config: Arc::new(config),
            db: Arc::new(Mutex::new(conn)),
            relay: Arc::new(RelayHub::default()),
            auth_semaphore: Arc::new(Semaphore::new(2)),
            snapshot_semaphore: Arc::new(Semaphore::new(3)),
            media_semaphore: Arc::new(Semaphore::new(2)),
        })
    }

    /// Acquire the single SQLite connection. The lock is never held across an await point.
    pub fn conn(&self) -> Result<MutexGuard<'_, Connection>, AppError> {
        self.db
            .lock()
            .map_err(|_| AppError::internal("数据库连接不可用"))
    }
}

pub fn now() -> DateTime<Utc> {
    Utc::now()
}

pub fn format_time(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn now_string() -> String {
    format_time(now())
}

pub fn plus_seconds(seconds: i64) -> String {
    format_time(now() + Duration::seconds(seconds))
}

pub fn plus_days(days: i64) -> String {
    plus_seconds(days * 86_400)
}

pub fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|parsed| parsed.with_timezone(&Utc))
}

/// Seconds remaining until `expires_at`, rounded up, never negative.
pub fn remaining_seconds(expires_at: &str) -> i64 {
    let Some(expires) = parse_time(expires_at) else {
        return 0;
    };
    let millis = (expires - now()).num_milliseconds();
    if millis <= 0 {
        0
    } else {
        (millis + 999) / 1000
    }
}
