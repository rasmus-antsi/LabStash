use axum::{
    Router,
    extract::State,
    http::StatusCode,
    routing::{delete, get},
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::keys::{self, ApiKey, CreatedKey, NewKey},
    error::AppError,
    http::extract::{Json, Path},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/keys", get(list).post(create))
        .route("/v1/keys/{id}", delete(revoke))
}

/// Your keys; with admin, everyone's. Secrets are never listed.
#[utoipa::path(get, path = "/v1/keys", operation_id = "listKeys", tag = "keys", responses((status = 200, body = Vec<ApiKey>)))]
async fn list(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Vec<ApiKey>>, AppError> {
    Ok(Json(keys::list(&pool, &auth).await?))
}

/// Creates a key. Its scopes must be ones you can use; for someone else, admin.
/// The secret is in the response once.
#[utoipa::path(post, path = "/v1/keys", operation_id = "createKey", tag = "keys", request_body = NewKey,
    responses((status = 201, body = CreatedKey)))]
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

/// Revokes a key: your own, or anyone's with admin.
#[utoipa::path(delete, path = "/v1/keys/{id}", operation_id = "revokeKey", tag = "keys", params(("id" = i64, Path, description = "Key id")),
    responses((status = 204, description = "Revoked")))]
async fn revoke(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    keys::revoke(&pool, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
