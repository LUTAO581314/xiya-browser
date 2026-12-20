//! K30 代理真实出口探测：同步 shell 输出解析，不监听任何本地端口。

use std::net::IpAddr;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::client::K30Client;
use super::models::{
    validate_db_id, K30Error, K30ProbeControlPlane, K30ProbeStatus, K30ProxyProbeResult,
};

/// 同步 shell 探测命令：优先 api.ipify.org，失败或空结果时回退 icanhazip.com，
/// 最终以 `XIYA_PROBE:<code>:<ip>` 单行输出（固件在 `data.message` 中同步回传 stdout）。
/// 命令不含任何代理凭据，也不依赖本机回调地址。
pub(crate) const PROBE_SHELL_COMMAND: &str = "V=$(curl -sS --connect-timeout 8 --max-time 12 https://api.ipify.org 2>/dev/null); C=$?; if [ \"$C\" -ne 0 ] || [ -z \"$V\" ]; then V=$(curl -sS --connect-timeout 8 --max-time 12 https://icanhazip.com 2>/dev/null); C=$?; fi; printf 'XIYA_PROBE:%d:%s\\n' \"$C\" \"$(printf '%s' \"$V\" | tr -d '\\r\\n ')\"";

const PROBE_MARKER: &str = "XIYA_PROBE:";

pub(crate) const SHELL_OUTPUT_UNAVAILABLE: &str = "SHELL_OUTPUT_UNAVAILABLE";
pub(crate) const SHELL_SUBMIT_FAILED: &str = "SHELL_SUBMIT_FAILED";
pub(crate) const CONTROL_PLANE_UNAVAILABLE: &str = "CONTROL_PLANE_UNAVAILABLE";
pub(crate) const NO_ACTIVE_PROXY: &str = "NO_ACTIVE_PROXY";
pub(crate) const INVALID_EXIT_IP: &str = "INVALID_EXIT_IP";
/// 同步 curl 最长耗时 12s × 2 个端点，单次 shell 请求超时留足 30s 余量。
const PROBE_EXEC_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ProbeGeo {
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 解析 K30 `ip_geo` 响应的 `data`（仅取国家/地区/城市，用作展示）。
pub(crate) fn parse_probe_geo(value: &Value) -> ProbeGeo {
    let data = value.get("data").and_then(Value::as_object);
    ProbeGeo {
        country: data.and_then(|obj| non_empty_string(obj.get("country"))),
        region: data.and_then(|obj| non_empty_string(obj.get("region"))),
        city: data.and_then(|obj| non_empty_string(obj.get("city"))),
    }
}

pub(crate) fn build_probe_shell_command() -> String {
    PROBE_SHELL_COMMAND.to_string()
}

/// 解析同步 shell 输出中的 `XIYA_PROBE:<exit_code>:<ip>` 标记行。
/// 缺失标记、空输出、行缺少第二段或退出码非整数时返回 `SHELL_OUTPUT_UNAVAILABLE`。
pub(crate) fn parse_probe_output(message: &str) -> Result<ProbeOutput, String> {
    let payload = message
        .lines()
        .find_map(|line| line.trim().strip_prefix(PROBE_MARKER))
        .ok_or_else(|| SHELL_OUTPUT_UNAVAILABLE.to_string())?;
    let (code_raw, ip_raw) = payload
        .split_once(':')
        .ok_or_else(|| SHELL_OUTPUT_UNAVAILABLE.to_string())?;
    let exit_code = code_raw
        .trim()
        .parse::<i32>()
        .map_err(|_| SHELL_OUTPUT_UNAVAILABLE.to_string())?;
    Ok(ProbeOutput {
        exit_code,
        ip: ip_raw.trim().to_string(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProbeOutput {
    pub exit_code: i32,
    pub ip: String,
}

/// 评估解析结果：
/// - 退出码非 0 -> `CURL_EXIT_<n>`；
/// - 退出码 0 但 IP 非法 / 未指定地址 -> `INVALID_EXIT_IP`；
/// - 仅退出码 0 且合法 IPv4/IPv6 才返回 `egressOk=true`。
pub(crate) fn evaluate_probe_output(
    output: &ProbeOutput,
) -> (bool, Option<String>, Option<String>) {
    if output.exit_code != 0 {
        if output.exit_code == 28 {
            return (false, None, Some("EGRESS_TIMEOUT".to_string()));
        }
        return (
            false,
            None,
            Some(format!("CURL_EXIT_{}", output.exit_code)),
        );
    }
    match output.ip.trim().parse::<IpAddr>() {
        Ok(ip) if !ip.is_unspecified() => (true, Some(ip.to_string()), None),
        _ => (false, None, Some(INVALID_EXIT_IP.to_string())),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProbeControlPlaneState {
    pub healthy: bool,
    pub engine_type: i64,
    pub applied_rev: i64,
    pub has_active_proxy: bool,
}

impl ProbeControlPlaneState {
    fn unavailable() -> Self {
        Self {
            healthy: false,
            engine_type: 0,
            applied_rev: 0,
            has_active_proxy: false,
        }
    }
}

fn parse_boolish(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(num) => num.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(text) => matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        _ => false,
    }
}

fn is_explicitly_disabled(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => !*flag,
        Value::Number(num) => num.as_f64().map(|v| v == 0.0).unwrap_or(false),
        Value::String(text) => matches!(text.trim().to_ascii_lowercase().as_str(), "0" | "false"),
        _ => false,
    }
}

fn probe_int_field(data: &Map<String, Value>, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(value) = data.get(*key) else {
            continue;
        };
        let parsed = match value {
            Value::Number(num) => num.as_i64().or_else(|| {
                num.as_f64()
                    .filter(|v| v.is_finite() && v.fract() == 0.0)
                    .map(|v| v as i64)
            }),
            Value::String(text) => text.trim().parse::<i64>().ok(),
            _ => None,
        };
        if parsed.is_some() {
            return parsed;
        }
    }
    None
}

fn has_non_empty_string_field(obj: &Map<String, Value>, keys: &[&str]) -> bool {
    keys.iter().any(|key| {
        obj.get(*key)
            .and_then(Value::as_str)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    })
}

/// 判断 `cbs_proxy_get` 的 `data` 是否存在有效代理绑定。
/// 兼容 `proxy_config` / `proxyConfig` / `spec` 结构，以及 `enabled` / `enable` 显式禁用。
/// 无绑定时不能执行出口探测，否则会把宿主机直连出口误判为代理成功。
pub(crate) fn has_active_proxy_binding(data: &Map<String, Value>) -> bool {
    let active = data
        .get("proxy_config")
        .and_then(Value::as_object)
        .or_else(|| data.get("proxyConfig").and_then(Value::as_object))
        .or_else(|| data.get("spec").and_then(Value::as_object));
    let Some(active) = active else {
        return false;
    };
    for container in [active, data] {
        if let Some(flag) = container
            .get("enabled")
            .or_else(|| container.get("enable"))
        {
            if is_explicitly_disabled(flag) {
                return false;
            }
        }
    }
    if active.is_empty() {
        return false;
    }
    if has_non_empty_string_field(
        active,
        &[
            "name",
            "label",
            "server",
            "ip",
            "host",
            "proxyUrl",
            "proxy_url",
            "uri",
        ],
    ) {
        return true;
    }
    if active
        .get("nodes")
        .and_then(Value::as_array)
        .map(|nodes| !nodes.is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(transit) = active.get("transit").and_then(Value::as_object) {
        if has_non_empty_string_field(transit, &["server", "ip", "host"]) {
            return true;
        }
    }
    false
}

/// 解析 `cbs_proxy_get` 的 `data`：
/// - `controlPlaneHealthy` 仅来自 `data.healthy`（缺失时为 false，不依赖响应包级字段）；
/// - `engineType` / `applied_rev` 兼容 camelCase 与 snake_case，缺失时默认 0。
pub(crate) fn parse_probe_control_plane(data: &Map<String, Value>) -> ProbeControlPlaneState {
    ProbeControlPlaneState {
        healthy: data.get("healthy").map(parse_boolish).unwrap_or(false),
        engine_type: probe_int_field(data, &["engineType", "engine_type"]).unwrap_or(0),
        applied_rev: probe_int_field(data, &["applied_rev", "appliedRev"]).unwrap_or(0),
        has_active_proxy: has_active_proxy_binding(data),
    }
}

fn protocol_label(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "hy2" | "hysteria2" => "hysteria2".to_string(),
        "shadowsocks" => "ss".to_string(),
        other => other.to_string(),
    }
}

fn active_proxy_object(data: &Map<String, Value>) -> &Map<String, Value> {
    data.get("proxy_config")
        .and_then(Value::as_object)
        .or_else(|| data.get("proxyConfig").and_then(Value::as_object))
        .or_else(|| data.get("spec").and_then(Value::as_object))
        .unwrap_or(data)
}

fn protocol_from_map(obj: &Map<String, Value>) -> Option<String> {
    for key in ["proxyType", "proxy_type", "proxyName", "type"] {
        if let Some(raw) = obj.get(key).and_then(Value::as_str) {
            let label = protocol_label(raw);
            if !label.is_empty() {
                return Some(label);
            }
        }
    }
    None
}

/// 读取当前绑定代理协议（exit 优先，其次 nodes[0] 与 transit），用于兼容性诊断。
pub(crate) fn active_protocol_from_data(data: &Map<String, Value>) -> Option<String> {
    let active = active_proxy_object(data);
    if let Some(protocol) = protocol_from_map(active) {
        return Some(protocol);
    }
    if let Some(nodes) = active.get("nodes").and_then(Value::as_array) {
        for node in nodes {
            if let Some(obj) = node.as_object() {
                if let Some(protocol) = protocol_from_map(obj) {
                    return Some(protocol);
                }
            }
        }
    }
    if let Some(transit) = active.get("transit").and_then(Value::as_object) {
        if let Some(protocol) = protocol_from_map(transit) {
            return Some(protocol);
        }
    }
    if let Some(nodes) = active.get("transit").and_then(Value::as_array) {
        for node in nodes {
            if let Some(obj) = node.as_object() {
                if let Some(protocol) = protocol_from_map(obj) {
                    return Some(protocol);
                }
            }
        }
    }
    None
}

pub(crate) fn protocol_warning_for(protocol: Option<&str>) -> Option<String> {
    let protocol = protocol?.trim().to_ascii_lowercase();
    if protocol == "anytls" || protocol == "trojan" {
        return Some(format!(
            "当前绑定协议 {} 在 K30 CBS 1.1.9.3.1 不支持，必断网，请更换节点",
            protocol.to_ascii_uppercase()
        ));
    }
    None
}

fn build_probe_diagnostic(
    state: &ProbeControlPlaneState,
    active_protocol: Option<&str>,
    protocol_warning: Option<&str>,
    curl_exit_code: Option<i32>,
    error: Option<&str>,
) -> String {
    let mut parts = vec![format!("engineType={}", state.engine_type)];
    if let Some(code) = curl_exit_code {
        parts.push(format!("curl_exit={code}"));
    }
    if let Some(protocol) = active_protocol {
        parts.push(format!("protocol={protocol}"));
    }
    if let Some(error_code) = error {
        parts.push(format!("error={error_code}"));
    }
    if let Some(warning) = protocol_warning {
        parts.push(format!("warning={warning}"));
    }
    parts.join("; ")
}

fn elapsed_ms(started: Instant) -> u64 {
    let millis = started.elapsed().as_millis();
    u64::try_from(millis).unwrap_or(u64::MAX)
}

fn serialize_probe_result(
    state: &ProbeControlPlaneState,
    egress_ok: bool,
    exit_ip: Option<String>,
    error: Option<&str>,
    geo: &ProbeGeo,
    started: Instant,
    curl_exit_code: Option<i32>,
    active_protocol: Option<&str>,
    protocol_warning: Option<&str>,
) -> Result<Value, K30Error> {
    let status = if egress_ok {
        K30ProbeStatus::EgressVerified
    } else if matches!(
        error,
        Some(SHELL_OUTPUT_UNAVAILABLE) | Some(SHELL_SUBMIT_FAILED)
    ) {
        K30ProbeStatus::ControlPlaneOnly
    } else {
        K30ProbeStatus::EgressFailed
    };
    let result = K30ProxyProbeResult {
        control_plane_healthy: state.healthy,
        engine_type: state.engine_type,
        applied_rev: state.applied_rev,
        egress_ok,
        exit_ip: exit_ip.clone(),
        latency_ms: elapsed_ms(started),
        error: error.map(ToString::to_string),
        status,
        egress_ip: exit_ip,
        error_code: error.map(ToString::to_string),
        control_plane: K30ProbeControlPlane {
            healthy: state.healthy,
            engine_type: state.engine_type,
            applied_rev: state.applied_rev,
            has_active_proxy: state.has_active_proxy,
        },
        curl_exit_code,
        active_protocol: active_protocol.map(ToString::to_string),
        protocol_warning: protocol_warning.map(ToString::to_string),
        diagnostic: Some(build_probe_diagnostic(
            state,
            active_protocol,
            protocol_warning,
            curl_exit_code,
            error,
        )),
        exit_country: geo.country.clone(),
        exit_region: geo.region.clone(),
        exit_city: geo.city.clone(),
    };
    serde_json::to_value(&result)
        .map_err(|e| K30Error::invalid_response(format!("序列化出口探测结果失败: {e}")))
}

impl K30Client {
    /// 探测指定实例经当前代理绑定的真实容器出口。
    ///
    /// 流程与判定：
    /// 1. `cbs_proxy_get` 读取控制面状态与代理绑定。GET 失败或响应无法解析时返回结构化
    ///    `CONTROL_PLANE_UNAVAILABLE`（不执行 shell，也不猜测代理状态）；无有效绑定
    ///    （`proxy_config` / `spec` 缺失、禁用或为空）时返回 `NO_ACTIVE_PROXY`，避免把直连出口
    ///    误报为代理成功。
    /// 2. 通过同步 `POST /android_api/v1/shell/{db}` 提交 curl 命令（ipify -> icanhazip 回退），
    ///    命令与日志不包含任何代理凭据；固件在 `data.message` 中同步返回 stdout。
    /// 3. 解析 `XIYA_PROBE:<code>:<ip>`：退出码 0 且为合法 IP 才判定 `egressOk=true`。
    ///    缺失/空输出、无标记或标记格式非法返回 `SHELL_OUTPUT_UNAVAILABLE`。
    ///
    /// 固件的 `engineType=1/applied_rev=0/healthy` 仅作为控制面诊断字段返回，不是成功依据；
    /// `egressOk` 才是唯一权威标记（控制面 `healthy=false` 但真实出口成功时 `egressOk=true`）。
    pub async fn proxy_probe_egress(&self, db_id: &str) -> Result<Value, K30Error> {
        validate_db_id(db_id)?;
        let control_started = Instant::now();
        let control_value = match self.proxy_get(db_id).await {
            Ok(value) => value,
            Err(_) => {
                let state = ProbeControlPlaneState::unavailable();
                return serialize_probe_result(
                    &state,
                    false,
                    None,
                    Some(CONTROL_PLANE_UNAVAILABLE),
                    &ProbeGeo::default(),
                    control_started,
                    None,
                    None,
                    None,
                );
            }
        };
        let Some(data) = control_value.get("data").and_then(Value::as_object) else {
            let state = ProbeControlPlaneState::unavailable();
            return serialize_probe_result(
                &state,
                false,
                None,
                Some(CONTROL_PLANE_UNAVAILABLE),
                &ProbeGeo::default(),
                control_started,
                None,
                None,
                None,
            );
        };
        let state = parse_probe_control_plane(data);
        let active_protocol = active_protocol_from_data(data);
        let protocol_warning = protocol_warning_for(active_protocol.as_deref());
        if !state.has_active_proxy {
            return serialize_probe_result(
                &state,
                false,
                None,
                Some(NO_ACTIVE_PROXY),
                &ProbeGeo::default(),
                control_started,
                None,
                active_protocol.as_deref(),
                protocol_warning.as_deref(),
            );
        }

        // latencyMs 从提交同步 shell 开始计时，覆盖容器 curl 执行。
        let probe_started = Instant::now();
        let probe_timeout = Some(Duration::from_secs(PROBE_EXEC_TIMEOUT_SECS));
        let shell_response = match self
            .exec_shell_with_timeout(db_id, &build_probe_shell_command(), probe_timeout)
            .await
        {
            Ok(value) => value,
            Err(_) => {
                return serialize_probe_result(
                    &state,
                    false,
                    None,
                    Some(SHELL_SUBMIT_FAILED),
                    &ProbeGeo::default(),
                    probe_started,
                    None,
                    active_protocol.as_deref(),
                    protocol_warning.as_deref(),
                );
            }
        };
        let message = shell_response
            .get("data")
            .and_then(Value::as_object)
            .and_then(|data| data.get("message"))
            .and_then(Value::as_str);
        let mut curl_exit_code: Option<i32> = None;
        let (egress_ok, exit_ip, error) = match message {
            Some(message) => match parse_probe_output(message) {
                Ok(output) => {
                    curl_exit_code = Some(output.exit_code);
                    evaluate_probe_output(&output)
                }
                Err(code) => (false, None, Some(code)),
            },
            None => (false, None, Some(SHELL_OUTPUT_UNAVAILABLE.to_string())),
        };
        let geo = if egress_ok {
            match self.ip_geo(db_id, exit_ip.as_deref()).await {
                Ok(value) => parse_probe_geo(&value),
                Err(_) => ProbeGeo::default(),
            }
        } else {
            ProbeGeo::default()
        };
        serialize_probe_result(
            &state,
            egress_ok,
            exit_ip,
            error.as_deref(),
            &geo,
            probe_started,
            curl_exit_code,
            active_protocol.as_deref(),
            protocol_warning.as_deref(),
        )
    }
}
