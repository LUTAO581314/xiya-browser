//! Gateway path normalization and RBAC enforcement for `/relay/:host_id/remote/*`.
//!
//! All checks run on Team Server *before* touching `RelayHub` or upgrading a
//! WebSocket so unauthorized requests never reach the desktop relay host.

use axum::http::{Method, StatusCode};
use rusqlite::{params, OptionalExtension};

use crate::auth::User;
use crate::rbac;
use crate::state::AppState;

/// True only for `GET`/`HEAD` requests to the static remote login page shell.
/// API and WebSocket routes under `/remote/api/*` and `/remote/ws/*` always
/// require a valid Team Session Bearer token.
pub(crate) fn is_public_static_login_page(method: &Method, path_no_query: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD)
        && matches!(path_no_query, "/remote" | "/remote/")
}

/// True for WebSocket paths carrying replaceable live video frames where
/// `LatestFrameSlot` coalescing is desired instead of reliable FIFO delivery.
pub(crate) fn is_coalesced_media_ws_path(path_no_query: &str) -> bool {
    let lower = path_no_query.to_ascii_lowercase();
    lower.starts_with("/remote/ws/screencast/")
}

/// Split a host-relative path into `(path_without_query, optional_raw_query)`.
pub(crate) fn split_path_and_query(path: &str) -> (&str, Option<&str>) {
    match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    }
}

/// Normalize and validate a `/remote...` path against traversal and encoded bypasses.
pub(crate) fn normalize_remote_path(
    path_no_query: &str,
) -> Result<Vec<String>, (StatusCode, &'static str)> {
    let lower = path_no_query.to_ascii_lowercase();
    if path_no_query.contains('\\')
        || path_no_query.contains('\0')
        || path_no_query.contains("//")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%00")
        || path_no_query.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err((StatusCode::BAD_REQUEST, "invalid_remote_path"));
    }

    let mut segments = Vec::new();
    for raw_seg in path_no_query.split('/') {
        if raw_seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_strict(raw_seg)
            .ok_or((StatusCode::BAD_REQUEST, "invalid_remote_path"))?;
        if decoded.is_empty()
            || decoded == "."
            || decoded == ".."
            || decoded.contains('/')
            || decoded.contains('\\')
            || decoded.contains('\0')
            || decoded.chars().any(char::is_control)
        {
            return Err((StatusCode::BAD_REQUEST, "invalid_remote_path"));
        }
        segments.push(decoded);
    }
    Ok(segments)
}

fn percent_decode_strict(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_query_pairs(raw_query: Option<&str>) -> Result<Vec<(String, String)>, (StatusCode, &'static str)> {
    let Some(query) = raw_query else {
        return Ok(Vec::new());
    };
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let mut pairs = Vec::new();
    for item in query.split('&') {
        if item.is_empty() {
            continue;
        }
        let (k, v) = item.split_once('=').unwrap_or((item, ""));
        let key = percent_decode_strict(&k.replace('+', " "))
            .ok_or((StatusCode::BAD_REQUEST, "invalid_query"))?;
        let val = percent_decode_strict(&v.replace('+', " "))
            .ok_or((StatusCode::BAD_REQUEST, "invalid_query"))?;
        pairs.push((key, val));
    }
    Ok(pairs)
}

fn is_admin_only_segment(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    lower == "shell"
        || lower == "adb"
        || lower.starts_with("adb_")
        || lower.starts_with("adb-")
}

fn is_viewer_forbidden_ws_segment(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    matches!(lower.as_str(), "touch" | "input")
}

/// Enforce gateway RBAC for an authenticated team member accessing
/// `/relay/:host_id/remote/*` or `/relay/:host_id/remote/ws/*`.
pub(crate) fn authorize_relay_request(
    state: &AppState,
    relay_host_id: &str,
    user: &User,
    method: &Method,
    path_no_query: &str,
    raw_query: Option<&str>,
    is_ws: bool,
) -> Result<(), (StatusCode, &'static str)> {
    let segments = normalize_remote_path(path_no_query)?;
    let query_pairs = parse_query_pairs(raw_query)?;

    let is_admin = rbac::is_admin(user);

    // 1. Admin-only shell / adb routes (both HTTP and WS).
    if !is_admin && segments.iter().any(|seg| is_admin_only_segment(seg)) {
        return Err((StatusCode::FORBIDDEN, "REMOTE_ADMIN_REQUIRED"));
    }

    // 2. Viewer is strictly read-only: no mutating HTTP methods, no touch/input WS.
    if rbac::is_viewer(user) {
        if !is_ws && !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
            return Err((StatusCode::FORBIDDEN, "REMOTE_ROLE_FORBIDDEN"));
        }
        if is_ws && segments.iter().any(|seg| is_viewer_forbidden_ws_segment(seg)) {
            return Err((StatusCode::FORBIDDEN, "REMOTE_ROLE_FORBIDDEN"));
        }
    }

    // 3. K30 edge host sharing guard: if hostId is specified on an edge route,
    // verify the relay host actually shares that edge host.
    let touches_edge = segments.iter().any(|seg| seg.eq_ignore_ascii_case("edge"));
    if touches_edge {
        for (k, v) in &query_pairs {
            if k.eq_ignore_ascii_case("hostId") {
                if let Some(handle) = state.relay.resolve(relay_host_id) {
                    if handle.shared_edge_host(v.trim()).is_none() {
                        return Err((StatusCode::FORBIDDEN, "edge_host_not_shared"));
                    }
                }
            }
        }
    }

    // 4. Cross-group / unpermitted profile & resource access checks for non-admins.
    if !is_admin {
        for (k, v) in &query_pairs {
            if k.eq_ignore_ascii_case("group") {
                let group = v.trim();
                if group.is_empty() || !rbac::can_view_group(user, group) {
                    return Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN"));
                }
            }
        }

        let seg_lower: Vec<String> = segments.iter().map(|s| s.to_ascii_lowercase()).collect();
        let seg_refs: Vec<&str> = seg_lower.iter().map(String::as_str).collect();
        match seg_refs.as_slice() {
            ["remote", "api", "profiles", _, ..] => {
                let profile_id = &segments[3];
                check_profile_group(state, user, profile_id)?;
            }
            ["remote", "ws", "screencast", _, ..] => {
                let profile_id = &segments[3];
                check_profile_group(state, user, profile_id)?;
            }
            ["remote", "api", "resources", _, _, ..] => {
                let kind = &segments[3];
                let resource_id = &segments[4];
                check_resource_group(state, user, kind, resource_id)?;
            }
            _ => {}
        }
    }

    Ok(())
}

fn check_profile_group(
    state: &AppState,
    user: &User,
    profile_id: &str,
) -> Result<(), (StatusCode, &'static str)> {
    let conn = state
        .conn()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "relay_auth_db_error"))?;
    let group: Option<String> = conn
        .query_row(
            "SELECT group_name FROM profiles WHERE profile_id = ?1",
            params![profile_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "relay_auth_db_error"))?;
    let group = match group {
        Some(g) => Some(g),
        None => conn
            .query_row(
                "SELECT group_name FROM team_resources WHERE kind = 'profile' AND resource_id = ?1",
                params![profile_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "relay_auth_db_error"))?,
    };
    match group {
        Some(group_name) if rbac::can_view_group(user, &group_name) => Ok(()),
        _ => Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN")),
    }
}

fn check_resource_group(
    state: &AppState,
    user: &User,
    kind: &str,
    resource_id: &str,
) -> Result<(), (StatusCode, &'static str)> {
    let conn = state
        .conn()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "relay_auth_db_error"))?;
    let group: Option<String> = conn
        .query_row(
            "SELECT group_name FROM team_resources WHERE kind = ?1 AND resource_id = ?2",
            params![kind, resource_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "relay_auth_db_error"))?;
    match group {
        Some(group_name) if rbac::can_view_group(user, &group_name) => Ok(()),
        _ => Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use tempfile::TempDir;

    fn test_user(role: &str, allowed_groups: &[&str]) -> User {
        User {
            id: format!("u-{role}"),
            username: role.to_string(),
            role: role.to_string(),
            allowed_groups: allowed_groups.iter().map(|s| s.to_string()).collect(),
            disabled: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn test_state() -> (TempDir, AppState) {
        let dir = TempDir::new().expect("tempdir");
        let cfg = Config::for_test(dir.path().to_path_buf(), 60, 1024 * 1024);
        let state = AppState::new(cfg).expect("app state");
        (dir, state)
    }

    #[test]
    fn normalizes_and_rejects_traversal_and_encoded_bypasses() {
        assert_eq!(
            normalize_remote_path("/remote/api/overview").unwrap(),
            vec!["remote", "api", "overview"]
        );
        assert_eq!(
            normalize_remote_path("/remote/api/%61%64%62").unwrap(),
            vec!["remote", "api", "adb"]
        );
        for bad in [
            "/remote/../secret",
            "/remote/api/%2e%2e/shell",
            "/remote/api/%2E%2E/shell",
            "/remote/api/a%2fb",
            "/remote/api/a%5cb",
            "/remote/api/a\\b",
            "/remote/api/a//b",
            "/remote/api/a%00b",
            "/remote/api/%zz",
        ] {
            assert_eq!(
                normalize_remote_path(bad),
                Err((StatusCode::BAD_REQUEST, "invalid_remote_path")),
                "expected reject for {bad}"
            );
        }
    }

    #[test]
    fn public_login_whitelist_and_coalesced_media_match_strictly() {
        assert!(is_public_static_login_page(&Method::GET, "/remote"));
        assert!(is_public_static_login_page(&Method::HEAD, "/remote/"));
        assert!(!is_public_static_login_page(&Method::POST, "/remote"));
        assert!(!is_public_static_login_page(&Method::GET, "/remote/api/overview"));
        assert!(!is_public_static_login_page(&Method::GET, "/remote/api/login"));
        assert!(!is_public_static_login_page(&Method::GET, "/remote/ws/screencast/p1"));

        assert!(is_coalesced_media_ws_path("/remote/ws/screencast/p1"));
        assert!(is_coalesced_media_ws_path("/remote/ws/SCREENCAST/p1"));
        assert!(!is_coalesced_media_ws_path("/remote/ws/edge/EDGE1/video"));
        assert!(!is_coalesced_media_ws_path("/remote/ws/edge/EDGE1/touch"));
        assert!(!is_coalesced_media_ws_path("/remote/ws/control"));
    }

    #[test]
    fn rbac_blocks_viewer_writes_non_admin_shell_adb_and_cross_group() {
        let (_dir, state) = test_state();
        {
            let conn = state.conn().unwrap();
            conn.execute(
                "INSERT INTO profiles (profile_id, group_name, revision, encrypted_metadata, created_by, updated_by, updated_at)
                 VALUES ('prof-a', 'team-a', 1, 'enc', 'u-owner', 'u-owner', '2026-01-01T00:00:00Z'),
                        ('prof-b', 'team-b', 1, 'enc', 'u-owner', 'u-owner', '2026-01-01T00:00:00Z')",
                [],
            )
            .unwrap();
        }
        let owner = test_user(rbac::ROLE_OWNER, &[]);
        let operator = test_user(rbac::ROLE_OPERATOR, &["team-a"]);
        let viewer = test_user(rbac::ROLE_VIEWER, &["team-a"]);

        // Viewer writes and touch WS are rejected.
        assert_eq!(
            authorize_relay_request(&state, "h1", &viewer, &Method::POST, "/remote/api/edge/instances/1/proxy", None, false),
            Err((StatusCode::FORBIDDEN, "REMOTE_ROLE_FORBIDDEN"))
        );
        assert_eq!(
            authorize_relay_request(&state, "h1", &viewer, &Method::GET, "/remote/ws/edge/1/touch", None, true),
            Err((StatusCode::FORBIDDEN, "REMOTE_ROLE_FORBIDDEN"))
        );
        assert!(authorize_relay_request(&state, "h1", &viewer, &Method::GET, "/remote/api/overview", None, false).is_ok());

        // Encoded /shell and /adb paths are blocked for viewer & operator, allowed for owner.
        for path in [
            "/remote/api/shell",
            "/remote/api/adb",
            "/remote/api/%61%64%62",
            "/remote/api/edge/instances/1/adb_exec",
            "/remote/api/edge/instances/1/adb-shell",
            "/remote/ws/shell",
            "/remote/ws/adb",
        ] {
            let is_ws = path.contains("/ws/");
            assert_eq!(
                authorize_relay_request(&state, "h1", &operator, &Method::GET, path, None, is_ws),
                Err((StatusCode::FORBIDDEN, "REMOTE_ADMIN_REQUIRED")),
                "operator must be blocked on {path}"
            );
            assert_eq!(
                authorize_relay_request(&state, "h1", &viewer, &Method::GET, path, None, is_ws),
                Err((StatusCode::FORBIDDEN, "REMOTE_ADMIN_REQUIRED")),
                "viewer must be blocked on {path}"
            );
            assert!(
                authorize_relay_request(&state, "h1", &owner, &Method::GET, path, None, is_ws).is_ok(),
                "owner should be allowed on {path}"
            );
        }

        // Group checks.
        assert!(authorize_relay_request(&state, "h1", &operator, &Method::GET, "/remote/api/profiles/prof-a/launch", None, false).is_ok());
        assert_eq!(
            authorize_relay_request(&state, "h1", &operator, &Method::GET, "/remote/api/profiles/prof-b/launch", None, false),
            Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN"))
        );
        assert_eq!(
            authorize_relay_request(&state, "h1", &operator, &Method::GET, "/remote/api/profiles/unknown-local/launch", None, false),
            Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN"))
        );
        assert_eq!(
            authorize_relay_request(&state, "h1", &operator, &Method::GET, "/remote/api/overview", Some("group=team-b"), false),
            Err((StatusCode::FORBIDDEN, "REMOTE_GROUP_FORBIDDEN"))
        );
        assert!(authorize_relay_request(&state, "h1", &operator, &Method::GET, "/remote/api/overview", Some("group=team-a"), false).is_ok());
    }
}
