use std::collections::HashMap;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::Connection;
use tokio::sync::Semaphore;

use crate::relay::RelayHub;
use crate::{config::Config, db, error::AppError};

const LOGIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const LOGIN_LOCKOUT: std::time::Duration = std::time::Duration::from_secs(60);
const LOGIN_MAX_PER_ACCOUNT: u32 = 10;
const LOGIN_MAX_PER_IP: u32 = 20;

#[derive(Default)]
struct LoginAttempt {
    fails: u32,
    window_start: Option<Instant>,
    locked_until: Option<Instant>,
}

/// Login failure rate limiter across both `(ip, username)` and `ip` buckets.
#[derive(Default)]
pub struct AuthLoginLimiter {
    inner: Mutex<HashMap<String, LoginAttempt>>,
}

impl AuthLoginLimiter {
    fn account_key(ip: &str, username: &str) -> String {
        format!("acct:{ip}:{}", username.trim().to_ascii_lowercase())
    }

    fn ip_key(ip: &str) -> String {
        format!("ip:{ip}")
    }

    fn prune_if_needed(map: &mut HashMap<String, LoginAttempt>, now: Instant) {
        if map.len() <= 1024 {
            return;
        }
        map.retain(|_, attempt| {
            attempt.locked_until.is_some_and(|until| until > now)
                || attempt
                    .window_start
                    .is_some_and(|started| now.duration_since(started) < LOGIN_WINDOW)
        });
    }

    fn check_key(map: &mut HashMap<String, LoginAttempt>, key: &str, now: Instant) -> Option<u64> {
        let entry = map.get_mut(key)?;
        match entry.locked_until {
            Some(until) if until > now => Some((until - now).as_secs().max(1)),
            Some(_) => {
                entry.locked_until = None;
                entry.fails = 0;
                entry.window_start = None;
                None
            }
            None => None,
        }
    }

    fn record_key(
        map: &mut HashMap<String, LoginAttempt>,
        key: String,
        limit: u32,
        now: Instant,
    ) {
        let entry = map.entry(key).or_default();
        if entry.locked_until.is_some_and(|until| until > now) {
            return;
        }
        match entry.window_start {
            Some(started) if now.duration_since(started) < LOGIN_WINDOW => {
                entry.fails += 1;
            }
            _ => {
                entry.fails = 1;
                entry.window_start = Some(now);
            }
        }
        if entry.fails >= limit {
            entry.locked_until = Some(now + LOGIN_LOCKOUT);
            entry.fails = 0;
            entry.window_start = None;
        }
    }

    pub fn check(&self, ip: &str, username: &str) -> Result<(), u64> {
        let now = Instant::now();
        let Ok(mut map) = self.inner.lock() else {
            return Ok(());
        };
        Self::prune_if_needed(&mut map, now);
        let acct_key = Self::account_key(ip, username);
        let ip_key = Self::ip_key(ip);
        let locked = Self::check_key(&mut map, &acct_key, now)
            .into_iter()
            .chain(Self::check_key(&mut map, &ip_key, now))
            .max();
        match locked {
            Some(secs) => Err(secs),
            None => Ok(()),
        }
    }

    pub fn record_failure(&self, ip: &str, username: &str) {
        let now = Instant::now();
        if let Ok(mut map) = self.inner.lock() {
            Self::prune_if_needed(&mut map, now);
            Self::record_key(&mut map, Self::account_key(ip, username), LOGIN_MAX_PER_ACCOUNT, now);
            Self::record_key(&mut map, Self::ip_key(ip), LOGIN_MAX_PER_IP, now);
        }
    }

    pub fn record_success(&self, ip: &str, username: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(&Self::account_key(ip, username));
        }
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: Arc<Mutex<Connection>>,
    pub relay: Arc<RelayHub>,
    pub auth_semaphore: Arc<Semaphore>,
    pub auth_waiters: Arc<AtomicUsize>,
    pub snapshot_semaphore: Arc<Semaphore>,
    pub media_semaphore: Arc<Semaphore>,
    pub relay_http_semaphore: Arc<Semaphore>,
    pub login_limiter: Arc<AuthLoginLimiter>,
}

impl AppState {
    pub fn new(config: Config) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let conn = db::open(&config)?;
        Ok(Self {
            config: Arc::new(config),
            db: Arc::new(Mutex::new(conn)),
            relay: Arc::new(RelayHub::default()),
            auth_semaphore: Arc::new(Semaphore::new(2)),
            auth_waiters: Arc::new(AtomicUsize::new(0)),
            snapshot_semaphore: Arc::new(Semaphore::new(3)),
            media_semaphore: Arc::new(Semaphore::new(2)),
            relay_http_semaphore: Arc::new(Semaphore::new(32)),
            login_limiter: Arc::new(AuthLoginLimiter::default()),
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
