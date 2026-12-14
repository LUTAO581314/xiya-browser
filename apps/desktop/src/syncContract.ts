/**
 * Keep these numbers aligned with `apps/desktop/src-tauri/src/sync_contract.rs`.
 * The 30s loop syncs profile metadata and team resources, not session snapshots.
 * The lock TTL is the Team Server default; the desktop app does not send it.
 */
export const METADATA_SYNC_INTERVAL_SEC = 30;
export const METADATA_SYNC_INTERVAL_MS = METADATA_SYNC_INTERVAL_SEC * 1000;
export const LEASE_HEARTBEAT_INTERVAL_SEC = 30;
export const LEASE_TTL_SEC = 90;
