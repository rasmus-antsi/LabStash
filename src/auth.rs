//! Keys, the Auth extractor, and permission checks.
//!
//! A request is allowed when BOTH the actor's role and the key's scopes allow it.
//! Roles and disabled status are read on every request, so changes apply at once.

use axum::{
    extract::{FromRef, FromRequestParts},
    http::{header::AUTHORIZATION, request::Parts},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool};

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub enum Scope {
    #[serde(rename = "read")]
    Read,
    #[serde(rename = "stock:write")]
    StockWrite,
    #[serde(rename = "catalog:write")]
    CatalogWrite,
    #[serde(rename = "admin")]
    Admin,
}

impl Scope {
    pub const ALL: [Scope; 4] = [
        Scope::Read,
        Scope::StockWrite,
        Scope::CatalogWrite,
        Scope::Admin,
    ];
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Role {
    Owner,
    Editor,
    Viewer,
}

impl Role {
    /// The role column of the access table in docs/PLAN.md.
    pub fn allows(self, scope: Scope) -> bool {
        match self {
            Role::Owner => true,
            Role::Editor => scope != Scope::Admin,
            Role::Viewer => scope == Scope::Read,
        }
    }
}

/// Who is calling. Built from the Bearer key on each request.
#[derive(Debug, Clone)]
pub struct Auth {
    pub actor_id: i64,
    /// The key this request came with, for GET /v1/me and POST /v1/logout.
    pub key_id: i64,
    pub role: Role,
    pub scopes: Vec<Scope>,
}

impl Auth {
    /// True when both the role and the key allow `scope`.
    pub fn can(&self, scope: Scope) -> bool {
        self.role.allows(scope) && self.scopes.contains(&scope)
    }

    /// The scopes this request may actually use, in `Scope::ALL` order.
    pub fn permissions(&self) -> Vec<Scope> {
        Scope::ALL.into_iter().filter(|s| self.can(*s)).collect()
    }
}

/// 403 unless both the role and the key allow `scope`. Domain functions call this
/// first, so REST and MCP get the same checks.
pub fn require(auth: &Auth, scope: Scope) -> Result<(), AppError> {
    if auth.can(scope) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// A new secret: `inv_` + 32 random bytes as hex. Show it once, store only `hash_key`.
pub fn new_key() -> String {
    let bytes: [u8; 32] = rand::random();
    format!("inv_{}", hex::encode(bytes))
}

/// SHA-256 hex. Fine for keys (they're random and long); passwords use Argon2.
pub fn hash_key(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

/// Scopes are stored as a JSON array of strings.
pub fn scopes_to_json(scopes: &[Scope]) -> String {
    serde_json::to_string(scopes).expect("scopes always serialize")
}

pub fn scopes_from_json(json: &str) -> Result<Vec<Scope>, AppError> {
    serde_json::from_str(json).map_err(|e| AppError::Internal(format!("bad scopes in db: {e}")))
}

#[derive(FromRow)]
struct KeyRow {
    key_id: i64,
    actor_id: i64,
    role: Role,
    scopes: String,
}

/// Looks up a live key: not revoked, not expired, owner not disabled.
pub async fn authenticate(pool: &PgPool, key: &str) -> Result<Auth, AppError> {
    let row = sqlx::query_as::<_, KeyRow>(
        "SELECT k.id AS key_id, a.id AS actor_id, a.role, k.scopes::text AS scopes
         FROM api_key k JOIN actor a ON a.id = k.actor_id
         WHERE k.key_hash = $1
           AND k.revoked_at IS NULL
           AND (k.expires_at IS NULL OR k.expires_at > utc_now())
           AND a.disabled_at IS NULL",
    )
    .bind(hash_key(key))
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::Unauthorized)?;

    Ok(Auth {
        actor_id: row.actor_id,
        key_id: row.key_id,
        role: row.role,
        scopes: scopes_from_json(&row.scopes)?,
    })
}

/// Lets handlers take `auth: Auth` as an argument. Missing or bad key -> 401.
impl<S> FromRequestParts<S> for Auth
where
    PgPool: FromRef<S>,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let key = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or(AppError::Unauthorized)?;
        authenticate(&PgPool::from_ref(state), key.trim()).await
    }
}

/// Compares secrets without exiting early on the first differing byte,
/// so response time doesn't reveal how much of a guess was right.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
