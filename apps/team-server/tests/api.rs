use std::path::Path;
use std::time::Duration;

use reqwest::{Client, Method, Response, StatusCode};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use xiya_team_server::{build_router, AppState, Config};

const OWNER_USERNAME: &str = "owner";
const OWNER_PASSWORD: &str = "ownerpass123";
const MEMBER_PASSWORD: &str = "memberpass123";

struct TestServer {
    dir: TempDir,
    base: String,
    client: Client,
    handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        Self::start_with(30, 1024 * 1024).await
    }

    async fn start_with(lock_ttl_secs: u64, max_snapshot_bytes: usize) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        let config = Config::for_test(
            dir.path().to_path_buf(),
            lock_ttl_secs,
            max_snapshot_bytes,
        );
        let state = AppState::new(config).expect("create app state");
        let router = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("read listener addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .expect("build http client");
        Self {
            dir,
            base: format!("http://{addr}"),
            client,
            handle,
        }
    }

    fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    fn request(&self, method: Method, path: &str, token: Option<&str>) -> reqwest::RequestBuilder {
        let mut builder = self.client.request(method, format!("{}{}", self.base, path));
        if let Some(token) = token {
            builder = builder.bearer_auth(token);
        }
        builder
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Response {
        self.request(Method::GET, path, token)
            .send()
            .await
            .expect("GET request failed")
    }

    async fn post(&self, path: &str, token: Option<&str>) -> Response {
        self.request(Method::POST, path, token)
            .send()
            .await
            .expect("POST request failed")
    }

    async fn post_json(&self, path: &str, token: Option<&str>, body: Value) -> Response {
        self.request(Method::POST, path, token)
            .json(&body)
            .send()
            .await
            .expect("POST json request failed")
    }

    async fn patch_json(&self, path: &str, token: Option<&str>, body: Value) -> Response {
        self.request(Method::PATCH, path, token)
            .json(&body)
            .send()
            .await
            .expect("PATCH json request failed")
    }

    async fn put_json(&self, path: &str, token: Option<&str>, body: Value) -> Response {
        self.request(Method::PUT, path, token)
            .json(&body)
            .send()
            .await
            .expect("PUT json request failed")
    }

    async fn put_bytes(&self, path: &str, token: Option<&str>, body: Vec<u8>) -> Response {
        self.request(Method::PUT, path, token)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(body)
            .send()
            .await
            .expect("PUT bytes request failed")
    }

    async fn delete(&self, path: &str, token: Option<&str>) -> Response {
        self.request(Method::DELETE, path, token)
            .send()
            .await
            .expect("DELETE request failed")
    }

    async fn delete_json(&self, path: &str, token: Option<&str>, body: Value) -> Response {
        self.request(Method::DELETE, path, token)
            .json(&body)
            .send()
            .await
            .expect("DELETE json request failed")
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

async fn expect_json(response: Response, expected: StatusCode) -> Value {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    assert_eq!(status, expected, "unexpected status, body: {text}");
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("response is not valid JSON ({error}): {text}"))
}

async fn split_json(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, value)
}

async fn expect_empty(response: Response, expected: StatusCode) {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    assert_eq!(status, expected, "unexpected status, body: {text}");
}

async fn bootstrap_owner(server: &TestServer) -> (String, Value) {
    let response = server
        .post_json(
            "/api/v1/auth/bootstrap",
            None,
            json!({ "username": OWNER_USERNAME, "password": OWNER_PASSWORD }),
        )
        .await;
    let body = expect_json(response, StatusCode::CREATED).await;
    let token = body["token"]
        .as_str()
        .expect("bootstrap token")
        .to_string();
    (token, body["user"].clone())
}

async fn login_token(server: &TestServer, username: &str, password: &str) -> String {
    let response = server
        .post_json(
            "/api/v1/auth/login",
            None,
            json!({ "username": username, "password": password }),
        )
        .await;
    let body = expect_json(response, StatusCode::OK).await;
    body["token"]
        .as_str()
        .expect("login token")
        .to_string()
}

async fn create_member(
    server: &TestServer,
    token: &str,
    username: &str,
    role: &str,
    allowed_groups: Vec<&str>,
) -> Value {
    let response = server
        .post_json(
            "/api/v1/members",
            Some(token),
            json!({
                "username": username,
                "password": MEMBER_PASSWORD,
                "role": role,
                "allowedGroups": allowed_groups,
            }),
        )
        .await;
    expect_json(response, StatusCode::CREATED).await
}

async fn create_profile(server: &TestServer, token: &str, profile_id: &str, group: &str) -> Value {
    let response = server
        .put_json(
            &format!("/api/v1/sync/profiles/{profile_id}"),
            Some(token),
            json!({
                "expectedRevision": 0,
                "group": group,
                "encryptedMetadata": "{\"format\":\"xiya.team.vault.v1\",\"ciphertext\":\"opaque\"}",
            }),
        )
        .await;
    expect_json(response, StatusCode::OK).await
}

async fn acquire(server: &TestServer, token: &str, profile_id: &str, device: &str) -> (StatusCode, Value) {
    let response = server
        .post_json(
            &format!("/api/v1/profiles/{profile_id}/lock"),
            Some(token),
            json!({ "deviceName": device }),
        )
        .await;
    split_json(response).await
}

async fn acquire_ok(server: &TestServer, token: &str, profile_id: &str, device: &str) -> Value {
    let (status, body) = acquire(server, token, profile_id, device).await;
    assert_eq!(status, StatusCode::OK, "expected lock, body: {body}");
    body
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn error_code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("<missing code>")
}

#[tokio::test]
async fn team_resources_enforce_roles_exact_groups_creator_and_revisions() {
    let server = TestServer::start().await;
    let (owner, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner, "resource-admin", "admin", vec![]).await;
    create_member(&server, &owner, "resource-operator", "operator", vec!["team-blue"]).await;
    create_member(&server, &owner, "resource-viewer", "viewer", vec!["Team-Blue"]).await;
    let admin = login_token(&server, "resource-admin", MEMBER_PASSWORD).await;
    let operator = login_token(&server, "resource-operator", MEMBER_PASSWORD).await;
    let viewer = login_token(&server, "resource-viewer", MEMBER_PASSWORD).await;
    let list = "/api/v1/sync/resources";
    let detail = "/api/v1/sync/resources/profile/profile-one";
    let first_path = format!("{detail}?expectedRevision=0&group=team-blue");
    let second_path = format!("{detail}?expectedRevision=1&group=team-blue");

    assert_eq!(server.get(list, None).await.status(), StatusCode::UNAUTHORIZED);
    let unauthorized = server.put_bytes(&first_path, Some(&operator), vec![0x01]).await;
    assert_eq!(unauthorized.status(), StatusCode::FORBIDDEN);
    let first = expect_json(
        server.put_bytes(&first_path, Some(&owner), vec![0x00, 0xff]).await,
        StatusCode::OK,
    ).await;
    assert_eq!(first["kind"], "profile");
    assert_eq!(first["resourceId"], "profile-one");
    assert_eq!(first["group"], "team-blue");
    assert_eq!(first["revision"], 1);
    assert_eq!(first["createdBy"], OWNER_USERNAME);
    assert_eq!(first["updatedBy"], OWNER_USERNAME);
    assert!(first["updatedAt"].as_str().is_some());

    let second = expect_json(
        server.put_bytes(&second_path, Some(&admin), vec![0x88, 0x00, 0xfe]).await,
        StatusCode::OK,
    ).await;
    assert_eq!(second["revision"], 2);
    assert_eq!(second["createdBy"], OWNER_USERNAME);
    assert_eq!(second["updatedBy"], "resource-admin");

    let stale = expect_json(
        server.put_bytes(&second_path, Some(&owner), vec![0x02]).await,
        StatusCode::CONFLICT,
    ).await;
    assert_eq!(error_code(&stale), "revision_conflict");
    assert_eq!(stale["error"]["currentRevision"], 2);

    let moved = expect_json(
        server.put_bytes(&format!("{detail}?expectedRevision=2&group=other"), Some(&admin), vec![0xa0]).await,
        StatusCode::CONFLICT,
    ).await;
    assert_eq!(error_code(&moved), "resource_group_conflict");

    let visible = expect_json(server.get(list, Some(&operator)).await, StatusCode::OK).await;
    assert_eq!(visible, json!({"resources": [second]}));
    let hidden = expect_json(server.get(list, Some(&viewer)).await, StatusCode::OK).await;
    assert_eq!(hidden, json!({"resources": []}));
    assert_eq!(server.get(detail, Some(&viewer)).await.status(), StatusCode::NOT_FOUND);
    let response = server.get(detail, Some(&operator)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-resource-revision"], "2");
    assert_eq!(response.headers()["content-type"], "application/octet-stream");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert_eq!(response.bytes().await.unwrap().as_ref(), &[0x88, 0x00, 0xfe]);

    let concurrent_path = format!("{detail}?expectedRevision=2&group=team-blue");
    let (left, right) = tokio::join!(
        server.put_bytes(&concurrent_path, Some(&admin), vec![0x11]),
        server.put_bytes(&concurrent_path, Some(&owner), vec![0x22]),
    );
    let statuses = [left.status(), right.status()];
    assert!(statuses.contains(&StatusCode::OK));
    assert!(statuses.contains(&StatusCode::CONFLICT));
}

#[tokio::test]
async fn team_resources_enforce_kind_specific_limits_and_reject_invalid_input() {
    let server = TestServer::start_with(30, 32).await;
    let (owner, _) = bootstrap_owner(&server).await;
    let catalog = "/api/v1/sync/resources";

    for (kind, limit) in [("profile", 256 * 1024), ("proxy", 256 * 1024), ("extension", 32)] {
        let path = format!("{catalog}/{kind}/bounded?expectedRevision=0&group=limits");
        let oversized = server.put_bytes(&path, Some(&owner), vec![0xa5; limit + 1]).await;
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let exact = server.put_bytes(&path, Some(&owner), vec![0xa5; limit]).await;
        assert_eq!(exact.status(), StatusCode::OK);
    }

    for path in [
        format!("{catalog}/unknown/bounded?expectedRevision=0&group=limits"),
        format!("{catalog}/proxy/bad.id?expectedRevision=0&group=limits"),
        format!("{catalog}/proxy/fresh?expectedRevision=-1&group=limits"),
        format!("{catalog}/proxy/fresh?expectedRevision=0&group="),
        format!("{catalog}/proxy/fresh?expectedRevision=0&group=*"),
        format!("{catalog}/proxy/fresh?expectedRevision=0&group=limits&createdBy=other"),
    ] {
        let response = server.put_bytes(&path, Some(&owner), vec![0x00]).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

#[test]
fn adding_team_resources_preserves_the_existing_database() {
    let data = TempDir::new().expect("temp directory");
    let config = Config::for_test(data.path(), 30, 1_024);
    let conn = xiya_team_server::db::open(&config).expect("initial database");
    conn.execute_batch(
        "DROP TABLE team_resources;
         INSERT INTO profiles
           (profile_id, group_name, revision, encrypted_metadata, updated_by, updated_at)
         VALUES ('existing', 'team', 1, 'opaque', 'owner', '2026-01-01');",
    ).unwrap();
    drop(conn);

    let upgraded = xiya_team_server::db::open(&config).expect("upgrade existing database");
    let existing: String = upgraded.query_row(
        "SELECT encrypted_metadata FROM profiles WHERE profile_id = 'existing'", [], |row| row.get(0),
    ).unwrap();
    assert_eq!(existing, "opaque");
    let count: i64 = upgraded.query_row("SELECT COUNT(*) FROM team_resources", [], |row| row.get(0)).unwrap();
    assert_eq!(count, 0);
}

// ---------------------------------------------------------------------------
// Health & bootstrap
// ---------------------------------------------------------------------------

#[tokio::test]
async fn health_reports_bootstrapped_state() {
    let server = TestServer::start().await;

    let body = expect_json(server.get("/health", None).await, StatusCode::OK).await;
    assert_eq!(body["version"], xiya_team_server::VERSION);
    assert_eq!(body["bootstrapped"], false);

    let (token, _) = bootstrap_owner(&server).await;
    let body = expect_json(server.get("/health", None).await, StatusCode::OK).await;
    assert_eq!(body["bootstrapped"], true);

    let me = expect_json(
        server.get("/api/v1/auth/me", Some(&token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(me["username"], OWNER_USERNAME);
    assert_eq!(me["role"], "owner");
}

#[tokio::test]
async fn bootstrap_validates_input_and_creates_first_owner() {
    let server = TestServer::start().await;

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/bootstrap",
                None,
                json!({ "username": "ab", "password": "longenough" }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_username");

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/bootstrap",
                None,
                json!({ "username": "owner", "password": "short" }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_password");

    let health = expect_json(server.get("/health", None).await, StatusCode::OK).await;
    assert_eq!(health["bootstrapped"], false);

    let response = server
        .post_json(
            "/api/v1/auth/bootstrap",
            None,
            json!({ "username": OWNER_USERNAME, "password": OWNER_PASSWORD }),
        )
        .await;
    let body = expect_json(response, StatusCode::CREATED).await;
    let token = body["token"].as_str().expect("token");
    assert_eq!(token.len(), 64);
    assert!(token.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(body["user"]["username"], OWNER_USERNAME);
    assert_eq!(body["user"]["role"], "owner");
    assert_eq!(body["user"]["allowedGroups"], json!([]));
    assert_eq!(body["user"]["disabled"], false);
    assert!(body["user"]["createdAt"]
        .as_str()
        .expect("createdAt")
        .ends_with('Z'));

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/bootstrap",
                None,
                json!({ "username": "second", "password": "secondpass123" }),
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "already_bootstrapped");
}

// ---------------------------------------------------------------------------
// Login / logout / sessions
// ---------------------------------------------------------------------------

#[tokio::test]
async fn login_logout_and_token_validation() {
    let server = TestServer::start().await;
    let _ = bootstrap_owner(&server).await;

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/login",
                None,
                json!({ "username": OWNER_USERNAME, "password": "wrong-password" }),
            )
            .await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_credentials");

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/login",
                None,
                json!({ "username": "nobody", "password": OWNER_PASSWORD }),
            )
            .await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_credentials");

    let response = server
        .post_json(
            "/api/v1/auth/login",
            None,
            json!({ "username": OWNER_USERNAME, "password": OWNER_PASSWORD }),
        )
        .await;
    let body = expect_json(response, StatusCode::OK).await;
    let token = body["token"].as_str().expect("token").to_string();
    assert_eq!(token.len(), 64);
    assert!(token.chars().all(|ch| ch.is_ascii_hexdigit()));

    expect_json(
        server.get("/api/v1/auth/me", Some(&token)).await,
        StatusCode::OK,
    )
    .await;

    let forged = "0".repeat(64);
    expect_json(
        server.get("/api/v1/auth/me", Some(&forged)).await,
        StatusCode::UNAUTHORIZED,
    )
    .await;

    expect_empty(
        server.post("/api/v1/auth/logout", Some(&token)).await,
        StatusCode::NO_CONTENT,
    )
    .await;

    expect_json(
        server.get("/api/v1/auth/me", Some(&token)).await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
}

// ---------------------------------------------------------------------------
// Member management
// ---------------------------------------------------------------------------

#[tokio::test]
async fn member_management_rules() {
    let server = TestServer::start().await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();

    let body = expect_json(
        server
            .post_json(
                "/api/v1/members",
                Some(&owner_token),
                json!({
                    "username": "badrole",
                    "password": MEMBER_PASSWORD,
                    "role": "superuser"
                }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_role");

    let admin = create_member(&server, &owner_token, "admin", "admin", vec![]).await;
    assert_eq!(admin["role"], "admin");

    let body = expect_json(
        server
            .post_json(
                "/api/v1/members",
                Some(&owner_token),
                json!({
                    "username": "admin",
                    "password": MEMBER_PASSWORD,
                    "role": "viewer"
                }),
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "username_exists");

    let admin_token = login_token(&server, "admin", MEMBER_PASSWORD).await;
    let body = expect_json(
        server
            .post_json(
                "/api/v1/members",
                Some(&admin_token),
                json!({
                    "username": "owner-by-admin",
                    "password": MEMBER_PASSWORD,
                    "role": "owner"
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let body = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{owner_id}"),
                Some(&owner_token),
                json!({ "role": "operator" }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "last_owner");

    let second_owner = create_member(&server, &owner_token, "owner2", "owner", vec![]).await;
    let second_owner_id = second_owner["id"].as_str().expect("owner2 id").to_string();
    let demoted = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{second_owner_id}"),
                Some(&owner_token),
                json!({ "role": "operator" }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(demoted["role"], "operator");

    let operator = create_member(&server, &owner_token, "operator", "operator", vec!["team"]).await;
    let operator_id = operator["id"].as_str().expect("operator id").to_string();

    let disabled = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{operator_id}"),
                Some(&owner_token),
                json!({ "disabled": true }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(disabled["disabled"], true);

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/login",
                None,
                json!({ "username": "operator", "password": MEMBER_PASSWORD }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "account_disabled");

    let updated = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{operator_id}"),
                Some(&owner_token),
                json!({ "disabled": false, "password": "newpass12345" }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["disabled"], false);

    let body = expect_json(
        server
            .post_json(
                "/api/v1/auth/login",
                None,
                json!({ "username": "operator", "password": MEMBER_PASSWORD }),
            )
            .await,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_credentials");

    let _ = login_token(&server, "operator", "newpass12345").await;

    let body = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{owner_id}"),
                Some(&owner_token),
                json!({ "disabled": true }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_request");
}

// ---------------------------------------------------------------------------
// RBAC & group visibility
// ---------------------------------------------------------------------------

#[tokio::test]
async fn rbac_enforces_roles_and_group_visibility() {
    let server = TestServer::start().await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();

    let admin = create_member(&server, &owner_token, "admin", "admin", vec![]).await;
    let _operator = create_member(&server, &owner_token, "operator", "operator", vec!["team-a"]).await;
    let viewer = create_member(&server, &owner_token, "viewer", "viewer", vec!["team-a"]).await;
    let admin_token = login_token(&server, "admin", MEMBER_PASSWORD).await;
    let operator_token = login_token(&server, "operator", MEMBER_PASSWORD).await;
    let viewer_token = login_token(&server, "viewer", MEMBER_PASSWORD).await;

    create_profile(&server, &owner_token, "profile-a", "team-a").await;
    create_profile(&server, &owner_token, "profile-b", "team-b").await;

    let lease = acquire_ok(&server, &operator_token, "profile-a", "operator-laptop").await;
    let lease_id = lease["leaseId"].as_str().expect("lease id");
    expect_empty(
        server
            .delete_json(
                "/api/v1/profiles/profile-a/lock",
                Some(&operator_token),
                json!({ "leaseId": lease_id }),
            )
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    let (status, body) = acquire(&server, &operator_token, "profile-b", "operator-laptop").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(error_code(&body), "forbidden");

    expect_json(
        server
            .get("/api/v1/sync/profiles/profile-b/snapshot", Some(&operator_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;

    let body = expect_json(
        server
            .delete("/api/v1/sync/profiles/profile-a", Some(&operator_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let body = expect_json(
        server
            .post_json(
                "/api/v1/members",
                Some(&operator_token),
                json!({
                    "username": "nope",
                    "password": MEMBER_PASSWORD,
                    "role": "viewer"
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let (status, body) = acquire(&server, &viewer_token, "profile-a", "viewer-device").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "body: {body}");
    assert_eq!(error_code(&body), "forbidden");

    expect_json(
        server
            .get("/api/v1/sync/profiles/profile-a/snapshot", Some(&viewer_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;

    let response = server
        .put_bytes(
            "/api/v1/sync/profiles/profile-a/snapshot?expectedRevision=0&leaseId=whatever",
            Some(&viewer_token),
            vec![1, 2, 3],
        )
        .await;
    let body = expect_json(response, StatusCode::FORBIDDEN).await;
    assert_eq!(error_code(&body), "forbidden");

    let owner_lease = acquire_ok(&server, &owner_token, "profile-a", "owner-desktop").await;
    assert_eq!(owner_lease["holderUsername"], OWNER_USERNAME);
    let _ = admin;
    let payload = b"rbac-test-ciphertext".to_vec();
    let response = server
        .put_bytes(
            &format!(
                "/api/v1/sync/profiles/profile-a/snapshot?expectedRevision=0&leaseId={}",
                owner_lease["leaseId"].as_str().expect("owner lease")
            ),
            Some(&owner_token),
            payload.clone(),
        )
        .await;
    expect_json(response, StatusCode::OK).await;

    let snapshot = server
        .get("/api/v1/sync/profiles/profile-a/snapshot", Some(&operator_token))
        .await;
    let status = snapshot.status();
    let bytes = snapshot.bytes().await.expect("snapshot bytes");
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes.as_ref(), payload.as_slice());

    let body = expect_json(
        server
            .get("/api/v1/sync/profiles/profile-a/snapshot", Some(&viewer_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let body = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{owner_id}"),
                Some(&admin_token),
                json!({ "allowedGroups": ["team-b"] }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let body = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{owner_id}"),
                Some(&admin_token),
                json!({ "disabled": true }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let admin_id = admin["id"].as_str().expect("admin id");
    let updated_admin = expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{admin_id}"),
                Some(&owner_token),
                json!({ "allowedGroups": ["team-a"] }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated_admin["allowedGroups"], json!(["team-a"]));

    let admin_profiles = expect_json(
        server.get("/api/v1/sync/profiles", Some(&admin_token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(
        admin_profiles["profiles"].as_array().expect("profiles").len(),
        2
    );

    let viewer_profiles = expect_json(
        server.get("/api/v1/sync/profiles", Some(&viewer_token)).await,
        StatusCode::OK,
    )
    .await;
    let viewer_profiles = viewer_profiles["profiles"].as_array().expect("profiles");
    assert_eq!(viewer_profiles.len(), 1);
    assert_eq!(viewer_profiles[0]["profileId"], "profile-a");

    let _ = viewer;
}

// ---------------------------------------------------------------------------
// Exclusive locks
// ---------------------------------------------------------------------------

#[tokio::test]
async fn exclusive_lock_conflict_expiry_heartbeat_and_force_release() {
    let server = TestServer::start_with(2, 1024 * 1024).await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();
    let operator = create_member(&server, &owner_token, "operator", "operator", vec!["team"]).await;
    let operator_id = operator["id"].as_str().expect("operator id").to_string();
    let operator_token = login_token(&server, "operator", MEMBER_PASSWORD).await;
    create_member(&server, &owner_token, "admin", "admin", vec![]).await;
    let admin_token = login_token(&server, "admin", MEMBER_PASSWORD).await;
    create_profile(&server, &owner_token, "shared", "team").await;

    let first = acquire_ok(&server, &owner_token, "shared", "desktop-a").await;
    let first_lease = first["leaseId"].as_str().expect("lease id").to_string();
    assert_eq!(first["profileId"], "shared");
    assert_eq!(first["holderUserId"], owner_id);
    assert_eq!(first["holderUsername"], OWNER_USERNAME);
    assert_eq!(first["deviceName"], "desktop-a");

    let renewed = acquire_ok(&server, &owner_token, "shared", "desktop-a").await;
    assert_eq!(renewed["leaseId"], first_lease);
    assert!(renewed["expiresAt"].as_str().unwrap() >= first["expiresAt"].as_str().unwrap());

    let (status, conflict) = acquire(&server, &owner_token, "shared", "desktop-c").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error_code(&conflict), "lock_conflict");
    assert_eq!(conflict["error"]["holder"]["deviceName"], "desktop-a");

    let (status, conflict) = acquire(&server, &operator_token, "shared", "laptop-b").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error_code(&conflict), "lock_conflict");
    assert_eq!(conflict["error"]["holder"]["holderUserId"], owner_id);
    assert_eq!(
        conflict["error"]["holder"]["holderUsername"],
        OWNER_USERNAME
    );
    assert_eq!(conflict["error"]["holder"]["deviceName"], "desktop-a");
    assert!(conflict["error"]["remainingSeconds"].as_i64().unwrap() >= 1);

    let locks = expect_json(
        server.get("/api/v1/locks", Some(&operator_token)).await,
        StatusCode::OK,
    )
    .await;
    let locks = locks["locks"].as_array().expect("locks");
    assert_eq!(locks.len(), 1);
    assert_eq!(locks[0]["holderUsername"], OWNER_USERNAME);

    let heartbeat_path = "/api/v1/profiles/shared/lock/heartbeat";
    let heartbeat = expect_json(
        server
            .post_json(
                heartbeat_path,
                Some(&owner_token),
                json!({ "leaseId": first_lease }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(heartbeat["leaseId"], first_lease);
    assert!(heartbeat["expiresAt"].as_str().unwrap() >= first["expiresAt"].as_str().unwrap());

    let body = expect_json(
        server
            .post_json(
                heartbeat_path,
                Some(&operator_token),
                json!({ "leaseId": first_lease }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    tokio::time::sleep(Duration::from_millis(2600)).await;

    let locks = expect_json(
        server.get("/api/v1/locks", Some(&operator_token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(locks["locks"].as_array().expect("locks").len(), 0);

    let second = acquire_ok(&server, &operator_token, "shared", "laptop-b").await;
    let second_lease = second["leaseId"].as_str().expect("lease id").to_string();
    assert_eq!(second["holderUserId"], operator_id);

    let body = expect_json(
        server
            .delete_json(
                "/api/v1/profiles/shared/lock",
                Some(&operator_token),
                json!({ "leaseId": "not-the-lease" }),
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "lease_lost");

    expect_empty(
        server
            .delete_json(
                "/api/v1/profiles/shared/lock",
                Some(&operator_token),
                json!({ "leaseId": second_lease }),
            )
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    let locks = expect_json(server.get("/api/v1/locks", None).await, StatusCode::UNAUTHORIZED).await;
    assert_eq!(error_code(&locks), "unauthorized");

    let third = acquire_ok(&server, &operator_token, "shared", "laptop-b").await;
    assert!(third["leaseId"].as_str().is_some());

    expect_empty(
        server
            .delete("/api/v1/profiles/shared/lock?force=true", Some(&admin_token))
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    let locks = expect_json(
        server.get("/api/v1/locks", Some(&admin_token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(locks["locks"].as_array().expect("locks").len(), 0);

    let audit = expect_json(
        server
            .get(
                "/api/v1/audit-logs?action=lock_force_released",
                Some(&owner_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    let logs = audit["logs"].as_array().expect("logs");
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0]["action"], "lock_force_released");
    let detail: Value =
        serde_json::from_str(logs[0]["detail"].as_str().expect("audit detail")).expect("detail json");
    assert_eq!(detail["holderUsername"].as_str().unwrap(), "operator");
}

// ---------------------------------------------------------------------------
// Optimistic concurrency for profiles
// ---------------------------------------------------------------------------

#[tokio::test]
async fn profile_revisions_are_optimistic() {
    let server = TestServer::start().await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();
    create_member(&server, &owner_token, "operator", "operator", vec!["team"]).await;
    let operator_token = login_token(&server, "operator", MEMBER_PASSWORD).await;

    let created = create_profile(&server, &owner_token, "profile-x", "team").await;
    assert_eq!(created["profileId"], "profile-x");
    assert_eq!(created["revision"], 1);
    assert_eq!(created["group"], "team");
    assert_eq!(created["snapshotRevision"], 0);
    assert_eq!(created["snapshotSize"], 0);
    assert_eq!(created["activeLock"], Value::Null);
    assert_eq!(created["updatedBy"], owner_id);

    let body = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/profile-x",
                Some(&owner_token),
                json!({
                    "expectedRevision": 0,
                    "group": "team",
                    "encryptedMetadata": "{}"
                }),
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "revision_conflict");
    assert_eq!(body["error"]["currentRevision"], 1);

    let updated = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/profile-x",
                Some(&owner_token),
                json!({
                    "expectedRevision": 1,
                    "group": "team",
                    "encryptedMetadata": "{\"ciphertext\":\"v2\"}"
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["revision"], 2);

    let body = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/profile-new",
                Some(&owner_token),
                json!({
                    "expectedRevision": 5,
                    "group": "team",
                    "encryptedMetadata": "{}"
                }),
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "revision_conflict");
    assert_eq!(body["error"]["currentRevision"], 0);

    let body = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/profile-x",
                Some(&operator_token),
                json!({
                    "expectedRevision": 2,
                    "group": "team",
                    "encryptedMetadata": "{}"
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&body), "forbidden");

    let body = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/..%2Fevil",
                Some(&owner_token),
                json!({
                    "expectedRevision": 0,
                    "group": "team",
                    "encryptedMetadata": "{}"
                }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "invalid_profile_id");

    let huge = "x".repeat(256 * 1024 + 1);
    let body = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/profile-x",
                Some(&owner_token),
                json!({
                    "expectedRevision": 2,
                    "group": "team",
                    "encryptedMetadata": huge
                }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&body), "metadata_too_large");

    let profiles = expect_json(
        server.get("/api/v1/sync/profiles", Some(&owner_token)).await,
        StatusCode::OK,
    )
    .await;
    let profiles = profiles["profiles"].as_array().expect("profiles");
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["revision"], 2);

    let _ = owner_id;
}

// ---------------------------------------------------------------------------
// Encrypted snapshots
// ---------------------------------------------------------------------------

#[tokio::test]
async fn encrypted_snapshot_roundtrip() {
    let server = TestServer::start().await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_profile(&server, &owner_token, "vault", "team").await;
    create_profile(&server, &owner_token, "vault-unlocked", "team").await;

    let body = expect_json(
        server
            .get("/api/v1/sync/profiles/vault/snapshot", Some(&owner_token))
            .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(error_code(&body), "snapshot_missing");

    let response = server
        .put_bytes(
            "/api/v1/sync/profiles/vault-unlocked/snapshot?expectedRevision=0&leaseId=missing-lease",
            Some(&owner_token),
            vec![1, 2, 3],
        )
        .await;
    let body = expect_json(response, StatusCode::CONFLICT).await;
    assert_eq!(error_code(&body), "lock_lost");

    let lease = acquire_ok(&server, &owner_token, "vault", "desktop-a").await;
    let lease_id = lease["leaseId"].as_str().expect("lease id").to_string();

    let mut payload: Vec<u8> = (0..=255u8).collect();
    payload.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFE]);
    payload.extend(std::iter::repeat(0x00).take(128));
    let digest = sha256_hex(&payload);

    let upload_path = format!(
        "/api/v1/sync/profiles/vault/snapshot?expectedRevision=0&leaseId={lease_id}"
    );
    let response = server
        .put_bytes(&upload_path, Some(&owner_token), payload.clone())
        .await;
    let uploaded = expect_json(response, StatusCode::OK).await;
    assert_eq!(uploaded["profileId"], "vault");
    assert_eq!(uploaded["snapshotRevision"], 1);
    assert_eq!(uploaded["snapshotSize"], payload.len() as i64);
    assert_eq!(uploaded["sha256"], digest);
    assert!(uploaded["updatedAt"].as_str().unwrap().ends_with('Z'));

    let body = expect_json(
        server
            .put_bytes(&upload_path, Some(&owner_token), payload.clone())
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "revision_conflict");
    assert_eq!(body["error"]["currentRevision"], 1);

    let response = server
        .get("/api/v1/sync/profiles/vault/snapshot", Some(&owner_token))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        response
            .headers()
            .get("x-snapshot-revision")
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );
    assert_eq!(
        response
            .headers()
            .get("x-snapshot-sha256")
            .and_then(|value| value.to_str().ok()),
        Some(digest.as_str())
    );
    let downloaded = response.bytes().await.expect("snapshot body");
    assert_eq!(downloaded.as_ref(), payload.as_slice());

    let second_payload = b"second generation ciphertext\x00\xff".to_vec();
    let second_digest = sha256_hex(&second_payload);
    let response = server
        .put_bytes(
            &format!(
                "/api/v1/sync/profiles/vault/snapshot?expectedRevision=1&leaseId={lease_id}"
            ),
            Some(&owner_token),
            second_payload.clone(),
        )
        .await;
    let uploaded = expect_json(response, StatusCode::OK).await;
    assert_eq!(uploaded["snapshotRevision"], 2);
    assert_eq!(uploaded["sha256"], second_digest);

    let response = server
        .get("/api/v1/sync/profiles/vault/snapshot", Some(&owner_token))
        .await;
    assert_eq!(
        response
            .headers()
            .get("x-snapshot-revision")
            .and_then(|value| value.to_str().ok()),
        Some("2")
    );
    let downloaded = response.bytes().await.expect("snapshot body");
    assert_eq!(downloaded.as_ref(), second_payload.as_slice());

    let body = expect_json(
        server
            .delete("/api/v1/sync/profiles/vault", Some(&owner_token))
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&body), "lock_active");

    expect_empty(
        server
            .delete_json(
                "/api/v1/profiles/vault/lock",
                Some(&owner_token),
                json!({ "leaseId": lease_id }),
            )
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    expect_empty(
        server
            .delete("/api/v1/sync/profiles/vault", Some(&owner_token))
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    let blob = server.data_dir().join("blobs").join("vault.bin");
    assert!(!blob.exists(), "blob should be removed with the profile");

    let body = expect_json(
        server
            .get("/api/v1/sync/profiles/vault/snapshot", Some(&owner_token))
            .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(error_code(&body), "profile_not_found");
}

#[tokio::test]
async fn snapshot_reads_follow_the_committed_revision_during_interrupted_publish() {
    let server = TestServer::start().await;
    let (token, _) = bootstrap_owner(&server).await;
    create_profile(&server, &token, "recoverable", "team").await;
    let lease = acquire_ok(&server, &token, "recoverable", "desktop-a").await;
    let lease_id = lease["leaseId"].as_str().unwrap();
    let endpoint = "/api/v1/sync/profiles/recoverable/snapshot";
    let old = b"previous ciphertext";
    let new = b"staged ciphertext";
    let third = b"replacement ciphertext";

    let response = server.put_bytes(
        &format!("{endpoint}?expectedRevision=0&leaseId={lease_id}"),
        Some(&token),
        old.to_vec(),
    ).await;
    assert_eq!(expect_json(response, StatusCode::OK).await["snapshotRevision"], 1);

    let blobs = server.data_dir().join("blobs");
    let canonical = blobs.join("recoverable.bin");
    let staged = blobs.join(".upload-recoverable.2.pending");
    std::fs::write(&staged, new).expect("staged content before commit");
    let response = server.get(endpoint, Some(&token)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-snapshot-revision"], "1");
    assert_eq!(response.bytes().await.unwrap().as_ref(), old);

    // Simulate a persisted commit followed by interruption before the final rename.
    let conn = rusqlite::Connection::open(server.data_dir().join("team.db")).unwrap();
    conn.execute(
        "UPDATE profiles SET snapshot_revision = 2, snapshot_sha256 = ?1, snapshot_size = ?2
         WHERE profile_id = 'recoverable'",
        rusqlite::params![sha256_hex(new), new.len() as i64],
    ).unwrap();
    let response = server.get(endpoint, Some(&token)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-snapshot-revision"], "2");
    assert_eq!(response.headers()["x-snapshot-sha256"].to_str().unwrap(), sha256_hex(new));
    assert_eq!(response.bytes().await.unwrap().as_ref(), new);
    assert_eq!(std::fs::read(&canonical).unwrap(), old);

    // An audit insert failure must roll back the revision and keep the committed data.
    conn.execute_batch(
        "CREATE TRIGGER reject_snapshot_audit BEFORE INSERT ON audit_logs
         WHEN NEW.action = 'snapshot_uploaded' BEGIN
           SELECT RAISE(ABORT, 'test audit failure');
         END;",
    ).unwrap();
    let replacement = format!("{endpoint}?expectedRevision=2&leaseId={lease_id}");
    let failure = server.put_bytes(&replacement, Some(&token), third.to_vec()).await;
    assert_eq!(failure.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(!blobs.join(".upload-recoverable.3.pending").exists());
    let response = server.get(endpoint, Some(&token)).await;
    assert_eq!(response.headers()["x-snapshot-revision"], "2");
    assert_eq!(response.bytes().await.unwrap().as_ref(), new);
    conn.execute_batch("DROP TRIGGER reject_snapshot_audit;").unwrap();

    let response = server.put_bytes(&replacement, Some(&token), third.to_vec()).await;
    assert_eq!(expect_json(response, StatusCode::OK).await["snapshotRevision"], 3);
    assert_eq!(std::fs::read(canonical).unwrap(), third);
    assert!(!staged.exists());
    assert!(!blobs.join(".upload-recoverable.3.pending").exists());
}

#[tokio::test]
async fn snapshot_rejects_oversized_payloads() {
    let server = TestServer::start_with(30, 64).await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_profile(&server, &owner_token, "small", "team").await;
    let lease = acquire_ok(&server, &owner_token, "small", "desktop").await;
    let lease_id = lease["leaseId"].as_str().expect("lease id");

    let too_big = vec![0xABu8; 65];
    let response = server
        .put_bytes(
            &format!(
                "/api/v1/sync/profiles/small/snapshot?expectedRevision=0&leaseId={lease_id}"
            ),
            Some(&owner_token),
            too_big,
        )
        .await;
    let body = expect_json(response, StatusCode::PAYLOAD_TOO_LARGE).await;
    assert_eq!(error_code(&body), "snapshot_too_large");

    let body = expect_json(
        server
            .get("/api/v1/sync/profiles/small/snapshot", Some(&owner_token))
            .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(error_code(&body), "snapshot_missing");

    let exact = vec![0xCDu8; 64];
    let digest = sha256_hex(&exact);
    let response = server
        .put_bytes(
            &format!(
                "/api/v1/sync/profiles/small/snapshot?expectedRevision=0&leaseId={lease_id}"
            ),
            Some(&owner_token),
            exact.clone(),
        )
        .await;
    let uploaded = expect_json(response, StatusCode::OK).await;
    assert_eq!(uploaded["snapshotSize"], 64);
    assert_eq!(uploaded["sha256"], digest);

    let response = server
        .get("/api/v1/sync/profiles/small/snapshot", Some(&owner_token))
        .await;
    let bytes = response.bytes().await.expect("body");
    assert_eq!(bytes.as_ref(), exact.as_slice());
}

// ---------------------------------------------------------------------------
// Audit logs
// ---------------------------------------------------------------------------

#[tokio::test]
async fn audit_logs_cover_actions_and_respect_visibility() {
    let server = TestServer::start().await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();

    let _ = login_token(&server, OWNER_USERNAME, OWNER_PASSWORD).await;
    create_profile(&server, &owner_token, "audited", "team").await;
    let lease = acquire_ok(&server, &owner_token, "audited", "owner-desktop").await;
    let lease_id = lease["leaseId"].as_str().expect("lease id").to_string();
    expect_json(
        server
            .put_bytes(
                &format!(
                    "/api/v1/sync/profiles/audited/snapshot?expectedRevision=0&leaseId={lease_id}"
                ),
                Some(&owner_token),
                b"audit-snapshot".to_vec(),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    let audit = expect_json(
        server
            .get("/api/v1/audit-logs?limit=200", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let logs = audit["logs"].as_array().expect("logs");
    let actions: Vec<&str> = logs
        .iter()
        .filter_map(|log| log["action"].as_str())
        .collect();
    for expected in [
        "auth_bootstrap",
        "auth_login",
        "profile_upserted",
        "lock_acquired",
        "snapshot_uploaded",
    ] {
        assert!(
            actions.contains(&expected),
            "expected audit action {expected}, got {actions:?}"
        );
    }
    assert_eq!(logs[0]["action"], "snapshot_uploaded");
    assert_eq!(logs[0]["id"].as_i64().is_some(), true);
    assert_eq!(logs[0]["actorId"], owner_id);
    assert_eq!(logs[0]["targetId"], "audited");

    let filtered = expect_json(
        server
            .get("/api/v1/audit-logs?action=lock_acquired", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let filtered = filtered["logs"].as_array().expect("logs");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0]["action"], "lock_acquired");

    let by_target = expect_json(
        server
            .get("/api/v1/audit-logs?targetId=audited", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let by_target = by_target["logs"].as_array().expect("logs");
    assert!(by_target
        .iter()
        .all(|log| log["targetId"].as_str() == Some("audited")));

    let limited = expect_json(
        server
            .get("/api/v1/audit-logs?limit=1", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(limited["logs"].as_array().expect("logs").len(), 1);

    expect_empty(
        server
            .delete_json(
                "/api/v1/profiles/audited/lock",
                Some(&owner_token),
                json!({ "leaseId": lease_id }),
            )
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;

    let operator = create_member(&server, &owner_token, "operator", "operator", vec!["team"]).await;
    let operator_id = operator["id"]
        .as_str()
        .expect("operator id")
        .to_string();
    let operator_token = login_token(&server, "operator", MEMBER_PASSWORD).await;
    acquire_ok(&server, &operator_token, "audited", "operator-device").await;

    let audit = expect_json(
        server
            .get("/api/v1/audit-logs", Some(&operator_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let logs = audit["logs"].as_array().expect("logs");
    assert!(!logs.is_empty());
    for log in logs {
        let actor = log["actorId"].as_str();
        let target = log["targetId"].as_str();
        let visible = actor == Some(operator_id.as_str()) || target == Some("audited");
        assert!(
            visible,
            "operator saw an audit entry outside its visibility: {log}"
        );
        assert_ne!(log["action"], "auth_bootstrap");
    }
    assert!(
        logs.iter()
            .any(|log| log["action"] == "lock_acquired" && log["actorId"] == operator_id),
        "operator should see its own lock_acquired audit"
    );
}
