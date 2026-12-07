use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::items::{self, Item, ItemPatch, ItemSearch, NewItem},
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/items", get(search).post(create))
        .route("/v1/items/{id}", get(get_one).patch(update))
}

/// `?q=10k resistor&category=resistor&attr.package=0805&include_archived=true`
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

async fn get_one(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<Json<Item>, AppError> {
    Ok(Json(items::get(&pool, &auth, id).await?))
}

async fn update(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<ItemPatch>,
) -> Result<Json<Item>, AppError> {
    Ok(Json(items::patch(&pool, &auth, id, patch).await?))
}
