//! Timing shared by the desktop client and the team UI.
//!
//! The lock TTL is the Team Server default. The client does not send a TTL;
//! heartbeats renew whatever lease the server issued.

/// Silent sync of profile metadata and team resources. Session snapshots are not part of this loop.
#[cfg(test)]
pub(crate) const METADATA_SYNC_INTERVAL_SECS: u64 = 30;

/// How often a running profile renews its exclusive lease.
pub(crate) const LEASE_HEARTBEAT_INTERVAL_SECS: u64 = 30;

/// Default exclusive-lock lifetime on Team Server (`XIYA_LOCK_TTL_SECS`).
#[cfg(test)]
pub(crate) const LEASE_TTL_SECS: u64 = xiya_team_server::config::DEFAULT_LOCK_TTL_SECS;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_intervals_match_the_documented_contract() {
        assert_eq!(METADATA_SYNC_INTERVAL_SECS, 30);
        assert_eq!(LEASE_HEARTBEAT_INTERVAL_SECS, 30);
        assert_eq!(LEASE_TTL_SECS, 90);
    }
}
