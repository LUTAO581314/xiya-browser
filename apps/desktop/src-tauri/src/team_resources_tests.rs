use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use reqwest::{Client, Method, StatusCode};
use serde_json::{json, Value};

use super::{
    publish_resource_in, republish_group_in, sync_resources_in, BatchSelection, ResourceKind,
};
use crate::models::{ExtensionItem, PersistedState, ProxyConfig};
use crate::team_sync::{TeamConfig, TeamUser};
use crate::AppContext;

const OWNER: &str = "e2e-owner";
const MEMBER: &str = "e2e-member";
const PASSWORD: &str = "test-server-password";
const GROUP: &str = "e2e-group";
const PROXY_ID: &str = "px-e2e";
const EXTENSION_ID: &str = "ext-e2e";
const PROFILE_PASSWORD: &str = "synthetic-never-shared";
const MANIFEST: &[u8] = br#"{"manifest_version":3,"name":"Fixture extension","version":"1.0.0"}"#;

struct Fixture {
    dir: PathBuf,
    server: Option<Child>,
    origin: String,
    client: Client,
}

impl Fixture {
    async fn start() -> Self {
        let binary = std::env::var_os("XIYA_E2E_TEAM_SERVER")
            .expect("set XIYA_E2E_TEAM_SERVER to a locally built team-server executable");
        let forced_proxy = std::env::var("XIYA_TEAM_PROXY").unwrap_or_default();
        assert!(
            !matches!(
                forced_proxy.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            ),
            "run the loopback fixture without a forced proxy"
        );
        let reserved = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = reserved.local_addr().unwrap();
        let dir = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("xiya-team-resources-e2e-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let mut fixture = Self {
            dir,
            server: None,
            origin: format!("http://{addr}"),
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
        };
        let server_data = fixture.dir.join("server");
        let mut process = Command::new(Path::new(&binary).canonicalize().unwrap());
        process
            .env("XIYA_TEAM_BIND", addr.to_string())
            .env("XIYA_TEAM_DATA_DIR", &server_data)
            .env("XIYA_LOCK_TTL_SECS", "90")
            .env("XIYA_MAX_SNAPSHOT_MB", "5")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            process.creation_flags(0x08000000);
        }
        drop(reserved);
        fixture.server = Some(process.spawn().expect("start the isolated team server"));
        for _ in 0..100 {
            assert!(fixture
                .server
                .as_mut()
                .unwrap()
                .try_wait()
                .unwrap()
                .is_none());
            if server_data.join("team.db").is_file() {
                if let Ok(response) = fixture
                    .client
                    .get(format!("{}/health", fixture.origin))
                    .send()
                    .await
                {
                    let health: Value = response.error_for_status().unwrap().json().await.unwrap();
                    assert_eq!(health["bootstrapped"], false);
                    assert!(fixture
                        .server
                        .as_mut()
                        .unwrap()
                        .try_wait()
                        .unwrap()
                        .is_none());
                    return fixture;
                }
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        panic!("isolated team server did not become ready");
    }

    async fn json(&self, method: Method, route: &str, token: Option<&str>, body: Value) -> Value {
        let mut request = self
            .client
            .request(method, format!("{}{route}", self.origin));
        if let Some(token) = token {
            request = request.bearer_auth(token);
        }
        request
            .json(&body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn login(&self, username: &str) -> Value {
        self.json(
            Method::POST,
            "/api/v1/auth/login",
            None,
            json!({"username": username, "password": PASSWORD}),
        )
        .await
    }

    fn config(&self, auth: &Value, device: &str) -> TeamConfig {
        let user: TeamUser = serde_json::from_value(auth["user"].clone()).unwrap();
        TeamConfig {
            enabled: true,
            server_url: self.origin.clone(),
            username: user.username,
            user_id: user.id,
            role: user.role,
            allowed_groups: user.allowed_groups,
            session_token: auth["token"].as_str().unwrap().into(),
            vault_key_base64: base64::engine::general_purpose::STANDARD.encode([7_u8; 32]),
            vault_key_server_url: self.origin.clone(),
            device_name: device.into(),
            dirty_profile_ids: Vec::new(),
            applied_profile_metadata: Vec::new(),
        }
    }

    fn device(&self, name: &str, auth: &Value) -> AppContext {
        let data_dir = self.dir.join(name);
        fs::create_dir(&data_dir).unwrap();
        AppContext {
            data_dir,
            persisted: Arc::new(Mutex::new(Ok(PersistedState {
                team: self.config(auth, name),
                ..PersistedState::default()
            }))),
            sessions: Default::default(),
            profile_lifecycle: Default::default(),
            local_api: Default::default(),
            remote_console: Default::default(),
            relay: Default::default(),
            local_team_server: Default::default(),
            team: Default::default(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(child) = &mut self.server {
            let _ = child.kill();
            let _ = child.wait();
        }
        if fs::canonicalize(&self.dir).is_ok_and(|actual| actual == self.dir) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

#[tokio::test]
#[ignore = "requires XIYA_E2E_TEAM_SERVER and local loopback"]
async fn desktop_resource_round_trip_over_team_server() {
    let fixture = Fixture::start().await;
    let owner_auth = fixture
        .json(
            Method::POST,
            "/api/v1/auth/bootstrap",
            None,
            json!({"username": OWNER, "password": PASSWORD}),
        )
        .await;
    let owner_token = owner_auth["token"].as_str().unwrap();
    let member = fixture.json(Method::POST, "/api/v1/members", Some(owner_token), json!({
        "username": MEMBER, "password": PASSWORD, "role": "operator", "allowedGroups": [GROUP],
    })).await;
    let member_id = member["id"].as_str().unwrap();
    let writer = fixture.device("writer", &owner_auth);
    let member_auth = fixture.login(MEMBER).await;
    let reader = fixture.device("reader", &member_auth);
    reader
        .change(|state| {
            state.team.vault_key_base64.clear();
            Ok(())
        })
        .unwrap();
    let application = serde_json::to_value(
        crate::team_sync::devices::request_in(&reader)
            .await
            .unwrap(),
    )
    .unwrap();
    let device_id = application["device"]["id"].as_str().unwrap().to_owned();
    let code = application["pairingCode"].as_str().unwrap().to_owned();
    assert!(sync_resources_in(&reader)
        .await
        .err()
        .unwrap()
        .contains("等待管理员批准"));
    let hidden = fixture
        .client
        .get(format!(
            "{}/api/v1/team/devices/{device_id}",
            fixture.origin
        ))
        .bearer_auth(owner_token)
        .send()
        .await
        .unwrap();
    assert_eq!(hidden.status(), StatusCode::NOT_FOUND);
    let forbidden =
        crate::team_sync::devices::approve_in(&reader, device_id.clone(), 0, code.clone()).await;
    assert!(forbidden.is_err());
    crate::team_sync::devices::approve_in(&writer, device_id.clone(), 0, code.clone())
        .await
        .unwrap();

    let ext_path = writer.data_dir.join("fixture-extension");
    fs::create_dir(&ext_path).unwrap();
    fs::write(ext_path.join("manifest.json"), MANIFEST).unwrap();
    writer
        .change(|state| {
            for id in [PROXY_ID, "px-restricted"] {
                state.proxies.push(ProxyConfig {
                    id: id.into(),
                    label: "Fixture proxy".into(),
                    proxy_type: "http".into(),
                    host: "proxy.example.test".into(),
                    port: 8080,
                    username: String::new(),
                    password: String::new(),
                    expected_country: String::new(),
                    last_check: None,
                    relay: None,
                });
            }
            state.extensions.push(ExtensionItem {
                id: EXTENSION_ID.into(),
                name: "Fixture extension".into(),
                version: "1.0.0".into(),
                description: String::new(),
                path: ext_path.to_string_lossy().into_owned(),
                scope: "ALL".into(),
                enabled: true,
            });
            Ok(())
        })
        .unwrap();
    let profile = crate::create_profile_in(
        &writer,
        serde_json::from_value(json!({
            "name": "Fixture profile", "group": GROUP, "proxyId": PROXY_ID,
            "extensionIds": [EXTENSION_ID], "accountPassword": PROFILE_PASSWORD,
        }))
        .unwrap(),
    )
    .unwrap();
    for (kind, id, group) in [
        (ResourceKind::Proxy, PROXY_ID, GROUP),
        (ResourceKind::Extension, EXTENSION_ID, GROUP),
        (ResourceKind::Profile, profile.id.as_str(), GROUP),
        (ResourceKind::Proxy, "px-restricted", "other-group"),
    ] {
        let meta = publish_resource_in(&writer, kind, id.into(), group.into())
            .await
            .unwrap();
        assert_eq!(meta.created_by, OWNER);
        assert_eq!(meta.revision, 1);
    }

    let result = sync_resources_in(&reader).await.unwrap();
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.resources.len(), 3);
    assert_eq!(result.imported, 3);
    let response = fixture
        .client
        .get(format!(
            "{}/api/v1/sync/resources/proxy/px-restricted",
            fixture.origin
        ))
        .bearer_auth(member_auth["token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    reader
        .read(|state| {
            let received = state
                .profiles
                .iter()
                .find(|item| item.id == profile.id)
                .unwrap();
            assert!(received.account_password.is_empty());
            assert_eq!(received.proxy_id.as_deref(), Some(PROXY_ID));
            assert_eq!(received.extension_ids, [EXTENSION_ID]);
            let proxy = state
                .proxies
                .iter()
                .find(|item| item.id == PROXY_ID)
                .unwrap();
            assert_eq!(proxy.host, "proxy.example.test");
            let extension = state
                .extensions
                .iter()
                .find(|item| item.id == EXTENSION_ID)
                .unwrap();
            assert!(!extension.enabled);
            assert_eq!(extension.scope, "MANUAL");
            assert_eq!(
                fs::read(Path::new(&extension.path).join("manifest.json")).unwrap(),
                MANIFEST
            );
            assert!(!state.proxies.iter().any(|item| item.id == "px-restricted"));
            Ok(())
        })
        .unwrap();

    fixture
        .json(
            Method::PATCH,
            &format!("/api/v1/members/{member_id}"),
            Some(owner_token),
            json!({"role": "admin"}),
        )
        .await;
    let member_auth = fixture.login(MEMBER).await;
    reader
        .change(|state| {
            state.team = fixture.config(&member_auth, "reader");
            state
                .profiles
                .iter_mut()
                .find(|item| item.id == profile.id)
                .unwrap()
                .name = "Edited on second device".into();
            Ok(())
        })
        .unwrap();
    let updated = publish_resource_in(
        &reader,
        ResourceKind::Profile,
        profile.id.clone(),
        GROUP.into(),
    )
    .await
    .unwrap();
    assert_eq!(updated.created_by, OWNER);
    assert_eq!(updated.updated_by, MEMBER);
    assert_eq!(updated.revision, 2);
    let result = sync_resources_in(&writer).await.unwrap();
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.imported, 1);
    writer
        .read(|state| {
            let updated = state
                .profiles
                .iter()
                .find(|item| item.id == profile.id)
                .unwrap();
            assert_eq!(updated.name, "Edited on second device");
            assert_eq!(updated.account_password, PROFILE_PASSWORD);
            Ok(())
        })
        .unwrap();

    let selected = vec![
        BatchSelection {
            kind: ResourceKind::Profile,
            resource_id: profile.id.clone(),
        },
        BatchSelection {
            kind: ResourceKind::Extension,
            resource_id: EXTENSION_ID.into(),
        },
        BatchSelection {
            kind: ResourceKind::Proxy,
            resource_id: PROXY_ID.into(),
        },
    ];
    writer
        .change(|state| {
            state.team.vault_key_base64 =
                base64::engine::general_purpose::STANDARD.encode([8_u8; 32]);
            Ok(())
        })
        .unwrap();
    let blocked = republish_group_in(&writer, GROUP.into(), vec![selected[0].clone()])
        .await
        .unwrap();
    assert_eq!(blocked.published.len(), 0);
    assert_eq!(blocked.errors.len(), 1);
    let batch = republish_group_in(&writer, GROUP.into(), selected)
        .await
        .unwrap();
    assert!(batch.errors.is_empty(), "{:?}", batch.errors);
    assert_eq!(batch.published.len(), 3);
    assert_eq!(batch.published[2].kind, ResourceKind::Profile);
    let old_key = sync_resources_in(&reader).await.unwrap();
    assert_eq!(old_key.errors.len(), 3);
    crate::team_sync::devices::approve_in(&writer, device_id, 1, code)
        .await
        .unwrap();
    let renewed = sync_resources_in(&reader).await.unwrap();
    assert!(renewed.errors.is_empty(), "{:?}", renewed.errors);
    assert_eq!(renewed.imported, 3);
}

#[test]
fn scoped_resource_id_and_canonical_local_id_handle_cross_group_sharing() {
    use super::{canonical_local_id, scoped_resource_id, ResourceMeta};

    let empty: Vec<ResourceMeta> = Vec::new();
    assert_eq!(
        scoped_resource_id("px-1", "group-a", &empty, ResourceKind::Proxy),
        "px-1"
    );

    let mut catalog = vec![ResourceMeta {
        kind: ResourceKind::Proxy,
        resource_id: "px-1".into(),
        group: "group-a".into(),
        revision: 1,
        created_by: "owner".into(),
        updated_by: "owner".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    }];
    // Same group reuses the existing resource id.
    assert_eq!(
        scoped_resource_id("px-1", "group-a", &catalog, ResourceKind::Proxy),
        "px-1"
    );

    // Different group gets deterministic __g_<12-hex> suffix.
    let scoped_b = scoped_resource_id("px-1", "group-b", &catalog, ResourceKind::Proxy);
    assert!(scoped_b.starts_with("px-1__g_"), "got {scoped_b}");
    assert_eq!(scoped_b.len(), "px-1__g_".len() + 12);
    assert_eq!(canonical_local_id(&scoped_b), "px-1");
    assert_eq!(canonical_local_id("px-1"), "px-1");

    // Once group-b is in catalog, subsequent calls for group-b reuse the same scoped id.
    catalog.push(ResourceMeta {
        kind: ResourceKind::Proxy,
        resource_id: scoped_b.clone(),
        group: "group-b".into(),
        revision: 1,
        created_by: "owner".into(),
        updated_by: "owner".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
    });
    assert_eq!(
        scoped_resource_id("px-1", "group-b", &catalog, ResourceKind::Proxy),
        scoped_b
    );
}
