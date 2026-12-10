use axum::{Router, extract::State, http::StatusCode, routing::get};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::locations::{self, Location, LocationDetail, LocationPatch, NewLocation},
    error::{AppError, ErrorBody},
    http::extract::{Json, Path},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/locations", get(list).post(create))
        .route(
            "/v1/locations/{id}",
            get(get_one).patch(update).delete(remove),
        )
}

/// Every location, storage, projects and loans.
#[utoipa::path(get, path = "/v1/locations", operation_id = "listLocations", tag = "locations", responses((status = 200, body = Vec<Location>)))]
async fn list(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Vec<Location>>, AppError> {
    Ok(Json(locations::list(&pool, &auth).await?))
}

/// Creates a location. Codes are unique (P1, P1-001).
#[utoipa::path(post, path = "/v1/locations", operation_id = "createLocation", tag = "locations", request_body = NewLocation,
    responses((status = 201, body = Location), (status = 409, description = "Code already used", body = ErrorBody)))]
async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(new): Json<NewLocation>,
) -> Result<(StatusCode, Json<Location>), AppError> {
    let location = locations::create(&pool, &auth, new).await?;
    Ok((StatusCode::CREATED, Json(location)))
}

/// Changes a location. A location can't move inside itself.
#[utoipa::path(patch, path = "/v1/locations/{id}", operation_id = "updateLocation", tag = "locations", params(("id" = i64, Path, description = "Location id")), request_body = LocationPatch,
    responses((status = 200, body = Location), (status = 409, description = "Code already used", body = ErrorBody)))]
async fn update(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<LocationPatch>,
) -> Result<Json<Location>, AppError> {
    Ok(Json(locations::patch(&pool, &auth, id, patch).await?))
}

/// A location with its children and everything inside it.
#[utoipa::path(get, path = "/v1/locations/{id}", operation_id = "getLocation", tag = "locations", params(("id" = i64, Path, description = "Location id")),
    responses((status = 200, body = LocationDetail)))]
async fn get_one(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<Json<LocationDetail>, AppError> {
    Ok(Json(locations::get(&pool, &auth, id).await?))
}

/// Deletes an empty location for good. 409 while it holds child locations, stock or units.
#[utoipa::path(delete, path = "/v1/locations/{id}", operation_id = "deleteLocation", tag = "locations", params(("id" = i64, Path, description = "Location id")),
    responses((status = 204, description = "Deleted"), (status = 409, description = "Not empty; the message says what's left", body = ErrorBody)))]
async fn remove(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
) -> Result<StatusCode, AppError> {
    locations::delete(&pool, &auth, id).await?;
    Ok(StatusCode::NO_CONTENT)
}
