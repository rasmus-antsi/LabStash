mod auth;
mod db;
mod domain;
mod error;
mod http;
mod mcp;
mod values;

use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRef, State},
    http::StatusCode,
    routing::get,
};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::error::AppError;

/// Connects to Postgres (`postgres://user:pass@host:5432/db`) and runs migrations.
/// On Railway the URL points at the private network (`*.railway.internal`).
pub async fn connect(url: &str) -> Result<PgPool, Box<dyn std::error::Error>> {
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(url)
        .await?;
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
    /// WEB_ORIGIN, comma-separated, e.g. `https://labstash-web.up.railway.app`. Browsers
    /// on these origins may call the REST API (CORS). Empty: no browser UI allowed.
    pub web_origins: Vec<String>,
}

/// Shared by all handlers. Cloned per request, so the config sits behind an Arc.
#[derive(Clone)]
pub(crate) struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
}

/// Lets handlers (and the Auth extractor) ask for just `State<PgPool>`.
impl FromRef<AppState> for PgPool {
    fn from_ref(state: &AppState) -> Self {
        state.pool.clone()
    }
}

pub fn app(pool: PgPool, config: Config) -> Router {
    let state = AppState {
        pool,
        config: Arc::new(config),
    };
    let rest = Router::new()
        .route("/health", get(health))
        .merge(http::openapi::routes())
        .merge(http::users::routes())
        .merge(http::keys::routes())
        .merge(http::locations::routes())
        .merge(http::items::routes())
        .merge(http::operations::routes())
        .merge(http::units::routes())
        .merge(http::backup::routes())
        .fallback(not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .layer(http::cors(&state.config.web_origins));
    // Merged after the CORS layer, so /mcp never answers browsers on other origins.
    rest.merge(mcp::routes(&state))
        // One INFO line per request: method, path, status, time. Headers (with the
        // Authorization key) are never logged.
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(state)
}

async fn not_found() -> AppError {
    AppError::NotFound
}

async fn method_not_allowed() -> AppError {
    AppError::Rejected(StatusCode::METHOD_NOT_ALLOWED, "method not allowed".into())
}

/// Liveness: answers "ok" when the database is reachable.
#[utoipa::path(get, path = "/health", operation_id = "health", tag = "session",
    responses((status = 200, description = "ok", body = String, content_type = "text/plain"),
              (status = 503, description = "The database is unreachable")))]
async fn health(State(pool): State<PgPool>) -> Result<&'static str, StatusCode> {
    sqlx::query("SELECT 1")
        .execute(&pool)
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok("ok")
}
