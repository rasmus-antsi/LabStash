use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::{get, post},
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::backup::{self, Export, ImportSummary},
    error::{AppError, ErrorBody},
    http::extract::Json,
};

/// Exports can be bigger than axum's default 2 MB body limit.
const IMPORT_LIMIT: usize = 256 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/export", get(export)).route(
        "/v1/import",
        post(import).layer(DefaultBodyLimit::max(IMPORT_LIMIT)),
    )
}

/// The whole inventory and its history as one document, without passwords or keys
/// (admin). Save it as a backup, or import it on another server.
#[utoipa::path(get, path = "/v1/export", operation_id = "exportAll", tag = "backup",
    responses((status = 200, body = Export)))]
async fn export(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Export>, AppError> {
    Ok(Json(backup::export(&pool, &auth).await?))
}

/// Restores an export on a freshly set-up server (admin). All or nothing. Ids are kept;
/// people are matched by email, and the rest come back disabled without a password.
#[utoipa::path(post, path = "/v1/import", operation_id = "importAll", tag = "backup",
    request_body = Export,
    responses((status = 201, body = ImportSummary),
              (status = 409, description = "The server already has inventory", body = ErrorBody)))]
async fn import(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(file): Json<Export>,
) -> Result<(StatusCode, Json<ImportSummary>), AppError> {
    Ok((
        StatusCode::CREATED,
        Json(backup::import(&pool, &auth, file).await?),
    ))
}
