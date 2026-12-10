use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use super::{double_option, items::Measure};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum LocationKind {
    Storage,
    Project,
    Loan,
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct Location {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub code: String,
    pub kind: LocationKind,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewLocation {
    pub parent_id: Option<i64>,
    pub code: String,
    pub kind: LocationKind,
    pub name: String,
    pub description: Option<String>,
}

/// Missing fields are left alone. `parent_id` and `description` can be cleared with null.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct LocationPatch {
    #[serde(default, deserialize_with = "double_option")]
    pub parent_id: Option<Option<i64>>,
    pub code: Option<String>,
    pub kind: Option<LocationKind>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
}

pub async fn list(pool: &PgPool, auth: &Auth) -> Result<Vec<Location>, AppError> {
    auth::require(auth, Scope::Read)?;
    let locations = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location ORDER BY code",
    )
    .fetch_all(pool)
    .await?;
    Ok(locations)
}

/// An unknown `parent_id` fails the foreign key (422); a taken `code` fails UNIQUE (409).
pub async fn create(pool: &PgPool, auth: &Auth, new: NewLocation) -> Result<Location, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let location = sqlx::query_as::<_, Location>(
        "INSERT INTO location (parent_id, code, kind, name, description)
         VALUES ($1, $2, $3, $4, $5)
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
    pool: &PgPool,
    auth: &Auth,
    id: i64,
    patch: LocationPatch,
) -> Result<Location, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let mut tx = crate::db::begin_write(pool).await?;

    let mut location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE id = $1",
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
                     SELECT $1::bigint
                     UNION
                     SELECT l.parent_id FROM location l JOIN ancestor a ON l.id = a.id
                     WHERE l.parent_id IS NOT NULL
                 )
                 SELECT EXISTS (SELECT 1 FROM ancestor WHERE id = $2)",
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
        "UPDATE location SET parent_id = $1, code = $2, kind = $3, name = $4, description = $5
         WHERE id = $6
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
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LocationDetail {
    #[serde(flatten)]
    pub location: Location,
    pub children: Vec<ChildLocation>,
    /// Stock here and in every location inside this one, by location code then name.
    pub contents: Vec<Content>,
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct ChildLocation {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub kind: LocationKind,
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
#[schema(as = LocationContent)]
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

pub async fn get(pool: &PgPool, auth: &Auth, id: i64) -> Result<LocationDetail, AppError> {
    auth::require(auth, Scope::Read)?;
    let location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    detail(pool, location).await
}

/// Same as `get`, by code (`P1-001`). Codes are what people say and what's on labels.
pub async fn get_by_code(
    pool: &PgPool,
    auth: &Auth,
    code: &str,
) -> Result<LocationDetail, AppError> {
    auth::require(auth, Scope::Read)?;
    let location = sqlx::query_as::<_, Location>(
        "SELECT id, parent_id, code, kind, name, description FROM location WHERE code = $1",
    )
    .bind(code)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    detail(pool, location).await
}

async fn detail(pool: &PgPool, location: Location) -> Result<LocationDetail, AppError> {
    let children = sqlx::query_as::<_, ChildLocation>(
        "SELECT id, code, name, kind FROM location WHERE parent_id = $1 ORDER BY code",
    )
    .bind(location.id)
    .fetch_all(pool)
    .await?;

    // Walk down the tree from this location, then collect stock in all of it.
    let contents = sqlx::query_as::<_, Content>(
        "WITH RECURSIVE tree(id) AS (
             SELECT $1::bigint
             UNION
             SELECT l.id FROM location l JOIN tree t ON l.parent_id = t.id
         )
         SELECT s.item_id, i.name, i.category, i.measure, s.location_id, l.code, s.quantity
         FROM stock s
         JOIN tree t ON s.location_id = t.id
         JOIN location l ON l.id = s.location_id
         JOIN item i ON i.id = s.item_id
         WHERE s.quantity > 0
         ORDER BY l.code, lower(i.name)",
    )
    .bind(location.id)
    .fetch_all(pool)
    .await?;

    Ok(LocationDetail {
        location,
        children,
        contents,
    })
}

/// Deletes an empty location for good: no child locations, no stock, no units in it
/// (409 saying what's left). Its movements add up to zero and go with it, as do unit
/// changes that mention it; operations that had other changes too are marked pruned.
pub async fn delete(pool: &PgPool, auth: &Auth, id: i64) -> Result<(), AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let mut tx = crate::db::begin_write(pool).await?;

    let code: String = sqlx::query_scalar("SELECT code FROM location WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(AppError::NotFound)?;

    let mut left = Vec::new();
    let children: Vec<String> =
        sqlx::query_scalar("SELECT code FROM location WHERE parent_id = $1 ORDER BY code")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?;
    if !children.is_empty() {
        left.push(format!(
            "locations {} (delete them or move them elsewhere first)",
            children.join(", ")
        ));
    }
    let stock: Vec<(String, i64)> = sqlx::query_as(
        "SELECT i.name, s.quantity FROM stock s JOIN item i ON i.id = s.item_id
         WHERE s.location_id = $1 AND s.quantity > 0 ORDER BY i.name",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if !stock.is_empty() {
        let list: Vec<String> = stock.iter().map(|(n, q)| format!("{n} ({q})")).collect();
        left.push(format!(
            "stock of {} (take it out or move it with move_stock or set_level first)",
            list.join(", ")
        ));
    }
    let units: Vec<String> = sqlx::query_scalar(
        "SELECT COALESCE(u.label, i.name || ' #' || u.id) FROM unit u JOIN item i ON i.id = u.item_id
         WHERE u.location_id = $1 ORDER BY 1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    if !units.is_empty() {
        left.push(format!(
            "units {} (move them with update_unit first)",
            units.join(", ")
        ));
    }
    if !left.is_empty() {
        return Err(AppError::Conflict(format!(
            "{code} isn't empty; it still holds {}",
            left.join("; ")
        )));
    }

    let operations: Vec<i64> = sqlx::query_scalar(
        "SELECT operation_id FROM movement WHERE location_id = $1
         UNION
         SELECT operation_id FROM unit_change WHERE from_location_id = $1 OR to_location_id = $1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for sql in [
        "DELETE FROM unit_change WHERE from_location_id = $1 OR to_location_id = $1",
        "DELETE FROM movement WHERE location_id = $1",
        "DELETE FROM stock WHERE location_id = $1",
        "DELETE FROM location WHERE id = $1",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    super::stock::prune(&mut tx, &operations).await?;

    tx.commit().await?;
    Ok(())
}
