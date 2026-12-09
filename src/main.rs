use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // One line per request and any internal errors. RUST_LOG overrides, e.g.
    // RUST_LOG=labstash=debug,tower_http=debug for request details.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("labstash=info,tower_http=info")),
        )
        // Colours only in a terminal; Railway's log viewer would show the escape codes.
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let url = std::env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_string());

    let config = labstash::Config {
        bootstrap_token: std::env::var("BOOTSTRAP_TOKEN")
            .ok()
            .filter(|t| !t.is_empty()),
        public_host: std::env::var("PUBLIC_HOST").ok().filter(|h| !h.is_empty()),
        web_origins: std::env::var("WEB_ORIGIN")
            .unwrap_or_default()
            .split(',')
            .map(|o| o.trim().trim_end_matches('/').to_string())
            .filter(|o| !o.is_empty())
            .collect(),
    };

    let pool = labstash::connect(&url).await?;
    let app = labstash::app(pool.clone(), config);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await?;
    tracing::info!(
        "labstash {} listening on port {port}",
        env!("CARGO_PKG_VERSION")
    );
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    pool.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// Resolves on Ctrl-C or SIGTERM (what Railway and Docker send on redeploy). The server
/// then stops accepting connections and finishes the requests already running.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutting down, finishing requests in flight");
}
