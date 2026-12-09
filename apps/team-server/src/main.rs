use xiya_team_server::{build_router, AppState, Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = Config::from_env();
    let bind = config.bind.clone();
    let data_dir = config.data_dir.clone();

    let state = AppState::new(config)?;
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!(
        "xiya-team-server {} listening on http://{} (data dir: {})",
        xiya_team_server::VERSION,
        bind,
        data_dir.display()
    );
    axum::serve(listener, app).await?;
    Ok(())
}
