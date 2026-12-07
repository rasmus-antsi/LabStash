use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::{
        shopping::{self, Entry},
        units::{self, NewUnit, Unit},
    },
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/items/{id}/units", get(list).post(create))
        .route("/v1/shopping-list", get(shopping_list))
}

async fn list(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(item_id): Path<i64>,
) -> Result<Json<Vec<Unit>>, AppError> {
    Ok(Json(units::list(&pool, &auth, item_id).await?))
}

async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(item_id): Path<i64>,
    Json(new): Json<NewUnit>,
) -> Result<(StatusCode, Json<Unit>), AppError> {
    Ok((
        StatusCode::CREATED,
        Json(units::create(&pool, &auth, item_id, new).await?),
    ))
}

async fn shopping_list(
    State(pool): State<PgPool>,
    auth: Auth,
) -> Result<Json<Vec<Entry>>, AppError> {
    Ok(Json(shopping::list(&pool, &auth).await?))
}
