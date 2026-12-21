use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GeoSourceVote {
    pub name: String,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IpCheckResult {
    pub ok: bool,
    pub exit_ip: Option<String>,
    pub country: Option<String>,
    pub timezone: Option<String>,
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    pub latency_ms: u64,
    pub checked_at: String,
    pub error: Option<String>,
    #[serde(default)]
    pub sources: Vec<GeoSourceVote>,
    #[serde(default)]
    pub geo_conflict: bool,
    #[serde(default)]
    pub geo_note: Option<String>,
    #[serde(default)]
    pub via_relay: bool,
    #[serde(default)]
    pub relay_name: Option<String>,
    #[serde(default)]
    pub sources_count: u32,
    /// "full" | "partial" | "conflict" | "unknown"
    #[serde(default)]
    pub geo_confidence: String,
    #[serde(default)]
    pub conflicts: Vec<crate::egress::EgressConflict>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileGuardrails {
    pub enabled: bool,
    pub max_actions_per_hour: u32,
    pub max_actions_per_day: u32,
    pub max_launches_per_day: u32,
    pub quiet_hours_enabled: bool,
    pub active_hour_start: u8,
    pub active_hour_end: u8,
    pub cooldown_minutes_on_limit: u32,
    pub cooldown_until: Option<String>,
}

impl Default for ProfileGuardrails {
    fn default() -> Self {
        Self {
            enabled: true,
            max_actions_per_hour: 120,
            max_actions_per_day: 600,
            max_launches_per_day: 24,
            quiet_hours_enabled: false,
            active_hour_start: 8,
            active_hour_end: 23,
            cooldown_minutes_on_limit: 30,
            cooldown_until: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileActionLedger {
    pub hour_bucket: String,
    pub hourly_actions: u32,
    pub hourly_by_kind: HashMap<String, u32>,
    pub day_bucket: String,
    pub daily_actions: u32,
    pub daily_launches: u32,
    pub last_action_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyConfig {
    pub id: String,
    pub label: String,
    /// "http" | "socks5"
    pub proxy_type: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub expected_country: String,
    pub last_check: Option<IpCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<crate::proxy_relay::ProxyRelayConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyView {
    pub id: String,
    pub label: String,
    pub proxy_type: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub has_password: bool,
    pub expected_country: String,
    pub last_check: Option<IpCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<crate::proxy_relay::ProxyRelayView>,
}

impl From<&ProxyConfig> for ProxyView {
    fn from(p: &ProxyConfig) -> Self {
        Self {
            id: p.id.clone(),
            label: p.label.clone(),
            proxy_type: p.proxy_type.clone(),
            host: p.host.clone(),
            port: p.port,
            username: p.username.clone(),
            has_password: !p.password.is_empty(),
            expected_country: p.expected_country.clone(),
            last_check: p.last_check.clone(),
            relay: crate::proxy_relay::relay_view(p.relay.as_ref()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionItem {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub path: String,
    /// "ALL" | "FB" | "TK" | "WA" | "MANUAL"
    pub scope: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub id: String,
    pub uuid: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub platform: String,
    pub window_color: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub account_username: String,
    #[serde(default)]
    pub account_password: String,
    #[serde(default)]
    pub cookies: String,
    pub seed: u32,
    /// "windows" | "macos" | "linux"
    pub os: String,
    #[serde(default)]
    pub os_version: String,
    /// "Chrome" | "Edge"
    pub brand: String,
    #[serde(default)]
    pub brand_version: String,
    #[serde(default)]
    pub user_agent: String,
    pub cpu_cores: u8,
    pub device_memory: u8,
    pub lang: String,
    pub accept_lang: String,
    pub timezone: String,
    #[serde(default = "default_true")]
    pub auto_timezone_by_ip: bool,
    #[serde(default)]
    pub auto_lang_by_ip: bool,
    #[serde(default = "default_geolocation_mode")]
    pub geolocation_mode: String,
    #[serde(default)]
    pub screen_width: u32,
    #[serde(default)]
    pub screen_height: u32,
    #[serde(default = "default_true")]
    pub hardware_acceleration: bool,
    pub proxy_id: Option<String>,
    #[serde(default)]
    pub extension_ids: Vec<String>,
    #[serde(default)]
    pub start_url: String,
    /// "manual" | "agent"
    pub default_mode: String,
    #[serde(default)]
    pub clear_on_close: bool,
    #[serde(default)]
    pub disable_canvas_spoof: bool,
    #[serde(default)]
    pub disable_webgl_spoof: bool,
    #[serde(default)]
    pub disable_audio_spoof: bool,
    #[serde(default)]
    pub disable_client_rects_spoof: bool,
    #[serde(default)]
    pub disable_font_spoof: bool,
    #[serde(default = "default_webgpu_policy")]
    pub webgpu_policy: String,
    #[serde(default = "default_device_scale_factor")]
    pub device_scale_factor: f64,
    #[serde(default = "default_webrtc_policy")]
    pub webrtc_policy: String,
    #[serde(default = "default_dnt")]
    pub do_not_track: String,
    #[serde(default = "default_true")]
    pub port_scan_protection: bool,
    #[serde(default)]
    pub disk_encrypted: bool,
    #[serde(default)]
    pub totp_secret: Option<String>,
    #[serde(default)]
    pub custom_args: String,
    #[serde(default = "default_true")]
    pub spoof_focus_visibility: bool,
    #[serde(default)]
    pub guardrails: ProfileGuardrails,
    #[serde(default)]
    pub action_ledger: ProfileActionLedger,
    pub created_at: String,
    pub last_launch: Option<String>,
    pub sessions: u32,
    pub runtime_min: u64,
    #[serde(default)]
    pub recent_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    /// "darkA" | "lightD"
    pub theme: String,
    /// "indigo" | "emerald" | "sky" | "amber"
    pub accent: String,
    /// "table" | "card"
    pub density: String,
    pub ui_lang: String,
    pub kernel_version: String,
    pub sound_captcha_alert: bool,
    pub sound_mute_auto: bool,
    pub auto_close_idle: bool,
    #[serde(default = "default_start_url")]
    pub default_start_url: String,
    pub auto_check_update: bool,
    pub auto_start_tray: bool,
    pub launch_require_proxy: bool,
    pub launch_single_lock: bool,
    pub dns_blocklist: bool,
    pub guard_webrtc: bool,
    pub local_encryption: bool,
    pub zero_telemetry: bool,
    pub ephemeral_default: bool,
    pub trash_days: u16,
    pub disable_canvas_spoof: bool,
    #[serde(default)]
    pub use_system_font_fallback: bool,
    #[serde(default)]
    pub font_spoof_v031_migrated: bool,
    pub debug_log_level: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "darkA".to_string(),
            accent: "indigo".to_string(),
            density: "table".to_string(),
            ui_lang: "zh-CN".to_string(),
            kernel_version: "148.0.7778.215".to_string(),
            sound_captcha_alert: true,
            sound_mute_auto: true,
            auto_close_idle: true,
            default_start_url: default_start_url(),
            auto_check_update: true,
            auto_start_tray: false,
            launch_require_proxy: false,
            launch_single_lock: true,
            dns_blocklist: true,
            guard_webrtc: true,
            local_encryption: true,
            zero_telemetry: true,
            ephemeral_default: false,
            trash_days: 30,
            disable_canvas_spoof: false,
            use_system_font_fallback: false,
            font_spoof_v031_migrated: true,
            debug_log_level: "info".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    pub groups: Vec<String>,
    pub profiles: Vec<Profile>,
    pub proxies: Vec<ProxyConfig>,
    pub extensions: Vec<ExtensionItem>,
    pub settings: AppSettings,
    #[serde(default)]
    pub local_api: crate::local_api::Settings,
    /// M3 团队协作模式配置（默认关闭，单机模式不发任何外部请求）。
    #[serde(default)]
    pub team: crate::team_sync::TeamConfig,
    #[serde(default)]
    pub(crate) team_resource_revisions: Vec<crate::team_sync::resources::LocalResourceRevision>,
    #[serde(default)]
    pub(crate) team_devices: Vec<crate::team_sync::devices::DeviceIdentity>,
    /// M4 远程监工服务配置（默认关闭，安全优先，由用户主动开启）。
    #[serde(default)]
    pub remote_console: crate::remote_console::RemoteConsoleConfig,
    /// M4 手机 Webhook 告警推送配置（默认关闭）。
    #[serde(default)]
    pub webhook: crate::webhook::WebhookConfig,
    /// M5 经 Team Server 的反向中继配置（默认关闭，桌面端主动外连）。
    #[serde(default)]
    pub relay: crate::relay::RelayConfig,
    /// 本机内嵌 Team Server 配置（默认关闭，支持在桌面端一键运行本机团队服务）。
    #[serde(default)]
    pub local_team_server: crate::local_team_server::LocalTeamServerConfig,
    /// VMOS Edge K30 边缘实机宿主机列表（默认空，由用户按需添加）。
    #[serde(default)]
    pub k30_hosts: Vec<crate::k30::models::K30HostConfig>,
    /// 已导入的 VPN / 机场订阅节点列表（加密保存于本地）。
    #[serde(default)]
    pub k30_vpn_nodes: Vec<crate::k30::vpn::K30VpnNode>,
    /// VPN / 机场订阅分组元数据列表（支持多订阅独立刷新与删除）。
    #[serde(default)]
    pub k30_vpn_subscriptions: Vec<crate::k30::vpn::K30VpnSubscription>,
    /// 云手机全局默认出口节点（支持从 Xiya 代理池或 VPN 节点库指定）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k30_default_edge_proxy: Option<crate::k30::vpn::K30GlobalDefaultProxy>,
    /// Persisted latest K30 egress probe results (no credentials).
    #[serde(default)]
    pub k30_probe_results: Vec<crate::k30::probe_store::K30EdgeProbeRecord>,
    /// Persisted K30 binding references for one-IP/one-proxy conflict detection.
    #[serde(default)]
    pub k30_edge_bindings: Vec<crate::k30::probe_store::K30EdgeBindingRecord>,
    /// Persisted K30 GPS injections for geo consistency warnings.
    #[serde(default)]
    pub k30_gps_records: Vec<crate::k30::probe_store::K30GpsRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningSessionView {
    pub profile_id: String,
    pub mode: String,
    pub pid: u32,
    pub cdp_port: Option<u16>,
    /// 本机 CDP WebSocket 地址，仅 `agent` 模式就绪后返回。
    #[serde(default)]
    pub ws_endpoint: Option<String>,
    pub bridge_port: Option<u16>,
    pub started_at: String,
    pub needs_human: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KernelInfo {
    pub version: String,
    pub status: String,
    pub published_at: String,
    pub patches_public: bool,
    pub notes: String,
    pub installed: bool,
    pub executable_path: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStateResponse {
    pub groups: Vec<String>,
    pub profiles: Vec<Profile>,
    pub proxies: Vec<ProxyView>,
    pub extensions: Vec<ExtensionItem>,
    pub settings: AppSettings,
    pub running_sessions: Vec<RunningSessionView>,
    pub kernels: Vec<KernelInfo>,
    pub data_dir: String,
    pub dpapi_protected: bool,
    #[serde(default)]
    pub mcp_tool_count: usize,
}

fn default_true() -> bool {
    true
}

fn default_start_url() -> String {
    "https://pingip.co/".to_string()
}

fn default_geolocation_mode() -> String {
    "prompt".to_string()
}

fn default_webrtc_policy() -> String {
    "disable_non_proxied_udp".to_string()
}

fn default_dnt() -> String {
    "default".to_string()
}

fn default_webgpu_policy() -> String {
    "disabled".to_string()
}

fn default_device_scale_factor() -> f64 {
    1.0
}
