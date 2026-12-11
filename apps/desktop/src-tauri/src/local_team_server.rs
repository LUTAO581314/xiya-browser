//! 本机内嵌 Team Server 控制器：允许用户在桌面端一键启动/停止本机 Team Server，
//! 无需单独下载命令行服务端或配置 Docker；数据保存在 `<data_dir>/team-server`。

use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::remote_console::{detect_network_addresses, NetworkAddress};
use crate::AppContext;

pub const DEFAULT_PORT: u16 = 18900;
pub const DEFAULT_BIND_HOST: &str = "0.0.0.0";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LocalTeamServerConfig {
    /// 是否启用本机 Team Server（启用时随客户端启动自动运行）。
    pub enabled: bool,
    /// 监听 IPv4 地址：默认 `0.0.0.0`（允许局域网 / Tailscale 成员连接），或 `127.0.0.1` 仅本机。
    pub bind_host: String,
    /// 监听端口，默认 `18900`。
    pub port: u16,
}

impl Default for LocalTeamServerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_host: DEFAULT_BIND_HOST.to_string(),
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTeamServerStatus {
    pub enabled: bool,
    pub running: bool,
    pub bind_host: String,
    pub port: u16,
    pub version: String,
    pub local_url: String,
    pub lan_urls: Vec<String>,
    pub data_dir: String,
    pub error: Option<String>,
    pub network_addresses: Vec<NetworkAddress>,
}

#[derive(Default)]
struct Runtime {
    port: Option<u16>,
    bind_host: Option<String>,
    error: Option<String>,
    shutdown: Option<watch::Sender<bool>>,
    task: Option<JoinHandle<()>>,
}

#[derive(Clone, Default)]
pub struct Controller {
    inner: Arc<Mutex<Runtime>>,
}

pub fn team_server_data_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("team-server")
}

pub fn validate_config(config: &LocalTeamServerConfig, allow_ephemeral_port: bool) -> Result<Ipv4Addr, String> {
    let host = config.bind_host.trim();
    let ip: Ipv4Addr = host
        .parse::<Ipv4Addr>()
        .map_err(|_| "监听地址请填写有效的本机 IPv4 地址（如 0.0.0.0 或 127.0.0.1）".to_string())?;
    if !allow_ephemeral_port && config.port < 1024 {
        return Err("监听端口需在 1024 ~ 65535 之间".to_string());
    }
    Ok(ip)
}

fn collect_lan_urls(bind_host: &str, port: u16, addresses: &[NetworkAddress]) -> Vec<String> {
    let mut urls = Vec::new();
    let host = bind_host.trim();
    if host == "0.0.0.0" {
        let mut sorted: Vec<&NetworkAddress> = addresses
            .iter()
            .filter(|item| item.kind != "loopback" && item.kind != "virtual")
            .collect();
        sorted.sort_by_key(|item| match item.kind.as_str() {
            "tailscale" => 0,
            "lan" => 1,
            _ => 2,
        });
        for item in sorted {
            let url = format!("http://{}:{port}", item.address);
            if !urls.contains(&url) {
                urls.push(url);
            }
        }
    } else if host != "127.0.0.1" && !host.is_empty() {
        urls.push(format!("http://{host}:{port}"));
    }
    urls
}

impl Controller {
    fn take_running(&self) -> (Option<watch::Sender<bool>>, Option<JoinHandle<()>>) {
        let Ok(mut runtime) = self.inner.lock() else {
            return (None, None);
        };
        runtime.port = None;
        runtime.bind_host = None;
        (runtime.shutdown.take(), runtime.task.take())
    }

    pub fn stop(&self) {
        let (shutdown, task) = self.take_running();
        if let Some(tx) = shutdown {
            let _ = tx.send(true);
        }
        if let Some(handle) = task {
            handle.abort();
        }
    }

    async fn stop_and_wait(&self) {
        let (shutdown, task) = self.take_running();
        if let Some(tx) = shutdown {
            let _ = tx.send(true);
        }
        if let Some(handle) = task {
            if tokio::time::timeout(Duration::from_millis(600), handle)
                .await
                .is_err()
            {
                // Timed out waiting for graceful shutdown; task handle was moved into timeout.
            }
        }
    }

    pub fn status(&self, data_dir: &Path, config: &LocalTeamServerConfig) -> LocalTeamServerStatus {
        let (running_port, running_host, error) = self
            .inner
            .lock()
            .map(|r| (r.port, r.bind_host.clone(), r.error.clone()))
            .unwrap_or((None, None, Some("本机 Team 服务状态锁异常".to_string())));

        let effective_port = running_port.unwrap_or(config.port);
        let effective_host = running_host.unwrap_or_else(|| config.bind_host.clone());
        let network_addresses = detect_network_addresses();
        let lan_urls = if running_port.is_some() {
            collect_lan_urls(&effective_host, effective_port, &network_addresses)
        } else {
            Vec::new()
        };

        LocalTeamServerStatus {
            enabled: config.enabled,
            running: running_port.is_some(),
            bind_host: effective_host,
            port: effective_port,
            version: xiya_team_server::VERSION.to_string(),
            local_url: format!("http://127.0.0.1:{effective_port}"),
            lan_urls,
            data_dir: team_server_data_dir(data_dir).to_string_lossy().into_owned(),
            error,
            network_addresses,
        }
    }

    pub async fn apply(
        &self,
        data_dir: &Path,
        config: &LocalTeamServerConfig,
    ) -> LocalTeamServerStatus {
        self.apply_inner(data_dir, config, false).await
    }

    async fn apply_inner(
        &self,
        data_dir: &Path,
        config: &LocalTeamServerConfig,
        allow_ephemeral_port: bool,
    ) -> LocalTeamServerStatus {
        self.stop_and_wait().await;

        if !config.enabled {
            if let Ok(mut runtime) = self.inner.lock() {
                runtime.error = None;
            }
            return self.status(data_dir, config);
        }

        let ip = match validate_config(config, allow_ephemeral_port) {
            Ok(ip) => ip,
            Err(err) => {
                if let Ok(mut runtime) = self.inner.lock() {
                    runtime.error = Some(err);
                }
                return self.status(data_dir, config);
            }
        };

        let listener = match TcpListener::bind((IpAddr::V4(ip), config.port)).await {
            Ok(listener) => listener,
            Err(err) => {
                if let Ok(mut runtime) = self.inner.lock() {
                    runtime.error = Some(format!(
                        "启动失败（{ip}:{}）：{err}。若本机已有独立 Team Server 运行，可直接点击下方「检测服务」连接，或更换端口。",
                        config.port
                    ));
                }
                return self.status(data_dir, config);
            }
        };

        let bound_port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(err) => {
                if let Ok(mut runtime) = self.inner.lock() {
                    runtime.error = Some(format!("获取监听端口失败：{err}"));
                }
                return self.status(data_dir, config);
            }
        };

        let server_data_dir = team_server_data_dir(data_dir);
        let server_config = xiya_team_server::Config {
            bind: format!("{ip}:{bound_port}"),
            data_dir: server_data_dir,
            lock_ttl: xiya_team_server::config::DEFAULT_LOCK_TTL_SECS,
            max_snapshot_bytes: (xiya_team_server::config::DEFAULT_MAX_SNAPSHOT_MB as usize)
                .saturating_mul(1024 * 1024),
            max_media_bytes: (xiya_team_server::config::DEFAULT_MAX_MEDIA_MB as usize)
                .saturating_mul(1024 * 1024),
            media_pool_max_bytes: xiya_team_server::config::DEFAULT_MEDIA_POOL_MAX_MB
                .saturating_mul(1024 * 1024),
            media_retention_hours: xiya_team_server::config::DEFAULT_MEDIA_RETENTION_HOURS,
        };

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let runtime_ref = self.inner.clone();
        let task = tokio::spawn(async move {
            let shutdown_fut = async move {
                while !*shutdown_rx.borrow() {
                    if shutdown_rx.changed().await.is_err() {
                        break;
                    }
                }
            };
            let result =
                xiya_team_server::serve_with_shutdown(listener, server_config, shutdown_fut).await;
            if let Ok(mut runtime) = runtime_ref.lock() {
                runtime.port = None;
                runtime.bind_host = None;
                if let Err(err) = result {
                    runtime.error = Some(format!("本机 Team 服务异常退出：{err}"));
                }
            }
        });

        if let Ok(mut runtime) = self.inner.lock() {
            runtime.port = Some(bound_port);
            runtime.bind_host = Some(ip.to_string());
            runtime.error = None;
            runtime.shutdown = Some(shutdown_tx);
            runtime.task = Some(task);
        }

        self.status(data_dir, config)
    }
}

pub async fn start_if_enabled(app: AppHandle) {
    let ctx = app.state::<AppContext>();
    let Ok(config) = ctx.read(|state| Ok(state.local_team_server.clone())) else {
        return;
    };
    if config.enabled {
        let _ = ctx.local_team_server.apply(&ctx.data_dir, &config).await;
    }
}

#[tauri::command]
pub async fn get_local_team_server(
    ctx: State<'_, AppContext>,
) -> Result<LocalTeamServerStatus, String> {
    let config = ctx.read(|state| Ok(state.local_team_server.clone()))?;
    Ok(ctx.local_team_server.status(&ctx.data_dir, &config))
}

#[tauri::command]
pub async fn save_local_team_server(
    ctx: State<'_, AppContext>,
    mut config: LocalTeamServerConfig,
) -> Result<LocalTeamServerStatus, String> {
    config.bind_host = config.bind_host.trim().to_string();
    if config.bind_host.is_empty() {
        config.bind_host = DEFAULT_BIND_HOST.to_string();
    }
    if config.enabled {
        validate_config(&config, false)?;
    }
    let saved = ctx.change(|state| {
        state.local_team_server = config.clone();
        Ok(config)
    })?;
    Ok(ctx.local_team_server.apply(&ctx.data_dir, &saved).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ipv4_and_port_bounds() {
        let ok = LocalTeamServerConfig {
            enabled: true,
            bind_host: "0.0.0.0".into(),
            port: 18900,
        };
        assert_eq!(validate_config(&ok, false).unwrap(), Ipv4Addr::UNSPECIFIED);

        let bad_host = LocalTeamServerConfig {
            enabled: true,
            bind_host: "not-an-ip".into(),
            port: 18900,
        };
        assert!(validate_config(&bad_host, false).is_err());

        let bad_port = LocalTeamServerConfig {
            enabled: true,
            bind_host: "127.0.0.1".into(),
            port: 80,
        };
        assert!(validate_config(&bad_port, false).is_err());
    }

    #[tokio::test]
    async fn embedded_local_team_server_serves_health_and_stops_cleanly() {
        let temp_dir = std::env::temp_dir().join(format!(
            "xiya-local-team-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let controller = Controller::default();
        let cfg = LocalTeamServerConfig {
            enabled: true,
            bind_host: "127.0.0.1".into(),
            port: 0,
        };
        let status = controller.apply_inner(&temp_dir, &cfg, true).await;
        assert!(status.running, "error: {:?}", status.error);
        assert!(status.port > 0);
        assert_eq!(status.version, xiya_team_server::VERSION);

        let health_url = format!("{}/health", status.local_url);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client.get(&health_url).send().await.unwrap();
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["version"], xiya_team_server::VERSION);
        assert_eq!(body["bootstrapped"], false);

        let stopped = controller
            .apply_inner(
                &temp_dir,
                &LocalTeamServerConfig {
                    enabled: false,
                    ..cfg
                },
                true,
            )
            .await;
        assert!(!stopped.running);
        assert!(stopped.error.is_none());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn collect_lan_urls_excludes_virtual_and_loopback_and_prefers_tailscale() {
        let addrs = vec![
            NetworkAddress {
                address: "127.0.0.1".into(),
                label: "本机 127.0.0.1".into(),
                kind: "loopback".into(),
            },
            NetworkAddress {
                address: "10.20.0.1".into(),
                label: "虚拟网卡 10.20.0.1（Karing TUN Network Adapter）".into(),
                kind: "virtual".into(),
            },
            NetworkAddress {
                address: "192.168.1.25".into(),
                label: "局域网 192.168.1.25（WLAN）".into(),
                kind: "lan".into(),
            },
            NetworkAddress {
                address: "100.64.0.99".into(),
                label: "Tailscale 100.64.0.99（Tailscale）".into(),
                kind: "tailscale".into(),
            },
        ];
        let urls = collect_lan_urls("0.0.0.0", 18900, &addrs);
        assert_eq!(
            urls,
            vec![
                "http://100.64.0.99:18900".to_string(),
                "http://192.168.1.25:18900".to_string(),
            ]
        );
    }
}
