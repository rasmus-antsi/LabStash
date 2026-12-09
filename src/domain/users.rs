//! Actors (people and agents), setup, and login.

use std::sync::LazyLock;

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier},
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use super::keys::{self, ApiKey, CreatedKey};
use crate::{
    auth::{self, Auth, Role, Scope},
    error::AppError,
};

const LOGIN_KEY_LIFETIME: &str = "30 days";
const MIN_PASSWORD_LEN: usize = 8;

/// Hash of a password nobody knows, made on first use. Login checks against it
/// when the account doesn't exist, so both paths take the same time.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    Argon2::default()
        .hash_password(auth::new_key().as_bytes())
        .expect("hash dummy password")
        .to_string()
});

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum ActorKind {
    User,
    Agent,
}

/// An actor as returned by the API. No password hash.
#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct Actor {
    pub id: i64,
    pub kind: ActorKind,
    pub name: String,
    pub email: Option<String>,
    pub role: Role,
    pub disabled_at: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewActor {
    pub kind: ActorKind,
    pub name: String,
    pub role: Role,
    /// Users need email and password; agents have neither and use keys only.
    pub email: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct ActorPatch {
    pub name: Option<String>,
    pub role: Option<Role>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct SetupRequest {
    pub token: String,
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct SetupResponse {
    pub actor: Actor,
    pub key: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LoginResponse {
    pub key: String,
    pub expires_at: Option<String>,
}

/// GET /v1/me: who is calling, with which key, and what they may do.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Me {
    pub actor: Actor,
    /// The key this request used. The secret itself is never shown again.
    pub key: ApiKey,
    /// What both the role and the key allow. The UI hides what isn't here.
    pub permissions: Vec<Scope>,
}

/// Any valid key may ask about itself; no scope needed.
pub async fn me(pool: &PgPool, auth: &Auth) -> Result<Me, AppError> {
    let actor = sqlx::query_as::<_, Actor>(
        "SELECT id, kind, name, email, role, disabled_at FROM actor WHERE id = $1",
    )
    .bind(auth.actor_id)
    .fetch_one(pool)
    .await?;
    Ok(Me {
        actor,
        key: keys::current(pool, auth).await?,
        permissions: auth.permissions(),
    })
}

pub async fn list(pool: &PgPool, auth: &Auth) -> Result<Vec<Actor>, AppError> {
    auth::require(auth, Scope::Admin)?;
    let actors = sqlx::query_as::<_, Actor>(
        "SELECT id, kind, name, email, role, disabled_at FROM actor ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    Ok(actors)
}

pub async fn create(pool: &PgPool, auth: &Auth, new: NewActor) -> Result<Actor, AppError> {
    auth::require(auth, Scope::Admin)?;
    let password_hash = match (new.kind, &new.email, new.password) {
        (ActorKind::User, Some(_), Some(password)) => Some(hash_password(password).await?),
        (ActorKind::User, _, _) => {
            return Err(AppError::Unprocessable(
                "users need email and password".into(),
            ));
        }
        (ActorKind::Agent, None, None) if new.role != Role::Owner => None,
        (ActorKind::Agent, _, _) => {
            return Err(AppError::Unprocessable(
                "agents have no email or password and can't be owner".into(),
            ));
        }
    };
    let actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor (kind, name, email, password_hash, role) VALUES ($1, $2, $3, $4, $5)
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
    pool: &PgPool,
    auth: &Auth,
    id: i64,
    patch: ActorPatch,
) -> Result<Actor, AppError> {
    auth::require(auth, Scope::Admin)?;
    let mut tx = crate::db::begin_write(pool).await?;

    // Refuse anything that would leave no active owner: nobody could manage users again.
    let (role, disabled_at): (Role, Option<String>) =
        sqlx::query_as("SELECT role, disabled_at FROM actor WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(AppError::NotFound)?;
    let is_active_owner = role == Role::Owner && disabled_at.is_none();
    let stops_being_one =
        patch.role.is_some_and(|r| r != Role::Owner) || patch.disabled == Some(true);
    if is_active_owner && stops_being_one {
        let other_owners: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM actor WHERE role = 'owner' AND disabled_at IS NULL AND id <> $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if other_owners == 0 {
            return Err(AppError::Unprocessable(
                "can't remove the last active owner".into(),
            ));
        }
    }

    let disabled = patch.disabled.map(|d| if d { 1 } else { 0 });
    let actor = sqlx::query_as::<_, Actor>(
        "UPDATE actor SET
             name = COALESCE($1, name),
             role = COALESCE($2, role),
             disabled_at = CASE $3
                 WHEN 1 THEN COALESCE(disabled_at, utc_now())
                 WHEN 0 THEN NULL
                 ELSE disabled_at
             END
         WHERE id = $4
         RETURNING id, kind, name, email, role, disabled_at",
    )
    .bind(patch.name)
    .bind(patch.role)
    .bind(disabled)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(actor)
}

/// Creates the first owner. Wrong or unset token is 401; once anyone exists, 409.
pub async fn setup(
    pool: &PgPool,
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
    let mut tx = crate::db::begin_write(pool).await?;
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM actor")
        .fetch_one(&mut *tx)
        .await?;
    if existing > 0 {
        return Err(AppError::Conflict("already set up".into()));
    }
    let actor = sqlx::query_as::<_, Actor>(
        "INSERT INTO actor (kind, name, email, password_hash, role)
         VALUES ('user', $1, $2, $3, 'owner')
         RETURNING id, kind, name, email, role, disabled_at",
    )
    .bind(req.name)
    .bind(req.email)
    .bind(password_hash)
    .fetch_one(&mut *tx)
    .await?;
    let CreatedKey { key, .. } =
        keys::insert(&mut tx, actor.id, "setup", &Scope::ALL, None).await?;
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
pub async fn login(pool: &PgPool, req: LoginRequest) -> Result<LoginResponse, AppError> {
    let row = sqlx::query_as::<_, LoginRow>(
        "SELECT id, password_hash, disabled_at FROM actor WHERE kind = 'user' AND email = $1",
    )
    .bind(&req.email)
    .fetch_optional(pool)
    .await?;
    // Run Argon2 even when there's no usable account, so a fast 401 doesn't
    // reveal that an email is unknown or disabled.
    let (id, hash) = match row {
        Some(LoginRow {
            id,
            password_hash: Some(hash),
            disabled_at: None,
        }) => (Some(id), Some(hash)),
        _ => (None, None),
    };
    let valid = verify_password(req.password, hash).await?;
    let Some(id) = id.filter(|_| valid) else {
        return Err(AppError::Unauthorized);
    };

    // All scopes: the role limits what the key can do, and a later role change
    // takes effect without logging in again.
    let mut tx = crate::db::begin_write(pool).await?;
    let expires_at: String = sqlx::query_scalar("SELECT utc_text(now() + $1::interval)")
        .bind(LOGIN_KEY_LIFETIME)
        .fetch_one(&mut *tx)
        .await?;
    let created = keys::insert(&mut tx, id, "login", &Scope::ALL, Some(&expires_at)).await?;
    tx.commit().await?;
    Ok(LoginResponse {
        key: created.key,
        expires_at: created.info.expires_at,
    })
}

/// Argon2 is slow on purpose. `spawn_blocking` runs it on a thread meant for
/// blocking work, so it doesn't stall other requests.
async fn hash_password(password: String) -> Result<String, AppError> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err(AppError::Unprocessable(format!(
            "password must be at least {MIN_PASSWORD_LEN} characters"
        )));
    }
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(password.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| AppError::Internal(format!("hash password: {e}")))
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

/// With no hash, checks against a dummy so it takes as long as a real check, then fails.
async fn verify_password(password: String, hash: Option<String>) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let argon2 = Argon2::default();
        match hash {
            Some(hash) => argon2
                .verify_password(password.as_bytes(), hash.as_str())
                .is_ok(),
            None => {
                let _ = argon2.verify_password(password.as_bytes(), DUMMY_HASH.as_str());
                false
            }
        }
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))
}
