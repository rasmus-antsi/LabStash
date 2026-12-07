use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch},
};
use sqlx::SqlitePool;

use crate::{
    domain::locations::{self, Location, LocationPatch, NewLocation},
    error::AppError,
};

pub fn routes() -> Router<SqlitePool> {
    Router::new()
        .route("/v1/locations", get(list).post(create))
        .route("/v1/locations/{id}", patch(update))
}

async fn list(State(pool): State<SqlitePool>) -> Result<Json<Vec<Location>>, AppError> {
    Ok(Json(locations::list(&pool).await?))
}

async fn create(
    State(pool): State<SqlitePool>,
    Json(new): Json<NewLocation>,
) -> Result<(StatusCode, Json<Location>), AppError> {
    let location = locations::create(&pool, new).await?;
    Ok((StatusCode::CREATED, Json(location)))
}

async fn update(
    State(pool): State<SqlitePool>,
    Path(id): Path<i64>,
    Json(patch): Json<LocationPatch>,
) -> Result<Json<Location>, AppError> {
    Ok(Json(locations::patch(&pool, id, patch).await?))
}
