use axum::{
    Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use serde::Deserialize;
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::stock::{self, NewOperation, Operation, OperationQuery, Outcome},
    error::{AppError, ErrorBody},
    http::extract::{Json, Path, Query},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/operations", get(list).post(create))
        .route("/v1/operations/{id}/undo", post(undo))
}

#[derive(Deserialize, utoipa::ToSchema)]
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

/// Operations, newest first.
#[utoipa::path(get, path = "/v1/operations", operation_id = "listOperations", tag = "operations", params(OperationQuery),
    responses((status = 200, body = Vec<Operation>)))]
async fn list(
    State(pool): State<PgPool>,
    auth: Auth,
    Query(query): Query<OperationQuery>,
) -> Result<Json<Vec<Operation>>, AppError> {
    Ok(Json(stock::list(&pool, &auth, query).await?))
}

/// Applies stock lines and unit changes together. A move is two lines.
/// Retrying with the same request_id returns the first result with 200.
#[utoipa::path(post, path = "/v1/operations", operation_id = "createOperation", tag = "operations", request_body = NewOperation,
    responses((status = 201, description = "Applied", body = Operation),
              (status = 200, description = "A retry; nothing changed again", body = Operation),
              (status = 409, description = "Not enough stock, or request_id was used for a different operation", body = ErrorBody)))]
async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(new): Json<NewOperation>,
) -> Result<(StatusCode, Json<Operation>), AppError> {
    Ok(respond(stock::apply(&pool, &auth, new).await?))
}

/// Undoes an operation with a new, opposite one.
#[utoipa::path(post, path = "/v1/operations/{id}/undo", operation_id = "undoOperation", tag = "operations", params(("id" = i64, Path, description = "Operation id")), request_body = UndoRequest,
    responses((status = 201, description = "Undone", body = Operation),
              (status = 200, description = "A retry; nothing changed again", body = Operation),
              (status = 409, description = "Already undone, a unit changed since, or not enough stock to take back", body = ErrorBody)))]
async fn undo(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(req): Json<UndoRequest>,
) -> Result<(StatusCode, Json<Operation>), AppError> {
    Ok(respond(
        stock::undo(&pool, &auth, id, req.request_id).await?,
    ))
}
