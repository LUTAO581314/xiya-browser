use std::path::PathBuf;

pub const DEFAULT_BIND: &str = "0.0.0.0:18900";
pub const DEFAULT_DATA_DIR: &str = "./team-data";
pub const DEFAULT_LOCK_TTL_SECS: u64 = 90;
pub const DEFAULT_MAX_SNAPSHOT_MB: u64 = 50;
pub const DEFAULT_MAX_MEDIA_MB: u64 = 250;
pub const DEFAULT_MEDIA_POOL_MAX_MB: u64 = 5120;
pub const DEFAULT_MEDIA_RETENTION_HOURS: u64 = 72;
pub const MAX_METADATA_BYTES: usize = 256 * 1024;
pub const SESSION_TTL_DAYS: i64 = 7;

/// Runtime configuration for the team server.
///
/// All fields are public so integration tests can build a config directly:
/// `Config { bind, data_dir, lock_ttl, max_snapshot_bytes }`.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    /// Lease duration in seconds.
    pub lock_ttl: u64,
    /// Maximum accepted encrypted snapshot size in bytes.
    pub max_snapshot_bytes: usize,
    /// Maximum accepted single media upload size in bytes.
    pub max_media_bytes: usize,
    /// Maximum total active (non-purged) media pool size in bytes.
    pub media_pool_max_bytes: u64,
    /// Hours after publication before media blobs are automatically purged.
    pub media_retention_hours: u64,
}

impl Config {
    pub fn from_env() -> Self {
        let bind = std::env::var("XIYA_TEAM_BIND").unwrap_or_else(|_| DEFAULT_BIND.to_string());
        let data_dir =
            std::env::var("XIYA_TEAM_DATA_DIR").unwrap_or_else(|_| DEFAULT_DATA_DIR.to_string());
        let lock_ttl = env_u64("XIYA_LOCK_TTL_SECS")
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_LOCK_TTL_SECS);
        let max_mb = env_u64("XIYA_MAX_SNAPSHOT_MB")
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_MAX_SNAPSHOT_MB);
        let max_media_mb = env_u64("XIYA_MAX_MEDIA_MB")
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_MAX_MEDIA_MB);
        let media_pool_max_mb = env_u64("XIYA_MEDIA_POOL_MAX_MB")
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_MEDIA_POOL_MAX_MB);
        let media_retention_hours = env_u64("XIYA_MEDIA_RETENTION_HOURS")
            .filter(|v| *v > 0)
            .unwrap_or(DEFAULT_MEDIA_RETENTION_HOURS);
        Self {
            bind,
            data_dir: PathBuf::from(data_dir),
            lock_ttl,
            max_snapshot_bytes: (max_mb as usize).saturating_mul(1024 * 1024),
            max_media_bytes: (max_media_mb as usize).saturating_mul(1024 * 1024),
            media_pool_max_bytes: media_pool_max_mb.saturating_mul(1024 * 1024),
            media_retention_hours,
        }
    }

    /// Convenience constructor used by tests and embedders.
    pub fn for_test(data_dir: impl Into<PathBuf>, lock_ttl: u64, max_snapshot_bytes: usize) -> Self {
        Self {
            bind: "127.0.0.1:0".to_string(),
            data_dir: data_dir.into(),
            lock_ttl,
            max_snapshot_bytes,
            max_media_bytes: (DEFAULT_MAX_MEDIA_MB as usize).saturating_mul(1024 * 1024),
            media_pool_max_bytes: DEFAULT_MEDIA_POOL_MAX_MB.saturating_mul(1024 * 1024),
            media_retention_hours: DEFAULT_MEDIA_RETENTION_HOURS,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("team.db")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.data_dir.join("blobs")
    }

    pub fn media_dir(&self) -> PathBuf {
        self.blobs_dir().join("media")
    }

    pub fn media_path(&self, media_id: &str) -> PathBuf {
        self.media_dir().join(format!("{media_id}.bin"))
    }

    pub fn snapshot_path(&self, profile_id: &str) -> PathBuf {
        self.blobs_dir().join(format!("{profile_id}.bin"))
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
}
