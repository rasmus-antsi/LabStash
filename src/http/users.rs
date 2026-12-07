use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::users::{
        self, Actor, ActorPatch, LoginRequest, LoginResponse, NewActor, SetupRequest, SetupResponse,
    },
    error::AppError,
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/setup", post(setup))
        .route("/v1/login", post(login))
        .route("/v1/users", get(list).post(create))
        .route("/v1/users/{id}", patch(update))
}

async fn setup(
    State(state): State<AppState>,
    Json(req): Json<SetupRequest>,
) -> Result<(StatusCode, Json<SetupResponse>), AppError> {
    let token = state.config.bootstrap_token.as_deref();
    Ok((
        StatusCode::CREATED,
        Json(users::setup(&state.pool, token, req).await?),
    ))
}

async fn login(
    State(pool): State<PgPool>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    Ok(Json(users::login(&pool, req).await?))
}

async fn list(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Vec<Actor>>, AppError> {
    Ok(Json(users::list(&pool, &auth).await?))
}

async fn create(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(new): Json<NewActor>,
) -> Result<(StatusCode, Json<Actor>), AppError> {
    Ok((
        StatusCode::CREATED,
        Json(users::create(&pool, &auth, new).await?),
    ))
}

async fn update(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<ActorPatch>,
) -> Result<Json<Actor>, AppError> {
    Ok(Json(users::patch(&pool, &auth, id, patch).await?))
}
