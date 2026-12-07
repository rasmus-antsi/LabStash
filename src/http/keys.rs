use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get},
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::keys::{self, ApiKey, CreatedKey, NewKey},
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/keys", get(list).post(create))
        .route("/v1/keys/{id}", delete(revoke))
}

async fn list(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Vec<ApiKey>>, AppError> {
    Ok(Json(keys::list(&pool, &auth).await?))
}

async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(new): Json<NewKey>,
) -> Result<(StatusCode, Json<CreatedKey>), AppError> {
    Ok((
        StatusCode::CREATED,
        Json(keys::create(&pool, &auth, new).await?),
    ))
}

async fn revoke(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    keys::revoke(&pool, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
