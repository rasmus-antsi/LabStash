use axum::{Router, extract::State, http::StatusCode, routing::get};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::items::{self, Item, ItemPatch, ItemSearch, NewItem},
    error::{AppError, ErrorBody},
    http::extract::{Json, Path, Query},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/items", get(search).post(create))
        .route("/v1/items/{id}", get(get_one).patch(update).delete(remove))
}

/// `?q=10k resistor&category=resistor&attr.package=0805&include_archived=true`
/// Searches items. Values are matched loosely: 10k, 4k7 and 0.1u all work.
/// Filter on any attribute with `attr.<key>=<value>`, e.g. `attr.package=0805`.
#[utoipa::path(get, path = "/v1/items", operation_id = "searchItems", tag = "items",
    params(("q" = Option<String>, Query, description = "Words and values, e.g. `10k resistor`"),
           ("category" = Option<String>, Query, description = "e.g. `resistor`"),
           ("include_archived" = Option<bool>, Query, description = "Default false")),
    responses((status = 200, body = Vec<Item>),
              (status = 422, description = "Unknown parameter or bad value", body = ErrorBody)))]
async fn search(
    State(pool): State<PgPool>,
    auth: Auth,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Vec<Item>>, AppError> {
    let mut search = ItemSearch::default();
    for (key, value) in params {
        match key.as_str() {
            "q" => search.q = Some(value),
            "category" => search.category = Some(value),
            "include_archived" => {
                search.include_archived = value.parse().map_err(|_| {
                    AppError::Unprocessable("include_archived must be true or false".into())
                })?
            }
            _ => match key.strip_prefix("attr.") {
                Some(attr) => search.attributes.push((attr.to_string(), value)),
                None => {
                    return Err(AppError::Unprocessable(format!(
                        "unknown parameter \"{key}\""
                    )));
                }
            },
        }
    }
    Ok(Json(items::search(&pool, &auth, search).await?))
}

/// Creates an item. Names, categories and attribute values follow docs/CONVENTIONS.md.
#[utoipa::path(post, path = "/v1/items", operation_id = "createItem", tag = "items", request_body = NewItem,
    responses((status = 201, body = Item), (status = 409, description = "Name already used", body = ErrorBody)))]
async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(new): Json<NewItem>,
) -> Result<(StatusCode, Json<Item>), AppError> {
    Ok((
        StatusCode::CREATED,
        Json(items::create(&pool, &auth, new).await?),
    ))
}

/// One item with its stock and units.
#[utoipa::path(get, path = "/v1/items/{id}", operation_id = "getItem", tag = "items", params(("id" = i64, Path, description = "Item id")), responses((status = 200, body = Item)))]
async fn get_one(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<Json<Item>, AppError> {
    Ok(Json(items::get(&pool, &auth, id).await?))
}

/// Changes an item. `"archived": true` archives it.
#[utoipa::path(patch, path = "/v1/items/{id}", operation_id = "updateItem", tag = "items", params(("id" = i64, Path, description = "Item id")), request_body = ItemPatch,
    responses((status = 200, body = Item), (status = 409, description = "Name already used", body = ErrorBody)))]
async fn update(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<ItemPatch>,
) -> Result<Json<Item>, AppError> {
    Ok(Json(items::patch(&pool, &auth, id, patch).await?))
}

/// Deletes an item for good, with its stock, units and history lines. Operations that
/// lose only some of their lines can no longer be undone. To hide an item but keep its
/// history, archive it with PATCH instead.
#[utoipa::path(delete, path = "/v1/items/{id}", operation_id = "deleteItem", tag = "items", params(("id" = i64, Path, description = "Item id")),
    responses((status = 204, description = "Deleted")))]
async fn remove(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    items::delete(&pool, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
