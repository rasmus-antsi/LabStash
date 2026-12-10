//! Stock operations: every change is an operation with lines (stock movements
//! for quantity and level items) and unit changes (units moved, broken, used up).
//! Nothing is edited in place; undo is a new operation with the opposite changes.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction};

use super::{double_option, items::Tracking, units::UnitStatus};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 500;
/// Levels: 0 out, 1 low, 2 plenty.
pub const MAX_LEVEL: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
#[schema(as = OperationLine)]
pub struct Line {
    pub item_id: i64,
    pub location_id: i64,
    pub delta: i64,
}

/// A requested change to one unit. Missing fields are left alone; for
/// `location_id` and `remaining`, null clears the value.
#[derive(Debug, Clone, Default, Deserialize, utoipa::ToSchema)]
pub struct UnitChangeRequest {
    pub unit_id: i64,
    #[serde(default, deserialize_with = "double_option")]
    pub location_id: Option<Option<i64>>,
    pub status: Option<UnitStatus>,
    #[serde(default, deserialize_with = "double_option")]
    pub remaining: Option<Option<i64>>,
}

impl UnitChangeRequest {
    fn is_empty(&self) -> bool {
        self.location_id.is_none() && self.status.is_none() && self.remaining.is_none()
    }
}

/// What a unit was before and after, all three fields, so undo can restore it.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct UnitChange {
    pub unit_id: i64,
    pub from_location_id: Option<i64>,
    pub to_location_id: Option<i64>,
    pub from_status: UnitStatus,
    pub to_status: UnitStatus,
    pub from_remaining: Option<i64>,
    pub to_remaining: Option<i64>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Operation {
    pub id: i64,
    pub actor_id: i64,
    pub request_id: String,
    pub reason: Option<String>,
    pub reverses_id: Option<i64>,
    pub created_at: String,
    /// When a delete removed some of its lines or unit changes. Such an operation
    /// can't be undone.
    pub pruned_at: Option<String>,
    pub lines: Vec<Line>,
    pub unit_changes: Vec<UnitChange>,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct NewOperation {
    pub request_id: String,
    pub reason: Option<String>,
    #[serde(default)]
    pub lines: Vec<Line>,
    #[serde(default)]
    pub unit_changes: Vec<UnitChangeRequest>,
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct OperationQuery {
    /// Only operations that touch this item.
    pub item_id: Option<i64>,
    /// How many to return, newest first.
    pub limit: Option<i64>,
    /// Operation id: show only older ones (the next page).
    pub before: Option<i64>,
}

/// Whether the request did something now or matched an earlier one with the
/// same request_id (a retry). The HTTP layer answers 201 or 200.
pub enum Outcome {
    Created(Operation),
    Replayed(Operation),
}

#[derive(FromRow)]
struct OperationRow {
    id: i64,
    actor_id: i64,
    request_id: String,
    reason: Option<String>,
    reverses_id: Option<i64>,
    created_at: String,
    pruned_at: Option<String>,
}

/// Applies everything or nothing. A retry with the same request_id and the same
/// changes returns the earlier operation; the same request_id with other changes is 409.
pub async fn apply(pool: &PgPool, auth: &Auth, new: NewOperation) -> Result<Outcome, AppError> {
    auth::require(auth, Scope::StockWrite)?;
    check_request_id(&new.request_id)?;
    if new.lines.is_empty() && new.unit_changes.is_empty() {
        return Err(AppError::Unprocessable(
            "an operation needs at least one line or unit change".into(),
        ));
    }
    if new.lines.iter().any(|l| l.delta == 0) {
        return Err(AppError::Unprocessable("delta can't be 0".into()));
    }
    if let Some(c) = new.unit_changes.iter().find(|c| c.is_empty()) {
        return Err(AppError::Unprocessable(format!(
            "unit change for unit {} changes nothing",
            c.unit_id
        )));
    }

    let mut tx = crate::db::begin_write(pool).await?;
    if let Some(earlier) = find_by_request(&mut tx, auth.actor_id, &new.request_id).await? {
        let same_units = earlier
            .unit_changes
            .iter()
            .map(|c| c.unit_id)
            .eq(new.unit_changes.iter().map(|c| c.unit_id));
        return if earlier.reverses_id.is_none() && earlier.lines == new.lines && same_units {
            Ok(Outcome::Replayed(earlier))
        } else {
            Err(request_id_taken(&new.request_id))
        };
    }
    let op = record(
        &mut tx,
        auth,
        &new.request_id,
        new.reason,
        None,
        new.lines,
        new.unit_changes,
    )
    .await?;
    tx.commit().await?;
    Ok(Outcome::Created(op))
}

/// Reverses operation `id` with a new operation. Each operation can be undone once;
/// undoing an undo redoes it. Units must still be as the operation left them.
pub async fn undo(
    pool: &PgPool,
    auth: &Auth,
    id: i64,
    request_id: String,
) -> Result<Outcome, AppError> {
    auth::require(auth, Scope::StockWrite)?;
    check_request_id(&request_id)?;

    let mut tx = crate::db::begin_write(pool).await?;
    if let Some(earlier) = find_by_request(&mut tx, auth.actor_id, &request_id).await? {
        return if earlier.reverses_id == Some(id) {
            Ok(Outcome::Replayed(earlier))
        } else {
            Err(request_id_taken(&request_id))
        };
    }

    let original = load(&mut tx, id).await?.ok_or(AppError::NotFound)?;
    if original.pruned_at.is_some() {
        return Err(AppError::Conflict(format!(
            "operation {id} can't be undone: part of it was deleted with an item or location"
        )));
    }
    let already: Option<i64> =
        sqlx::query_scalar("SELECT id FROM operation WHERE reverses_id = $1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(undo_id) = already {
        return Err(AppError::Conflict(format!(
            "operation {id} was already undone by {undo_id}"
        )));
    }

    // Units changed again since can't be put back without losing that later change.
    for change in &original.unit_changes {
        let now = unit_state(&mut tx, change.unit_id).await?;
        if (now.location_id, now.status, now.remaining)
            != (change.to_location_id, change.to_status, change.to_remaining)
        {
            return Err(AppError::Conflict(format!(
                "unit {} has changed since operation {id}; undo the later change first",
                change.unit_id
            )));
        }
    }

    let lines = original
        .lines
        .into_iter()
        .map(|l| Line {
            delta: -l.delta,
            ..l
        })
        .collect();
    let unit_changes = original
        .unit_changes
        .into_iter()
        .rev()
        .map(|c| UnitChangeRequest {
            unit_id: c.unit_id,
            location_id: Some(c.from_location_id),
            status: Some(c.from_status),
            remaining: Some(c.from_remaining),
        })
        .collect();
    let op = record(
        &mut tx,
        auth,
        &request_id,
        Some(format!("undo {id}")),
        Some(id),
        lines,
        unit_changes,
    )
    .await?;
    tx.commit().await?;
    Ok(Outcome::Created(op))
}

/// Newest first. `before` and `limit` page through the history.
pub async fn list(
    pool: &PgPool,
    auth: &Auth,
    query: OperationQuery,
) -> Result<Vec<Operation>, AppError> {
    auth::require(auth, Scope::Read)?;
    let limit = query.limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(AppError::Unprocessable(format!(
            "limit must be 1 to {MAX_LIMIT}"
        )));
    }
    let rows = sqlx::query_as::<_, OperationRow>(
        "SELECT id, actor_id, request_id, reason, reverses_id, created_at, pruned_at FROM operation o
         WHERE ($1::bigint IS NULL
                OR EXISTS (SELECT 1 FROM movement m WHERE m.operation_id = o.id AND m.item_id = $1)
                OR EXISTS (SELECT 1 FROM unit_change c JOIN unit u ON u.id = c.unit_id
                           WHERE c.operation_id = o.id AND u.item_id = $1))
           AND ($2::bigint IS NULL OR o.id < $2)
         ORDER BY o.id DESC
         LIMIT $3",
    )
    .bind(query.item_id)
    .bind(query.before)
    .bind(limit)
    .fetch_all(pool)
    .await?;

    let mut ops = Vec::with_capacity(rows.len());
    let mut conn = pool.acquire().await?;
    for row in rows {
        let op = with_changes(&mut conn, row).await?;
        ops.push(op);
    }
    Ok(ops)
}

/// The level of a level item at one location: 0 out, 1 low, 2 plenty.
pub async fn level_at(
    pool: &PgPool,
    auth: &Auth,
    item_id: i64,
    location_id: i64,
) -> Result<i64, AppError> {
    auth::require(auth, Scope::Read)?;
    let level =
        sqlx::query_scalar("SELECT quantity FROM stock WHERE item_id = $1 AND location_id = $2")
            .bind(item_id)
            .bind(location_id)
            .fetch_optional(pool)
            .await?;
    Ok(level.unwrap_or(0))
}

/// Writes the operation, then applies each line and unit change, checking
/// items, locations, amounts and units. Any error drops the transaction, so
/// nothing is kept.
async fn record(
    tx: &mut Transaction<'_, Postgres>,
    auth: &Auth,
    request_id: &str,
    reason: Option<String>,
    reverses_id: Option<i64>,
    lines: Vec<Line>,
    unit_changes: Vec<UnitChangeRequest>,
) -> Result<Operation, AppError> {
    let row = sqlx::query_as::<_, OperationRow>(
        "INSERT INTO operation (actor_id, request_id, reason, reverses_id) VALUES ($1, $2, $3, $4)
         RETURNING id, actor_id, request_id, reason, reverses_id, created_at, pruned_at",
    )
    .bind(auth.actor_id)
    .bind(request_id)
    .bind(reason)
    .bind(reverses_id)
    .fetch_one(&mut **tx)
    .await?;

    for line in &lines {
        apply_line(tx, row.id, line).await?;
    }
    let mut changes = Vec::with_capacity(unit_changes.len());
    for request in &unit_changes {
        changes.push(apply_unit_change(tx, row.id, request).await?);
    }
    Ok(Operation {
        id: row.id,
        actor_id: row.actor_id,
        request_id: row.request_id,
        reason: row.reason,
        reverses_id: row.reverses_id,
        created_at: row.created_at,
        pruned_at: row.pruned_at,
        lines,
        unit_changes: changes,
    })
}

async fn apply_line(
    tx: &mut Transaction<'_, Postgres>,
    operation_id: i64,
    line: &Line,
) -> Result<(), AppError> {
    let tracking: Tracking = sqlx::query_scalar("SELECT tracking FROM item WHERE id = $1")
        .bind(line.item_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::Unprocessable(format!("item {} doesn't exist", line.item_id)))?;
    if tracking == Tracking::Unit {
        return Err(AppError::Unprocessable(format!(
            "item {} is tracked as units; change its units instead",
            line.item_id
        )));
    }
    let code = location_code(tx, line.location_id).await?;

    let current: i64 =
        sqlx::query_scalar("SELECT quantity FROM stock WHERE item_id = $1 AND location_id = $2")
            .bind(line.item_id)
            .bind(line.location_id)
            .fetch_optional(&mut **tx)
            .await?
            .unwrap_or(0);
    let after = current + line.delta;
    if after < 0 {
        return Err(AppError::Conflict(format!(
            "not enough of item {} at {code}: {current} there, {} asked for",
            line.item_id, -line.delta
        )));
    }
    if tracking == Tracking::Level && after > MAX_LEVEL {
        return Err(AppError::Unprocessable(format!(
            "item {} is a level (0 out, 1 low, 2 plenty); {current} + {} would be {after}",
            line.item_id, line.delta
        )));
    }

    // Upsert: insert the row, or update it if (item, location) already exists.
    sqlx::query(
        "INSERT INTO stock (item_id, location_id, quantity) VALUES ($1, $2, $3)
         ON CONFLICT (item_id, location_id) DO UPDATE SET quantity = excluded.quantity",
    )
    .bind(line.item_id)
    .bind(line.location_id)
    .bind(after)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO movement (operation_id, item_id, location_id, delta) VALUES ($1, $2, $3, $4)",
    )
    .bind(operation_id)
    .bind(line.item_id)
    .bind(line.location_id)
    .bind(line.delta)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(FromRow)]
struct UnitState {
    location_id: Option<i64>,
    status: UnitStatus,
    remaining: Option<i64>,
    has_measure: bool,
}

async fn unit_state(
    tx: &mut Transaction<'_, Postgres>,
    unit_id: i64,
) -> Result<UnitState, AppError> {
    sqlx::query_as::<_, UnitState>(
        "SELECT u.location_id, u.status, u.remaining, i.measure IS NOT NULL AS has_measure
         FROM unit u JOIN item i ON i.id = u.item_id WHERE u.id = $1",
    )
    .bind(unit_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::Unprocessable(format!("unit {unit_id} doesn't exist")))
}

async fn apply_unit_change(
    tx: &mut Transaction<'_, Postgres>,
    operation_id: i64,
    request: &UnitChangeRequest,
) -> Result<UnitChange, AppError> {
    let before = unit_state(tx, request.unit_id).await?;
    let to_location_id = request.location_id.unwrap_or(before.location_id);
    let to_status = request.status.unwrap_or(before.status);
    let to_remaining = request.remaining.unwrap_or(before.remaining);
    if let Some(location_id) = to_location_id {
        location_code(tx, location_id).await?;
    }
    if request.remaining.is_some() {
        super::units::check_remaining(to_remaining, before.has_measure)?;
    }

    sqlx::query("UPDATE unit SET location_id = $1, status = $2, remaining = $3 WHERE id = $4")
        .bind(to_location_id)
        .bind(to_status)
        .bind(to_remaining)
        .bind(request.unit_id)
        .execute(&mut **tx)
        .await?;
    let change = sqlx::query_as::<_, UnitChange>(
        "INSERT INTO unit_change (operation_id, unit_id, from_location_id, to_location_id,
                                  from_status, to_status, from_remaining, to_remaining)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING unit_id, from_location_id, to_location_id, from_status, to_status,
                   from_remaining, to_remaining",
    )
    .bind(operation_id)
    .bind(request.unit_id)
    .bind(before.location_id)
    .bind(to_location_id)
    .bind(before.status)
    .bind(to_status)
    .bind(before.remaining)
    .bind(to_remaining)
    .fetch_one(&mut **tx)
    .await?;
    Ok(change)
}

/// The location's code, or 422 if it doesn't exist.
async fn location_code(
    tx: &mut Transaction<'_, Postgres>,
    location_id: i64,
) -> Result<String, AppError> {
    sqlx::query_scalar("SELECT code FROM location WHERE id = $1")
        .bind(location_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::Unprocessable(format!("location {location_id} doesn't exist")))
}

async fn find_by_request(
    tx: &mut Transaction<'_, Postgres>,
    actor_id: i64,
    request_id: &str,
) -> Result<Option<Operation>, AppError> {
    let id: Option<i64> =
        sqlx::query_scalar("SELECT id FROM operation WHERE actor_id = $1 AND request_id = $2")
            .bind(actor_id)
            .bind(request_id)
            .fetch_optional(&mut **tx)
            .await?;
    match id {
        Some(id) => load(tx, id).await,
        None => Ok(None),
    }
}

async fn load(tx: &mut Transaction<'_, Postgres>, id: i64) -> Result<Option<Operation>, AppError> {
    let row = sqlx::query_as::<_, OperationRow>(
        "SELECT id, actor_id, request_id, reason, reverses_id, created_at, pruned_at FROM operation WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(with_changes(tx, row).await?)),
        None => Ok(None),
    }
}

/// Adds lines and unit changes to an operation row. Works on a transaction or a
/// plain connection: both deref to `PgConnection`.
async fn with_changes(
    conn: &mut sqlx::PgConnection,
    row: OperationRow,
) -> Result<Operation, AppError> {
    let lines = sqlx::query_as::<_, Line>(
        "SELECT item_id, location_id, delta FROM movement WHERE operation_id = $1 ORDER BY id",
    )
    .bind(row.id)
    .fetch_all(&mut *conn)
    .await?;
    let unit_changes = sqlx::query_as::<_, UnitChange>(
        "SELECT unit_id, from_location_id, to_location_id, from_status, to_status,
                from_remaining, to_remaining
         FROM unit_change WHERE operation_id = $1 ORDER BY id",
    )
    .bind(row.id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Operation {
        id: row.id,
        actor_id: row.actor_id,
        request_id: row.request_id,
        reason: row.reason,
        reverses_id: row.reverses_id,
        created_at: row.created_at,
        pruned_at: row.pruned_at,
        lines,
        unit_changes,
    })
}

fn check_request_id(request_id: &str) -> Result<(), AppError> {
    if request_id.trim().is_empty() || request_id.len() > 100 {
        return Err(AppError::Unprocessable(
            "request_id must be 1 to 100 characters".into(),
        ));
    }
    Ok(())
}

fn request_id_taken(request_id: &str) -> AppError {
    AppError::Conflict(format!(
        "request_id \"{request_id}\" was already used for a different operation"
    ))
}

/// After a delete removed movements or unit changes from operations `ids`: operations
/// left with nothing are deleted (undos pointing at them lose the link first, so the
/// foreign key holds), and the rest get `pruned_at`, which makes undo refuse them.
pub(crate) async fn prune(tx: &mut Transaction<'_, Postgres>, ids: &[i64]) -> Result<(), AppError> {
    let empty: Vec<i64> = sqlx::query_scalar(
        "SELECT o.id FROM operation o
         WHERE o.id = ANY($1)
           AND NOT EXISTS (SELECT 1 FROM movement m WHERE m.operation_id = o.id)
           AND NOT EXISTS (SELECT 1 FROM unit_change c WHERE c.operation_id = o.id)",
    )
    .bind(ids)
    .fetch_all(&mut **tx)
    .await?;
    sqlx::query("UPDATE operation SET reverses_id = NULL WHERE reverses_id = ANY($1)")
        .bind(&empty)
        .execute(&mut **tx)
        .await?;
    sqlx::query("DELETE FROM operation WHERE id = ANY($1)")
        .bind(&empty)
        .execute(&mut **tx)
        .await?;
    sqlx::query(
        "UPDATE operation SET pruned_at = COALESCE(pruned_at, utc_now()) WHERE id = ANY($1)",
    )
    .bind(ids)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
