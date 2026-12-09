use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction};

use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

/// A key as listed. The secret and its hash never leave the server.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ApiKey {
    pub id: i64,
    pub actor_id: i64,
    pub name: String,
    pub scopes: Vec<Scope>,
    pub expires_at: Option<String>,
    pub revoked_at: Option<String>,
}

/// Returned once, on create. `key` is the secret.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct CreatedKey {
    #[serde(flatten)]
    pub info: ApiKey,
    pub key: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewKey {
    pub name: String,
    pub scopes: Vec<Scope>,
    /// Defaults to the caller. Someone else needs admin.
    pub actor_id: Option<i64>,
    /// UTC ISO-8601. None = never expires.
    pub expires_at: Option<String>,
}

#[derive(FromRow)]
struct KeyRow {
    id: i64,
    actor_id: i64,
    name: String,
    scopes: String,
    expires_at: Option<String>,
    revoked_at: Option<String>,
}

impl TryFrom<KeyRow> for ApiKey {
    type Error = AppError;
    fn try_from(row: KeyRow) -> Result<Self, AppError> {
        Ok(ApiKey {
            id: row.id,
            actor_id: row.actor_id,
            name: row.name,
            scopes: auth::scopes_from_json(&row.scopes)?,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
        })
    }
}

/// Admins see every key; everyone else sees their own.
pub async fn list(pool: &PgPool, auth: &Auth) -> Result<Vec<ApiKey>, AppError> {
    let rows = if auth.can(Scope::Admin) {
        sqlx::query_as::<_, KeyRow>(
            "SELECT id, actor_id, name, scopes::text AS scopes, expires_at, revoked_at FROM api_key ORDER BY id",
        )
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, KeyRow>(
            "SELECT id, actor_id, name, scopes::text AS scopes, expires_at, revoked_at FROM api_key
             WHERE actor_id = $1 ORDER BY id",
        )
        .bind(auth.actor_id)
        .fetch_all(pool)
        .await?
    };
    rows.into_iter().map(ApiKey::try_from).collect()
}

pub async fn create(pool: &PgPool, auth: &Auth, new: NewKey) -> Result<CreatedKey, AppError> {
    let actor_id = new.actor_id.unwrap_or(auth.actor_id);
    if actor_id != auth.actor_id {
        auth::require(auth, Scope::Admin)?;
    }
    // A key can only hand out scopes the caller can use (role and key both), so a
    // read-only key can't mint a write key, nor a viewer's login key.
    if new.scopes.iter().any(|s| !auth.can(*s)) {
        return Err(AppError::Forbidden);
    }
    let expires_at = match new.expires_at {
        Some(raw) => Some(normalize_timestamp(pool, &raw).await?),
        None => None,
    };

    let mut tx = crate::db::begin_write(pool).await?;
    let created = insert(
        &mut tx,
        actor_id,
        &new.name,
        &new.scopes,
        expires_at.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(created)
}

/// Sets `revoked_at`. Your own keys, or anyone's with admin.
pub async fn revoke(pool: &PgPool, auth: &Auth, id: i64) -> Result<(), AppError> {
    let owner: i64 = sqlx::query_scalar("SELECT actor_id FROM api_key WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or(AppError::NotFound)?;
    if owner != auth.actor_id {
        auth::require(auth, Scope::Admin)?;
    }
    sqlx::query(
        "UPDATE api_key SET revoked_at = utc_now()
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// The key the caller is using.
pub async fn current(pool: &PgPool, auth: &Auth) -> Result<ApiKey, AppError> {
    sqlx::query_as::<_, KeyRow>(
        "SELECT id, actor_id, name, scopes::text AS scopes, expires_at, revoked_at FROM api_key
         WHERE id = $1",
    )
    .bind(auth.key_id)
    .fetch_one(pool)
    .await?
    .try_into()
}

/// Revokes the key the caller is using. Their other keys keep working.
pub async fn logout(pool: &PgPool, auth: &Auth) -> Result<(), AppError> {
    sqlx::query("UPDATE api_key SET revoked_at = utc_now() WHERE id = $1 AND revoked_at IS NULL")
        .bind(auth.key_id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Creates a key inside the caller's transaction. Used by create, setup and login.
pub(crate) async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: i64,
    name: &str,
    scopes: &[Scope],
    expires_at: Option<&str>,
) -> Result<CreatedKey, AppError> {
    let key = auth::new_key();
    let row = sqlx::query_as::<_, KeyRow>(
        "INSERT INTO api_key (actor_id, name, key_hash, scopes, expires_at)
         VALUES ($1, $2, $3, $4::jsonb, $5)
         RETURNING id, actor_id, name, scopes::text AS scopes, expires_at, revoked_at",
    )
    .bind(actor_id)
    .bind(name)
    .bind(auth::hash_key(&key))
    .bind(auth::scopes_to_json(scopes))
    .bind(expires_at)
    .fetch_one(&mut **tx)
    .await?;
    Ok(CreatedKey {
        info: row.try_into()?,
        key,
    })
}

/// Rewrites any timestamp Postgres understands into our stored format, so string
/// comparison against `utc_now()` works. Garbage is 422.
async fn normalize_timestamp(pool: &PgPool, raw: &str) -> Result<String, AppError> {
    sqlx::query_scalar::<_, String>("SELECT utc_text($1::timestamptz)")
        .bind(raw)
        .fetch_one(pool)
        .await
        .map_err(|_| AppError::Unprocessable(format!("not a timestamp: {raw}")))
}
