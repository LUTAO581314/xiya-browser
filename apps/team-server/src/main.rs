use std::net::SocketAddr;

use xiya_team_server::{build_router, AppState, Config};

fn worker_threads_from_env() -> usize {
    std::env::var("XIYA_WORKER_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .map(|value| value.clamp(1, 16))
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get().clamp(1, 4))
                .unwrap_or(2)
        })
}

fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let worker_threads = worker_threads_from_env();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .max_blocking_threads(8)
        .thread_stack_size(1024 * 1024)
        .enable_all()
        .build()?;

    runtime.block_on(async_main())
}

async fn async_main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = Config::from_env();
    let bind = config.bind.clone();
    let data_dir = config.data_dir.clone();

    let state = AppState::new(config)?;
    let _sweep_handle = xiya_team_server::hub::spawn_media_sweep_task(state.clone());
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!(
        "xiya-team-server {} listening on http://{} (data dir: {})",
        xiya_team_server::VERSION,
        bind,
        data_dir.display()
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .tcp_nodelay(true)
    .await?;
    Ok(())
}
