use serde::{Deserialize, Serialize};
use sqlx::{FromRow, SqlitePool};

use super::{double_option, items::Measure};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum LocationKind {
    Storage,
    Project,
    Loan,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Location {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub code: String,
    pub kind: LocationKind,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NewLocation {
    pub parent_id: Option<i64>,
    pub code: String,
    pub kind: LocationKind,
    pub name: String,
    pub description: Option<String>,
}

/// Missing fields are left alone. `parent_id` and `description` can be cleared with null.
#[derive(Debug, Default, Deserialize)]
pub struct LocationPatch {
    #[serde(default, deserialize_with = "double_option")]
    pub parent_id: Option<Option<i64>>,
    pub code: Option<String>,
    pub kind: Option<LocationKind>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
}

pub async fn list(pool: &SqlitePool, auth: &Auth) -> Result<Vec<Location>, AppError> {
    auth::require(auth, Scope::Read)?;
    let locations = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location ORDER BY code",
    )
    .fetch_all(pool)
    .await?;
    Ok(locations)
}

/// An unknown `parent_id` fails the foreign key (422); a taken `code` fails UNIQUE (409).
pub async fn create(pool: &SqlitePool, auth: &Auth, new: NewLocation) -> Result<Location, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let location = sqlx::query_as::<_, Location>(
        "INSERT INTO location (parent_id, code, kind, name, description)
         VALUES (?, ?, ?, ?, ?)
         RETURNING id, parent_id, code, kind, name, description",
    )
    .bind(new.parent_id)
    .bind(new.code)
    .bind(new.kind)
    .bind(new.name)
    .bind(new.description)
    .fetch_one(pool)
    .await?;
    Ok(location)
}

/// Read, apply the patch in Rust, write back, all in one write transaction.
pub async fn patch(
    pool: &SqlitePool,
    auth: &Auth,
    id: i64,
    patch: LocationPatch,
) -> Result<Location, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let mut location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;

    if let Some(parent_id) = patch.parent_id {
        if let Some(new_parent) = parent_id {
            // Walk up from the new parent. Reaching this location means a loop
            // (including "my own parent", where the walk starts on it).
            let would_loop: bool = sqlx::query_scalar(
                "WITH RECURSIVE ancestor(id) AS (
                     SELECT ?
                     UNION
                     SELECT l.parent_id FROM location l JOIN ancestor a ON l.id = a.id
                     WHERE l.parent_id IS NOT NULL
                 )
                 SELECT EXISTS (SELECT 1 FROM ancestor WHERE id = ?)",
            )
            .bind(new_parent)
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
            if would_loop {
                return Err(AppError::Unprocessable(
                    "a location can't be inside itself".into(),
                ));
            }
        }
        location.parent_id = parent_id;
    }
    if let Some(code) = patch.code {
        location.code = code;
    }
    if let Some(kind) = patch.kind {
        location.kind = kind;
    }
    if let Some(name) = patch.name {
        location.name = name;
    }
    if let Some(description) = patch.description {
        location.description = description;
    }

    let location = sqlx::query_as::<_, Location>(
        "UPDATE location SET parent_id = ?, code = ?, kind = ?, name = ?, description = ?
         WHERE id = ?
         RETURNING id, parent_id, code, kind, name, description",
    )
    .bind(location.parent_id)
    .bind(location.code)
    .bind(location.kind)
    .bind(location.name)
    .bind(location.description)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(location)
}

/// A location with its direct children and everything stored in it or below it.
#[derive(Debug, Serialize)]
pub struct LocationDetail {
    #[serde(flatten)]
    pub location: Location,
    pub children: Vec<ChildLocation>,
    /// Stock here and in every location inside this one, by location code then name.
    pub contents: Vec<Content>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ChildLocation {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub kind: LocationKind,
}

#[derive(Debug, Serialize, FromRow)]
pub struct Content {
    pub item_id: i64,
    pub name: String,
    pub category: Option<String>,
    pub measure: Option<Measure>,
    /// Where exactly: this location or one inside it.
    pub location_id: i64,
    pub code: String,
    pub quantity: i64,
}

pub async fn get(pool: &SqlitePool, auth: &Auth, id: i64) -> Result<LocationDetail, AppError> {
    auth::require(auth, Scope::Read)?;
    let location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    detail(pool, location).await
}

/// Same as `get`, by code (`P1-001`). Codes are what people say and what's on labels.
pub async fn get_by_code(pool: &SqlitePool, auth: &Auth, code: &str) -> Result<LocationDetail, AppError> {
    auth::require(auth, Scope::Read)?;
    let location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE code = ?",
    )
    .bind(code)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    detail(pool, location).await
}

async fn detail(pool: &SqlitePool, location: Location) -> Result<LocationDetail, AppError> {
    let children = sqlx::query_as::<_, ChildLocation>(
        "SELECT id, code, name, kind FROM location WHERE parent_id = ? ORDER BY code",
    )
    .bind(location.id)
    .fetch_all(pool)
    .await?;

    // Walk down the tree from this location, then collect stock in all of it.
    let contents = sqlx::query_as::<_, Content>(
        "WITH RECURSIVE tree(id) AS (
             SELECT ?
             UNION
             SELECT l.id FROM location l JOIN tree t ON l.parent_id = t.id
         )
         SELECT s.item_id, i.name, i.category, i.measure, s.location_id, l.code, s.quantity
         FROM stock s
         JOIN tree t ON s.location_id = t.id
         JOIN location l ON l.id = s.location_id
         JOIN item i ON i.id = s.item_id
         WHERE s.quantity > 0
         ORDER BY l.code, i.name COLLATE NOCASE",
    )
    .bind(location.id)
    .fetch_all(pool)
    .await?;

    Ok(LocationDetail { location, children, contents })
}
