//! Items: create, get, patch, archive, search. Attribute values are checked
//! against docs/CONVENTIONS.md by `values::check`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{FromRow, PgPool};

use super::{
    double_option,
    locations::LocationKind,
    units::{self, Unit},
};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
    values::{self, Term, ValueForm},
};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Tracking {
    Quantity,
    Level,
    Unit,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, utoipa::ToSchema,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Measure {
    Pcs,
    Mm,
    G,
    Ml,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Item {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tracking: Tracking,
    pub measure: Option<Measure>,
    pub attributes: Map<String, Value>,
    pub min_quantity: Option<i64>,
    pub archived_at: Option<String>,
    /// Quantity and level items: sum over all locations, projects and loans included.
    /// Unit items: units that aren't retired.
    pub total: i64,
    /// What's available: stock in storage locations only (not projects or loans).
    /// Unit items: working units in storage or nowhere in particular.
    pub free: i64,
    /// Where it is, only locations with a quantity above zero.
    pub stock: Vec<StockLine>,
    /// Unit items: each unit. Empty for other items.
    pub units: Vec<Unit>,
}

#[derive(Debug, Serialize, FromRow, utoipa::ToSchema)]
pub struct StockLine {
    #[serde(skip)]
    pub item_id: i64,
    pub location_id: i64,
    pub code: String,
    pub name: String,
    pub kind: LocationKind,
    pub quantity: i64,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewItem {
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tracking: Tracking,
    pub measure: Option<Measure>,
    #[serde(default)]
    pub attributes: Map<String, Value>,
    pub min_quantity: Option<i64>,
}

/// Missing fields are left alone. `attributes` is merged: a key set to null is
/// removed. Unknown fields (like `tracking`) are refused.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemPatch {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub category: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    pub min_quantity: Option<Option<i64>>,
    pub attributes: Option<Map<String, Value>>,
    pub archived: Option<bool>,
}

#[derive(Debug, Default)]
pub struct ItemSearch {
    pub q: Option<String>,
    pub category: Option<String>,
    /// `attr.package=0805` becomes ("package", "0805").
    pub attributes: Vec<(String, String)>,
    pub include_archived: bool,
}

#[derive(FromRow)]
struct ItemRow {
    id: i64,
    name: String,
    description: Option<String>,
    category: Option<String>,
    tracking: Tracking,
    measure: Option<Measure>,
    attributes: String,
    min_quantity: Option<i64>,
    archived_at: Option<String>,
}

impl ItemRow {
    fn into_item(self, stock: Vec<StockLine>, units: Vec<Unit>) -> Result<Item, AppError> {
        let attributes = serde_json::from_str(&self.attributes)
            .map_err(|e| AppError::Internal(format!("item {} attributes: {e}", self.id)))?;
        let (total, free) = if self.tracking == Tracking::Unit {
            (
                units.iter().filter(|u| u.counts()).count() as i64,
                units.iter().filter(|u| u.is_free()).count() as i64,
            )
        } else {
            (
                stock.iter().map(|s| s.quantity).sum(),
                stock
                    .iter()
                    .filter(|s| s.kind == LocationKind::Storage)
                    .map(|s| s.quantity)
                    .sum(),
            )
        };
        Ok(Item {
            id: self.id,
            name: self.name,
            description: self.description,
            category: self.category,
            tracking: self.tracking,
            measure: self.measure,
            attributes,
            min_quantity: self.min_quantity,
            archived_at: self.archived_at,
            total,
            free,
            stock,
            units,
        })
    }
}

pub async fn create(pool: &PgPool, auth: &Auth, new: NewItem) -> Result<Item, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    check_name(&new.name)?;
    if let Some(category) = &new.category {
        check_category(category)?;
    }
    let mut attributes = Map::new();
    merge_attributes(&mut attributes, new.attributes, false)?;
    let name = new.name.clone();

    let row = sqlx::query_as::<_, ItemRow>(
        "INSERT INTO item (name, description, category, tracking, measure, attributes, min_quantity)
         VALUES ($1, $2, $3, $4, $5, $6::jsonb, $7)
         RETURNING id, name, description, category, tracking, measure, attributes::text AS attributes,
                   min_quantity, archived_at",
    )
    .bind(new.name)
    .bind(new.description)
    .bind(new.category)
    .bind(new.tracking)
    .bind(new.measure)
    .bind(Value::Object(attributes).to_string())
    .bind(new.min_quantity)
    .fetch_one(pool)
    .await
    .map_err(|e| name_taken(e.into(), &name))?;
    row.into_item(Vec::new(), Vec::new())
}

pub async fn get(pool: &PgPool, auth: &Auth, id: i64) -> Result<Item, AppError> {
    auth::require(auth, Scope::Read)?;
    let row = sqlx::query_as::<_, ItemRow>(
        "SELECT id, name, description, category, tracking, measure, attributes::text AS attributes,
                min_quantity, archived_at
         FROM item WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    let stock = load_stock(pool, Some(id))
        .await?
        .remove(&id)
        .unwrap_or_default();
    let units = units::load(pool, Some(id))
        .await?
        .remove(&id)
        .unwrap_or_default();
    row.into_item(stock, units)
}

pub async fn patch(
    pool: &PgPool,
    auth: &Auth,
    id: i64,
    patch: ItemPatch,
) -> Result<Item, AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let mut tx = crate::db::begin_write(pool).await?;

    let mut row = sqlx::query_as::<_, ItemRow>(
        "SELECT id, name, description, category, tracking, measure, attributes::text AS attributes,
                min_quantity, archived_at
         FROM item WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;

    if let Some(name) = patch.name {
        check_name(&name)?;
        row.name = name;
    }
    if let Some(description) = patch.description {
        row.description = description;
    }
    if let Some(category) = patch.category {
        if let Some(c) = &category {
            check_category(c)?;
        }
        row.category = category;
    }
    if let Some(min_quantity) = patch.min_quantity {
        row.min_quantity = min_quantity;
    }
    if let Some(changes) = patch.attributes {
        let mut attributes: Map<String, Value> = serde_json::from_str(&row.attributes)
            .map_err(|e| AppError::Internal(format!("item {id} attributes: {e}")))?;
        merge_attributes(&mut attributes, changes, true)?;
        row.attributes = Value::Object(attributes).to_string();
    }
    let archived = patch.archived.map(|a| if a { 1 } else { 0 });
    let name = row.name.clone();

    let row = sqlx::query_as::<_, ItemRow>(
        "UPDATE item SET
             name = $1, description = $2, category = $3, attributes = $4::jsonb, min_quantity = $5,
             archived_at = CASE $6
                 WHEN 1 THEN COALESCE(archived_at, utc_now())
                 WHEN 0 THEN NULL
                 ELSE archived_at
             END
         WHERE id = $7
         RETURNING id, name, description, category, tracking, measure, attributes::text AS attributes,
                   min_quantity, archived_at",
    )
    .bind(row.name)
    .bind(row.description)
    .bind(row.category)
    .bind(row.attributes)
    .bind(row.min_quantity)
    .bind(archived)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| name_taken(e.into(), &name))?;
    tx.commit().await?;

    let stock = load_stock(pool, Some(id))
        .await?
        .remove(&id)
        .unwrap_or_default();
    let units = units::load(pool, Some(id))
        .await?
        .remove(&id)
        .unwrap_or_default();
    row.into_item(stock, units)
}

/// Category and archived are filtered in SQL; words and attribute filters in Rust.
/// A hobby lab has hundreds to a few thousand items, so scanning them is instant
/// and keeps the value matching in one place (`values`).
pub async fn search(pool: &PgPool, auth: &Auth, search: ItemSearch) -> Result<Vec<Item>, AppError> {
    auth::require(auth, Scope::Read)?;
    let rows = sqlx::query_as::<_, ItemRow>(
        "SELECT id, name, description, category, tracking, measure, attributes::text AS attributes,
                min_quantity, archived_at
         FROM item
         WHERE ($1 IS NULL OR category = $1) AND ($2 OR archived_at IS NULL)
         ORDER BY name",
    )
    .bind(search.category.as_deref().map(str::to_lowercase))
    .bind(search.include_archived)
    .fetch_all(pool)
    .await?;

    let terms = values::search_terms(search.q.as_deref().unwrap_or(""));
    let filters: Vec<(String, AttrFilter)> = search
        .attributes
        .into_iter()
        .map(|(key, raw)| {
            let filter = match values::loose_value(&raw) {
                Some(form) => AttrFilter::Value(form),
                None => AttrFilter::Text(raw.to_lowercase()),
            };
            (key, filter)
        })
        .collect();

    let mut stock = load_stock(pool, None).await?;
    let mut all_units = units::load(pool, None).await?;
    let mut found = Vec::new();
    for row in rows {
        let attributes: Map<String, Value> = serde_json::from_str(&row.attributes)
            .map_err(|e| AppError::Internal(format!("item {} attributes: {e}", row.id)))?;
        let all_match = terms.iter().all(|t| term_matches(&row, &attributes, t))
            && filters
                .iter()
                .all(|(key, f)| f.matches(attributes.get(key)));
        if all_match {
            let lines = stock.remove(&row.id).unwrap_or_default();
            let units = all_units.remove(&row.id).unwrap_or_default();
            found.push(row.into_item(lines, units)?);
        }
    }
    Ok(found)
}

enum AttrFilter {
    Value(ValueForm),
    Text(String),
}

impl AttrFilter {
    fn matches(&self, stored: Option<&Value>) -> bool {
        let Some(stored) = stored.map(value_text) else {
            return false;
        };
        match self {
            AttrFilter::Value(form) => form.matches(&stored),
            AttrFilter::Text(text) => stored.to_lowercase() == *text,
        }
    }
}

/// Attribute values as text: strings as they are, numbers and booleans printed.
fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A word matches if it's anywhere in the item's text (case-insensitive), or,
/// when it reads as a value, equals an attribute value in standard form.
fn term_matches(row: &ItemRow, attributes: &Map<String, Value>, term: &Term) -> bool {
    let attr_texts: Vec<String> = attributes.values().map(value_text).collect();
    let free_text = [Some(&row.name), row.description.as_ref()];
    let lower = term.text.to_lowercase();

    match &term.value {
        Some(form) => {
            attr_texts.iter().any(|a| form.matches(a))
                || free_text.iter().flatten().any(|t| form.found_in(t))
                // Also as typed, for names that don't follow the conventions.
                || free_text
                    .iter()
                    .flatten()
                    .any(|t| values::found_as_word(&t.to_lowercase(), &lower, true))
        }
        None => {
            let fields = free_text.into_iter().flatten().chain(row.category.as_ref());
            fields
                .chain(attr_texts.iter())
                .any(|t| t.to_lowercase().contains(&lower))
        }
    }
}

/// Stock lines with quantity above zero, grouped by item. One item, or all.
async fn load_stock(
    pool: &PgPool,
    item_id: Option<i64>,
) -> Result<HashMap<i64, Vec<StockLine>>, AppError> {
    let lines = sqlx::query_as::<_, StockLine>(
        "SELECT s.item_id, s.location_id, l.code, l.name, l.kind, s.quantity
         FROM stock s JOIN location l ON l.id = s.location_id
         WHERE s.quantity > 0 AND ($1 IS NULL OR s.item_id = $1)
         ORDER BY l.code",
    )
    .bind(item_id)
    .fetch_all(pool)
    .await?;
    let mut by_item: HashMap<i64, Vec<StockLine>> = HashMap::new();
    for line in lines {
        by_item.entry(line.item_id).or_default().push(line);
    }
    Ok(by_item)
}

/// Checks and adds `changes` to `attributes`. With `allow_remove`, null removes a key
/// (PATCH); otherwise null is refused (create).
fn merge_attributes(
    attributes: &mut Map<String, Value>,
    changes: Map<String, Value>,
    allow_remove: bool,
) -> Result<(), AppError> {
    for (key, value) in changes {
        let key_ok = key.starts_with(|c: char| c.is_ascii_lowercase())
            && key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !key_ok {
            return Err(AppError::Unprocessable(format!(
                "attribute key \"{key}\": use lowercase letters, digits and _"
            )));
        }
        match value {
            Value::Null if allow_remove => {
                attributes.remove(&key);
            }
            Value::String(s) => {
                let stored = values::check(&key, &s)
                    .map_err(|msg| AppError::Unprocessable(format!("{key}: {msg}")))?;
                attributes.insert(key, Value::String(stored));
            }
            Value::Number(_) | Value::Bool(_) => {
                attributes.insert(key, value);
            }
            _ => {
                return Err(AppError::Unprocessable(format!(
                    "attribute \"{key}\" must be text, a number or true/false"
                )));
            }
        }
    }
    Ok(())
}

/// The only unique rule on items is the active name (migration 0002), so a
/// conflict here means that. Says so in words Claude and people can act on.
fn name_taken(err: AppError, name: &str) -> AppError {
    match err {
        AppError::Conflict(_) => AppError::Conflict(format!(
            "an active item named \"{name}\" already exists; search for it and use that one"
        )),
        other => other,
    }
}

/// The rules POST /v1/items applies, for import. Returns the attributes in stored form.
pub(crate) fn check_item(
    name: &str,
    category: Option<&str>,
    attributes: Map<String, Value>,
) -> Result<Map<String, Value>, AppError> {
    check_name(name)?;
    if let Some(category) = category {
        check_category(category)?;
    }
    let mut stored = Map::new();
    merge_attributes(&mut stored, attributes, false)?;
    Ok(stored)
}

fn check_name(name: &str) -> Result<(), AppError> {
    if name.trim().is_empty() {
        return Err(AppError::Unprocessable("name can't be empty".into()));
    }
    Ok(())
}

/// Lowercase, like `resistor` or `power supply`.
fn check_category(category: &str) -> Result<(), AppError> {
    let ok = !category.is_empty()
        && category
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == ' ' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(AppError::Unprocessable(format!(
            "category \"{category}\": use lowercase, like \"resistor\""
        )))
    }
}

/// Deletes an item for good, with its stock, units, movements and the unit changes of
/// its units. Operations that had other lines too are marked pruned (no undo).
pub async fn delete(pool: &PgPool, auth: &Auth, id: i64) -> Result<(), AppError> {
    auth::require(auth, Scope::CatalogWrite)?;
    let mut tx = crate::db::begin_write(pool).await?;

    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM item WHERE id = $1)")
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
    if !exists {
        return Err(AppError::NotFound);
    }

    let operations: Vec<i64> = sqlx::query_scalar(
        "SELECT operation_id FROM movement WHERE item_id = $1
         UNION
         SELECT c.operation_id FROM unit_change c JOIN unit u ON u.id = c.unit_id
         WHERE u.item_id = $1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;

    // Children before parents, for the foreign keys.
    for sql in [
        "DELETE FROM unit_change WHERE unit_id IN (SELECT id FROM unit WHERE item_id = $1)",
        "DELETE FROM unit WHERE item_id = $1",
        "DELETE FROM movement WHERE item_id = $1",
        "DELETE FROM stock WHERE item_id = $1",
        "DELETE FROM item WHERE id = $1",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    super::stock::prune(&mut tx, &operations).await?;

    tx.commit().await?;
    Ok(())
}
