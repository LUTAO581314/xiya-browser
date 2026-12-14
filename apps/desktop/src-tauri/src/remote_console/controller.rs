use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Bytes;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::auth::SessionStore;

// ---------------------------------------------------------------------------
// 运行状态与桌面端视图
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub(super) struct CachedThumbnail {
    pub(super) jpeg: Bytes,
    pub(super) captured_at: Instant,
}

#[derive(Clone)]
pub struct Controller {
    pub(super) inner: Arc<Mutex<Runtime>>,
    /// 全部远程登录会话；重启服务时保留，重置口令时整体清空。
    pub(super) session_store: Arc<SessionStore>,
    pub(super) thumbnail_cache: Arc<Mutex<HashMap<String, CachedThumbnail>>>,
    pub(crate) online: Arc<AtomicUsize>,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Runtime::default())),
            session_store: Arc::new(SessionStore::new()),
            thumbnail_cache: Arc::new(Mutex::new(HashMap::new())),
            online: Arc::new(AtomicUsize::new(0)),
        }
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    pub(super) port: Option<u16>,
    /// 实际绑定的套接字地址（含监听 IP），供反向中继选择正确目标。
    pub(super) address: Option<SocketAddr>,
    pub(super) accept: Option<JoinHandle<()>>,
    pub(super) error: Option<String>,
    pub(super) shutdown: Option<watch::Sender<bool>>,
}

impl Controller {
    pub fn stop(&self) {
        if let Ok(mut runtime) = self.inner.lock() {
            runtime.stop();
        }
    }

    /// 本机访问远程监工服务的实际目标地址：`ip:port`。
    ///
    /// 监听 `0.0.0.0`（所有网卡）时，本机回环访问使用 `127.0.0.1:{port}`；
    /// 监听具体网卡地址时直接使用该地址，避免反向中继误连回环导致 502。
    pub(crate) fn local_target(&self) -> Option<String> {
        let runtime = self.inner.lock().ok()?;
        runtime.address.map(target_from_addr)
    }

    /// 清空全部远程登录会话（重置口令 / 主动登出全部设备）。
    pub fn clear_sessions(&self) {
        self.session_store.clear();
    }
}

impl Runtime {
    pub(super) fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = self.accept.take() {
            task.abort();
        }
        self.port = None;
        self.address = None;
    }
}

/// 把监听套接字地址转换为本机访问目标：未指定 IP（0.0.0.0 / ::）时退回回环。
pub(super) fn target_from_addr(addr: SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        format!("127.0.0.1:{}", addr.port())
    } else {
        addr.to_string()
    }
}
