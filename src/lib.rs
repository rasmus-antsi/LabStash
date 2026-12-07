mod auth;
mod domain;
mod error;
mod http;
mod mcp;
mod values;

use std::{str::FromStr, sync::Arc};

use axum::{
    Router,
    extract::{FromRef, State},
    http::StatusCode,
    routing::get,
};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

pub async fn connect(url: &str) -> Result<SqlitePool, Box<dyn std::error::Error>> {
    let options = SqliteConnectOptions::from_str(url)?
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal);
    let pool = SqlitePoolOptions::new().connect_with(options).await?;
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}

/// Settings read from the environment in main.rs and passed in, so tests can set them.
#[derive(Debug, Clone, Default)]
pub struct Config {
    /// BOOTSTRAP_TOKEN. When unset, POST /v1/setup refuses every request.
    pub bootstrap_token: Option<String>,
    /// PUBLIC_HOST, e.g. `labstash.up.railway.app` (no https://). Added to the hosts
    /// /mcp accepts; without it only localhost works.
    pub public_host: Option<String>,
}

/// Shared by all handlers. Cloned per request, so the config sits behind an Arc.
#[derive(Clone)]
pub(crate) struct AppState {
    pub pool: SqlitePool,
    pub config: Arc<Config>,
}

/// Lets handlers (and the Auth extractor) ask for just `State<SqlitePool>`.
impl FromRef<AppState> for SqlitePool {
    fn from_ref(state: &AppState) -> Self {
        state.pool.clone()
    }
}

pub fn app(pool: SqlitePool, config: Config) -> Router {
    let state = AppState { pool, config: Arc::new(config) };
    Router::new()
        .route("/health", get(health))
        .merge(http::users::routes())
        .merge(http::keys::routes())
        .merge(http::locations::routes())
        .merge(http::items::routes())
        .merge(http::operations::routes())
        .merge(mcp::routes(&state))
        .with_state(state)
}

async fn health(State(pool): State<SqlitePool>) -> Result<&'static str, StatusCode> {
    sqlx::query("SELECT 1")
        .execute(&pool)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok("ok")
}
