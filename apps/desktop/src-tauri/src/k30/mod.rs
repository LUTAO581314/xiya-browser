// K30 云机 API 模块：客户端、命令层、实时投屏桥接与数据模型统一导出
pub mod client;
pub mod commands;
pub mod egress;
pub mod models;
pub mod probe;
pub mod probe_store;
pub mod proxy_payload;
pub mod relay_client;
pub mod stream_bridge;
pub mod validation;
pub mod vpn;

#[cfg(test)]
mod tests;

pub use client::K30Client;
pub use models::*;
pub use stream_bridge::{global_stream_bridge, K30StreamEndpoints, K30StreamSessionInfo};
