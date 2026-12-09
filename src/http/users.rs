use axum::{
    Router,
    extract::State,
    http::StatusCode,
    routing::{get, patch, post},
};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::keys,
    domain::users::{
        self, Actor, ActorPatch, LoginRequest, LoginResponse, Me, NewActor, PasswordChange,
        SetupRequest, SetupResponse,
    },
    error::{AppError, ErrorBody},
    http::extract::{Json, Path},
};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/setup", post(setup))
        .route("/v1/login", post(login))
        .route("/v1/logout", post(logout))
        .route("/v1/me", get(me))
        .route("/v1/me/password", post(change_password))
        .route("/v1/users", get(list).post(create))
        .route("/v1/users/{id}", patch(update))
}

/// Creates the first owner. Needs BOOTSTRAP_TOKEN; refused once any user exists.
#[utoipa::path(post, path = "/v1/setup", operation_id = "setup", tag = "session", request_body = SetupRequest,
    responses((status = 201, body = SetupResponse),
              (status = 401, description = "Wrong or unset bootstrap token", body = ErrorBody),
              (status = 409, description = "Already set up", body = ErrorBody)))]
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

/// Signs in with email and password. Returns a key that expires after 30 days.
#[utoipa::path(post, path = "/v1/login", operation_id = "login", tag = "session", request_body = LoginRequest,
    responses((status = 200, body = LoginResponse),
              (status = 401, description = "Wrong email or password, or the user is disabled", body = ErrorBody)))]
async fn login(
    State(pool): State<PgPool>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<LoginResponse>, AppError> {
    Ok(Json(users::login(&pool, req).await?))
}

/// Revokes the key this request uses. Other keys keep working.
#[utoipa::path(post, path = "/v1/logout", operation_id = "logout", tag = "session",
    responses((status = 204, description = "The key is revoked")))]
async fn logout(State(pool): State<PgPool>, auth: Auth) -> Result<StatusCode, AppError> {
    keys::logout(&pool, &auth).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Who the key belongs to and what it may do. Needs no scope.
#[utoipa::path(get, path = "/v1/me", operation_id = "me", tag = "session", responses((status = 200, body = Me)))]
async fn me(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Me>, AppError> {
    Ok(Json(users::me(&pool, &auth).await?))
}

/// Changes your own password. This key stays signed in; your other sign-ins end.
#[utoipa::path(post, path = "/v1/me/password", operation_id = "changePassword", tag = "session",
    request_body = PasswordChange,
    responses((status = 204, description = "Changed")))]
async fn change_password(
    State(pool): State<PgPool>,
    auth: Auth,
    Json(change): Json<PasswordChange>,
) -> Result<StatusCode, AppError> {
    users::change_password(&pool, &auth, change).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every person and agent (admin).
#[utoipa::path(get, path = "/v1/users", operation_id = "listUsers", tag = "users", responses((status = 200, body = Vec<Actor>)))]
async fn list(State(pool): State<PgPool>, auth: Auth) -> Result<Json<Vec<Actor>>, AppError> {
    Ok(Json(users::list(&pool, &auth).await?))
}

/// Creates a person (email and password) or an agent (keys only) (admin).
#[utoipa::path(post, path = "/v1/users", operation_id = "createUser", tag = "users", request_body = NewActor,
    responses((status = 201, body = Actor), (status = 409, description = "Email already used", body = ErrorBody)))]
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

/// Renames, changes the role of, disables or sets the password of an actor (admin).
/// A new password ends that person's sign-ins. The last active owner stays.
#[utoipa::path(patch, path = "/v1/users/{id}", operation_id = "updateUser", tag = "users", params(("id" = i64, Path, description = "Actor id")), request_body = ActorPatch,
    responses((status = 200, body = Actor)))]
async fn update(
    State(pool): State<PgPool>,
    auth: Auth,
    Path(id): Path<i64>,
    Json(patch): Json<ActorPatch>,
) -> Result<Json<Actor>, AppError> {
    Ok(Json(users::patch(&pool, &auth, id, patch).await?))
}
