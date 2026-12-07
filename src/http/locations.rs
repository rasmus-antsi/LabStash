use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
};
use sqlx::SqlitePool;

use crate::{
    AppState,
    auth::Auth,
    domain::locations::{self, Location, LocationDetail, LocationPatch, NewLocation},
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/locations", get(list).post(create))
        .route("/v1/locations/{id}", get(get_one).patch(update))
}

async fn list(State(pool): State<SqlitePool>, auth: Auth) -> Result<Json<Vec<Location>>, AppError> {
    Ok(Json(locations::list(&pool, &auth).await?))
}

async fn create(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Json(new): Json<NewLocation>,
) -> Result<(StatusCode, Json<Location>), AppError> {
    let location = locations::create(&pool, &auth, new).await?;
    Ok((StatusCode::CREATED, Json(location)))
}

async fn update(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<LocationPatch>,
) -> Result<Json<Location>, AppError> {
    Ok(Json(locations::patch(&pool, &auth, id, patch).await?))
}

async fn get_one(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<Json<LocationDetail>, AppError> {
    Ok(Json(locations::get(&pool, &auth, id).await?))
}
