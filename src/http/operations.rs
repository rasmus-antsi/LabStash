use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::{
    AppState,
    auth::Auth,
    domain::stock::{self, NewOperation, Operation, OperationQuery, Outcome},
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/operations", get(list).post(create))
        .route("/v1/operations/{id}/undo", post(undo))
}

#[derive(Deserialize)]
struct UndoRequest {
    request_id: String,
}

/// 201 for a new operation, 200 when a retry matched an earlier one.
fn respond(outcome: Outcome) -> (StatusCode, Json<Operation>) {
    match outcome {
        Outcome::Created(op) => (StatusCode::CREATED, Json(op)),
        Outcome::Replayed(op) => (StatusCode::OK, Json(op)),
    }
}

async fn list(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Query(query): Query<OperationQuery>,
) -> Result<Json<Vec<Operation>>, AppError> {
    Ok(Json(stock::list(&pool, &auth, query).await?))
}

async fn create(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Json(new): Json<NewOperation>,
) -> Result<(StatusCode, Json<Operation>), AppError> {
    Ok(respond(stock::apply(&pool, &auth, new).await?))
}

async fn undo(
    State(pool): State<SqlitePool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(req): Json<UndoRequest>,
) -> Result<(StatusCode, Json<Operation>), AppError> {
    Ok(respond(stock::undo(&pool, &auth, id, req.request_id).await?))
}
