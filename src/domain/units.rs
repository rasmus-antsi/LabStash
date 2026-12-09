//! Units: one record per physical thing (a soldering iron, a filament roll),
//! for items tracked as `unit`. Location and label are optional: most tools are
//! just "I own this". Changes after creation are operations (domain::stock).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};

use super::{items::Tracking, locations::LocationKind};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum UnitStatus {
    Ok,
    Broken,
    Retired,
}

#[derive(Debug, Clone, Serialize, FromRow, utoipa::ToSchema)]
pub struct Unit {
    pub id: i64,
    pub item_id: i64,
    pub location_id: Option<i64>,
    /// Code and kind of the location, when there is one.
    pub code: Option<String>,
    pub kind: Option<LocationKind>,
    pub label: Option<String>,
    pub serial: Option<String>,
    pub status: UnitStatus,
    /// How much is left, in the item's measure (e.g. g of filament).
    pub remaining: Option<i64>,
}

impl Unit {
    /// Counts toward total: everything except retired.
    pub fn counts(&self) -> bool {
        self.status != UnitStatus::Retired
    }

    /// Available: working, and either nowhere in particular or in storage
    /// (not in a project or on loan).
    pub fn is_free(&self) -> bool {
        self.status == UnitStatus::Ok && self.kind.is_none_or(|k| k == LocationKind::Storage)
    }
}

#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct NewUnit {
    pub label: Option<String>,
    pub serial: Option<String>,
    pub location_id: Option<i64>,
    pub remaining: Option<i64>,
}

pub async fn create(
    pool: &PgPool,
    auth: &Auth,
    item_id: i64,
    new: NewUnit,
) -> Result<Unit, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let (tracking, measure): (Tracking, Option<String>) =
        sqlx::query_as("SELECT tracking, measure FROM item WHERE id = $1")
            .bind(item_id)
            .fetch_optional(pool)
            .await?
            .ok_or(AppError::NotFound)?;
    if tracking != Tracking::Unit {
        return Err(AppError::Unprocessable(format!(
            "item {item_id} isn't tracked as units; use stock operations"
        )));
    }
    check_remaining(new.remaining, measure.is_some())?;

    let id: i64 = sqlx::query_scalar(
        "INSERT INTO unit (item_id, location_id, label, serial, remaining)
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(item_id)
    .bind(new.location_id)
    .bind(new.label)
    .bind(new.serial)
    .bind(new.remaining)
    .fetch_one(pool)
    .await?;
    let mut units = load(pool, Some(item_id))
        .await?
        .remove(&item_id)
        .unwrap_or_default();
    units.retain(|u| u.id == id);
    units
        .pop()
        .ok_or_else(|| AppError::Internal(format!("unit {id} vanished")))
}

pub async fn list(pool: &PgPool, auth: &Auth, item_id: i64) -> Result<Vec<Unit>, AppError> {
    auth::require(auth, Scope::Read)?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM item WHERE id = $1)")
        .bind(item_id)
        .fetch_one(pool)
        .await?;
    if !exists {
        return Err(AppError::NotFound);
    }
    Ok(load(pool, Some(item_id))
        .await?
        .remove(&item_id)
        .unwrap_or_default())
}

/// Units grouped by item, oldest first. One item, or all.
pub(crate) async fn load(
    pool: &PgPool,
    item_id: Option<i64>,
) -> Result<HashMap<i64, Vec<Unit>>, AppError> {
    let units = sqlx::query_as::<_, Unit>(
        "SELECT u.id, u.item_id, u.location_id, l.code, l.kind, u.label, u.serial, u.status, u.remaining
         FROM unit u LEFT JOIN location l ON l.id = u.location_id
         WHERE $1::bigint IS NULL OR u.item_id = $1
         ORDER BY u.id",
    )
    .bind(item_id)
    .fetch_all(pool)
    .await?;
    let mut by_item: HashMap<i64, Vec<Unit>> = HashMap::new();
    for unit in units {
        by_item.entry(unit.item_id).or_default().push(unit);
    }
    Ok(by_item)
}

/// `remaining` needs the item to have a measure and can't be negative.
pub(crate) fn check_remaining(remaining: Option<i64>, has_measure: bool) -> Result<(), AppError> {
    match remaining {
        Some(_) if !has_measure => Err(AppError::Unprocessable(
            "remaining needs the item to have a measure (g, mm, ml or pcs)".into(),
        )),
        Some(r) if r < 0 => Err(AppError::Unprocessable(
            "remaining can't be negative".into(),
        )),
        _ => Ok(()),
    }
}
