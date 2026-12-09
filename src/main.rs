#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    let app = labstash::app(pool, config);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await?;
    println!("listening on http://localhost:{port}");
    axum::serve(listener, app).await?;
    Ok(())
}
