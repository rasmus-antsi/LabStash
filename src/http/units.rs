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
    error::{AppError, ErrorBody},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/items/{id}/units", get(list).post(create))
        .route("/v1/shopping-list", get(shopping_list))
}

/// The units of a unit-tracked item.
#[utoipa::path(get, path = "/v1/items/{id}/units", operation_id = "listUnits", tag = "items", params(("id" = i64, Path, description = "Item id")), responses((status = 200, body = Vec<Unit>)))]
async fn list(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(item_id): Path<i64>,
) -> Result<Json<Vec<Unit>>, AppError> {
    Ok(Json(units::list(&pool, &auth, item_id).await?))
}

/// Adds a unit to a unit-tracked item. Location and label are optional.
#[utoipa::path(post, path = "/v1/items/{id}/units", operation_id = "createUnit", tag = "items", params(("id" = i64, Path, description = "Item id")), request_body = NewUnit,
    responses((status = 201, body = Unit), (status = 409, description = "Label already used", body = ErrorBody)))]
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

/// What to buy: below the minimum, or running low. Sorted by category, then name.
#[utoipa::path(get, path = "/v1/shopping-list", operation_id = "shoppingList", tag = "items", responses((status = 200, body = Vec<Entry>)))]
async fn shopping_list(
    State(pool): State<PgPool>,
    auth: Auth,
) -> Result<Json<Vec<Entry>>, AppError> {
    Ok(Json(shopping::list(&pool, &auth).await?))
}
