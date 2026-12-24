use std::net::SocketAddr;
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
        Self::start_with_config(lock_ttl_secs, max_snapshot_bytes, |_| {}).await
    }

    async fn start_with_config(
        lock_ttl_secs: u64,
        max_snapshot_bytes: usize,
        configure: impl FnOnce(&mut Config),
    ) -> Self {
        let dir = TempDir::new().expect("create temp dir");
        Self::start_in_dir(dir, lock_ttl_secs, max_snapshot_bytes, configure).await
    }

    async fn start_in_dir(
        dir: TempDir,
        lock_ttl_secs: u64,
        max_snapshot_bytes: usize,
        configure: impl FnOnce(&mut Config),
    ) -> Self {
        let mut config = Config::for_test(
            dir.path().to_path_buf(),
            lock_ttl_secs,
            max_snapshot_bytes,
        );
        configure(&mut config);
        let state = AppState::new(config).expect("create app state");
        let router = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("read listener addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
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

    async fn post_bytes(&self, path: &str, token: Option<&str>, body: Vec<u8>) -> Response {
        self.request(Method::POST, path, token)
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .body(body)
            .send()
            .await
            .expect("POST bytes request failed")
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
    let (owner, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();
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
    let operator_extension = server
        .put_bytes(
            "/api/v1/sync/resources/extension/ext-one?expectedRevision=0&group=team-blue",
            Some(&operator),
            vec![0x01],
        )
        .await;
    assert_eq!(operator_extension.status(), StatusCode::FORBIDDEN);
    let unauthorized = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/profile/profile-one?expectedRevision=0&group=team-other",
                Some(&operator),
                vec![0x01],
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&unauthorized), "forbidden");
    let first = expect_json(
        server.put_bytes(&first_path, Some(&owner), vec![0x00, 0xff]).await,
        StatusCode::OK,
    ).await;
    assert_eq!(first["kind"], "profile");
    assert_eq!(first["resourceId"], "profile-one");
    assert_eq!(first["group"], "team-blue");
    assert_eq!(first["revision"], 1);
    assert_eq!(first["createdBy"], owner_id);
    assert_eq!(first["updatedBy"], OWNER_USERNAME);
    assert!(first["updatedAt"].as_str().is_some());

    let own_denied = expect_json(
        server.put_bytes(&second_path, Some(&operator), vec![0x01]).await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&own_denied), "resource_not_owned");

    let second = expect_json(
        server.put_bytes(&second_path, Some(&admin), vec![0x88, 0x00, 0xfe]).await,
        StatusCode::OK,
    ).await;
    assert_eq!(second["revision"], 2);
    assert_eq!(second["createdBy"], owner_id);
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
    let legacy_created_by: String = upgraded
        .query_row(
            "SELECT created_by FROM profiles WHERE profile_id = 'existing'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_created_by, "owner");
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
    assert_eq!(created["createdBy"], owner_id);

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
    assert_eq!(updated["createdBy"], owner_id);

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
    assert_eq!(error_code(&body), "profile_not_owned");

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
    assert!(
        !server
            .data_dir()
            .join("blobs")
            .join(".upload-small.1.pending")
            .exists(),
        ".pending staging file must be cleaned up on 413"
    );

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
    assert_eq!(
        response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()),
        Some("64")
    );
    let bytes = response.bytes().await.expect("body");
    assert_eq!(bytes.as_ref(), exact.as_slice());
}

#[tokio::test]
async fn streaming_snapshot_multi_chunk_limit_and_pending_cleanup() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const LIMIT: usize = 256 * 1024; // 4 x 64 KiB streaming chunks
    let server = TestServer::start_with(30, LIMIT).await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_profile(&server, &owner_token, "streaming", "team").await;
    let lease = acquire_ok(&server, &owner_token, "streaming", "desktop").await;
    let lease_id = lease["leaseId"].as_str().expect("lease id");

    let upload_path = format!(
        "/api/v1/sync/profiles/streaming/snapshot?expectedRevision=0&leaseId={lease_id}"
    );
    let pending_path = server
        .data_dir()
        .join("blobs")
        .join(".upload-streaming.1.pending");

    // 1. Chunked transfer encoding (no Content-Length) exceeding limit by 1 byte
    //    must fail with 413 snapshot_too_large and immediately delete .pending.
    let addr = server.base.strip_prefix("http://").expect("http base");
    let mut stream = tokio::net::TcpStream::connect(addr)
        .await
        .expect("connect raw tcp");
    let head = format!(
        "PUT {upload_path} HTTP/1.1\r\n\
         Host: {addr}\r\n\
         Authorization: Bearer {owner_token}\r\n\
         Content-Type: application/octet-stream\r\n\
         Transfer-Encoding: chunked\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await.expect("write head");

    let chunk_64k = vec![0x5Au8; 64 * 1024];
    for _ in 0..4 {
        let len_line = format!("{:x}\r\n", chunk_64k.len());
        stream.write_all(len_line.as_bytes()).await.expect("chunk len");
        stream.write_all(&chunk_64k).await.expect("chunk data");
        stream.write_all(b"\r\n").await.expect("chunk crlf");
    }
    // +1 overflow byte
    stream.write_all(b"1\r\n\xff\r\n0\r\n\r\n").await.expect("overflow chunk");
    stream.flush().await.expect("flush");

    let mut raw_response = Vec::new();
    stream.read_to_end(&mut raw_response).await.expect("read response");
    let response_text = String::from_utf8_lossy(&raw_response);
    assert!(
        response_text.starts_with("HTTP/1.1 413 "),
        "expected 413 response, got: {response_text}"
    );
    assert!(
        response_text.contains("snapshot_too_large"),
        "expected snapshot_too_large in body: {response_text}"
    );
    assert!(
        !pending_path.exists(),
        ".pending file must be removed immediately after chunked 413 overflow"
    );

    // 2. Exact max_snapshot_bytes (256 KiB) passes and round-trips via 64 KiB streaming download.
    let exact: Vec<u8> = (0..LIMIT).map(|i| (i % 251) as u8).collect();
    let digest = sha256_hex(&exact);
    let response = server
        .put_bytes(&upload_path, Some(&owner_token), exact.clone())
        .await;
    let uploaded = expect_json(response, StatusCode::OK).await;
    assert_eq!(uploaded["snapshotRevision"], 1);
    assert_eq!(uploaded["snapshotSize"], LIMIT as i64);
    assert_eq!(uploaded["sha256"], digest);
    assert!(!pending_path.exists());

    let response = server
        .get("/api/v1/sync/profiles/streaming/snapshot", Some(&owner_token))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()),
        Some("262144")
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
    let downloaded = response.bytes().await.expect("downloaded body");
    assert_eq!(downloaded.len(), LIMIT);
    assert_eq!(downloaded.as_ref(), exact.as_slice());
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
    create_member(&server, &owner_token, "audit-viewer", "viewer", vec!["team"]).await;
    let viewer_token = login_token(&server, "audit-viewer", MEMBER_PASSWORD).await;
    create_member(&server, &owner_token, "audit-admin", "admin", vec![]).await;
    let admin_token = login_token(&server, "audit-admin", MEMBER_PASSWORD).await;
    acquire_ok(&server, &operator_token, "audited", "operator-device").await;

    // K30-SEC-001: GET /api/v1/audit-logs is restricted to owner/admin.
    for (role, tok) in [("operator", &operator_token), ("viewer", &viewer_token)] {
        let status = server.get("/api/v1/audit-logs", Some(tok)).await.status();
        assert_eq!(status, StatusCode::FORBIDDEN, "{role} must receive 403 on audit-logs");
    }
    let admin_audit = expect_json(
        server.get("/api/v1/audit-logs", Some(&admin_token)).await,
        StatusCode::OK,
    )
    .await;
    assert!(
        admin_audit["logs"]
            .as_array()
            .expect("admin logs")
            .iter()
            .any(|log| log["action"] == "lock_acquired" && log["actorId"] == operator_id),
        "admin should see full audit log including operator lock_acquired"
    );

    // Direct audit::list scoping for non-admins must only ever return actor_id = viewer.id.
    {
        let conn = rusqlite::Connection::open(server.dir.path().join("team.db")).expect("open team.db");
        let op_user = xiya_team_server::auth::User {
            id: operator_id.clone(),
            username: "operator".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["team".to_string()],
            disabled: false,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        };
        let scoped = xiya_team_server::audit::list(&conn, &op_user, None, None, None, 100)
            .expect("audit::list scoped");
        assert!(!scoped.is_empty());
        assert!(
            scoped.iter().all(|log| log.actor_id.as_deref() == Some(operator_id.as_str())),
            "non-admin audit::list must not leak another actor's records: {scoped:?}"
        );
    }
}

#[test]
fn migrating_pre_040_audit_logs_adds_ip_and_device_columns_idempotently() {
    let data = TempDir::new().expect("temp directory");
    let config = Config::for_test(data.path(), 30, 1_024);
    let conn = xiya_team_server::db::open(&config).expect("initial database");
    conn.execute_batch(
        "DROP TABLE audit_logs;
         CREATE TABLE audit_logs (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             action TEXT NOT NULL,
             actor_id TEXT,
             actor_username TEXT,
             target_id TEXT,
             detail TEXT,
             created_at TEXT NOT NULL
         );
         INSERT INTO audit_logs (action, actor_id, actor_username, target_id, detail, created_at)
         VALUES ('auth_login', 'u-1', 'owner', NULL, '{\"username\":\"owner\"}', '2026-01-01T00:00:00Z');",
    )
    .unwrap();
    drop(conn);

    let upgraded = xiya_team_server::db::open(&config).expect("first migration");
    drop(upgraded);
    let reopened = xiya_team_server::db::open(&config).expect("idempotent second open");

    let mut stmt = reopened.prepare("PRAGMA table_info(audit_logs)").unwrap();
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get(1))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert!(cols.iter().any(|c| c == "actor_ip"));
    assert!(cols.iter().any(|c| c == "device_name"));

    let index_count: i64 = reopened
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_audit_actor'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(index_count, 1);

    let (action, actor_ip, device_name): (String, Option<String>, Option<String>) = reopened
        .query_row(
            "SELECT action, actor_ip, device_name FROM audit_logs WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(action, "auth_login");
    assert_eq!(actor_ip, None);
    assert_eq!(device_name, None);
}

#[tokio::test]
async fn audit_logs_track_ip_device_login_failures_actor_filter_and_client_events() {
    let server = TestServer::start().await;
    let (owner_token, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();

    let alice = create_member(&server, &owner_token, "alice", "operator", vec!["team-a"]).await;
    let alice_id = alice["id"].as_str().expect("alice id").to_string();
    let alice_token = login_token(&server, "alice", MEMBER_PASSWORD).await;

    let disabled_user =
        create_member(&server, &owner_token, "disabled_bob", "viewer", vec!["team-a"]).await;
    let disabled_id = disabled_user["id"].as_str().expect("disabled id").to_string();
    expect_json(
        server
            .patch_json(
                &format!("/api/v1/members/{disabled_id}"),
                Some(&owner_token),
                json!({ "disabled": true }),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    // 1. Missing user login failure with X-Forwarded-For & percent-encoded Chinese device header
    let missing_login = server
        .request(Method::POST, "/api/v1/auth/login", None)
        .header("x-forwarded-for", "bad, 203.0.113.42, 10.0.0.5")
        .header("x-xiya-device", "%E5%BC%A0%E4%B8%89%E7%9A%84%E7%94%B5%E8%84%91")
        .json(&json!({ "username": "ghost_user", "password": "wrongpassword" }))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_login.status(), StatusCode::UNAUTHORIZED);

    // 2. Wrong password login failure with X-Real-IP
    let wrong_pw_login = server
        .request(Method::POST, "/api/v1/auth/login", None)
        .header("x-real-ip", "198.51.100.88")
        .header("x-xiya-device", "Office-PC%0A%07")
        .json(&json!({ "username": "alice", "password": "not-the-password" }))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_pw_login.status(), StatusCode::UNAUTHORIZED);

    // 3. Disabled account login failure (uses ConnectInfo 127.0.0.1 fallback)
    let disabled_login = server
        .post_json(
            "/api/v1/auth/login",
            None,
            json!({ "username": "disabled_bob", "password": MEMBER_PASSWORD }),
        )
        .await;
    assert_eq!(disabled_login.status(), StatusCode::FORBIDDEN);

    let failed_logs = expect_json(
        server
            .get("/api/v1/audit-logs?action=auth_login_failed", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let failed_logs = failed_logs["logs"].as_array().unwrap();
    assert_eq!(failed_logs.len(), 3);

    // Ordered DESC: disabled_bob, alice, ghost_user
    assert_eq!(failed_logs[0]["actorId"], disabled_id);
    assert_eq!(failed_logs[0]["actorUsername"], "disabled_bob");
    assert_eq!(failed_logs[0]["actorIp"], "127.0.0.1");
    let detail0: Value = serde_json::from_str(failed_logs[0]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(detail0["reason"], "account_disabled");
    assert_eq!(detail0["username"], "disabled_bob");

    assert_eq!(failed_logs[1]["actorId"], alice_id);
    assert_eq!(failed_logs[1]["actorIp"], "198.51.100.88");
    assert_eq!(failed_logs[1]["deviceName"], "Office-PC");
    let detail1: Value = serde_json::from_str(failed_logs[1]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(detail1["reason"], "invalid_credentials");

    assert_eq!(failed_logs[2]["actorId"], Value::Null);
    assert_eq!(failed_logs[2]["actorIp"], "203.0.113.42");
    assert_eq!(failed_logs[2]["deviceName"], "张三的电脑");
    let detail2: Value = serde_json::from_str(failed_logs[2]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(detail2["reason"], "invalid_credentials");
    assert_eq!(detail2["username"], "ghost_user");

    // 4. Lock acquired falls back to body deviceName when header is absent
    create_profile(&server, &owner_token, "lock-audit-prof", "team-a").await;
    let _ = acquire_ok(&server, &alice_token, "lock-audit-prof", "Alice-Laptop").await;
    let lock_logs = expect_json(
        server
            .get("/api/v1/audit-logs?action=lock_acquired", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let lock_log = &lock_logs["logs"].as_array().unwrap()[0];
    assert_eq!(lock_log["deviceName"], "Alice-Laptop");
    assert_eq!(lock_log["actorIp"], "127.0.0.1");

    // 5. Client audit event endpoint validation + persistence
    assert_eq!(
        server
            .post_json(
                "/api/v1/audit-logs/events",
                None,
                json!({ "action": "session_opened" }),
            )
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let invalid_action = expect_json(
        server
            .post_json(
                "/api/v1/audit-logs/events",
                Some(&alice_token),
                json!({ "action": "arbitrary_evil_action" }),
            )
            .await,
        StatusCode::BAD_REQUEST,
    )
    .await;
    assert_eq!(error_code(&invalid_action), "invalid_audit_action");

    let long_target = "a".repeat(129);
    assert_eq!(
        server
            .post_json(
                "/api/v1/audit-logs/events",
                Some(&alice_token),
                json!({ "action": "session_opened", "targetId": long_target }),
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    let big_detail = "x".repeat(4097);
    assert_eq!(
        server
            .post_json(
                "/api/v1/audit-logs/events",
                Some(&alice_token),
                json!({ "action": "session_opened", "detail": { "blob": big_detail } }),
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    let event_resp = server
        .request(Method::POST, "/api/v1/audit-logs/events", Some(&alice_token))
        .header("x-forwarded-for", "192.0.2.55")
        .header("x-xiya-device", "%E6%B5%8B%E8%AF%95%E6%9C%BA")
        .json(&json!({
            "action": "cookie_exported",
            "targetId": "lock-audit-prof",
            "detail": { "profileName": "Shop A", "savedToProfile": true }
        }))
        .send()
        .await
        .unwrap();
    let event_body = expect_json(event_resp, StatusCode::CREATED).await;
    assert_eq!(event_body, json!({ "ok": true }));

    // 6. Actor filter (by username and by id) + limit up to 500
    let by_username = expect_json(
        server
            .get("/api/v1/audit-logs?actor=alice&limit=500", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let by_username = by_username["logs"].as_array().unwrap();
    assert!(by_username.iter().all(|l| l["actorUsername"] == "alice"));
    assert_eq!(by_username[0]["action"], "cookie_exported");
    assert_eq!(by_username[0]["actorIp"], "192.0.2.55");
    assert_eq!(by_username[0]["deviceName"], "测试机");

    let by_id = expect_json(
        server
            .get(
                &format!("/api/v1/audit-logs?actor={owner_id}"),
                Some(&owner_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    let by_id = by_id["logs"].as_array().unwrap();
    assert!(!by_id.is_empty());
    assert!(by_id.iter().all(|l| l["actorId"] == owner_id));
}

#[tokio::test]
async fn team_resource_delete_download_audit_and_device_audit_events() {
    let server = TestServer::start().await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner_token, "res-op", "operator", vec!["team-a"]).await;
    let op_token = login_token(&server, "res-op", MEMBER_PASSWORD).await;
    create_member(&server, &owner_token, "other-op", "operator", vec!["team-b"]).await;
    let other_token = login_token(&server, "other-op", MEMBER_PASSWORD).await;

    // Publish and download team resource
    let put_path = "/api/v1/sync/resources/proxy/proxy-a?expectedRevision=0&group=team-a";
    expect_json(
        server.put_bytes(put_path, Some(&owner_token), vec![1, 2, 3, 4]).await,
        StatusCode::OK,
    )
    .await;

    let dl = server
        .request(Method::GET, "/api/v1/sync/resources/proxy/proxy-a", Some(&op_token))
        .header("x-xiya-device", "%E8%BF%90%E8%90%A5%E7%AB%AF")
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), StatusCode::OK);

    // Non-admins cannot read /api/v1/audit-logs; owner/admin see the resource audit entries.
    assert_eq!(
        server.get("/api/v1/audit-logs", Some(&op_token)).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server.get("/api/v1/audit-logs", Some(&other_token)).await.status(),
        StatusCode::FORBIDDEN
    );
    let owner_logs = expect_json(
        server.get("/api/v1/audit-logs", Some(&owner_token)).await,
        StatusCode::OK,
    )
    .await;
    let owner_actions: Vec<&str> = owner_logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["action"].as_str())
        .collect();
    assert!(owner_actions.contains(&"team_resource_published"));
    assert!(owner_actions.contains(&"team_resource_downloaded"));

    // Non-admin cannot delete resource; missing resource returns 404
    assert_eq!(
        server
            .delete("/api/v1/sync/resources/proxy/proxy-a", Some(&op_token))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let missing = expect_json(
        server
            .delete("/api/v1/sync/resources/proxy/nonexistent", Some(&owner_token))
            .await,
        StatusCode::NOT_FOUND,
    )
    .await;
    assert_eq!(error_code(&missing), "resource_not_found");

    // Admin deletes resource -> 204, gone from catalog & download, audit recorded
    let del_resp = server
        .request(
            Method::DELETE,
            "/api/v1/sync/resources/proxy/proxy-a",
            Some(&owner_token),
        )
        .header("x-forwarded-for", "198.51.100.12")
        .header("x-xiya-device", "Admin-Workstation")
        .send()
        .await
        .unwrap();
    expect_empty(del_resp, StatusCode::NO_CONTENT).await;

    let catalog = expect_json(
        server.get("/api/v1/sync/resources", Some(&owner_token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(catalog["resources"], json!([]));
    assert_eq!(
        server
            .get("/api/v1/sync/resources/proxy/proxy-a", Some(&owner_token))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );

    let del_logs = expect_json(
        server
            .get(
                "/api/v1/audit-logs?action=team_resource_deleted",
                Some(&owner_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    let del_log = &del_logs["logs"].as_array().unwrap()[0];
    assert_eq!(del_log["targetId"], "proxy-a");
    assert_eq!(del_log["actorIp"], "198.51.100.12");
    assert_eq!(del_log["deviceName"], "Admin-Workstation");
    let del_detail: Value = serde_json::from_str(del_log["detail"].as_str().unwrap()).unwrap();
    assert_eq!(
        del_detail,
        json!({ "kind": "proxy", "group": "team-a", "revision": 1 })
    );

    // Device request & approval audit events
    let device_id = "11111111-2222-4333-8444-555555555555";
    let pub_key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [7u8; 32]);
    let enc_key = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [8u8; 32]);
    let ciphertext = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, [9u8; 48]);

    expect_json(
        server
            .put_json(
                &format!("/api/v1/team/devices/{device_id}"),
                Some(&op_token),
                json!({ "label": "MacBook 团队机", "publicKey": pub_key }),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    expect_json(
        server
            .put_json(
                &format!("/api/v1/team/devices/{device_id}/approval"),
                Some(&owner_token),
                json!({
                    "expectedRevision": 0,
                    "publicKey": pub_key,
                    "delivery": {
                        "encapsulatedKey": enc_key,
                        "ciphertext": ciphertext,
                    }
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    let req_logs = expect_json(
        server
            .get("/api/v1/audit-logs?action=device_requested", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let req_detail: Value =
        serde_json::from_str(req_logs["logs"][0]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(
        req_detail,
        json!({ "deviceId": device_id, "label": "MacBook 团队机" })
    );

    let app_logs = expect_json(
        server
            .get("/api/v1/audit-logs?action=device_approved", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    let app_detail: Value =
        serde_json::from_str(app_logs["logs"][0]["detail"].as_str().unwrap()).unwrap();
    assert_eq!(
        app_detail,
        json!({
            "deviceId": device_id,
            "targetUsername": "res-op",
            "label": "MacBook 团队机",
            "revision": 1
        })
    );
}

#[tokio::test]
async fn hub_messages_posts_media_streaming_and_range_download() {
    // Use tiny max_snapshot_bytes (1024 -> 2 MiB body_limit) to prove /api/v1/hub/media
    // bypasses the outer body_limit while enforcing max_media_bytes via streaming.
    let server = TestServer::start_with(30, 1024).await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner_token, "hub-op", "operator", vec!["team-a"]).await;
    create_member(&server, &owner_token, "hub-view", "viewer", vec!["team-a"]).await;
    let op_token = login_token(&server, "hub-op", MEMBER_PASSWORD).await;
    let view_token = login_token(&server, "hub-view", MEMBER_PASSWORD).await;

    // 1) Messages: chat + sinceId + viewer write block + 4000 char bound
    let msg1 = expect_json(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&op_token),
                json!({ "channelGroup": "*", "body": "大家好，准备发今日视频" }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let msg1_id = msg1["id"].as_i64().unwrap();
    assert_eq!(msg1["kind"], "chat");
    assert_eq!(msg1["channelGroup"], "*");

    let msg2 = expect_json(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&op_token),
                json!({ "channelGroup": "team-a", "body": "team-a 频道通知" }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let msg2_id = msg2["id"].as_i64().unwrap();

    // Viewer cannot send messages, but can read
    assert_eq!(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&view_token),
                json!({ "channelGroup": "*", "body": "viewer try" }),
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let view_msgs = expect_json(
        server
            .get("/api/v1/hub/messages?group=*&sinceId=0&limit=100", Some(&view_token))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(view_msgs["messages"].as_array().unwrap().len(), 1);
    assert_eq!(view_msgs["messages"][0]["id"], msg1_id);

    // sinceId filtering on team-a
    let team_msgs_since = expect_json(
        server
            .get(
                &format!("/api/v1/hub/messages?group=team-a&sinceId={msg2_id}"),
                Some(&op_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(team_msgs_since["messages"].as_array().unwrap().len(), 0);

    // > 4000 chars rejected
    let too_long = "a".repeat(4001);
    assert_eq!(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&op_token),
                json!({ "channelGroup": "*", "body": too_long }),
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    // 2) Streaming media upload (> 2 MiB outer body_limit) + HTTP Range 206 download
    let media_len = 2_200_000usize;
    let mut media_bytes = vec![0u8; media_len];
    for (idx, b) in media_bytes.iter_mut().enumerate() {
        *b = (idx % 251) as u8;
    }
    let expected_sha = sha256_hex(&media_bytes);

    let upload_resp = server
        .request(
            Method::POST,
            "/api/v1/hub/media?group=team-a&fileName=launch%20demo.mp4&mimeType=video/mp4",
            Some(&op_token),
        )
        .header(reqwest::header::CONTENT_TYPE, "video/mp4")
        .header("x-forwarded-for", "203.0.113.50")
        .header("x-xiya-device", "Hub-Studio")
        .body(media_bytes.clone())
        .send()
        .await
        .expect("upload media");
    let media_meta = expect_json(upload_resp, StatusCode::CREATED).await;
    let media_id = media_meta["id"].as_str().unwrap().to_string();
    assert_eq!(media_meta["sizeBytes"], media_len as i64);
    assert_eq!(media_meta["sha256"], expected_sha);
    assert_eq!(media_meta["fileName"], "launch demo.mp4");
    assert_eq!(media_meta["mimeType"], "video/mp4");
    assert_eq!(media_meta["purged"], false);

    let media_file = server
        .data_dir()
        .join("blobs")
        .join("media")
        .join(format!("{media_id}.bin"));
    assert!(media_file.exists());

    // HTTP Range 206 partial content
    let range_resp = server
        .request(
            Method::GET,
            &format!("/api/v1/hub/media/{media_id}"),
            Some(&view_token),
        )
        .header(reqwest::header::RANGE, "bytes=100-199")
        .send()
        .await
        .expect("range download");
    assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp.headers().get("accept-ranges").unwrap().to_str().unwrap(),
        "bytes"
    );
    assert_eq!(
        range_resp.headers().get("content-range").unwrap().to_str().unwrap(),
        format!("bytes 100-199/{media_len}")
    );
    assert_eq!(
        range_resp.headers().get("content-type").unwrap().to_str().unwrap(),
        "video/mp4"
    );
    let slice = range_resp.bytes().await.unwrap();
    assert_eq!(&slice[..], &media_bytes[100..200]);

    // Suffix / open-ended range
    let tail_resp = server
        .request(
            Method::GET,
            &format!("/api/v1/hub/media/{media_id}"),
            Some(&op_token),
        )
        .header(reqwest::header::RANGE, "bytes=2199900-")
        .send()
        .await
        .expect("tail range download");
    assert_eq!(tail_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        tail_resp.headers().get("content-range").unwrap().to_str().unwrap(),
        format!("bytes 2199900-2199999/{media_len}")
    );
    assert_eq!(&tail_resp.bytes().await.unwrap()[..], &media_bytes[2199900..]);

    // Out-of-bounds range -> 416
    let bad_range = server
        .request(
            Method::GET,
            &format!("/api/v1/hub/media/{media_id}"),
            Some(&op_token),
        )
        .header(reqwest::header::RANGE, "bytes=9999999-")
        .send()
        .await
        .expect("bad range");
    assert_eq!(bad_range.status(), StatusCode::RANGE_NOT_SATISFIABLE);

    // 3) Create post linking media, verify post_notice & filters & status transitions
    let created_post = expect_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_token),
                json!({
                    "group": "team-a",
                    "platform": "TikTok",
                    "title": "夏日新品开箱",
                    "body": "超轻便携款上线",
                    "hashtags": "#summer #unboxing",
                    "targetProfileId": "prof-tiktok-1",
                    "targetProfileName": "TikTok官方号",
                    "mediaIds": [media_id],
                }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let post_id = created_post["id"].as_str().unwrap().to_string();
    assert_eq!(created_post["status"], "pending");
    assert_eq!(created_post["media"].as_array().unwrap().len(), 1);
    assert_eq!(created_post["media"][0]["postId"], post_id);

    let filtered_posts = expect_json(
        server
            .get(
                "/api/v1/hub/posts?group=team-a&status=pending&profileId=prof-tiktok-1&platform=tiktok",
                Some(&view_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(filtered_posts["posts"].as_array().unwrap().len(), 1);
    assert_eq!(filtered_posts["posts"][0]["id"], post_id);

    // Status transition: pending -> claimed -> published
    let claimed = expect_json(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{post_id}/status"),
                Some(&op_token),
                json!({
                    "status": "claimed",
                    "profileId": "prof-tiktok-1",
                    "note": "AI 准备发布",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(claimed["status"], "claimed");
    assert_eq!(claimed["claimedBy"], "hub-op");
    assert_eq!(claimed["claimedProfileId"], "prof-tiktok-1");
    assert!(claimed["claimedAt"].is_string());

    let published = expect_json(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{post_id}/status"),
                Some(&op_token),
                json!({
                    "status": "published",
                    "profileId": "prof-tiktok-1",
                    "publishedUrl": "https://www.tiktok.com/@shop/video/12345",
                    "note": "发布成功",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(published["status"], "published");
    assert_eq!(
        published["publishedUrl"],
        "https://www.tiktok.com/@shop/video/12345"
    );
    assert!(published["publishedAt"].is_string());

    // Verify post_notice messages in team-a
    let notices = expect_json(
        server
            .get(
                &format!("/api/v1/hub/messages?group=team-a&sinceId={msg2_id}"),
                Some(&op_token),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    let notice_msgs = notices["messages"].as_array().unwrap();
    assert_eq!(notice_msgs.len(), 3);
    assert!(notice_msgs.iter().all(|m| m["kind"] == "post_notice"));

    // Verify audit logs recorded
    let audit_logs = expect_json(
        server
            .get("/api/v1/audit-logs?action=hub_media_uploaded", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(audit_logs["logs"][0]["actorIp"], "203.0.113.50");
    assert_eq!(audit_logs["logs"][0]["deviceName"], "Hub-Studio");

    // 4) Delete post removes .bin + rows and audits hub_post_deleted
    expect_empty(
        server
            .delete(&format!("/api/v1/hub/posts/{post_id}"), Some(&op_token))
            .await,
        StatusCode::NO_CONTENT,
    )
    .await;
    assert!(!media_file.exists());
    assert_eq!(
        server
            .get(&format!("/api/v1/hub/media/{media_id}"), Some(&owner_token))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    let del_audit = expect_json(
        server
            .get("/api/v1/audit-logs?action=hub_post_deleted", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(del_audit["logs"][0]["targetId"], post_id);
}

#[tokio::test]
async fn hub_purge_published_quota_eviction_and_410_gone() {
    let server = TestServer::start_with_config(30, 1024 * 1024, |cfg| {
        cfg.max_media_bytes = 1024 * 1024;
        cfg.media_pool_max_bytes = 2500;
        cfg.media_retention_hours = 72;
    })
    .await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner_token, "quota-op", "operator", vec!["*"]).await;
    let op_token = login_token(&server, "quota-op", MEMBER_PASSWORD).await;

    // Upload M1 (1000B), link to P1, mark published
    let m1 = expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=*&fileName=v1.mp4&mimeType=video/mp4",
                Some(&op_token),
                vec![1u8; 1000],
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let m1_id = m1["id"].as_str().unwrap().to_string();
    let p1 = expect_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_token),
                json!({
                    "group": "*",
                    "platform": "YouTube",
                    "title": "视频1",
                    "body": "文案1保留",
                    "hashtags": "#v1",
                    "mediaIds": [&m1_id],
                }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let p1_id = p1["id"].as_str().unwrap().to_string();
    expect_json(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{p1_id}/status"),
                Some(&op_token),
                json!({
                    "status": "published",
                    "publishedUrl": "https://youtu.be/v1",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    // Upload M2 (1000B), link to P2 (stays pending)
    let m2 = expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=*&fileName=v2.mp4&mimeType=video/mp4",
                Some(&op_token),
                vec![2u8; 1000],
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let m2_id = m2["id"].as_str().unwrap().to_string();
    expect_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_token),
                json!({
                    "group": "*",
                    "platform": "YouTube",
                    "title": "视频2",
                    "body": "待发布文案",
                    "mediaIds": [&m2_id],
                }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;

    // Check /stats
    let stats = expect_json(
        server.get("/api/v1/hub/stats", Some(&op_token)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(stats["activeMediaBytes"], 2000);
    assert_eq!(stats["publishedMediaBytes"], 1000);
    assert_eq!(stats["pendingMediaBytes"], 1000);
    assert_eq!(stats["mediaPoolMaxBytes"], 2500);
    assert_eq!(stats["pendingPostCount"], 1);
    assert_eq!(stats["publishedPostCount"], 1);

    // Upload M3 (1000B): 2000 + 1000 > 2500 -> auto-evicts oldest published media M1
    let m3 = expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=*&fileName=v3.mp4&mimeType=video/mp4",
                Some(&op_token),
                vec![3u8; 1000],
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let m3_id = m3["id"].as_str().unwrap().to_string();

    // M1 blob removed & returns 410 Gone, while P1 text & URL remain intact
    let m1_file = server
        .data_dir()
        .join("blobs")
        .join("media")
        .join(format!("{m1_id}.bin"));
    assert!(!m1_file.exists());
    let (m1_status, m1_err) = split_json(
        server
            .get(&format!("/api/v1/hub/media/{m1_id}"), Some(&op_token))
            .await,
    )
    .await;
    assert_eq!(m1_status, StatusCode::GONE);
    assert_eq!(error_code(&m1_err), "media_purged");
    assert_eq!(
        m1_err["error"]["message"],
        "该视频已发布并完成自动空间清理"
    );

    let posts = expect_json(
        server.get("/api/v1/hub/posts", Some(&op_token)).await,
        StatusCode::OK,
    )
    .await;
    let p1_after = posts["posts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == p1_id)
        .unwrap();
    assert_eq!(p1_after["body"], "文案1保留");
    assert_eq!(p1_after["publishedUrl"], "https://youtu.be/v1");
    assert_eq!(p1_after["media"][0]["purged"], true);
    assert_eq!(
        p1_after["media"][0]["purgedReason"],
        "1H1G 媒体池配额循环淘汰"
    );

    // Upload M4 (1000B): active is 2000 (M2 pending + M3 unlinked), zero published left -> 413 media_pool_full
    let (m4_status, m4_err) = split_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=*&fileName=v4.mp4&mimeType=video/mp4",
                Some(&op_token),
                vec![4u8; 1000],
            )
            .await,
    )
    .await;
    assert_eq!(m4_status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(error_code(&m4_err), "media_pool_full");

    // Link M3 to P3 and publish P3
    let p3 = expect_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_token),
                json!({
                    "group": "*",
                    "platform": "Instagram",
                    "title": "视频3",
                    "body": "文案3保留",
                    "mediaIds": [&m3_id],
                }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let p3_id = p3["id"].as_str().unwrap().to_string();
    expect_json(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{p3_id}/status"),
                Some(&op_token),
                json!({
                    "status": "published",
                    "publishedUrl": "https://instagram.com/p/v3",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;

    // Non-admin blocked from purge-published; admin succeeds
    assert_eq!(
        server
            .post("/api/v1/hub/purge-published", Some(&op_token))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let purged = expect_json(
        server
            .post("/api/v1/hub/purge-published", Some(&owner_token))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(purged["purgedFiles"], 1);
    assert_eq!(purged["freedBytes"], 1000);
    assert_eq!(
        server
            .get(&format!("/api/v1/hub/media/{m3_id}"), Some(&owner_token))
            .await
            .status(),
        StatusCode::GONE
    );

    // Now M4 upload succeeds!
    expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=*&fileName=v4.mp4&mimeType=video/mp4",
                Some(&op_token),
                vec![4u8; 1000],
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
}

#[tokio::test]
async fn hub_rbac_group_isolation_and_retention_sweep() {
    let server = TestServer::start().await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner_token, "op-a", "operator", vec!["group-a"]).await;
    create_member(&server, &owner_token, "op-b", "operator", vec!["group-b"]).await;
    create_member(&server, &owner_token, "view-a", "viewer", vec!["group-a"]).await;
    create_member(&server, &owner_token, "op-none", "operator", vec![]).await;

    let op_a = login_token(&server, "op-a", MEMBER_PASSWORD).await;
    let op_b = login_token(&server, "op-b", MEMBER_PASSWORD).await;
    let view_a = login_token(&server, "view-a", MEMBER_PASSWORD).await;
    let op_none = login_token(&server, "op-none", MEMBER_PASSWORD).await;

    // op-none can chat in '*', cannot access group-a
    expect_json(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&op_none),
                json!({ "channelGroup": "*", "body": "全员大厅你好" }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    assert_eq!(
        server
            .get("/api/v1/hub/messages?group=group-a", Some(&op_none))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // op-a uploads media + creates post in group-a
    let media_a = expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=group-a&fileName=a.mp4",
                Some(&op_a),
                b"group-a-video".to_vec(),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let media_a_id = media_a["id"].as_str().unwrap().to_string();

    let post_a = expect_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_a),
                json!({
                    "group": "group-a",
                    "platform": "Facebook",
                    "title": "Group A 独占",
                    "body": "仅 A 组可见",
                    "mediaIds": [&media_a_id],
                }),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let post_a_id = post_a["id"].as_str().unwrap().to_string();

    // op-b is isolated from group-a
    assert_eq!(
        server
            .get("/api/v1/hub/messages?group=group-a", Some(&op_b))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .get("/api/v1/hub/posts?group=group-a", Some(&op_b))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .get(&format!("/api/v1/hub/media/{media_a_id}"), Some(&op_b))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{post_a_id}/status"),
                Some(&op_b),
                json!({ "status": "claimed" }),
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .delete(&format!("/api/v1/hub/posts/{post_a_id}"), Some(&op_b))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let op_b_all_posts = expect_json(
        server.get("/api/v1/hub/posts", Some(&op_b)).await,
        StatusCode::OK,
    )
    .await;
    assert!(op_b_all_posts["posts"].as_array().unwrap().is_empty());

    // view-a can read group-a posts/media and see pendingPostCount=1, but cannot mutate
    let view_posts = expect_json(
        server.get("/api/v1/hub/posts", Some(&view_a)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(view_posts["posts"].as_array().unwrap().len(), 1);
    let view_stats = expect_json(
        server.get("/api/v1/hub/stats", Some(&view_a)).await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(view_stats["pendingPostCount"], 1);
    assert_eq!(
        server
            .post_bytes(
                "/api/v1/hub/media?group=group-a&fileName=v.mp4",
                Some(&view_a),
                b"nope".to_vec(),
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&view_a),
                json!({ "group": "group-a", "platform": "TikTok", "title": "no" }),
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{post_a_id}/status"),
                Some(&view_a),
                json!({ "status": "claimed" }),
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .delete(&format!("/api/v1/hub/posts/{post_a_id}"), Some(&view_a))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // Retention sweep: mark post_a published, create orphan media, backdate both in SQLite, run sweep_media
    expect_json(
        server
            .patch_json(
                &format!("/api/v1/hub/posts/{post_a_id}/status"),
                Some(&op_a),
                json!({ "status": "published", "publishedUrl": "https://fb.com/1" }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    let orphan = expect_json(
        server
            .post_bytes(
                "/api/v1/hub/media?group=group-a&fileName=orphan.mp4",
                Some(&op_a),
                b"orphan-bytes".to_vec(),
            )
            .await,
        StatusCode::CREATED,
    )
    .await;
    let orphan_id = orphan["id"].as_str().unwrap().to_string();

    {
        let conn = rusqlite::Connection::open(server.data_dir().join("team.db")).unwrap();
        let old_time = "2020-01-01T00:00:00.000Z";
        conn.execute(
            "UPDATE team_posts SET published_at = ?1 WHERE id = ?2",
            rusqlite::params![old_time, &post_a_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE team_media SET created_at = ?1 WHERE id = ?2",
            rusqlite::params![old_time, &orphan_id],
        )
        .unwrap();
    }

    let sweep_state = AppState::new(Config::for_test(
        server.data_dir().to_path_buf(),
        30,
        1024 * 1024,
    ))
    .unwrap();
    let outcome = xiya_team_server::hub::sweep_media(&sweep_state, 0).unwrap();
    assert_eq!(outcome.purged_files, 2);

    assert_eq!(
        server
            .get(&format!("/api/v1/hub/media/{media_a_id}"), Some(&op_a))
            .await
            .status(),
        StatusCode::GONE
    );
    assert_eq!(
        server
            .get(&format!("/api/v1/hub/media/{orphan_id}"), Some(&op_a))
            .await
            .status(),
        StatusCode::GONE
    );
}

#[tokio::test]
async fn hub_not_found_errors_use_unified_codes_and_messages() {
    let server = TestServer::start().await;
    let (owner_token, _) = bootstrap_owner(&server).await;
    create_member(&server, &owner_token, "hub-error-op", "operator", vec!["*"]).await;
    let op_token = login_token(&server, "hub-error-op", MEMBER_PASSWORD).await;

    let (status, body) = split_json(
        server
            .patch_json(
                "/api/v1/hub/posts/post-missing/status",
                Some(&op_token),
                json!({ "status": "claimed" }),
            )
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "post_not_found");
    assert_eq!(body["error"]["message"], "作品不存在");

    let (status, body) = split_json(
        server
            .delete("/api/v1/hub/posts/post-missing", Some(&op_token))
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "post_not_found");
    assert_eq!(body["error"]["message"], "作品不存在");

    let (status, body) = split_json(
        server
            .post_json(
                "/api/v1/hub/messages",
                Some(&op_token),
                json!({ "channelGroup": "*", "body": "hello", "postId": "post-missing" }),
            )
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "post_not_found");
    assert_eq!(body["error"]["message"], "作品不存在");

    let (status, body) = split_json(
        server
            .get("/api/v1/hub/media/med-missing", Some(&op_token))
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "media_not_found");
    assert_eq!(body["error"]["message"], "媒体文件不存在");

    let (status, body) = split_json(
        server
            .post_json(
                "/api/v1/hub/posts",
                Some(&op_token),
                json!({
                    "group": "*",
                    "platform": "TikTok",
                    "title": "missing media",
                    "mediaIds": ["med-missing"],
                }),
            )
            .await,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(error_code(&body), "media_not_found");
    assert_eq!(body["error"]["message"], "媒体文件不存在");
}

#[tokio::test]
async fn operator_uploads_own_profile_lock_and_first_snapshot() {
    let server = TestServer::start().await;
    let (owner, _) = bootstrap_owner(&server).await;
    let admin = create_member(&server, &owner, "admin-user", "admin", vec![]).await;
    let admin_id = admin["id"].as_str().expect("admin id").to_string();
    let operator = create_member(&server, &owner, "op-one", "operator", vec!["team-a"]).await;
    let operator_id = operator["id"].as_str().expect("operator id").to_string();
    let other_operator = create_member(&server, &owner, "op-two", "operator", vec!["team-a"]).await;
    let other_operator_id = other_operator["id"].as_str().expect("other operator id").to_string();
    create_member(&server, &owner, "op-none", "operator", vec![]).await;
    create_member(&server, &owner, "viewer-one", "viewer", vec!["team-a"]).await;

    let admin_token = login_token(&server, "admin-user", MEMBER_PASSWORD).await;
    let operator_token = login_token(&server, "op-one", MEMBER_PASSWORD).await;
    let other_operator_token = login_token(&server, "op-two", MEMBER_PASSWORD).await;
    let empty_operator_token = login_token(&server, "op-none", MEMBER_PASSWORD).await;
    let viewer_token = login_token(&server, "viewer-one", MEMBER_PASSWORD).await;

    create_profile(&server, &owner, "owner-prof", "team-a").await;
    let created = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/op-prof",
                Some(&operator_token),
                json!({
                    "expectedRevision": 0,
                    "group": "team-a",
                    "encryptedMetadata": "{\"v\":1}",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(created["profileId"], "op-prof");
    assert_eq!(created["createdBy"], operator_id);
    assert_eq!(created["updatedBy"], operator_id);
    assert_eq!(created["group"], "team-a");
    assert_eq!(created["revision"], 1);

    let updated = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/op-prof",
                Some(&operator_token),
                json!({
                    "expectedRevision": 1,
                    "group": "team-a",
                    "encryptedMetadata": "{\"v\":2}",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["createdBy"], operator_id);
    assert_eq!(updated["updatedBy"], operator_id);

    let lease = acquire_ok(&server, &operator_token, "op-prof", "op-device").await;
    let lease_id = lease["leaseId"].as_str().expect("operator lease");
    let snapshot = expect_json(
        server
            .put_bytes(
                &format!(
                    "/api/v1/sync/profiles/op-prof/snapshot?expectedRevision=0&leaseId={lease_id}"
                ),
                Some(&operator_token),
                b"operator-first-snapshot".to_vec(),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(snapshot["snapshotRevision"], 1);

    // Admin can update metadata, but creator attribution stays with the operator.
    let admin_updated = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/op-prof",
                Some(&admin_token),
                json!({
                    "expectedRevision": 2,
                    "group": "team-a",
                    "encryptedMetadata": "{\"v\":3}",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(admin_updated["createdBy"], operator_id);
    assert_eq!(admin_updated["updatedBy"], admin_id);

    let own_again = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/op-prof",
                Some(&operator_token),
                json!({
                    "expectedRevision": 3,
                    "group": "team-a",
                    "encryptedMetadata": "{\"v\":4}",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(own_again["createdBy"], operator_id);
    let _ = other_operator_id;

    // Another operator / admin-owned profiles cannot be overwritten.
    let denied_owner_profile = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/owner-prof",
                Some(&operator_token),
                json!({
                    "expectedRevision": 1,
                    "group": "team-a",
                    "encryptedMetadata": "{}",
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&denied_owner_profile), "profile_not_owned");
    let denied_same_group_operator = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/op-prof",
                Some(&other_operator_token),
                json!({
                    "expectedRevision": 4,
                    "group": "team-a",
                    "encryptedMetadata": "{}",
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&denied_same_group_operator), "profile_not_owned");

    for body in [
        json!({
            "expectedRevision": 0,
            "group": "team-b",
            "encryptedMetadata": "{}",
        }),
        json!({
            "expectedRevision": 0,
            "group": "team-a",
            "encryptedMetadata": "{}",
        }),
    ] {
        let token = if body["group"] == "team-b" {
            &operator_token
        } else {
            &empty_operator_token
        };
        let denied = expect_json(
            server
                .put_json(
                    "/api/v1/sync/profiles/denied-by-group",
                    Some(token),
                    body,
                )
                .await,
            StatusCode::FORBIDDEN,
        )
        .await;
        assert_eq!(error_code(&denied), "forbidden");
    }

    let viewer_denied = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/viewer-prof",
                Some(&viewer_token),
                json!({
                    "expectedRevision": 0,
                    "group": "team-a",
                    "encryptedMetadata": "{}",
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&viewer_denied), "forbidden");

    // Deletion and extension publishing stay admin-only even for own assets.
    let delete_denied = expect_json(
        server
            .delete("/api/v1/sync/profiles/op-prof", Some(&operator_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&delete_denied), "forbidden");
    let extension_denied = server
        .put_bytes(
            "/api/v1/sync/resources/extension/op-ext?expectedRevision=0&group=team-a",
            Some(&operator_token),
            vec![1, 2, 3],
        )
        .await;
    assert_eq!(extension_denied.status(), StatusCode::FORBIDDEN);

    // Audit trail includes operator creation/upload with actor id and target.
    let audit = expect_json(
        server
            .get("/api/v1/audit-logs?limit=300", Some(&owner))
            .await,
        StatusCode::OK,
    )
    .await;
    let logs = audit["logs"].as_array().expect("audit logs");
    assert!(logs.iter().any(|log| {
        log["action"] == "profile_upserted"
            && log["actorId"] == operator_id
            && log["targetId"] == "op-prof"
    }));
    assert!(logs.iter().any(|log| {
        log["action"] == "snapshot_uploaded"
            && log["actorId"] == operator_id
            && log["targetId"] == "op-prof"
    }));
}

#[tokio::test]
async fn operator_uploads_only_own_profile_and_proxy_resources() {
    let server = TestServer::start().await;
    let (owner, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();
    let operator = create_member(&server, &owner, "proxy-op", "operator", vec!["team-a", "team-b"]).await;
    let operator_id = operator["id"].as_str().expect("operator id").to_string();
    let other_operator =
        create_member(&server, &owner, "proxy-op-2", "operator", vec!["team-a"]).await;
    let other_id = other_operator["id"].as_str().expect("other operator id").to_string();
    create_member(&server, &owner, "proxy-no-group", "operator", vec![]).await;
    create_member(&server, &owner, "proxy-viewer", "viewer", vec!["team-a"]).await;
    let operator_token = login_token(&server, "proxy-op", MEMBER_PASSWORD).await;
    let other_token = login_token(&server, "proxy-op-2", MEMBER_PASSWORD).await;
    let no_group_token = login_token(&server, "proxy-no-group", MEMBER_PASSWORD).await;
    let viewer_token = login_token(&server, "proxy-viewer", MEMBER_PASSWORD).await;

    let owner_resource = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/owner-proxy?expectedRevision=0&group=team-a",
                Some(&owner),
                vec![0x01],
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(owner_resource["createdBy"], owner_id);

    let own_proxy = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/op-proxy?expectedRevision=0&group=team-a",
                Some(&operator_token),
                vec![0x02],
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(own_proxy["createdBy"], operator_id);
    assert_eq!(own_proxy["updatedBy"], "proxy-op");
    let own_proxy_updated = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/op-proxy?expectedRevision=1&group=team-a",
                Some(&operator_token),
                vec![0x03],
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(own_proxy_updated["revision"], 2);
    assert_eq!(own_proxy_updated["createdBy"], operator_id);

    let own_profile_resource = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/profile/op-profile-res?expectedRevision=0&group=team-a",
                Some(&operator_token),
                vec![0x04],
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(own_profile_resource["createdBy"], operator_id);

    let other_denied = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/op-proxy?expectedRevision=2&group=team-a",
                Some(&other_token),
                vec![0x05],
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&other_denied), "resource_not_owned");
    let owner_denied = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/owner-proxy?expectedRevision=1&group=team-a",
                Some(&operator_token),
                vec![0x06],
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&owner_denied), "resource_not_owned");
    let _ = other_id;

    for (path, token, expected) in [
        (
            "/api/v1/sync/resources/proxy/op-unauthorized?expectedRevision=0&group=team-c",
            &operator_token,
            StatusCode::FORBIDDEN,
        ),
        (
            "/api/v1/sync/resources/proxy/op-empty?expectedRevision=0&group=team-a",
            &no_group_token,
            StatusCode::FORBIDDEN,
        ),
        (
            "/api/v1/sync/resources/proxy/viewer-proxy?expectedRevision=0&group=team-a",
            &viewer_token,
            StatusCode::FORBIDDEN,
        ),
        (
            "/api/v1/sync/resources/extension/op-ext?expectedRevision=0&group=team-a",
            &operator_token,
            StatusCode::FORBIDDEN,
        ),
    ] {
        let response = server.put_bytes(path, Some(token), vec![0x07]).await;
        assert_eq!(response.status(), expected, "path: {path}");
    }

    let group_conflict = expect_json(
        server
            .put_bytes(
                "/api/v1/sync/resources/proxy/op-proxy?expectedRevision=2&group=team-b",
                Some(&operator_token),
                vec![0x08],
            )
            .await,
        StatusCode::CONFLICT,
    )
    .await;
    assert_eq!(error_code(&group_conflict), "resource_group_conflict");
    let delete_denied = expect_json(
        server
            .delete("/api/v1/sync/resources/proxy/op-proxy", Some(&operator_token))
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&delete_denied), "forbidden");

    let audit = expect_json(
        server
            .get("/api/v1/audit-logs?limit=300", Some(&owner))
            .await,
        StatusCode::OK,
    )
    .await;
    let logs = audit["logs"].as_array().expect("audit logs");
    assert!(logs.iter().any(|log| {
        log["action"] == "team_resource_published"
            && log["actorId"] == operator_id
            && log["targetId"] == "op-proxy"
    }));
}

#[tokio::test]
async fn legacy_profiles_created_by_migration_backfills_and_protects_rows() {
    let dir = TempDir::new().expect("temp dir");
    let config = Config::for_test(dir.path().to_path_buf(), 30, 1024 * 1024);
    std::fs::create_dir_all(config.data_dir.clone()).expect("create data dir");
    {
        let conn = rusqlite::Connection::open(config.db_path()).expect("open raw legacy db");
        conn.execute_batch(
            "CREATE TABLE profiles (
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
            INSERT INTO profiles
              (profile_id, group_name, revision, encrypted_metadata, snapshot_revision,
               snapshot_sha256, snapshot_size, updated_by, updated_at)
            VALUES
              ('legacy-admin', 'team-a', 1, 'opaque-legacy', 0, NULL, 0,
               'legacy-owner-id', '2026-01-01T00:00:00.000Z');",
        )
        .expect("seed legacy profiles");
    }

    // First open migrates schema and backfills; second open must be idempotent.
    let first = xiya_team_server::db::open(&config).expect("first migration open");
    let columns: Vec<String> = {
        let mut stmt = first.prepare("PRAGMA table_info(profiles)").unwrap();
        stmt.query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    };
    assert!(columns.iter().any(|col| col == "created_by"));
    let backfilled: String = first
        .query_row(
            "SELECT created_by FROM profiles WHERE profile_id = 'legacy-admin'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(backfilled, "legacy-owner-id");
    let integrity: String = first
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    drop(first);
    let second = xiya_team_server::db::open(&config).expect("second idempotent open");
    let preserved: String = second
        .query_row(
            "SELECT encrypted_metadata FROM profiles WHERE profile_id = 'legacy-admin'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(preserved, "opaque-legacy");
    drop(second);

    let server = TestServer::start_in_dir(dir, 30, 1024 * 1024, |_| {}).await;
    let (owner, owner_user) = bootstrap_owner(&server).await;
    let owner_id = owner_user["id"].as_str().expect("owner id").to_string();
    create_member(&server, &owner, "legacy-operator", "operator", vec!["team-a"]).await;
    let operator_token = login_token(&server, "legacy-operator", MEMBER_PASSWORD).await;

    let listed = expect_json(
        server
            .get("/api/v1/sync/profiles", Some(&owner))
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(listed["profiles"][0]["createdBy"], "legacy-owner-id");

    let denied = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/legacy-admin",
                Some(&operator_token),
                json!({
                    "expectedRevision": 1,
                    "group": "team-a",
                    "encryptedMetadata": "{}",
                }),
            )
            .await,
        StatusCode::FORBIDDEN,
    )
    .await;
    assert_eq!(error_code(&denied), "profile_not_owned");

    let owner_updated = expect_json(
        server
            .put_json(
                "/api/v1/sync/profiles/legacy-admin",
                Some(&owner),
                json!({
                    "expectedRevision": 1,
                    "group": "team-a",
                    "encryptedMetadata": "{\"updated\":true}",
                }),
            )
            .await,
        StatusCode::OK,
    )
    .await;
    assert_eq!(owner_updated["createdBy"], "legacy-owner-id");
    assert_eq!(owner_updated["updatedBy"], owner_id);
}
