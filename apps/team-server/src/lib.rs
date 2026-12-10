pub mod api;
pub mod audit;
pub mod auth;
pub mod config;
pub mod db;
mod devices;
pub mod error;
pub mod locks;
pub mod rbac;
pub mod relay;
mod resources;
pub mod state;
pub mod sync;

pub use api::build_router;
pub use config::Config;
pub use error::AppError;
pub use state::AppState;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
