use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::models::{AppSettings, PersistedState};

#[cfg(windows)]
#[path = "storage_dpapi.rs"]
mod dpapi;

pub fn uses_dpapi() -> bool {
    cfg!(windows)
}

pub fn resolve_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("XIYA_DATA_DIR") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local_app).join("XiyaBrowser").join("data");
    }
    if let Ok(home) = std::env::var("HOME") {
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
        format!("配置文件的 JSON 无效（第 {} 行，第 {} 列）", e.line(), e.column())
    })?;
    let encrypted = value.get("format").is_some() || value.get("ciphertext").is_some();
    let mut state: PersistedState = if encrypted {
        #[cfg(windows)]
        {
            dpapi::decode_state(value)?
        }
        #[cfg(not(windows))]
        return Err("此配置由 Windows DPAPI 保护，请使用原 Windows 账户打开。".to_string());
    } else {
        serde_json::from_value(value).map_err(|_| "旧版配置文件的数据结构无效。".to_string())?
    };

    let mut migrated_v031 = false;
    if !state.settings.font_spoof_v031_migrated {
        state.settings.use_system_font_fallback = false;
        state.settings.font_spoof_v031_migrated = true;
        migrated_v031 = true;
    }

    if needs_recovery || (uses_dpapi() && !encrypted) || migrated_v031 {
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
    #[cfg(not(windows))]
    let serialized = serde_json::to_vec_pretty(state).map_err(|e| format!("无法序列化应用配置：{e}"))?;

    let mut tmp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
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
        let temp_dir = std::env::temp_dir().join(format!("xiya-storage-test-{}", uuid::Uuid::new_v4()));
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
        });
        for source in ["state.json", "state.json.tmp"] {
            let temp_dir = std::env::temp_dir()
                .join(format!("xiya-migration-test-{}", uuid::Uuid::new_v4()));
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
        let temp_dir = std::env::temp_dir().join(format!("xiya-dpapi-test-{}", uuid::Uuid::new_v4()));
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
