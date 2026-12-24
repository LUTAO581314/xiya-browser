use super::*;
use std::path::Path;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "xiya-team-sync-{tag}-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn test_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = index as u8;
    }
    key
}

fn raw_tar_gz(name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut header = tar::Header::new_gnu();
    {
        let old = header.as_old_mut();
        let len = name.len().min(old.name.len());
        old.name[..len].copy_from_slice(&name[..len]);
    }
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut builder = tar::Builder::new(encoder);
    builder.append(&header, data).expect("append raw entry");
    builder.into_inner().expect("builder inner").finish().expect("finish gzip")
}

fn write_cookie_database(path: &Path, value: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch("CREATE TABLE cookies (host_key TEXT, value TEXT, encrypted_value BLOB);")
        .unwrap();
    conn.execute(
        "INSERT INTO cookies (host_key, value, encrypted_value) VALUES ('example.test', ?1, X'')",
        [value],
    )
    .unwrap();
}

fn read_cookie_database(path: &Path) -> String {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.query_row("SELECT value FROM cookies", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn vault_key_is_32_bytes_base64() {
    let key = generate_vault_key();
    let decoded = base64::engine::general_purpose::STANDARD.decode(key).expect("base64");
    assert_eq!(decoded.len(), 32);
    assert!(decode_key(&generate_vault_key()).is_ok());
    assert!(decode_key("not-base64!!").is_err());
    assert!(decode_key("AAAA").is_err());
}

#[test]
fn crypto_roundtrip_and_envelope_serialization() {
    let key = test_key();
    let aad = snapshot_aad("profile-1", 1);
    let envelope = encrypt_payload(&key, &aad, "会话快照".as_bytes()).expect("encrypt");
    let json = serde_json::to_string(&envelope).expect("serialize envelope");
    let parsed: Envelope = serde_json::from_str(&json).expect("parse envelope");
    let plain = decrypt_payload(&key, &aad, &parsed).expect("decrypt");
    assert_eq!(String::from_utf8(plain).unwrap(), "会话快照");
    assert_eq!(parsed.aad, aad);
}

#[test]
fn crypto_rejects_tampered_ciphertext() {
    let key = test_key();
    let aad = snapshot_aad("profile-1", 1);
    let mut envelope = encrypt_payload(&key, &aad, b"payload").expect("encrypt");
    let mut bytes = base64::engine::general_purpose::STANDARD
        .decode(&envelope.ciphertext)
        .expect("decode");
    bytes[0] ^= 0xFF;
    envelope.ciphertext = base64::engine::general_purpose::STANDARD.encode(bytes);
    assert!(decrypt_payload(&key, &aad, &envelope).is_err());
}

#[test]
fn crypto_rejects_wrong_aad_and_wrong_key() {
    let key = test_key();
    let envelope = encrypt_payload(&key, &snapshot_aad("profile-1", 1), b"payload").expect("encrypt");
    assert!(decrypt_payload(&key, &snapshot_aad("profile-1", 2), &envelope).is_err());
    assert!(decrypt_payload(&key, &snapshot_aad("profile-2", 1), &envelope).is_err());
    let mut other = test_key();
    other[0] ^= 0xFF;
    assert!(decrypt_payload(&other, &snapshot_aad("profile-1", 1), &envelope).is_err());
}

#[test]
fn whitelist_accepts_only_session_paths() {
    assert!(allowed_session_path("Default/Cookies"));
    assert!(allowed_session_path("Default/Cookies-shm"));
    assert!(allowed_session_path("Default/Network/Cookies"));
    assert!(allowed_session_path("Default/Network/Cookies-shm"));
    assert!(allowed_session_path(
        "Default/Local Storage/leveldb/000001.ldb"
    ));
    assert!(!allowed_session_path("Default/Cache/data_0"));
    assert!(!allowed_session_path("Default/Code Cache/js/abc"));
    assert!(!allowed_session_path("Default/Network/Cookies/../../evil"));
}

#[test]
fn pack_session_excludes_cache_and_lock_files() {
    let source = temp_dir("pack-src");
    fs::create_dir_all(source.join("Default/Local Storage/leveldb")).unwrap();
    fs::create_dir_all(source.join("Default/Cache")).unwrap();
    fs::create_dir_all(source.join("Default/Code Cache")).unwrap();
    write_cookie_database(&source.join("Default/Cookies"), "");
    write_cookie_database(&source.join("Default/Network/Cookies"), "");
    fs::write(source.join("Default/Login Data"), b"login-data-db").unwrap();
    fs::write(
        source.join("Default/Login Data For Account"),
        b"login-data-account-db",
    )
    .unwrap();
    fs::write(source.join("Default/Local Storage/leveldb/000001.ldb"), b"ldb").unwrap();
    fs::write(source.join("Default/Local Storage/leveldb/LOCK"), b"lock").unwrap();
    fs::write(source.join("Default/Cache/data_0"), b"cache").unwrap();
    fs::write(source.join("Default/Code Cache/js.bin"), b"code-cache").unwrap();

    let (bytes, files) = pack_session(&source).expect("pack");
    assert!(files.iter().any(|file| file == "Default/Cookies"));
    assert!(!files.iter().any(|file| file.contains("Login Data")));
    assert!(files
        .iter()
        .any(|file| file == "Default/Local Storage/leveldb/000001.ldb"));
    assert!(!files.iter().any(|file| file.contains("Cache")));
    assert!(!files.iter().any(|file| file.contains("LOCK")));

    let target = temp_dir("pack-dst");
    fs::create_dir_all(target.join("Default")).unwrap();
    fs::write(target.join("Default/Login Data"), b"local-password-db").unwrap();
    fs::write(
        target.join("Default/Login Data For Account"),
        b"local-account-password-db",
    )
    .unwrap();
    let written = unpack_session(&target, &bytes).expect("unpack");
    assert!(target.join("Default/Cookies").is_file());
    assert_eq!(
        fs::read(target.join("Default/Login Data")).unwrap(),
        b"local-password-db",
        "session snapshots must not replace the local saved-password database"
    );
    assert_eq!(
        fs::read(target.join("Default/Login Data For Account")).unwrap(),
        b"local-account-password-db"
    );
    assert!(target.join("Default/Local Storage/leveldb/000001.ldb").is_file());
    assert!(!target.join("Default/Cache/data_0").exists());
    assert_eq!(written.len(), files.len());
    let _ = fs::remove_dir_all(source);
    let _ = fs::remove_dir_all(target);
}

#[test]
fn unpack_ignores_saved_password_databases_from_legacy_snapshots() {
    for (archive_path, local, file_name) in [
        (
            b"Default/Login Data".as_slice(),
            b"keep-passwords".as_slice(),
            "Login Data",
        ),
        (
            b"Default/Login Data For Account".as_slice(),
            b"keep-account-passwords".as_slice(),
            "Login Data For Account",
        ),
    ] {
        let target = temp_dir("legacy-password");
        fs::create_dir_all(target.join("Default")).unwrap();
        fs::write(target.join("Default").join(file_name), local).unwrap();
        let archive = raw_tar_gz(archive_path, b"old-snapshot-passwords");
        unpack_session(&target, &archive).expect("legacy password entries are ignored");
        assert_eq!(
            fs::read(target.join("Default").join(file_name)).unwrap(),
            local
        );
        fs::remove_dir_all(target).unwrap();
    }
}

#[test]
fn unpack_rejects_parent_traversal() {
    let target = temp_dir("traversal");
    let archive = raw_tar_gz(b"../evil.txt", b"evil");
    let error = unpack_session(&target, &archive).expect_err("must reject traversal");
    assert!(error.contains("非法路径") || error.contains("白名单"), "unexpected error: {error}");
    assert!(!target.parent().unwrap().join("evil.txt").exists());
    let _ = fs::remove_dir_all(target);
}

#[test]
fn unpack_rejects_absolute_path() {
    let target = temp_dir("absolute");
    for name in [b"/etc/evil.txt".as_slice(), b"C:/evil.txt".as_slice()] {
        let archive = raw_tar_gz(name, b"evil");
        assert!(unpack_session(&target, &archive).is_err(), "must reject {name:?}");
    }
    let _ = fs::remove_dir_all(target);
}

#[test]
fn unpack_rejects_entries_outside_whitelist() {
    let target = temp_dir("outside");
    let archive = raw_tar_gz(b"Default/Cache/data_0", b"cache");
    let error = unpack_session(&target, &archive).expect_err("must reject cache path");
    assert!(error.contains("白名单"), "unexpected error: {error}");
    assert!(!target.join("Default/Cache/data_0").exists());
    let _ = fs::remove_dir_all(target);
}

#[test]
fn server_url_normalization() {
    assert_eq!(normalize_server_url("127.0.0.1:18900").unwrap(), "http://127.0.0.1:18900");
    assert_eq!(normalize_server_url("http://team.local:18900/").unwrap(), "http://team.local:18900");
    assert_eq!(normalize_server_url(" HTTPS://Team.Example.com/team/ ").unwrap(), "https://team.example.com/team");
    assert_eq!(normalize_server_url("[::1]:18900").unwrap(), "http://[::1]:18900");
    for invalid in ["  ", "https://", "ftp://team.example.com", "http://team server:18900", "http://user:pass@team.example.com", "https://team.example.com/team?q=1", "https://team.example.com/#fragment"] {
        assert!(normalize_server_url(invalid).is_err(), "accepted {invalid}");
    }
}

#[test]
fn server_list_wrappers_deserialize() {
    let profiles: ProfilesResponse = serde_json::from_str(
        r#"{"profiles":[{"profileId":"p1","group":"g","revision":1,"snapshotRevision":0,"snapshotSize":0,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"u1"}]}"#,
    )
    .unwrap();
    assert_eq!(profiles.profiles.len(), 1);
    assert_eq!(profiles.profiles[0].profile_id, "p1");

    let locks: LocksResponse = serde_json::from_str(r#"{"locks":[]}"#).unwrap();
    assert!(locks.locks.is_empty());

    let members: MembersResponse = serde_json::from_str(
        r#"{"members":[{"id":"u1","username":"alice","role":"owner","allowedGroups":["*"],"disabled":false,"createdAt":"2026-01-01T00:00:00Z"}]}"#,
    )
    .unwrap();
    assert_eq!(members.members[0].username, "alice");
    assert_eq!(members.members[0].allowed_groups, vec!["*".to_string()]);

    let logs: AuditLogsResponse = serde_json::from_str(
        r#"{"logs":[{"id":1,"action":"login","actorId":"u1","actorUsername":"alice","targetId":null,"detail":"","createdAt":"2026-01-01T00:00:00Z"},{"id":2,"action":"lock_force_released","actorId":null,"actorUsername":null,"targetId":null,"detail":null,"createdAt":"2026-01-01T00:00:01Z"}]}"#,
    )
    .unwrap();
    assert_eq!(logs.logs.len(), 2);
    let first = AuditLog::from(logs.logs[0].clone());
    assert_eq!(first.action, "login");
    assert_eq!(first.actor_username, "alice");
    assert_eq!(first.target_id, "");
    let second = AuditLog::from(logs.logs[1].clone());
    assert_eq!(second.actor_id, "");
    assert_eq!(second.detail, "");
}

fn test_profile(id: &str) -> Profile {
    Profile {
        id: id.to_string(),
        uuid: format!("uuid-{id}"),
        name: format!("环境 {id}"),
        group: "team-a".to_string(),
        platform: "Windows".to_string(),
        window_color: "#6366f1".to_string(),
        tags: vec!["tk".to_string(), "us".to_string()],
        note: "海外账号备注".to_string(),
        account_username: "user@example.com".to_string(),
        account_password: "secret".to_string(),
        cookies: "c1=v1".to_string(),
        seed: 123456,
        os: "windows".to_string(),
        os_version: "11".to_string(),
        brand: "Chrome".to_string(),
        brand_version: "148.0.7778.215".to_string(),
        user_agent: "Mozilla/5.0".to_string(),
        cpu_cores: 8,
        device_memory: 16,
        lang: "en-US".to_string(),
        accept_lang: "en-US,en".to_string(),
        timezone: "America/New_York".to_string(),
        auto_timezone_by_ip: false,
        auto_lang_by_ip: false,
        geolocation_mode: "prompt".to_string(),
        screen_width: 1920,
        screen_height: 1080,
        hardware_acceleration: true,
        proxy_id: Some("proxy-1".to_string()),
        extension_ids: vec![],
        start_url: "https://www.wikipedia.org".to_string(),
        default_mode: "agent".to_string(),
        clear_on_close: false,
        disable_canvas_spoof: false,
        disable_webgl_spoof: false,
        disable_audio_spoof: false,
        disable_client_rects_spoof: false,
        disable_font_spoof: false,
        webgpu_policy: "disabled".to_string(),
        device_scale_factor: 1.0,
        webrtc_policy: "public".to_string(),
        do_not_track: "1".to_string(),
        port_scan_protection: true,
        disk_encrypted: false,
        totp_secret: Some("JBSWY3DPEHPK3PXP".to_string()),
        custom_args: "--lang=en-US".to_string(),
        spoof_focus_visibility: true,
        guardrails: crate::models::ProfileGuardrails::default(),
        action_ledger: crate::models::ProfileActionLedger::default(),
        created_at: "2026-01-01T00:00:00Z".to_string(),
        last_launch: None,
        sessions: 0,
        runtime_min: 0,
        recent_events: vec![],
    }
}

#[test]
fn full_profile_metadata_roundtrip() {
    let key = test_key();
    let profile = test_profile("p-full");
    let body = profile_metadata_envelope(&key, &profile, 3).expect("encrypt metadata");
    let envelope: Envelope = serde_json::from_str(&body).expect("parse envelope");
    let plain = decrypt_payload(&key, &metadata_aad("p-full", 3), &envelope).expect("decrypt");
    let decoded: Profile = serde_json::from_slice(&plain).expect("parse profile");
    assert_eq!(decoded.id, "p-full");
    assert_eq!(decoded.start_url, "https://www.wikipedia.org");
    assert_eq!(decoded.timezone, "America/New_York");
    assert_eq!(decoded.default_mode, "agent");
    assert_eq!(decoded.seed, 123456);
    assert_eq!(decoded.tags, vec!["tk".to_string(), "us".to_string()]);
    assert_eq!(decoded.cookies, "c1=v1");
    assert_eq!(decoded.totp_secret.as_deref(), Some("JBSWY3DPEHPK3PXP"));
    assert!(
        decrypt_payload(&key, &metadata_aad("p-full", 4), &envelope).is_err(),
        "revision 不一致时必须解密失败"
    );
}

#[test]
fn merge_remote_profile_updates_local_state_and_groups() {
    let mut profiles: Vec<Profile> = Vec::new();
    let mut groups: Vec<String> = vec!["default".to_string()];
    merge_profile_into(&mut profiles, &mut groups, test_profile("p1"));
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].id, "p1");
    assert!(groups.iter().any(|group| group == "team-a"));
    assert!(groups.iter().any(|group| group == "default"));

    let mut updated = test_profile("p1");
    updated.name = "改名后的环境".to_string();
    merge_profile_into(&mut profiles, &mut groups, updated);
    assert_eq!(profiles.len(), 1, "同 id 应覆盖而不是重复新增");
    assert_eq!(profiles[0].name, "改名后的环境");

    let mut second = test_profile("p2");
    second.group = "team-b".to_string();
    merge_profile_into(&mut profiles, &mut groups, second);
    assert_eq!(profiles.len(), 2);
    assert_eq!(groups.iter().filter(|group| *group == "team-a").count(), 1);
    assert!(groups.iter().any(|group| group == "team-b"));
}

#[test]
fn pull_payload_meets_local_merge_path() {
    // 模拟 `GET /api/v1/sync/profiles` 的真实响应：元数据字段是桌面端上传的密文信封。
    let key = test_key();
    let mut remote = test_profile("remote-1");
    remote.name = "云端环境".to_string();
    remote.group = "team-cloud".to_string();
    let body = profile_metadata_envelope(&key, &remote, 5).expect("encrypt metadata");
    let payload = format!(
        r#"{{"profiles":[{{"profileId":"remote-1","group":"team-cloud","revision":5,"encryptedMetadata":{},"snapshotRevision":2,"snapshotSize":1024,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"owner1"}}]}}"#,
        serde_json::to_string(&body).unwrap()
    );
    let response: ProfilesResponse = serde_json::from_str(&payload).expect("parse pull payload");
    assert_eq!(response.profiles.len(), 1);
    let meta = &response.profiles[0];
    let envelope: Envelope =
        serde_json::from_str(&meta.encrypted_metadata).expect("parse envelope");
    let plain = decrypt_payload(&key, &metadata_aad(&meta.profile_id, meta.revision), &envelope)
        .expect("decrypt");
    let mut profile: Profile = serde_json::from_slice(&plain).expect("parse profile");
    profile.id = meta.profile_id.clone();

    let mut state = crate::models::PersistedState {
        groups: vec!["default".to_string()],
        profiles: Vec::new(),
        proxies: Vec::new(),
        extensions: Vec::new(),
        settings: crate::models::AppSettings::default(),
        local_api: Default::default(),
        team: TeamConfig::default(),
        team_resource_revisions: vec![],
        team_devices: vec![],
        remote_console: Default::default(),
        webhook: Default::default(),
        relay: Default::default(),
        local_team_server: Default::default(),
        k30_hosts: vec![],
        k30_vpn_nodes: vec![],
        k30_vpn_subscriptions: vec![],
        k30_default_edge_proxy: None,
        k30_probe_results: vec![],
        k30_edge_bindings: vec![],
        k30_gps_records: vec![],
    };
    merge_profile_into(&mut state.profiles, &mut state.groups, profile);
    assert_eq!(state.profiles.len(), 1);
    assert_eq!(state.profiles[0].id, "remote-1");
    assert_eq!(state.profiles[0].name, "云端环境");
    assert!(state.groups.iter().any(|group| group == "team-cloud"));
}

#[test]
fn role_permissions_match_team_rules() {
    assert!(can_register_profile("owner"));
    assert!(can_register_profile("admin"));
    assert!(!can_register_profile("operator"));
    assert!(!can_register_profile("viewer"));
    assert!(can_upload_own("owner"));
    assert!(can_upload_own("admin"));
    assert!(can_upload_own("operator"));
    assert!(!can_upload_own("viewer"));
    let mut cfg = TeamConfig {
        role: "operator".to_string(),
        allowed_groups: vec!["team-a".to_string()],
        ..Default::default()
    };
    assert!(has_allowed_group(&cfg));
    assert!(group_allowed(&cfg, "team-a"));
    assert!(!group_allowed(&cfg, "team-b"));
    cfg.allowed_groups = vec!["*".to_string()];
    assert!(group_allowed(&cfg, "anything"));
    cfg.allowed_groups.clear();
    assert!(!has_allowed_group(&cfg));
    assert!(!group_allowed(&cfg, "team-a"));
    cfg.role = "admin".to_string();
    assert!(has_allowed_group(&cfg));
    assert!(group_allowed(&cfg, "team-a"));

    assert!(cookie_export_denied("operator"));
    assert!(cookie_export_denied("viewer"));
    assert!(!cookie_export_denied("admin"));
    assert!(!cookie_export_denied("owner"));

    assert!(proxy_manage_denied("operator"));
    assert!(proxy_manage_denied("viewer"));
    assert!(!proxy_manage_denied("admin"));
    assert!(!proxy_manage_denied("owner"));
}

#[tokio::test]
async fn operator_shares_own_profile_with_proxy_and_skips_unshared_extension() {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_srv = calls.clone();
    let (origin, srv) = spawn_mock_http(move |method, path| {
        calls_srv.lock().unwrap().push(format!("{method} {path}"));
        if method == "GET" && path == "/api/v1/sync/resources" {
            (200, r#"{"resources":[]}"#.to_string())
        } else if method == "PUT" && path.starts_with("/api/v1/sync/resources/proxy/px-own") {
            (
                200,
                r#"{"kind":"proxy","resourceId":"px-own","group":"team-a","revision":1,"createdBy":"op-id","updatedBy":"op","updatedAt":"t"}"#.to_string(),
            )
        } else if method == "GET" && path == "/api/v1/sync/profiles" {
            (200, r#"{"profiles":[]}"#.to_string())
        } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-own") {
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "POST" && path == "/api/v1/profiles/p-own/lock" {
            (
                200,
                r#"{"leaseId":"lease-op","profileId":"p-own","holderUserId":"op-id","holderUsername":"op","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-own/snapshot") {
            (200, r#"{"snapshotRevision":1}"#.to_string())
        } else if method == "DELETE" && path == "/api/v1/profiles/p-own/lock" {
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "GET" && path == "/api/v1/locks" {
            (200, r#"{"locks":[]}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let key = generate_vault_key();
    let mut profile = test_profile("p-own");
    profile.group = "team-a".to_string();
    profile.proxy_id = Some("px-own".to_string());
    profile.extension_ids = vec!["ext-unshared".to_string()];
    let state = crate::models::PersistedState {
        profiles: vec![profile],
        groups: vec!["team-a".to_string()],
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "op".to_string(),
            user_id: "op-id".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["team-a".to_string()],
            session_token: "tok-op".to_string(),
            vault_key_base64: key.clone(),
            vault_key_server_url: origin.clone(),
            device_name: "pc".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("operator-own-share", state);
    let ext_dir = dir.join("ext-unshared");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(
        ext_dir.join("manifest.json"),
        br#"{"manifest_version":3,"name":"UnsharedExt","version":"1.0"}"#,
    )
    .unwrap();
    ctx.change(|s| {
        s.proxies.push(crate::models::ProxyConfig {
            id: "px-own".to_string(),
            label: "Own proxy".to_string(),
            proxy_type: "http".to_string(),
            host: "proxy.example.test".to_string(),
            port: 8080,
            username: String::new(),
            password: String::new(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        });
        s.extensions.push(crate::models::ExtensionItem {
            id: "ext-unshared".to_string(),
            name: "UnsharedExt".to_string(),
            version: "1.0".to_string(),
            description: String::new(),
            path: ext_dir.to_string_lossy().into_owned(),
            scope: "ALL".to_string(),
            enabled: true,
        });
        Ok(())
    })
    .unwrap();
    let session_dir = dir.join("profiles/p-own/Default");
    fs::create_dir_all(&session_dir).unwrap();
    write_cookie_database(&session_dir.join("Cookies"), "operator-cookie");

    let res = team_share_profiles_in(&ctx, vec!["p-own".to_string()], Some("team-a".to_string()))
        .await
        .expect("operator should share own profile");
    assert_eq!(res.profiles_shared, 1);
    assert_eq!(res.proxies_shared, 1);
    assert_eq!(res.extensions_shared, 0);
    assert!(
        res.errors.is_empty(),
        "unexpected errors: {:?}",
        res.errors
    );
    assert!(res
        .skipped
        .iter()
        .any(|entry| entry.contains("UnsharedExt") && entry.contains("Owner/Admin")));
    let seen = calls.lock().unwrap().clone();
    assert!(seen
        .iter()
        .any(|call| call.starts_with("PUT /api/v1/sync/resources/proxy/px-own")));
    assert!(seen
        .iter()
        .any(|call| call.starts_with("PUT /api/v1/sync/profiles/p-own")));
    assert!(seen
        .iter()
        .any(|call| call.starts_with("PUT /api/v1/sync/profiles/p-own/snapshot")));
    assert!(!seen
        .iter()
        .any(|call| call.contains("/api/v1/sync/resources/extension/")));
    let (extension_ids, group, stored_key) = ctx
        .read(|s| {
            Ok((
                s.profiles[0].extension_ids.clone(),
                s.profiles[0].group.clone(),
                s.team.vault_key_base64.clone(),
            ))
        })
        .unwrap();
    assert!(extension_ids.is_empty());
    assert_eq!(group, "team-a");
    assert_eq!(stored_key, key);

    srv.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn operator_shares_other_profile_snapshot_only_without_metadata_upsert() {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_srv = calls.clone();
    let profiles_body = r#"{"profiles":[{"profileId":"p-other","group":"team-a","revision":1,"encryptedMetadata":"","snapshotRevision":0,"snapshotSize":0,"updatedAt":"t","updatedBy":"owner-id","createdBy":"owner-id"}]}"#;
    let (origin, srv) = spawn_mock_http(move |method, path| {
        calls_srv.lock().unwrap().push(format!("{method} {path}"));
        if method == "GET" && path == "/api/v1/sync/resources" {
            (200, r#"{"resources":[]}"#.to_string())
        } else if method == "GET" && path == "/api/v1/sync/profiles" {
            (200, profiles_body.to_string())
        } else if method == "POST" && path == "/api/v1/profiles/p-other/lock" {
            (
                200,
                r#"{"leaseId":"lease-other","profileId":"p-other","holderUserId":"op-id","holderUsername":"op","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-other/snapshot") {
            (200, r#"{"snapshotRevision":1}"#.to_string())
        } else if method == "DELETE" && path == "/api/v1/profiles/p-other/lock" {
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "GET" && path == "/api/v1/locks" {
            (200, r#"{"locks":[]}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let mut profile = test_profile("p-other");
    profile.group = "local-group".to_string();
    profile.proxy_id = None;
    profile.extension_ids.clear();
    let state = crate::models::PersistedState {
        profiles: vec![profile],
        groups: vec!["local-group".to_string()],
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "op".to_string(),
            user_id: "op-id".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["team-a".to_string()],
            session_token: "tok-op".to_string(),
            vault_key_base64: generate_vault_key(),
            vault_key_server_url: origin.clone(),
            device_name: "pc".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("operator-other-share", state);
    let session_dir = dir.join("profiles/p-other/Default");
    fs::create_dir_all(&session_dir).unwrap();
    write_cookie_database(&session_dir.join("Cookies"), "other-cookie");

    let res = team_share_profiles_in(&ctx, vec!["p-other".to_string()], Some("team-a".to_string()))
        .await
        .expect("snapshot-only path should complete");
    assert_eq!(res.profiles_shared, 1);
    assert!(res.errors.is_empty(), "unexpected errors: {:?}", res.errors);
    assert!(res
        .skipped
        .iter()
        .any(|entry| entry.contains("未修改他人环境配置")));
    let seen = calls.lock().unwrap().clone();
    assert!(!seen
        .iter()
        .any(|call| call == "PUT /api/v1/sync/profiles/p-other"));
    assert!(seen
        .iter()
        .any(|call| call.starts_with("PUT /api/v1/sync/profiles/p-other/snapshot")));
    let group = ctx
        .read(|s| Ok(s.profiles[0].group.clone()))
        .unwrap();
    assert_eq!(group, "local-group");

    srv.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn operator_without_vault_key_cannot_share_or_generate_key() {
    let state = crate::models::PersistedState {
        profiles: vec![test_profile("p-nokey")],
        groups: vec!["team-a".to_string()],
        team: TeamConfig {
            enabled: true,
            server_url: "http://127.0.0.1:9".to_string(),
            username: "op".to_string(),
            user_id: "op-id".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["team-a".to_string()],
            session_token: "tok-op".to_string(),
            vault_key_base64: String::new(),
            vault_key_server_url: String::new(),
            device_name: "pc".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("operator-no-key", state);
    let error = team_share_profiles_in(&ctx, vec!["p-nokey".to_string()], None)
        .await
        .expect_err("operator without vault key must fail");
    assert!(error.contains("vault_key_missing"), "error: {error}");
    assert!(error.contains("Owner/Admin"), "error: {error}");
    let (key, key_server) = ctx
        .read(|s| Ok((s.team.vault_key_base64.clone(), s.team.vault_key_server_url.clone())))
        .unwrap();
    assert!(key.is_empty());
    assert!(key_server.is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn operator_group_restrictions_fail_closed_before_http() {
    let base_state = |allowed_groups: Vec<String>| crate::models::PersistedState {
        profiles: vec![test_profile("p-group")],
        groups: vec!["team-a".to_string(), "team-b".to_string()],
        team: TeamConfig {
            enabled: true,
            server_url: "http://127.0.0.1:9".to_string(),
            username: "op".to_string(),
            user_id: "op-id".to_string(),
            role: "operator".to_string(),
            allowed_groups,
            session_token: "tok-op".to_string(),
            vault_key_base64: generate_vault_key(),
            vault_key_server_url: "http://127.0.0.1:9".to_string(),
            device_name: "pc".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx(
        "operator-group-denied",
        base_state(vec!["team-a".to_string()]),
    );
    let error = team_share_profiles_in(&ctx, vec!["p-group".to_string()], Some("team-b".to_string()))
        .await
        .expect_err("unauthorized group must fail");
    assert!(error.contains("group_not_allowed"), "error: {error}");
    let _ = fs::remove_dir_all(dir);

    let (dir, ctx) = make_test_ctx("operator-no-group", base_state(vec![]));
    let error = team_share_profiles_in(&ctx, vec!["p-group".to_string()], None)
        .await
        .expect_err("empty allowed groups must fail");
    assert!(error.contains("group_not_allowed"), "error: {error}");
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn operator_resource_publish_rejects_others_and_extensions() {
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_srv = calls.clone();
    let (origin, srv) = spawn_mock_http(move |method, path| {
        calls_srv.lock().unwrap().push(format!("{method} {path}"));
        if method == "GET" && path == "/api/v1/sync/resources" {
            (
                200,
                r#"{"resources":[{"kind":"proxy","resourceId":"px-admin","group":"team-a","revision":1,"createdBy":"admin-id","updatedBy":"admin","updatedAt":"t"}]}"#.to_string(),
            )
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let state = crate::models::PersistedState {
        groups: vec!["team-a".to_string()],
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "op".to_string(),
            user_id: "op-id".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["team-a".to_string()],
            session_token: "tok-op".to_string(),
            vault_key_base64: generate_vault_key(),
            vault_key_server_url: origin.clone(),
            device_name: "pc".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("operator-resource-guard", state);
    let cfg = config(&ctx).unwrap();
    let client = http_for_cfg(&cfg, 5).unwrap();
    let error = super::resources::publish_scoped_resource(
        &ctx,
        &cfg,
        &client,
        super::resources::ResourceKind::Proxy,
        "px-admin",
        "team-a",
    )
    .await
    .expect_err("operator must not overwrite admin resource");
    assert!(error.contains("resource_not_owned"), "error: {error}");
    let error = super::resources::publish_scoped_resource(
        &ctx,
        &cfg,
        &client,
        super::resources::ResourceKind::Extension,
        "ext-new",
        "team-a",
    )
    .await
    .expect_err("operator must not publish extensions");
    assert!(error.contains("resource_kind_forbidden"), "error: {error}");
    let seen = calls.lock().unwrap().clone();
    assert!(!seen.iter().any(|call| call.starts_with("PUT ")));

    srv.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn local_and_tailscale_targets_bypass_system_proxy() {
    for url in [
        "http://localhost:18900",
        "http://LOCALHOST.:18900",
        "http://127.0.0.1:18900/health",
        "http://192.168.1.104:18900",
        "http://10.0.0.5:18900",
        "http://172.16.3.4:18900",
        "http://169.254.10.20:18900",
        "http://100.64.0.7:18900",
        "http://100.127.255.254:18900",
        "http://[::1]:18900",
        "http://[::ffff:192.168.1.10]:18900",
        "http://[fd7a:115c:a1e0::1]:18900",
        "http://[fe80::1]:18900",
    ] {
        assert!(should_bypass_proxy(url), "expected direct connection for {url}");
    }
}

#[test]
fn public_domains_keep_system_proxy_and_env_can_override() {
    for url in [
        "https://team.example.com",
        "http://203.0.113.9:18900",
        "http://100.63.255.255:18900",
        "http://100.128.0.1:18900",
        "http://172.32.0.1:18900",
        "http://localhost.example.com:18900",
        "http://127.0.0.1:not-a-port",
    ] {
        assert!(!should_bypass_proxy(url), "expected proxied connection for {url}");
    }

    assert!(!bypasses_proxy_with("http://127.0.0.1:18900", Some("1")));
    assert!(!bypasses_proxy_with("http://127.0.0.1:18900", Some(" TRUE ")));
    assert!(bypasses_proxy_with("https://team.example.com", Some("0")));
    assert!(bypasses_proxy_with("https://team.example.com", Some("no")));
    // 无法识别的取值不强行覆盖，回退到按目标地址自动判断（公网域名走系统代理）。
    assert!(!bypasses_proxy_with("https://team.example.com", Some("unknown")));
    assert!(bypasses_proxy_with("http://192.168.1.10:18900", Some("unknown")));
    assert!(!bypasses_proxy_with("https://team.example.com", None));
}

#[test]
fn logout_reset_clears_runtime_caches() {
    let runtime = TeamRuntime::default();
    {
        let mut inner = runtime.inner.lock().unwrap();
        inner.health = Some(Health { version: "0.1.0".to_string(), bootstrapped: true });
        inner.locks.push(Lease::default());
        inner.profiles.push(ProfileMeta::default());
        inner.last_error = Some("旧错误".to_string());
        inner.leases.insert("p1".to_string(), "old-lease".to_string());
    }
    runtime.reset();
    let snapshot = runtime.snapshot();
    assert!(snapshot.health.is_none());
    assert!(snapshot.locks.is_empty());
    assert!(snapshot.profiles.is_empty());
    assert!(snapshot.last_error.is_none());
    assert!(runtime.lease_for("p1").is_none());
}

#[test]
fn whitelist_includes_history_bookmarks_and_extension_settings() {
    for allowed in [
        "Default/History",
        "Default/History-journal",
        "Default/History-wal",
        "Default/Bookmarks",
        "Default/Bookmarks.bak",
        "Default/Visited Links",
        "Default/Network/Cookies",
        "Default/Network/Cookies-wal",
        "Default/Extension State/000003.log",
        "Default/Local Extension Settings/ext1/000001.ldb",
        "Default/Sync Extension Settings/ext1/000001.ldb",
    ] {
        assert!(allowed_session_path(allowed), "expected allowed: {allowed}");
    }
    for excluded in [
        "Default/Web Data",
        "Default/Web Data-journal",
        "Default/Login Data",
        "Default/Login Data-wal",
        "Default/Login Data For Account",
    ] {
        assert!(!allowed_session_path(excluded), "must exclude: {excluded}");
    }
    assert!(!allowed_session_path("Default/Cache/data_0"));
    assert!(!allowed_session_path("Default/Code Cache/js/1"));
}

#[test]
fn invite_code_parses_from_wechat_message_text() {
    let key = generate_vault_key();
    let code = encode_invite_code(&InvitePayload {
        server_url: "http://100.64.0.12:18900".to_string(),
        username: "op1".to_string(),
        password: "pw-secret-123".to_string(),
        vault_key: key.clone(),
    })
    .expect("encode invite");

    let wechat_msg = format!(
        "【Xiya Browser 团队接入邀请】\n服务器：http://100.64.0.12:18900\n账号：op1\n接入码：{code}  \n请粘贴到客户端！"
    );
    let parsed = parse_invite_code(&wechat_msg).expect("parse invite from wechat text");
    assert_eq!(parsed.server_url, "http://100.64.0.12:18900");
    assert_eq!(parsed.username, "op1");
    assert_eq!(parsed.password, "pw-secret-123");
    assert_eq!(parsed.vault_key, key);

    assert!(parse_invite_code("没有接入码的普通消息").is_err());
    assert!(parse_invite_code("xiya-team://v1/!!!").is_err());
}

#[test]
fn header_percent_encoding_preserves_utf8_device_names() {
    assert_eq!(
        percent_encode_header("张三的电脑"),
        "%E5%BC%A0%E4%B8%89%E7%9A%84%E7%94%B5%E8%84%91"
    );
    assert_eq!(percent_encode_header("Office-PC_01"), "Office-PC_01");
}

#[test]
fn dirty_metadata_flag_survives_state_reload() {
    let (_dir, ctx) = make_test_ctx("dirty-reload", Default::default());
    persist_metadata_dirty(&ctx, "prof-keep");
    let loaded = crate::storage::load_state(&ctx.data_dir).expect("reload state");
    assert!(loaded.team.dirty_profile_ids.iter().any(|id| id == "prof-keep"));
    let runtime = TeamRuntime::default();
    runtime.hydrate_dirty_profiles(&loaded.team.dirty_profile_ids);
    assert!(runtime.is_metadata_dirty("prof-keep"));
    persist_metadata_clean(&ctx, "prof-keep");
    let cleared = crate::storage::load_state(&ctx.data_dir).expect("reload after share");
    assert!(!cleared.team.dirty_profile_ids.iter().any(|id| id == "prof-keep"));
    let _ = fs::remove_dir_all(&ctx.data_dir);
}

fn make_test_ctx(tag: &str, mut state: crate::models::PersistedState) -> (PathBuf, AppContext) {
    let dir = temp_dir(tag);
    if state.groups.is_empty() {
        state.groups = vec!["default".to_string()];
    }
    let ctx = AppContext {
        data_dir: dir.clone(),
        persisted: Arc::new(Mutex::new(Ok(state))),
        sessions: Default::default(),
        profile_lifecycle: Default::default(),
        local_api: Default::default(),
        remote_console: Default::default(),
        relay: Default::default(),
        local_team_server: Default::default(),
        team: Default::default(),
    };
    (dir, ctx)
}

async fn spawn_mock_http(
    handler: impl Fn(String, String) -> (u16, String) + Send + Sync + 'static,
) -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("mock addr");
    let handler = Arc::new(handler);
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                while let Ok(n) = stream.read(&mut tmp).await {
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        break;
                    }
                }
                let Some(hend) = header_end else {
                    return;
                };
                let head = String::from_utf8_lossy(&buf[..hend]);
                let mut lines = head.lines();
                let first = lines.next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("GET").to_string();
                let path = parts.next().unwrap_or("/").to_string();
                let content_length: usize = lines
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            v.trim().parse::<usize>().ok()
                        } else {
                            None
                        }
                    })
                    .unwrap_or(0);
                while buf.len() < hend + content_length {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        break;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let (status, body) = handler(method, path);
                let reason = match status {
                    200 => "OK",
                    401 => "Unauthorized",
                    403 => "Forbidden",
                    413 => "Payload Too Large",
                    _ => "Error",
                };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (format!("http://{addr}"), handle)
}

fn encrypted_snapshot_revision_body(
    key_base64: &str,
    profile_id: &str,
    revision: u64,
    cookie: &[u8],
) -> String {
    let source = temp_dir("snapshot-source");
    fs::create_dir_all(source.join("Default/Network")).unwrap();
    write_cookie_database(
        &source.join("Default/Network/Cookies"),
        std::str::from_utf8(cookie).unwrap(),
    );
    let (payload, _) = pack_session(&source).unwrap();
    let key = decode_key(key_base64).unwrap();
    let envelope = encrypt_payload(&key, &snapshot_aad(profile_id, revision), &payload).unwrap();
    let _ = fs::remove_dir_all(source);
    serde_json::to_string(&envelope).unwrap()
}

#[tokio::test]
async fn refresh_self_updates_promoted_role_and_clears_disabled_or_401() {
    let mode = Arc::new(Mutex::new("promote"));
    let mode_srv = mode.clone();
    let (origin, srv) = spawn_mock_http(move |_method, path| {
        if path.starts_with("/api/v1/auth/me") {
            let current = *mode_srv.lock().unwrap();
            match current {
                "promote" => (
                    200,
                    r#"{"id":"u1","username":"op1","role":"admin","allowedGroups":["*"],"disabled":false,"createdAt":"2026-01-01T00:00:00Z"}"#.to_string(),
                ),
                "disabled" => (
                    200,
                    r#"{"id":"u1","username":"op1","role":"admin","allowedGroups":["*"],"disabled":true,"createdAt":"2026-01-01T00:00:00Z"}"#.to_string(),
                ),
                _ => (
                    401,
                    r#"{"error":{"code":"unauthorized","message":"token expired"}}"#.to_string(),
                ),
            }
        } else {
            (404, "{}".to_string())
        }
    })
    .await;

    let state = crate::models::PersistedState {
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "op1".to_string(),
            user_id: "u1".to_string(),
            role: "operator".to_string(),
            allowed_groups: vec!["g1".to_string()],
            session_token: "tok-1".to_string(),
            vault_key_base64: generate_vault_key(),
            vault_key_server_url: origin.clone(),
            device_name: "pc-1".to_string(),
            dirty_profile_ids: Vec::new(),
            applied_profile_metadata: Vec::new(),
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("refresh-role", state);

    // Operator was promoted to admin on server: async guards revalidate immediately.
    ensure_proxy_manage_allowed_async(&ctx)
        .await
        .expect("promoted operator should manage proxy immediately");
    ensure_cookie_export_allowed_async(&ctx)
        .await
        .expect("promoted operator should export cookies immediately");
    let cfg = config(&ctx).unwrap();
    assert_eq!(cfg.role, "admin");
    assert_eq!(cfg.allowed_groups, vec!["*".to_string()]);
    assert!(ctx
        .team
        .snapshot()
        .events
        .iter()
        .any(|e| e.contains("团队权限已同步更新：admin")));

    // Disabled user clears session cleanly.
    *mode.lock().unwrap() = "disabled";
    let cfg = refresh_self_from_server(&ctx).await.unwrap();
    assert!(!cfg.enabled);
    assert!(cfg.session_token.is_empty());
    assert!(ctx
        .team
        .snapshot()
        .events
        .iter()
        .any(|e| e.contains("当前成员账号已被停用")));

    // Re-enable locally and simulate 401 unauthorized.
    ctx.change(|s| {
        s.team.enabled = true;
        s.team.session_token = "tok-2".to_string();
        s.team.role = "admin".to_string();
        Ok(())
    })
    .unwrap();
    *mode.lock().unwrap() = "401";
    let cfg = refresh_self_from_server(&ctx).await.unwrap();
    assert!(!cfg.enabled);
    assert!(cfg.session_token.is_empty());

    srv.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn collect_applicable_extension_ids_skips_missing_manifest() {
    let dir = temp_dir("ext-manifest");
    let valid_dir = dir.join("valid-ext");
    fs::create_dir_all(&valid_dir).unwrap();
    fs::write(valid_dir.join("manifest.json"), b"{}").unwrap();
    let missing_dir = dir.join("missing-ext");

    let profile = test_profile("p-ext");
    let extensions = vec![
        crate::models::ExtensionItem {
            id: "ext-ok".to_string(),
            name: "ValidExt".to_string(),
            version: "1.0".to_string(),
            description: String::new(),
            path: valid_dir.to_string_lossy().into_owned(),
            scope: "ALL".to_string(),
            enabled: true,
        },
        crate::models::ExtensionItem {
            id: "ext-missing".to_string(),
            name: "MissingExt".to_string(),
            version: "1.0".to_string(),
            description: String::new(),
            path: missing_dir.to_string_lossy().into_owned(),
            scope: "ALL".to_string(),
            enabled: true,
        },
    ];

    let (ids, warnings) = collect_applicable_extension_ids(&profile, "default", &extensions);
    assert_eq!(ids, vec!["ext-ok".to_string()]);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("MissingExt"));
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn team_share_profiles_continues_on_extension_and_snapshot_413_and_releases_lock() {
    let lock_released = Arc::new(Mutex::new(false));
    let lock_released_srv = lock_released.clone();
    let (origin, srv) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/resources" {
            (200, r#"{"resources":[]}"#.to_string())
        } else if method == "PUT" && path.starts_with("/api/v1/sync/resources/extension/") {
            (413, "413 Request Entity Too Large".to_string())
        } else if method == "GET" && path == "/api/v1/sync/profiles" {
            (200, r#"{"profiles":[]}"#.to_string())
        } else if method == "PUT" && path == "/api/v1/sync/profiles/p-413" {
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "POST" && path == "/api/v1/profiles/p-413/lock" {
            (
                200,
                r#"{"leaseId":"lease-413","profileId":"p-413","holderUserId":"u1","holderUsername":"owner","deviceName":"pc-1","acquiredAt":"2026-01-01T00:00:00Z","expiresAt":"2026-01-01T00:05:00Z"}"#.to_string(),
            )
        } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-413/snapshot") {
            (413, "413 Request Entity Too Large".to_string())
        } else if method == "DELETE" && path == "/api/v1/profiles/p-413/lock" {
            *lock_released_srv.lock().unwrap() = true;
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "GET" && path == "/api/v1/locks" {
            (200, r#"{"locks":[]}"#.to_string())
        } else {
            (200, "{}".to_string())
        }
    })
    .await;

    let mut profile = test_profile("p-413");
    profile.proxy_id = None;
    profile.group = String::new();
    let state = crate::models::PersistedState {
        profiles: vec![profile],
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            allowed_groups: vec!["*".to_string()],
            session_token: "tok-owner".to_string(),
            vault_key_base64: generate_vault_key(),
            vault_key_server_url: origin.clone(),
            device_name: "pc-1".to_string(),
            dirty_profile_ids: Vec::new(),
            applied_profile_metadata: Vec::new(),
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("share-413", state);
    let ext_dir = dir.join("ext-big");
    fs::create_dir_all(&ext_dir).unwrap();
    fs::write(
        ext_dir.join("manifest.json"),
        br#"{"manifest_version":3,"name":"BigExt","version":"1.0"}"#,
    )
    .unwrap();
    let session_default = dir.join("profiles/p-413/Default");
    fs::create_dir_all(&session_default).unwrap();
    write_cookie_database(&session_default.join("Cookies"), "cookie-bytes");

    ctx.change(|s| {
        s.extensions.push(crate::models::ExtensionItem {
            id: "ext-big".to_string(),
            name: "BigExt".to_string(),
            version: "1.0".to_string(),
            description: String::new(),
            path: ext_dir.to_string_lossy().into_owned(),
            scope: "ALL".to_string(),
            enabled: true,
        });
        Ok(())
    })
    .unwrap();

    let res = team_share_profiles_in(&ctx, vec!["p-413".to_string()], None)
        .await
        .expect("share should still complete with warnings");
    assert_eq!(res.profiles_shared, 1);
    assert!(res
        .errors
        .iter()
        .any(|e| e.contains("依赖扩展发布失败") && e.contains("client_max_body_size 128m;")));
    assert!(res
        .errors
        .iter()
        .any(|e| e.contains("会话快照上传失败") && e.contains("client_max_body_size 128m;")));
    assert!(*lock_released.lock().unwrap(), "lease must be released on snapshot failure");
    assert!(ctx.team.lease_for("p-413").is_none());

    srv.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn merge_remote_metadata_reports_vault_key_diagnostics() {
    let key = test_key();
    let remote = test_profile("remote-diag");
    let meta = ProfileMeta {
        profile_id: "remote-diag".to_string(),
        group: "default".to_string(),
        revision: 1,
        encrypted_metadata: profile_metadata_envelope(&key, &remote, 1).unwrap(),
        snapshot_revision: 0,
        snapshot_size: 0,
        updated_at: String::new(),
        updated_by: "owner".to_string(),
        created_by: "owner".to_string(),
        active_lock: None,
    };
    let (dir, ctx) = make_test_ctx("merge-diag", Default::default());
    let running = HashSet::new();

    let missing_key_cfg = TeamConfig {
        enabled: true,
        server_url: "http://127.0.0.1:18900".to_string(),
        session_token: "tok".to_string(),
        vault_key_base64: String::new(),
        ..Default::default()
    };
    let (count, diags) =
        merge_remote_metadata(&ctx, &missing_key_cfg, std::slice::from_ref(&meta), &running);
    assert_eq!(count, 0);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].contains("Team Vault Key"));

    let wrong_key_cfg = TeamConfig {
        vault_key_base64: generate_vault_key(),
        ..missing_key_cfg
    };
    let (count, diags) = merge_remote_metadata(&ctx, &wrong_key_cfg, &[meta], &running);
    assert_eq!(count, 0);
    assert_eq!(diags.len(), 1);
    assert!(diags[0].contains("Vault Key 不一致"));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn unpack_restores_backup_when_the_archive_is_invalid() {
    let target = temp_dir("unpack-crash");
    let cookies = target.join("Default/Cookies");
    fs::create_dir_all(cookies.parent().unwrap()).unwrap();
    fs::write(&cookies, b"original-cookies").unwrap();
    let backup = target.join(format!(
        "{}/Default/Cookies",
        session_pack::UNPACK_BACKUP_DIR
    ));
    fs::create_dir_all(backup.parent().unwrap()).unwrap();
    fs::rename(&cookies, &backup).unwrap();
    assert!(!cookies.exists());
    let error = unpack_session(&target, b"not-a-gzip").expect_err("invalid archive");
    assert!(
        cookies.is_file(),
        "interrupted unpack should restore cookies, err={error}"
    );
    assert_eq!(fs::read(&cookies).unwrap(), b"original-cookies");
    assert!(!target.join(session_pack::UNPACK_BACKUP_DIR).exists());
    assert!(!target.join(session_pack::UNPACK_STAGE_DIR).exists());
    let _ = fs::remove_dir_all(target);
}

#[test]
fn unpack_commit_leaves_no_stage_or_backup() {
    let source = temp_dir("unpack-clean-src");
    fs::create_dir_all(source.join("Default")).unwrap();
    write_cookie_database(&source.join("Default/Cookies"), "fresh-cookies");
    let (bytes, _) = pack_session(&source).unwrap();
    let target = temp_dir("unpack-clean-dst");
    fs::create_dir_all(target.join("Default")).unwrap();
    fs::write(target.join("Default/Cookies"), b"stale-cookies").unwrap();
    unpack_session(&target, &bytes).unwrap();
    assert_eq!(
        read_cookie_database(&target.join("Default/Cookies")),
        "fresh-cookies"
    );
    assert!(!target.join(session_pack::UNPACK_BACKUP_DIR).exists());
    assert!(!target.join(session_pack::UNPACK_STAGE_DIR).exists());
    assert!(!target.join(session_pack::UNPACK_COMMITTED).exists());
    let _ = fs::remove_dir_all(source);
    let _ = fs::remove_dir_all(target);
}

#[test]
fn merge_preserves_runtime_fields_and_skips_dirty_local_edits() {
    let key = test_key();
    let mut remote = test_profile("prof-merge");
    remote.name = "云端名称".to_string();
    remote.runtime_min = 1;
    remote.sessions = 1;
    remote.recent_events = vec!["cloud".to_string()];
    let meta = ProfileMeta {
        profile_id: "prof-merge".to_string(),
        group: "team-a".to_string(),
        revision: 2,
        encrypted_metadata: profile_metadata_envelope(&key, &remote, 2).unwrap(),
        snapshot_revision: 3,
        snapshot_size: 0,
        updated_at: String::new(),
        updated_by: "owner".to_string(),
        created_by: "owner".to_string(),
        active_lock: None,
    };
    let mut local = test_profile("prof-merge");
    local.name = "本地未共享".to_string();
    local.runtime_min = 40;
    local.sessions = 9;
    local.recent_events = vec!["local-event".to_string()];
    let (dir, ctx) = make_test_ctx(
        "merge-dirty",
        crate::models::PersistedState {
            profiles: vec![local],
            team: TeamConfig {
                enabled: true,
                server_url: "http://127.0.0.1:18900".to_string(),
                session_token: "tok".to_string(),
                vault_key_base64: base64::engine::general_purpose::STANDARD.encode(key),
                ..TeamConfig::default()
            },
            ..Default::default()
        },
    );
    ctx.team.mark_metadata_dirty("prof-merge");
    let running = HashSet::new();
    let cfg = config(&ctx).unwrap();
    let (count, diags) = merge_remote_metadata(&ctx, &cfg, &[meta.clone()], &running);
    assert_eq!(count, 0);
    assert!(diags.iter().any(|item| item.contains("尚未共享")));
    let kept = ctx
        .read(|state| {
            Ok(state
                .profiles
                .iter()
                .find(|profile| profile.id == "prof-merge")
                .cloned()
                .unwrap())
        })
        .unwrap();
    assert_eq!(kept.name, "本地未共享");
    assert_eq!(kept.runtime_min, 40);

    ctx.team.clear_metadata_dirty("prof-merge");
    let (count, _) = merge_remote_metadata(&ctx, &cfg, &[meta], &running);
    assert_eq!(count, 1);
    let merged = ctx
        .read(|state| {
            Ok(state
                .profiles
                .iter()
                .find(|profile| profile.id == "prof-merge")
                .cloned()
                .unwrap())
        })
        .unwrap();
    assert_eq!(merged.name, "云端名称");
    assert_eq!(merged.runtime_min, 40);
    assert_eq!(merged.sessions, 9);
    assert_eq!(merged.recent_events, vec!["local-event".to_string()]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn heartbeat_failure_keeps_the_lease_classification() {
    assert_eq!(
        classify_heartbeat_http(204, ""),
        Ok(())
    );
    assert_eq!(
        classify_heartbeat_http(503, "unavailable"),
        Err(HeartbeatFailure::Transient)
    );
    assert_eq!(
        classify_heartbeat_http(
            409,
            r#"{"error":{"code":"lock_lost","message":"独占锁已失效，请重新获取"}}"#
        ),
        Err(HeartbeatFailure::LeaseLost)
    );
    assert_eq!(
        classify_heartbeat_http(
            409,
            r#"{"error":{"code":"revision_conflict","message":"版本冲突"}}"#
        ),
        Err(HeartbeatFailure::LeaseLost)
    );
    let conflict = TeamRequestError::from_http(
        409,
        r#"{"error":{"code":"revision_conflict","message":"独占锁已失效 lock_lost"}}"#,
    );
    assert!(conflict.is_revision_conflict());
    assert!(!conflict.is_lease_lost());
    let lost = TeamRequestError::from_http(
        409,
        r#"{"error":{"code":"lock_lost","message":"版本冲突 revision_conflict"}}"#,
    );
    assert!(lost.is_lease_lost());
    assert!(!lost.is_revision_conflict());
}

#[tokio::test]
async fn revision_conflict_preserves_local_snapshot_without_retry() {
    let calls = Arc::new(Mutex::new(0u32));
    let calls_srv = calls.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "PUT" && path.contains("/snapshot") {
            assert!(path.contains("expectedRevision=1"), "must use local base: {path}");
            let mut count = calls_srv.lock().unwrap();
            *count += 1;
            if *count == 1 {
                (
                    409,
                    r#"{"error":{"code":"revision_conflict","message":"版本冲突"}}"#.to_string(),
                )
            } else {
                (200, r#"{"ok":true}"#.to_string())
            }
        } else if method == "GET" && path.starts_with("/api/v1/sync/profiles") {
            (
                200,
                r#"{"profiles":[{"profileId":"prof-retry","group":"default","revision":1,"snapshotRevision":4,"snapshotSize":1,"updatedAt":"2026-01-01T00:00:00Z","updatedBy":"owner"}]}"#.to_string(),
            )
        } else {
            (200, "{}".to_string())
        }
    })
    .await;
    let key = generate_vault_key();
    let mut profile = test_profile("prof-retry");
    profile.id = "prof-retry".to_string();
    let (dir, ctx) = make_test_ctx(
        "retry-409",
        crate::models::PersistedState {
            profiles: vec![profile.clone()],
            team: TeamConfig {
                enabled: true,
                server_url: origin.clone(),
                username: "owner".to_string(),
                user_id: "u1".to_string(),
                role: "owner".to_string(),
                session_token: "tok".to_string(),
                vault_key_base64: key,
                device_name: "pc-1".to_string(),
                ..TeamConfig::default()
            },
            ..Default::default()
        },
    );
    let session = dir.join("profiles/prof-retry/Default");
    fs::create_dir_all(&session).unwrap();
    write_cookie_database(&session.join("Cookies"), "retry-cookie");
    ctx.team.upsert_profile(ProfileMeta {
        profile_id: "prof-retry".to_string(),
        group: "default".to_string(),
        revision: 1,
        encrypted_metadata: String::new(),
        snapshot_revision: 4,
        snapshot_size: 1,
        updated_at: String::new(),
        updated_by: "owner".to_string(),
        created_by: "owner".to_string(),
        active_lock: None,
    });
    let cfg = config(&ctx).unwrap();
    let client = http_for_cfg(&cfg, 5).unwrap();
    record_applied_snapshot(&dir.join("profiles/prof-retry"), 1);
    let error = push_profile_snapshot_with_lease_retry(
        &ctx,
        &client,
        &cfg,
        &profile,
        "lease-retry",
    )
    .await
    .expect_err("revision conflict must not retry");
    assert!(error.to_string().contains("版本冲突"));
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(
        read_cookie_database(&session.join("Cookies")),
        "retry-cookie"
    );
    assert_eq!(
        snapshot::applied_snapshot_revision(&dir.join("profiles/prof-retry")),
        Some(1)
    );
    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cleanup_keeps_cookie_and_applied_revision_when_cleared_marker_cannot_be_written() {
    let dir = temp_dir("snapshot-clear-marker-failure");
    let session = dir.join("profiles").join("p-blocked");
    let cookie = session.join("Default/Network/Cookies");
    fs::create_dir_all(cookie.parent().unwrap()).unwrap();
    fs::write(&cookie, b"keep-cookie").unwrap();
    record_applied_snapshot(&session, 4);

    let cleared = snapshot::snapshot_cleared_path(&session);
    fs::create_dir_all(&cleared).unwrap();
    fs::write(cleared.join("blocker"), b"exists").unwrap();

    let error = crate::launcher::cleanup_profile_on_close(&session)
        .expect_err("a failed cleared marker must abort before deleting session files");
    assert!(error.contains("标记本地会话已清除失败"));
    assert!(error.contains("未删除任何会话文件"));
    assert!(error.contains("写入会话清除标记失败"));
    assert_eq!(fs::read(&cookie).unwrap(), b"keep-cookie");
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(4));

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn applied_snapshot_revision_survives_cleanup_without_matching_cleared_session() {
    let dir = temp_dir("snapshot-revision");
    let session = dir.join("profiles").join("p1");
    fs::create_dir_all(session.join("Default")).unwrap();
    fs::write(session.join("Default").join("Cookies"), b"cookies").unwrap();
    assert_eq!(snapshot::applied_snapshot_revision(&session), None);
    assert!(!snapshot::local_snapshot_matches(&session, 4));
    record_applied_snapshot(&session, 4);
    assert!(snapshot::local_snapshot_matches(&session, 4));
    assert!(!snapshot::local_snapshot_matches(&session, 5));
    snapshot::mark_snapshot_pending(&session);
    assert!(snapshot::has_pending_snapshot(&session));
    snapshot::clear_snapshot_pending(&session);
    crate::launcher::cleanup_profile_on_close(&session).unwrap();
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(4));
    assert!(snapshot::is_snapshot_cleared(&session));
    assert!(!snapshot::local_snapshot_matches(&session, 4));
    assert!(!session.join("Default").join("Cookies").exists());
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_launch_skips_download_for_current_revision_and_pending_marker() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let downloads = Arc::new(AtomicUsize::new(0));
    let seen = downloads.clone();
    let (origin, server) = spawn_mock_http(move |_method, path| {
        if path.contains("/snapshot") {
            seen.fetch_add(1, Ordering::SeqCst);
            return (500, "snapshot should not be downloaded".into());
        }
        if path.contains("/lock") {
            return (
                200,
                r#"{"leaseId":"lease-1","profileId":"p-skip","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.into(),
            );
        }
        if path.contains("/sync/profiles") {
            return (
                200,
                r#"{"profiles":[{"profileId":"p-skip","group":"default","revision":2,"encryptedMetadata":"","snapshotRevision":4,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;
    let profile = test_profile("p-skip");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin.clone(),
            username: "owner".into(),
            user_id: "u1".into(),
            role: "owner".into(),
            session_token: "tok".into(),
            vault_key_base64: "present".into(),
            device_name: "pc".into(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("skip-snapshot", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(&session).unwrap();
    record_applied_snapshot(&session, 4);
    let lease = prepare_launch(&ctx, &profile).await.expect("same revision skips download");
    assert!(lease.is_some());
    assert_eq!(downloads.load(Ordering::SeqCst), 0);

    snapshot::mark_snapshot_pending(&session);
    record_applied_snapshot(&session, 1);
    let error = prepare_launch(&ctx, &profile).await.expect_err("stale pending snapshot must not launch");
    assert!(error.contains("版本冲突"));
    assert!(snapshot::has_pending_snapshot(&session));
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(1));
    assert_eq!(downloads.load(Ordering::SeqCst), 0);
    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_launch_downloads_a_newer_snapshot_revision() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let downloads = Arc::new(AtomicUsize::new(0));
    let seen = downloads.clone();
    let (origin, server) = spawn_mock_http(move |_method, path| {
        if path.contains("/snapshot") {
            seen.fetch_add(1, Ordering::SeqCst);
            return (500, "newer snapshot".into());
        }
        if path.contains("/lock") {
            return (
                200,
                r#"{"leaseId":"lease-2","profileId":"p-new","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.into(),
            );
        }
        if path.contains("/sync/profiles") {
            return (
                200,
                r#"{"profiles":[{"profileId":"p-new","group":"default","revision":2,"encryptedMetadata":"","snapshotRevision":5,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.into(),
            );
        }
        (404, "{}".into())
    })
    .await;
    let profile = test_profile("p-new");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".into(),
            user_id: "u1".into(),
            role: "owner".into(),
            session_token: "tok".into(),
            vault_key_base64: generate_vault_key(),
            device_name: "pc".into(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("newer-snapshot", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(&session).unwrap();
    record_applied_snapshot(&session, 4);
    let error = prepare_launch(&ctx, &profile).await.expect_err("newer revision downloads");
    assert!(error.contains("下载团队快照失败"));
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn reset_keeps_persisted_dirty_profile_ids() {
    let (dir, ctx) = make_test_ctx("dirty-reset", Default::default());
    persist_metadata_dirty(&ctx, "prof-keep");
    ctx.team.reset();
    assert!(ctx.team.is_metadata_dirty("prof-keep"));
    let loaded = crate::storage::load_state(&dir).expect("reload");
    assert!(loaded.team.dirty_profile_ids.iter().any(|id| id == "prof-keep"));
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn release_failure_is_reported_and_stops_heartbeat() {
    let (origin, server) = spawn_mock_http(|method, path| {
        if method == "DELETE" && path == "/api/v1/profiles/p-held/lock" {
            (
                500,
                r#"{"error":{"code":"server_error","message":"release failed"}}"#.to_string(),
            )
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-held");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            session_token: "tok".to_string(),
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("release-failure", state);
    let cfg = config(&ctx).unwrap();
    ctx.team.remember_lease("p-held", "lease-held");
    assert!(ctx.team.try_begin_heartbeat("lease-held"));

    let outcome = lease::release_held_lease(&ctx, &cfg, &profile).await;
    assert!(matches!(outcome, lease::LeaseReleaseOutcome::Failed(_)));
    assert_eq!(ctx.team.lease_for("p-held").as_deref(), Some("lease-held"));
    assert!(!ctx.team.is_heartbeat_active("lease-held"));
    let events = ctx.team.snapshot().events;
    assert!(events.iter().any(|event| {
        event.contains("释放独占锁失败")
            && event.contains("本地租约记录已保留")
            && event.contains("release failed")
    }));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn stale_release_reply_does_not_delete_newer_lease() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let read = stream.read(&mut buf).await.unwrap();
            request.extend_from_slice(&buf[..read]);
            if read == 0 || request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        assert!(String::from_utf8_lossy(&request).starts_with("DELETE "));
        seen_tx.send(()).unwrap();
        reply_rx.await.unwrap();
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .await
            .unwrap();
    });
    let cfg = TeamConfig {
        server_url: format!("http://{addr}"),
        session_token: "tok".to_string(),
        device_name: "pc".to_string(),
        ..TeamConfig::default()
    };
    let (dir, ctx) = make_test_ctx("stale-release", Default::default());
    ctx.team.remember_lease("p-release", "old-lease");
    let client = http_for_cfg(&cfg, 5).unwrap();
    let mut release = Box::pin(lease::release_lease_id(
        &ctx,
        &client,
        &cfg,
        "p-release",
        "old-lease",
    ));
    tokio::select! {
        seen = seen_rx => seen.unwrap(),
        outcome = &mut release => panic!("release finished before reply: {outcome:?}"),
    }
    ctx.team.remember_lease("p-release", "new-lease");
    reply_tx.send(()).unwrap();
    assert_eq!(release.await, lease::LeaseReleaseOutcome::Released);
    assert_eq!(ctx.team.lease_for("p-release").as_deref(), Some("new-lease"));
    server.await.unwrap();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn keep_local_conflict_returns_success_when_upload_warns_about_release() {
    let (origin, server) = spawn_mock_http(|method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-conflict","group":"default","revision":1,"snapshotRevision":3,"snapshotSize":0,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-conflict/lock" {
            (
                200,
                r#"{"leaseId":"lease-old","profileId":"p-conflict","holderUserId":"u1","holderUsername":"operator","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "PUT" && path.starts_with("/api/v1/sync/profiles/p-conflict/snapshot") {
            (200, r#"{"ok":true}"#.to_string())
        } else if method == "DELETE" && path == "/api/v1/profiles/p-conflict/lock" {
            (
                500,
                r#"{"error":{"code":"server_error","message":"release failed"}}"#.to_string(),
            )
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-conflict");
    let state = crate::models::PersistedState {
        profiles: vec![profile],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "operator".to_string(),
            user_id: "u2".to_string(),
            role: "operator".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: generate_vault_key(),
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("conflict-upload-warning", state);
    let session_dir = dir.join("profiles/p-conflict");
    fs::create_dir_all(session_dir.join("Default")).unwrap();
    write_cookie_database(&session_dir.join("Default/Cookies"), "cookie");
    record_applied_snapshot(&session_dir, 2);
    snapshot::mark_snapshot_conflict(&session_dir);

    let message = conflict::resolve_snapshot_conflict(&ctx, "p-conflict", "keep_local")
        .await
        .expect("uploaded snapshot with release warning must still be success");
    assert!(message.contains("释放独占锁失败"));
    assert!(message.contains("release failed"));
    assert_eq!(snapshot::applied_snapshot_revision(&session_dir), Some(4));
    assert!(!snapshot::has_pending_snapshot(&session_dir));
    assert_eq!(ctx.team.lease_for("p-conflict").as_deref(), Some("lease-old"));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}


#[tokio::test]
async fn prepare_launch_pulls_cloud_snapshot_for_markerless_legacy_profile() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let key = generate_vault_key();
    let body = encrypted_snapshot_revision_body(&key, "p-legacy", 3, b"cloud-legacy");
    let downloads = Arc::new(AtomicUsize::new(0));
    let seen = downloads.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-legacy","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":3,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-legacy/lock" {
            (
                200,
                r#"{"leaseId":"lease-legacy","profileId":"p-legacy","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "GET" && path == "/api/v1/sync/profiles/p-legacy/snapshot" {
            seen.fetch_add(1, Ordering::SeqCst);
            (200, body.clone())
        } else if method == "DELETE" && path.contains("/lock") {
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-legacy");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: key,
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("legacy-markerless", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(session.join("Default/Network")).unwrap();
    fs::write(session.join("Default/Network/Cookies"), b"local-legacy").unwrap();
    assert_eq!(snapshot::applied_snapshot_revision(&session), None);
    assert!(!snapshot::local_snapshot_matches(&session, 3));

    let lease = prepare_launch(&ctx, &profile)
        .await
        .expect("markerless legacy profile should pull the cloud snapshot");
    assert!(lease.is_some());
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        read_cookie_database(&session.join("Default/Network/Cookies")),
        "cloud-legacy"
    );
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(3));
    assert!(!snapshot::has_pending_snapshot(&session));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_launch_backs_up_pending_markerless_session_before_pulling_cloud() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let key = generate_vault_key();
    let body = encrypted_snapshot_revision_body(&key, "p-legacy-pending", 5, b"cloud-v5");
    let downloads = Arc::new(AtomicUsize::new(0));
    let seen = downloads.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-legacy-pending","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":5,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-legacy-pending/lock" {
            (
                200,
                r#"{"leaseId":"lease-pending","profileId":"p-legacy-pending","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "GET" && path == "/api/v1/sync/profiles/p-legacy-pending/snapshot" {
            seen.fetch_add(1, Ordering::SeqCst);
            (200, body.clone())
        } else if method == "DELETE" && path.contains("/lock") {
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-legacy-pending");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: key,
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("legacy-pending", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(session.join("Default/Network")).unwrap();
    fs::write(
        session.join("Default/Network/Cookies"),
        b"unsynced-legacy-cookie",
    )
    .unwrap();
    // 非白名单文件：扩展本体与 Local State，拉取成功后必须原地保留。
    fs::create_dir_all(session.join("Default/Extensions/ext-id/1.0")).unwrap();
    fs::write(
        session.join("Default/Extensions/ext-id/1.0/manifest.json"),
        b"{\"name\":\"ext\"}",
    )
    .unwrap();
    fs::write(session.join("Local State"), b"local-state").unwrap();
    snapshot::mark_snapshot_pending(&session);

    let lease = prepare_launch(&ctx, &profile)
        .await
        .expect("legacy pending profile must not remain permanently blocked");
    assert!(lease.is_some());
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        read_cookie_database(&session.join("Default/Network/Cookies")),
        "cloud-v5"
    );
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(5));
    assert!(!snapshot::has_pending_snapshot(&session));
    assert_eq!(
        fs::read(session.join("Default/Extensions/ext-id/1.0/manifest.json")).unwrap(),
        b"{\"name\":\"ext\"}",
        "non-whitelist extension files must stay in place after pulling cloud snapshot"
    );
    assert_eq!(
        fs::read(session.join("Local State")).unwrap(),
        b"local-state",
        "Local State must not be moved away by the legacy backup"
    );

    let backups: Vec<_> = fs::read_dir(dir.join("conflict-backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(
        fs::read(backups[0].join("Default/Network/Cookies")).unwrap(),
        b"unsynced-legacy-cookie"
    );
    assert!(snapshot::has_pending_snapshot(&backups[0]));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_launch_keeps_legacy_pending_session_when_cloud_download_fails() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let key = generate_vault_key();
    let releases = Arc::new(AtomicUsize::new(0));
    let seen_releases = releases.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-legacy-fail","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":5,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-legacy-fail/lock" {
            (
                200,
                r#"{"leaseId":"lease-fail","profileId":"p-legacy-fail","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "GET" && path == "/api/v1/sync/profiles/p-legacy-fail/snapshot" {
            (500, r#"{"error":{"code":"boom","message":"snapshot unavailable"}}"#.to_string())
        } else if method == "DELETE" && path.contains("/lock") {
            seen_releases.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-legacy-fail");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: key,
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("legacy-pending-fail", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(session.join("Default/Network")).unwrap();
    fs::write(
        session.join("Default/Network/Cookies"),
        b"unsynced-legacy-cookie",
    )
    .unwrap();
    fs::create_dir_all(session.join("Default/Extensions/ext-id/1.0")).unwrap();
    fs::write(
        session.join("Default/Extensions/ext-id/1.0/manifest.json"),
        b"{\"name\":\"ext\"}",
    )
    .unwrap();
    fs::write(session.join("Local State"), b"local-state").unwrap();
    snapshot::mark_snapshot_pending(&session);

    let error = prepare_launch(&ctx, &profile)
        .await
        .expect_err("failed cloud download must abort the launch");
    assert!(error.contains("团队快照同步失败"), "unexpected error: {error}");
    assert_eq!(releases.load(Ordering::SeqCst), 1, "lease must be released");
    // 磁盘最终状态：原目录完整保留，可再次启动重试。
    assert_eq!(
        fs::read(session.join("Default/Network/Cookies")).unwrap(),
        b"unsynced-legacy-cookie"
    );
    assert_eq!(
        fs::read(session.join("Default/Extensions/ext-id/1.0/manifest.json")).unwrap(),
        b"{\"name\":\"ext\"}"
    );
    assert_eq!(fs::read(session.join("Local State")).unwrap(), b"local-state");
    assert!(snapshot::has_pending_snapshot(&session));
    assert_eq!(snapshot::applied_snapshot_revision(&session), None);

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn restart_after_clear_on_close_repulls_same_revision_instead_of_conflicting() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let key = generate_vault_key();
    let body = encrypted_snapshot_revision_body(&key, "p-clear-restart", 4, b"cloud-v4");
    let downloads = Arc::new(AtomicUsize::new(0));
    let seen = downloads.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-clear-restart","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":4,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-clear-restart/lock" {
            (
                200,
                r#"{"leaseId":"lease-restart","profileId":"p-clear-restart","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "GET" && path == "/api/v1/sync/profiles/p-clear-restart/snapshot" {
            seen.fetch_add(1, Ordering::SeqCst);
            (200, body.clone())
        } else if method == "DELETE" && path.contains("/lock") {
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-clear-restart");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            vault_key_base64: key,
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("clear-restart", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(session.join("Default/Network")).unwrap();
    fs::write(session.join("Default/Network/Cookies"), b"before-clear").unwrap();
    record_applied_snapshot(&session, 4);
    crate::launcher::cleanup_profile_on_close(&session).unwrap();
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(4));
    assert!(snapshot::is_snapshot_cleared(&session));
    assert!(!snapshot::local_snapshot_matches(&session, 4));

    let lease = prepare_launch(&ctx, &profile)
        .await
        .expect("restart after clear must pull the same revision without a conflict");
    assert!(lease.is_some());
    assert_eq!(downloads.load(Ordering::SeqCst), 1);
    assert_eq!(
        read_cookie_database(&session.join("Default/Network/Cookies")),
        "cloud-v4"
    );
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(4));
    assert!(!snapshot::is_snapshot_cleared(&session));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn cleared_launch_decision_is_fail_closed_without_vault_key() {
    use snapshot::ClearedLaunchDecision::*;
    assert_eq!(snapshot::cleared_launch_decision(false, 5, false), NotCleared);
    assert_eq!(snapshot::cleared_launch_decision(false, 0, false), NotCleared);
    assert_eq!(snapshot::cleared_launch_decision(true, 0, false), FreshSession);
    assert_eq!(snapshot::cleared_launch_decision(true, 0, true), FreshSession);
    assert_eq!(snapshot::cleared_launch_decision(true, 5, true), PullCloud);
    assert_eq!(
        snapshot::cleared_launch_decision(true, 5, false),
        RefuseMissingVault
    );
}

#[test]
fn shared_configuration_does_not_mask_an_active_state_snapshot() {
    assert!(!snapshot::stateful_team_session_required(
        true, true, 0, false, false
    ));
    assert!(snapshot::stateful_team_session_required(
        true, true, 3, false, false
    ));
    assert!(snapshot::stateful_team_session_required(
        true, true, 0, true, false
    ));
    assert!(snapshot::stateful_team_session_required(
        true, true, 0, false, true
    ));
    assert!(!snapshot::stateful_team_session_required(
        true, false, 0, false, false
    ));
}

#[tokio::test]
async fn prepare_launch_refuses_cleared_session_when_vault_key_missing() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let releases = Arc::new(AtomicUsize::new(0));
    let seen_releases = releases.clone();
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-cleared","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":4,"snapshotSize":8,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-cleared/lock" {
            (
                200,
                r#"{"leaseId":"lease-cleared","profileId":"p-cleared","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "DELETE" && path.contains("/lock") {
            seen_releases.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-cleared");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            // 未配置 Vault Key
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("cleared-no-vault", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(session.join("Default/Network")).unwrap();
    record_applied_snapshot(&session, 4);
    snapshot::mark_snapshot_cleared(&session).unwrap();

    let error = prepare_launch(&ctx, &profile)
        .await
        .expect_err("cleared session with cloud snapshot must not launch without vault key");
    assert!(error.contains("Vault Key"), "unexpected error: {error}");
    assert_eq!(releases.load(Ordering::SeqCst), 1, "lease must be released");
    // 磁盘最终状态：标记与基线都保留，空会话没有被放行。
    assert!(snapshot::is_snapshot_cleared(&session));
    assert_eq!(snapshot::applied_snapshot_revision(&session), Some(4));
    assert!(!session.join("Default/Network/Cookies").exists());

    server.abort();
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn prepare_launch_allows_cleared_session_when_cloud_has_no_snapshot() {
    let (origin, server) = spawn_mock_http(move |method, path| {
        if method == "GET" && path == "/api/v1/sync/profiles" {
            (
                200,
                r#"{"profiles":[{"profileId":"p-fresh","group":"default","revision":1,"encryptedMetadata":"","snapshotRevision":0,"snapshotSize":0,"updatedAt":"t","updatedBy":"owner"}]}"#.to_string(),
            )
        } else if method == "POST" && path == "/api/v1/profiles/p-fresh/lock" {
            (
                200,
                r#"{"leaseId":"lease-fresh","profileId":"p-fresh","holderUserId":"u1","holderUsername":"owner","deviceName":"pc","acquiredAt":"t","expiresAt":"t"}"#.to_string(),
            )
        } else if method == "DELETE" && path.contains("/lock") {
            (200, r#"{"ok":true}"#.to_string())
        } else {
            (404, "{}".to_string())
        }
    })
    .await;
    let profile = test_profile("p-fresh");
    let state = crate::models::PersistedState {
        profiles: vec![profile.clone()],
        team: TeamConfig {
            enabled: true,
            server_url: origin,
            username: "owner".to_string(),
            user_id: "u1".to_string(),
            role: "owner".to_string(),
            session_token: "tok".to_string(),
            device_name: "pc".to_string(),
            ..TeamConfig::default()
        },
        ..Default::default()
    };
    let (dir, ctx) = make_test_ctx("cleared-fresh", state);
    let session = dir.join("profiles").join(&profile.id);
    fs::create_dir_all(&session).unwrap();
    snapshot::mark_snapshot_cleared(&session).unwrap();

    let lease = prepare_launch(&ctx, &profile)
        .await
        .expect("cloud revision 0 is a legitimate fresh session");
    assert!(lease.is_some());
    assert!(!snapshot::is_snapshot_cleared(&session));

    server.abort();
    let _ = fs::remove_dir_all(dir);
}
