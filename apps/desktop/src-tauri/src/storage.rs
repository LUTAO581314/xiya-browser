use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::models::{AppSettings, PersistedState};

#[cfg(windows)]
#[path = "storage_dpapi.rs"]
mod dpapi;
#[cfg(unix)]
#[path = "storage_unix.rs"]
mod unix;

pub fn uses_dpapi() -> bool {
    cfg!(windows)
}

/// Windows only: wrap/unwrap bytes with the current user's DPAPI key.
#[cfg(windows)]
pub(crate) fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi::protect_bytes(data)
}

#[cfg(windows)]
pub(crate) fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi::unprotect_bytes(data)
}

pub fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("XIYA_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    // Existing installations used this location on Unix; keep their data in place.
    #[cfg(unix)]
    if let Some(home) = std::env::var_os("HOME") {
        let legacy = PathBuf::from(home).join(".xiya-browser").join("data");
        if legacy.join("state.json").exists() || legacy.join("state.json.tmp").exists() {
            return legacy;
        }
    }
    #[cfg(windows)]
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app).join("XiyaBrowser").join("data");
    }
    #[cfg(target_os = "linux")]
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|p| Path::new(p).is_absolute()) {
        return PathBuf::from(xdg).join("xiya-browser").join("data");
    }
    if let Ok(home) = std::env::var("HOME") {
        #[cfg(target_os = "macos")]
        return PathBuf::from(home).join("Library/Application Support/XiyaBrowser/data");
        #[cfg(target_os = "linux")]
        return PathBuf::from(home).join(".local/share/xiya-browser/data");
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        return PathBuf::from(home).join(".xiya-browser").join("data");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("data")
}

pub fn ensure_data_layout(data_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {e}"))?;
    fs::create_dir_all(data_dir.join("profiles"))
        .map_err(|e| format!("Failed to create profiles dir: {e}"))?;
    fs::create_dir_all(data_dir.join("extensions"))
        .map_err(|e| format!("Failed to create extensions dir: {e}"))?;
    fs::create_dir_all(data_dir.join("logs"))
        .map_err(|e| format!("Failed to create logs dir: {e}"))?;
    #[cfg(unix)]
    unix::protect_directories(data_dir)?;
    Ok(())
}

pub fn default_state() -> PersistedState {
    PersistedState {
        groups: vec![],
        profiles: vec![],
        proxies: vec![],
        extensions: vec![],
        settings: AppSettings::default(),
        local_api: crate::local_api::Settings::default(),
        team: crate::team_sync::TeamConfig::default(),
        team_resource_revisions: vec![],
        team_devices: vec![],
        remote_console: crate::remote_console::RemoteConsoleConfig::default(),
        webhook: crate::webhook::WebhookConfig::default(),
        relay: crate::relay::RelayConfig::default(),
        local_team_server: crate::local_team_server::LocalTeamServerConfig::default(),
        k30_hosts: vec![],
        k30_vpn_nodes: vec![],
        k30_vpn_subscriptions: vec![],
        k30_default_edge_proxy: None,
        k30_probe_results: vec![],
        k30_edge_bindings: vec![],
        k30_gps_records: vec![],
    }
}

pub fn load_state(data_dir: &Path) -> Result<PersistedState, String> {
    ensure_data_layout(data_dir)?;
    let state_path = data_dir.join("state.json");
    let legacy_tmp_path = data_dir.join("state.json.tmp");
    let (raw, needs_recovery) = match fs::read(&state_path) {
        Ok(raw) => (raw, false),
        Err(e) if e.kind() == ErrorKind::NotFound => match fs::read(&legacy_tmp_path) {
            Ok(raw) => (raw, true),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let initial = default_state();
                save_state(data_dir, &initial)?;
                return Ok(initial);
            }
            Err(e) => return Err(format!("无法读取未完成的配置文件 state.json.tmp：{e}")),
        },
        Err(e) => return Err(format!("无法读取配置文件 state.json：{e}")),
    };

    let value: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| {
        format!(
            "配置文件的 JSON 无效（第 {} 行，第 {} 列）",
            e.line(),
            e.column()
        )
    })?;
    let encrypted = value.get("format").is_some() || value.get("ciphertext").is_some();
    let mut state: PersistedState = if encrypted {
        #[cfg(windows)]
        {
            dpapi::decode_state(value)?
        }
        #[cfg(unix)]
        {
            unix::decode_state(data_dir, value)?
        }
        #[cfg(not(any(windows, unix)))]
        return Err("当前平台不支持加密配置。".to_string());
    } else {
        serde_json::from_value(value).map_err(|_| "旧版配置文件的数据结构无效。".to_string())?
    };

    let mut migrated_v031 = false;
    if !state.settings.font_spoof_v031_migrated {
        state.settings.use_system_font_fallback = false;
        state.settings.font_spoof_v031_migrated = true;
        migrated_v031 = true;
    }

    if needs_recovery || ((cfg!(windows) || cfg!(unix)) && !encrypted) || migrated_v031 {
        save_state(data_dir, &state)?;
    }
    match fs::remove_file(legacy_tmp_path) {
        Ok(()) => (),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(format!("无法清理旧版临时配置文件 state.json.tmp：{e}")),
    }
    Ok(state)
}

pub fn save_state(data_dir: &Path, state: &PersistedState) -> Result<(), String> {
    ensure_data_layout(data_dir)?;
    let state_path = data_dir.join("state.json");
    let tmp_path = data_dir.join(format!("state.json.{}.tmp", uuid::Uuid::new_v4()));
    #[cfg(windows)]
    let serialized = dpapi::encode_state(state)?;
    #[cfg(unix)]
    let serialized = unix::encode_state(data_dir, state)?;
    #[cfg(not(any(windows, unix)))]
    return Err("当前平台不支持加密配置。".to_string());

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut tmp_file = options
        .open(&tmp_path)
        .map_err(|e| format!("无法创建临时配置文件：{e}"))?;
    let written = tmp_file
        .write_all(&serialized)
        .and_then(|()| tmp_file.sync_all());
    drop(tmp_file);

    // Replace the committed file in one operation. Removing it first can lose the old state.
    let committed = written.and_then(|()| fs::rename(&tmp_path, &state_path));
    if let Err(e) = committed {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("无法保存配置文件 state.json：{e}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_state_persistence() {
        let temp_dir =
            std::env::temp_dir().join(format!("xiya-storage-test-{}", uuid::Uuid::new_v4()));
        let loaded = load_state(&temp_dir).expect("should create default state");
        assert!(loaded.groups.is_empty());
        assert_eq!(loaded.settings.kernel_version, "148.0.7778.215");

        let mut modified = loaded.clone();
        modified.groups.push("IG-测试组".to_string());
        save_state(&temp_dir, &modified).expect("should save state");

        let reloaded = load_state(&temp_dir).expect("should reload state");
        assert!(reloaded.groups.contains(&"IG-测试组".to_string()));
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[cfg(unix)]
    #[test]
    fn migrates_plaintext_and_rejects_missing_key_and_tampering() {
        use std::os::unix::fs::PermissionsExt;
        for source in ["state.json", "state.json.tmp"] {
            let dir =
                std::env::temp_dir().join(format!("xiya-unix-migration-{}", uuid::Uuid::new_v4()));
            ensure_data_layout(&dir).unwrap();
            let mut legacy = default_state();
            legacy.groups.push("private-test-value".to_string());
            fs::write(dir.join(source), serde_json::to_vec(&legacy).unwrap()).unwrap();
            assert_eq!(load_state(&dir).unwrap().groups, legacy.groups);
            let state_path = dir.join("state.json");
            let encrypted = fs::read(&state_path).unwrap();
            assert!(!String::from_utf8_lossy(&encrypted).contains("private-test-value"));
            assert_eq!(
                fs::metadata(dir.join("state.key"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&state_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert!(!dir.join("state.json.tmp").exists());
            let mut damaged: serde_json::Value = serde_json::from_slice(&encrypted).unwrap();
            damaged["ciphertext"] = serde_json::json!("AAAA");
            let damaged = serde_json::to_vec(&damaged).unwrap();
            fs::write(&state_path, &damaged).unwrap();
            assert!(load_state(&dir).is_err());
            assert_eq!(fs::read(&state_path).unwrap(), damaged);
            fs::write(&state_path, &encrypted).unwrap();
            fs::remove_file(dir.join("state.key")).unwrap();
            assert!(load_state(&dir).is_err());
            assert_eq!(fs::read(&state_path).unwrap(), encrypted);
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[cfg(windows)]
    #[test]
    fn migrates_legacy_configuration_without_preserving_plaintext() {
        use crate::models::ProxyConfig;

        let mut legacy = default_state();
        legacy.settings.local_encryption = false;
        legacy.proxies.push(ProxyConfig {
            id: "test-proxy".to_string(),
            label: "Legacy proxy".to_string(),
            proxy_type: "http".to_string(),
            host: "localhost".to_string(),
            port: 8080,
            username: "test-user".to_string(),
            password: "legacy-test-password".to_string(),
            expected_country: String::new(),
            last_check: None,
            relay: None,
        });
        for source in ["state.json", "state.json.tmp"] {
            let temp_dir =
                std::env::temp_dir().join(format!("xiya-migration-test-{}", uuid::Uuid::new_v4()));
            ensure_data_layout(&temp_dir).unwrap();
            fs::write(temp_dir.join(source), serde_json::to_vec(&legacy).unwrap()).unwrap();

            let migrated = load_state(&temp_dir).unwrap();
            assert_eq!(migrated.proxies[0].password, "legacy-test-password");
            let saved = fs::read_to_string(temp_dir.join("state.json")).unwrap();
            assert!(saved.contains("windows-dpapi-v1"));
            assert!(!saved.contains("legacy-test-password"));
            assert!(!temp_dir.join("state.json.tmp").exists());
            assert_eq!(
                load_state(&temp_dir).unwrap().proxies[0].password,
                "legacy-test-password"
            );
            let _ = fs::remove_dir_all(&temp_dir);
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_corrupted_encrypted_state_without_replacing_it() {
        let temp_dir =
            std::env::temp_dir().join(format!("xiya-dpapi-test-{}", uuid::Uuid::new_v4()));
        let state_path = temp_dir.join("state.json");
        save_state(&temp_dir, &default_state()).unwrap();
        let mut corrupted: serde_json::Value =
            serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
        corrupted["ciphertext"] = serde_json::json!("bm90LWEtZHBhcGktYmxvYg==");
        let corrupted = serde_json::to_vec(&corrupted).unwrap();
        fs::write(&state_path, &corrupted).unwrap();

        assert!(load_state(&temp_dir).is_err());
        assert_eq!(fs::read(&state_path).unwrap(), corrupted);
        let _ = fs::remove_dir_all(&temp_dir);
    }
}
