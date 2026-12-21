//! Persisted K30 egress probe/binding/GPS records (no credentials).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

use super::models::K30Error;
use crate::egress::EgressConflict;
use crate::models::PersistedState;
use crate::AppContext;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct K30EdgeProbeRecord {
    pub host_key: String,
    pub db_id: String,
    pub egress_ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_country: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_city: Option<String>,
    #[serde(default)]
    pub latency_ms: u64,
    #[serde(default)]
    pub checked_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub control_plane_healthy: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_warning: Option<String>,
    #[serde(default)]
    pub binding_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct K30EdgeBindingRecord {
    pub host_key: String,
    pub db_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub binding_fingerprint: String,
    #[serde(default)]
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct K30GpsRecord {
    pub host_key: String,
    pub db_id: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub updated_at: u64,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Hash a normalized binding request; only the digest is stored, never credentials.
pub fn binding_fingerprint(value: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

fn value_string(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        value
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    })
}

fn value_bool(value: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| value.get(*key).and_then(Value::as_bool))
}

fn value_u64(value: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(Value::as_u64))
}

/// Convert a `proxy_probe_egress` response into a persisted record.
/// Unknown/missing fields default to a non-verified (red) state.
pub fn probe_record_from_value(
    host_key: &str,
    db_id: &str,
    value: &Value,
    fingerprint: &str,
) -> K30EdgeProbeRecord {
    let control_plane = value.get("controlPlane");
    let control_plane_healthy = control_plane
        .and_then(|cp| cp.get("healthy"))
        .and_then(Value::as_bool)
        .or_else(|| value_bool(value, &["controlPlaneHealthy", "healthy"]))
        .unwrap_or(false);
    let egress_ok = value_bool(value, &["egressOk", "egress_ok"]).unwrap_or(false);
    let exit_ip = value_string(value, &["exitIp", "exit_ip", "egressIp", "egress_ip"]);
    let error_code = value_string(value, &["errorCode", "error_code", "error"]);
    let error = value_string(value, &["error", "errorCode", "error_code"]);
    let status = value_string(value, &["status"]).unwrap_or_else(|| {
        if egress_ok {
            "egress_verified".to_string()
        } else {
            "egress_failed".to_string()
        }
    });
    K30EdgeProbeRecord {
        host_key: host_key.to_string(),
        db_id: db_id.to_string(),
        egress_ok: egress_ok && exit_ip.is_some(),
        exit_ip,
        exit_country: value_string(value, &["exitCountry", "exit_country"]),
        exit_region: value_string(value, &["exitRegion", "exit_region"]),
        exit_city: value_string(value, &["exitCity", "exit_city"]),
        latency_ms: value_u64(value, &["latencyMs", "latency_ms"]).unwrap_or(0),
        checked_at: now_unix_secs(),
        error_code,
        error,
        status,
        control_plane_healthy,
        active_protocol: value_string(value, &["activeProtocol", "active_protocol"]),
        protocol_warning: value_string(value, &["protocolWarning", "protocol_warning"]),
        binding_fingerprint: fingerprint.to_string(),
    }
}

pub fn error_probe_record(
    host_key: &str,
    db_id: &str,
    error_code: &str,
    message: &str,
    fingerprint: &str,
) -> K30EdgeProbeRecord {
    K30EdgeProbeRecord {
        host_key: host_key.to_string(),
        db_id: db_id.to_string(),
        egress_ok: false,
        exit_ip: None,
        exit_country: None,
        exit_region: None,
        exit_city: None,
        latency_ms: 0,
        checked_at: now_unix_secs(),
        error_code: Some(error_code.to_string()),
        error: Some(message.to_string()),
        status: "egress_failed".to_string(),
        control_plane_healthy: false,
        active_protocol: None,
        protocol_warning: None,
        binding_fingerprint: fingerprint.to_string(),
    }
}

const MAX_PROBE_RECORDS: usize = 512;
const MAX_BINDING_RECORDS: usize = 512;
const MAX_GPS_RECORDS: usize = 256;

pub fn save_probe_in(ctx: &AppContext, record: K30EdgeProbeRecord) -> Result<(), K30Error> {
    ctx.change(|state| {
        state
            .k30_probe_results
            .retain(|r| !(r.host_key == record.host_key && r.db_id == record.db_id));
        state.k30_probe_results.push(record.clone());
        if state.k30_probe_results.len() > MAX_PROBE_RECORDS {
            state
                .k30_probe_results
                .sort_by_key(|r| r.checked_at);
            let overflow = state.k30_probe_results.len() - MAX_PROBE_RECORDS;
            state.k30_probe_results.drain(0..overflow);
        }
        Ok(())
    })
    .map_err(K30Error::storage)
}

pub fn get_probe_in(
    ctx: &AppContext,
    host_key: &str,
    db_id: &str,
) -> Result<Option<K30EdgeProbeRecord>, K30Error> {
    let state = ctx
        .read(|state| {
            Ok(state
                .k30_probe_results
                .iter()
                .find(|r| r.host_key == host_key && r.db_id == db_id)
                .cloned())
        })
        .map_err(K30Error::storage)?;
    Ok(state)
}

pub fn invalidate_host_in(
    ctx: &AppContext,
    host_key: &str,
    db_id: Option<&str>,
) -> Result<(), K30Error> {
    ctx.change(|state| {
        match db_id {
            Some(db_id) => {
                state
                    .k30_probe_results
                    .retain(|r| !(r.host_key == host_key && r.db_id == db_id));
                state
                    .k30_edge_bindings
                    .retain(|r| !(r.host_key == host_key && r.db_id == db_id));
                state
                    .k30_gps_records
                    .retain(|r| !(r.host_key == host_key && r.db_id == db_id));
            }
            None => {
                state.k30_probe_results.retain(|r| r.host_key != host_key);
                state.k30_edge_bindings.retain(|r| r.host_key != host_key);
                state.k30_gps_records.retain(|r| r.host_key != host_key);
            }
        }
        Ok(())
    })
    .map_err(K30Error::storage)
}

pub fn save_binding_in(
    ctx: &AppContext,
    binding: K30EdgeBindingRecord,
) -> Result<(), K30Error> {
    ctx.change(|state| {
        state
            .k30_edge_bindings
            .retain(|r| !(r.host_key == binding.host_key && r.db_id == binding.db_id));
        state.k30_edge_bindings.push(binding.clone());
        if state.k30_edge_bindings.len() > MAX_BINDING_RECORDS {
            state.k30_edge_bindings.sort_by_key(|r| r.updated_at);
            let overflow = state.k30_edge_bindings.len() - MAX_BINDING_RECORDS;
            state.k30_edge_bindings.drain(0..overflow);
        }
        Ok(())
    })
    .map_err(K30Error::storage)
}

pub fn save_gps_in(ctx: &AppContext, record: K30GpsRecord) -> Result<(), K30Error> {
    ctx.change(|state| {
        state
            .k30_gps_records
            .retain(|r| !(r.host_key == record.host_key && r.db_id == record.db_id));
        state.k30_gps_records.push(record.clone());
        if state.k30_gps_records.len() > MAX_GPS_RECORDS {
            state.k30_gps_records.sort_by_key(|r| r.updated_at);
            let overflow = state.k30_gps_records.len() - MAX_GPS_RECORDS;
            state.k30_gps_records.drain(0..overflow);
        }
        Ok(())
    })
    .map_err(K30Error::storage)
}

fn endpoint_k30(db_id: &str) -> String {
    format!("k30:{db_id}")
}

fn endpoint_browser(profile_id: &str, profile_name: &str) -> String {
    if profile_name.trim().is_empty() {
        format!("browser:{profile_id}")
    } else {
        format!("browser:{profile_name}")
    }
}

fn profile_names_for_proxy(state: &PersistedState, proxy_id: &str) -> Vec<(String, String)> {
    state
        .profiles
        .iter()
        .filter(|p| p.proxy_id.as_deref() == Some(proxy_id))
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect()
}

/// Detect one-machine-one-IP / shared-proxy conflicts across K30 and browser profiles.
pub fn detect_conflicts(
    state: &PersistedState,
    target_host_key: &str,
    target_db_id: &str,
    target_exit_ip: Option<&str>,
    target_proxy_id: Option<&str>,
) -> Vec<EgressConflict> {
    let mut conflicts = Vec::new();
    let mut push = |conflict: EgressConflict| {
        if !conflicts.iter().any(|c: &EgressConflict| {
            c.kind == conflict.kind
                && c.exit_ip == conflict.exit_ip
                && c.proxy_id == conflict.proxy_id
                && c.endpoints == conflict.endpoints
        }) {
            conflicts.push(conflict);
        }
    };

    if let Some(exit_ip) = target_exit_ip.filter(|ip| !ip.trim().is_empty()) {
        let mut endpoints = vec![endpoint_k30(target_db_id)];
        for record in &state.k30_probe_results {
            if record.egress_ok
                && !(record.host_key == target_host_key && record.db_id == target_db_id)
                && record.exit_ip.as_deref() == Some(exit_ip)
            {
                endpoints.push(endpoint_k30(&record.db_id));
            }
        }
        for proxy in &state.proxies {
            if proxy
                .last_check
                .as_ref()
                .is_some_and(|check| check.ok && check.exit_ip.as_deref() == Some(exit_ip))
            {
                for (profile_id, profile_name) in profile_names_for_proxy(state, &proxy.id) {
                    endpoints.push(endpoint_browser(&profile_id, &profile_name));
                }
            }
        }
        let mut unique = Vec::new();
        for e in endpoints {
            if !unique.contains(&e) {
                unique.push(e);
            }
        }
        if unique.len() > 1 {
            push(EgressConflict {
                kind: "duplicate_exit_ip".to_string(),
                severity: "warning".to_string(),
                message: format!(
                    "同一出口 IP {exit_ip} 被多个端点共享，可能破坏一机一 IP 隔离，请为每个环境分配独立出口"
                ),
                endpoints: unique,
                exit_ip: Some(exit_ip.to_string()),
                proxy_id: target_proxy_id.map(ToString::to_string),
            });
        }
    }

    if let Some(proxy_id) = target_proxy_id.filter(|id| !id.trim().is_empty()) {
        let proxy_label = state
            .proxies
            .iter()
            .find(|p| p.id == proxy_id)
            .map(|p| p.label.clone())
            .unwrap_or_else(|| proxy_id.to_string());
        let mut endpoints = vec![endpoint_k30(target_db_id)];
        for binding in &state.k30_edge_bindings {
            if !(binding.host_key == target_host_key && binding.db_id == target_db_id)
                && binding.proxy_id.as_deref() == Some(proxy_id)
            {
                endpoints.push(endpoint_k30(&binding.db_id));
            }
        }
        for (profile_id, profile_name) in profile_names_for_proxy(state, proxy_id) {
            endpoints.push(endpoint_browser(&profile_id, &profile_name));
        }
        let mut unique = Vec::new();
        for e in endpoints {
            if !unique.contains(&e) {
                unique.push(e);
            }
        }
        if unique.len() > 1 {
            push(EgressConflict {
                kind: "duplicate_proxy".to_string(),
                severity: "warning".to_string(),
                message: format!(
                    "同一代理节点「{proxy_label}」被多个端点绑定，可能共享出口 IP；请为每个环境分配独立代理"
                ),
                endpoints: unique,
                exit_ip: target_exit_ip.map(ToString::to_string),
                proxy_id: Some(proxy_id.to_string()),
            });
        }
    }

    if let Some(target_binding) = state
        .k30_edge_bindings
        .iter()
        .find(|b| b.host_key == target_host_key && b.db_id == target_db_id)
        .filter(|b| !b.binding_fingerprint.is_empty())
    {
        let mut endpoints = vec![endpoint_k30(target_db_id)];
        for binding in &state.k30_edge_bindings {
            if !(binding.host_key == target_binding.host_key
                && binding.db_id == target_binding.db_id)
                && binding.binding_fingerprint == target_binding.binding_fingerprint
            {
                endpoints.push(endpoint_k30(&binding.db_id));
            }
        }
        let mut unique = Vec::new();
        for e in endpoints {
            if !unique.contains(&e) {
                unique.push(e);
            }
        }
        if unique.len() > 1 {
            push(EgressConflict {
                kind: "duplicate_binding".to_string(),
                severity: "warning".to_string(),
                message: "多台 K30 云机绑定了同一代理/Relay 节点配置，可能共享出口 IP；请为每台云机分配独立出口节点"
                    .to_string(),
                endpoints: unique,
                exit_ip: target_exit_ip.map(ToString::to_string),
                proxy_id: target_proxy_id.map(ToString::to_string),
            });
        }
    }

    conflicts
}

/// Browser-side conflict detection (duplicate proxy binding / duplicate exit IP).
pub fn detect_browser_conflicts(
    state: &PersistedState,
    proxy_id: &str,
    exit_ip: Option<&str>,
) -> Vec<EgressConflict> {
    let mut conflicts = Vec::new();
    let profiles = profile_names_for_proxy(state, proxy_id);
    if profiles.len() > 1 {
        let endpoints: Vec<String> = profiles
            .iter()
            .map(|(id, name)| endpoint_browser(id, name))
            .collect();
        let label = state
            .proxies
            .iter()
            .find(|p| p.id == proxy_id)
            .map(|p| p.label.clone())
            .unwrap_or_else(|| proxy_id.to_string());
        conflicts.push(EgressConflict {
            kind: "duplicate_proxy".to_string(),
            severity: "warning".to_string(),
            message: format!(
                "同一代理节点「{label}」被 {} 个浏览器环境共用，可能共享出口 IP；请为每个环境分配独立代理",
                profiles.len()
            ),
            endpoints,
            exit_ip: exit_ip.map(ToString::to_string),
            proxy_id: Some(proxy_id.to_string()),
        });
    }
    if let Some(ip) = exit_ip.filter(|ip| !ip.trim().is_empty()) {
        let mut endpoints: Vec<String> = profiles
            .iter()
            .map(|(id, name)| endpoint_browser(id, name))
            .collect();
        for record in &state.k30_probe_results {
            if record.egress_ok && record.exit_ip.as_deref() == Some(ip) {
                endpoints.push(endpoint_k30(&record.db_id));
            }
        }
        for proxy in &state.proxies {
            if proxy.id == proxy_id {
                continue;
            }
            if proxy
                .last_check
                .as_ref()
                .is_some_and(|check| check.ok && check.exit_ip.as_deref() == Some(ip))
            {
                for (id, name) in profile_names_for_proxy(state, &proxy.id) {
                    endpoints.push(endpoint_browser(&id, &name));
                }
            }
        }
        let mut unique = Vec::new();
        for e in endpoints {
            if !unique.contains(&e) {
                unique.push(e);
            }
        }
        if unique.len() > 1 {
            conflicts.push(EgressConflict {
                kind: "duplicate_exit_ip".to_string(),
                severity: "warning".to_string(),
                message: format!(
                    "同一出口 IP {ip} 被多个端点共享，可能破坏一机一 IP 隔离，请为每个环境分配独立出口"
                ),
                endpoints: unique,
                exit_ip: Some(ip.to_string()),
                proxy_id: Some(proxy_id.to_string()),
            });
        }
    }
    conflicts
}

/// Attach latest persisted probe/conflicts to a K30 `edge_proxy_get` response.
pub fn attach_latest_probe(
    ctx: &AppContext,
    host_key: &str,
    db_id: &str,
    value: &mut Value,
) {
    let record = get_probe_in(ctx, host_key, db_id).ok().flatten();
    let conflicts = {
        let _ = (host_key, db_id);
        record.as_ref().map(|r| {
            ctx.read(|state| {
                Ok(detect_conflicts(
                    state,
                    host_key,
                    db_id,
                    r.exit_ip.as_deref(),
                    state
                        .k30_edge_bindings
                        .iter()
                        .find(|b| b.host_key == host_key && b.db_id == db_id)
                        .and_then(|b| b.proxy_id.as_deref()),
                ))
            })
            .unwrap_or_default()
        })
    };
    let latest = serde_json::json!({
        "latestProbe": record,
        "probeStale": record.as_ref().is_none(),
        "egressConflicts": conflicts.unwrap_or_default(),
    });
    if let Some(data) = value.get_mut("data").and_then(Value::as_object_mut) {
        if let Some(obj) = latest.as_object() {
            for (k, v) in obj {
                data.insert(k.clone(), v.clone());
            }
        }
    } else if let Some(obj) = value.as_object_mut() {
        if let Some(extra) = latest.as_object() {
            for (k, v) in extra {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn probe_record_never_turns_green_from_control_plane_healthy() {
        let value = json!({
            "controlPlaneHealthy": true,
            "egressOk": false,
            "exitIp": null,
            "latencyMs": 42,
            "errorCode": "CURL_EXIT_7",
            "error": "curl exit 7",
            "status": "egress_failed",
            "activeProtocol": "vless"
        });
        let record = probe_record_from_value("host-a", "db-a", &value, "fp");
        assert!(!record.egress_ok);
        assert!(record.exit_ip.is_none());
        assert_eq!(record.error_code.as_deref(), Some("CURL_EXIT_7"));
        assert!(record.control_plane_healthy);
    }

    #[test]
    fn probe_record_requires_exit_ip_for_egress_ok() {
        let value = json!({"egressOk": true, "exitIp": "", "latencyMs": 10});
        let record = probe_record_from_value("host-a", "db-a", &value, "fp");
        assert!(!record.egress_ok);
    }

    #[test]
    fn probe_record_serializes_camel_case_contract_fields() {
        let value = json!({
            "egressOk": true,
            "exitIp": "203.0.113.10",
            "exitCountry": "VN",
            "exitCity": "Ho Chi Minh City",
            "latencyMs": 88,
            "status": "egress_verified",
            "controlPlaneHealthy": true
        });
        let record = probe_record_from_value("host-a", "db-a", &value, "fp");
        let serialized = serde_json::to_value(&record).expect("serialize record");
        assert_eq!(serialized["egressOk"], true);
        assert_eq!(serialized["exitIp"], "203.0.113.10");
        assert_eq!(serialized["exitCountry"], "VN");
        assert_eq!(serialized["latencyMs"], 88);
        assert!(serialized.get("checkedAt").and_then(Value::as_u64).is_some());
        assert!(serialized.get("bindingFingerprint").is_some());
    }

    #[test]
    fn detects_duplicate_exit_ip_and_binding_conflicts_across_k30_instances() {
        let mut state = crate::storage::default_state();
        state.k30_probe_results = vec![
            K30EdgeProbeRecord {
                host_key: "host-a".to_string(),
                db_id: "db-1".to_string(),
                egress_ok: true,
                exit_ip: Some("203.0.113.10".to_string()),
                ..Default::default()
            },
            K30EdgeProbeRecord {
                host_key: "host-a".to_string(),
                db_id: "db-2".to_string(),
                egress_ok: true,
                exit_ip: Some("203.0.113.10".to_string()),
                ..Default::default()
            },
        ];
        let conflicts = detect_conflicts(&state, "host-a", "db-1", Some("203.0.113.10"), None);
        assert!(conflicts.iter().any(|c| c.kind == "duplicate_exit_ip"));
        assert!(conflicts[0].endpoints.contains(&"k30:db-2".to_string()));

        state.k30_edge_bindings = vec![
            K30EdgeBindingRecord {
                host_key: "host-a".to_string(),
                db_id: "db-1".to_string(),
                binding_fingerprint: "same-fp".to_string(),
                ..Default::default()
            },
            K30EdgeBindingRecord {
                host_key: "host-a".to_string(),
                db_id: "db-2".to_string(),
                binding_fingerprint: "same-fp".to_string(),
                ..Default::default()
            },
        ];
        let conflicts = detect_conflicts(&state, "host-a", "db-1", None, None);
        assert!(conflicts.iter().any(|c| c.kind == "duplicate_binding"));
    }
}
