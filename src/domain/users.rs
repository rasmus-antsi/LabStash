//! Actors (people and agents), setup, and login.

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier},
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use super::keys::{self, CreatedKey};
use crate::{
    auth::{self, Auth, Role, Scope},
    error::AppError,
};

const LOGIN_KEY_LIFETIME: &str = "+30 days";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum ActorKind {
    User,
    Agent,
}

/// An actor as returned by the API. No password hash.
#[derive(Debug, Serialize, FromRow)]
pub struct Actor {
    pub id: i64,
    pub kind: ActorKind,
    pub name: String,
    pub email: Option<String>,
    pub role: Role,
    pub disabled_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NewActor {
    pub kind: ActorKind,
    pub name: String,
    pub role: Role,
    /// Users need email and password; agents have neither and use keys only.
    pub email: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ActorPatch {
    pub name: Option<String>,
    pub role: Option<Role>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    pub token: String,
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct SetupResponse {
    pub actor: Actor,
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize)]
pub struct LoginResponse {
    pub key: String,
    pub expires_at: Option<String>,
}

pub async fn list(pool: &SqlitePool, auth: &Auth) -> Result<Vec<Actor>, AppError> {
    auth::require(auth, Scope::Admin)?;
    let actors = sqlx::query_as::<_, Actor>(
        "SELECT id, kind, name, email, role, disabled_at FROM actor ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(actors)
}

pub async fn create(pool: &SqlitePool, auth: &Auth, new: NewActor) -> Result<Actor, AppError> {
    auth::require(auth, Scope::Admin)?;
    let password_hash = match (new.kind, &new.email, new.password) {
        (ActorKind::User, Some(_), Some(password)) => Some(hash_password(password).await?),
        (ActorKind::User, _, _) => {
            return Err(AppError::Unprocessable("users need email and password".into()));
        }
        (ActorKind::Agent, None, None) if new.role != Role::Owner => None,
        (ActorKind::Agent, _, _) => {
            return Err(AppError::Unprocessable(
                "agents have no email or password and can't be owner".into(),
            ));
        }
    };
    let actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor (kind, name, email, password_hash, role) VALUES (?, ?, ?, ?, ?)
         RETURNING id, kind, name, email, role, disabled_at",
    )
    .bind(new.kind)
    .bind(new.name)
    .bind(new.email)
    .bind(password_hash)
    .bind(new.role)
    .fetch_one(pool)
    .await?;
    Ok(actor)
}

/// Change name or role, or disable/re-enable. Disabling cuts off all the actor's keys
/// at once, because every request checks `disabled_at`.
pub async fn patch(
    pool: &SqlitePool,
    auth: &Auth,
    id: i64,
    patch: ActorPatch,
) -> Result<Actor, AppError> {
    auth::require(auth, Scope::Admin)?;
    let disabled = patch.disabled.map(|d| if d { 1 } else { 0 });
    sqlx::query_as::<_, Actor>(
        "UPDATE actor SET
             name = COALESCE(?, name),
             role = COALESCE(?, role),
             disabled_at = CASE ?
                 WHEN 1 THEN COALESCE(disabled_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                 WHEN 0 THEN NULL
                 ELSE disabled_at
             END
         WHERE id = ?
         RETURNING id, kind, name, email, role, disabled_at",
    )
    .bind(patch.name)
    .bind(patch.role)
    .bind(disabled)
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)
}

/// Creates the first owner. Wrong or unset token is 401; once anyone exists, 409.
pub async fn setup(
    pool: &SqlitePool,
    bootstrap_token: Option<&str>,
    req: SetupRequest,
) -> Result<SetupResponse, AppError> {
    let token_ok = bootstrap_token
        .is_some_and(|expected| auth::constant_time_eq(expected.as_bytes(), req.token.as_bytes()));
    if !token_ok {
        return Err(AppError::Unauthorized);
    }
    let password_hash = hash_password(req.password).await?;

    // IMMEDIATE takes the write lock now, so two setups can't both see "no users".
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM actor")
        .fetch_one(&mut *tx)
        .await?;
    if existing > 0 {
        return Err(AppError::Conflict("already set up".into()));
    }
    let actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor (kind, name, email, password_hash, role)
         VALUES ('user', ?, ?, ?, 'owner')
         RETURNING id, kind, name, email, role, disabled_at",
    )
    .bind(req.name)
    .bind(req.email)
    .bind(password_hash)
    .fetch_one(&mut *tx)
    .await?;
    let CreatedKey { key, .. } = keys::insert(&mut tx, actor.id, "setup", &Scope::ALL, None).await?;
    tx.commit().await?;
    Ok(SetupResponse { actor, key })
}

#[derive(FromRow)]
struct LoginRow {
    id: i64,
    password_hash: Option<String>,
    disabled_at: Option<String>,
}

/// Email + password -> a key that expires in 30 days. Every failure is the same 401,
/// so the response doesn't reveal which emails exist.
pub async fn login(pool: &SqlitePool, req: LoginRequest) -> Result<LoginResponse, AppError> {
    let row = sqlx::query_as::<_, LoginRow>(
        "SELECT id, password_hash, disabled_at FROM actor WHERE kind = 'user' AND email = ?",
    )
    .bind(&req.email)
    .fetch_optional(pool)
    .await?;
    let Some(LoginRow { id, password_hash: Some(hash), disabled_at: None }) = row else {
        return Err(AppError::Unauthorized);
    };
    if !verify_password(req.password, hash).await? {
        return Err(AppError::Unauthorized);
    }

    // All scopes: the role limits what the key can do, and a later role change
    // takes effect without logging in again.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let expires_at: String =
        sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?)")
            .bind(LOGIN_KEY_LIFETIME)
            .fetch_one(&mut *tx)
            .await?;
    let created = keys::insert(&mut tx, id, "login", &Scope::ALL, Some(&expires_at)).await?;
    tx.commit().await?;
    Ok(LoginResponse { key: created.key, expires_at: created.info.expires_at })
}

/// Argon2 is slow on purpose. `spawn_blocking` runs it on a thread meant for
/// blocking work, so it doesn't stall other requests.
async fn hash_password(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| AppError::Internal(format!("hash password: {e}")))
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

async fn verify_password(password: String, hash: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .verify_password(password.as_bytes(), hash.as_str())
            .is_ok()
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))
}
