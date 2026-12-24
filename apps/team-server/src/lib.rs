use std::net::SocketAddr;

pub mod api;
pub mod audit;
pub mod auth;
pub mod config;
pub mod db;
mod devices;
pub mod error;
pub mod hub;
pub mod locks;
pub mod rbac;
pub mod relay;
pub mod relay_edge;
mod relay_guard;
mod resources;
pub mod state;
pub mod sync;

pub use api::{build_router, ClientMeta};
pub use config::Config;
pub use error::AppError;
pub use state::AppState;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Run the Team Server on an already-bound listener until `shutdown` resolves.
/// Used by the desktop client to host an embedded local Team Server in-process.
pub async fn serve_with_shutdown(
    listener: tokio::net::TcpListener,
    config: Config,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let state = AppState::new(config)?;
    let sweep_handle = hub::spawn_media_sweep_task(state.clone());
    let app = build_router(state);
    let result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .tcp_nodelay(true)
    .with_graceful_shutdown(shutdown)
    .await;
    sweep_handle.abort();
    result?;
    Ok(())
}
