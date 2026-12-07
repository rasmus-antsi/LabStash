//! Stock operations: every change is an operation with lines (movements).
//! Nothing is edited in place; undo is a new operation with opposite lines.

use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction};

use super::items::Tracking;
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, FromRow)]
pub struct Line {
    pub item_id: i64,
    pub location_id: i64,
    pub delta: i64,
}

#[derive(Debug, Serialize)]
pub struct Operation {
    pub id: i64,
    pub actor_id: i64,
    pub request_id: String,
    pub reason: Option<String>,
    pub reverses_id: Option<i64>,
    pub created_at: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Deserialize)]
pub struct NewOperation {
    pub request_id: String,
    pub reason: Option<String>,
    pub lines: Vec<Line>,
}

#[derive(Debug, Default, Deserialize)]
pub struct OperationQuery {
    pub item_id: Option<i64>,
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
}

/// Applies all lines or none. A retry with the same request_id and lines returns
/// the earlier operation; the same request_id with other lines is 409.
pub async fn apply(pool: &PgPool, auth: &Auth, new: NewOperation) -> Result<Outcome, AppError> {
    auth::require(auth, Scope::StockWrite)?;
    check_request_id(&new.request_id)?;
    if new.lines.is_empty() {
        return Err(AppError::Unprocessable(
            "an operation needs at least one line".into(),
        ));
    }
    if new.lines.iter().any(|l| l.delta == 0) {
        return Err(AppError::Unprocessable("delta can't be 0".into()));
    }

    // IMMEDIATE takes the write lock first, so two requests can't both spend the same parts.
    let mut tx = crate::db::begin_write(pool).await?;
    if let Some(earlier) = find_by_request(&mut tx, auth.actor_id, &new.request_id).await? {
        return if earlier.reverses_id.is_none() && earlier.lines == new.lines {
            Ok(Outcome::Replayed(earlier))
        } else {
            Err(request_id_taken(&new.request_id))
        };
    }
    let op = record(&mut tx, auth, &new.request_id, new.reason, None, new.lines).await?;
    tx.commit().await?;
    Ok(Outcome::Created(op))
}

/// Reverses operation `id` with a new operation. Each operation can be undone once;
/// undoing an undo redoes it.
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

    let lines = original
        .lines
        .into_iter()
        .map(|l| Line {
            delta: -l.delta,
            ..l
        })
        .collect();
    let op = record(
        &mut tx,
        auth,
        &request_id,
        Some(format!("undo {id}")),
        Some(id),
        lines,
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
        "SELECT id, actor_id, request_id, reason, reverses_id, created_at FROM operation o
         WHERE ($1 IS NULL OR EXISTS (
                   SELECT 1 FROM movement m WHERE m.operation_id = o.id AND m.item_id = $1))
           AND ($2 IS NULL OR o.id < $2)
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
        let lines = load_lines(&mut conn, row.id).await?;
        ops.push(with_lines(row, lines));
    }
    Ok(ops)
}

/// Writes the operation and applies each line, checking items, locations and
/// amounts. Any error drops the transaction, so nothing is kept.
async fn record(
    tx: &mut Transaction<'_, Postgres>,
    auth: &Auth,
    request_id: &str,
    reason: Option<String>,
    reverses_id: Option<i64>,
    lines: Vec<Line>,
) -> Result<Operation, AppError> {
    let row = sqlx::query_as::<_, OperationRow>(
        "INSERT INTO operation (actor_id, request_id, reason, reverses_id) VALUES ($1, $2, $3, $4)
         RETURNING id, actor_id, request_id, reason, reverses_id, created_at",
    )
    .bind(auth.actor_id)
    .bind(request_id)
    .bind(reason)
    .bind(reverses_id)
    .fetch_one(&mut **tx)
    .await?;

    for line in &lines {
        let tracking: Tracking = sqlx::query_scalar("SELECT tracking FROM item WHERE id = $1")
            .bind(line.item_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                AppError::Unprocessable(format!("item {} doesn't exist", line.item_id))
            })?;
        if tracking != Tracking::Quantity {
            return Err(AppError::Unprocessable(format!(
                "item {} isn't tracked by quantity; levels and units come in M6",
                line.item_id
            )));
        }
        let code: String = sqlx::query_scalar("SELECT code FROM location WHERE id = $1")
            .bind(line.location_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or_else(|| {
                AppError::Unprocessable(format!("location {} doesn't exist", line.location_id))
            })?;

        let current: i64 = sqlx::query_scalar(
            "SELECT quantity FROM stock WHERE item_id = $1 AND location_id = $2",
        )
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
        sqlx::query("INSERT INTO movement (operation_id, item_id, location_id, delta) VALUES ($1, $2, $3, $4)")
            .bind(row.id)
            .bind(line.item_id)
            .bind(line.location_id)
            .bind(line.delta)
            .execute(&mut **tx)
            .await?;
    }
    Ok(with_lines(row, lines))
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
        "SELECT id, actor_id, request_id, reason, reverses_id, created_at FROM operation WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => {
            let lines = load_lines(tx, row.id).await?;
            Ok(Some(with_lines(row, lines)))
        }
        None => Ok(None),
    }
}

/// Works on a transaction or a plain connection: both deref to `PgConnection`.
async fn load_lines(
    conn: &mut sqlx::PgConnection,
    operation_id: i64,
) -> Result<Vec<Line>, AppError> {
    let lines = sqlx::query_as::<_, Line>(
        "SELECT item_id, location_id, delta FROM movement WHERE operation_id = $1 ORDER BY id",
    )
    .bind(operation_id)
    .fetch_all(conn)
    .await?;
    Ok(lines)
}

fn with_lines(row: OperationRow, lines: Vec<Line>) -> Operation {
    Operation {
        id: row.id,
        actor_id: row.actor_id,
        request_id: row.request_id,
        reason: row.reason,
        reverses_id: row.reverses_id,
        created_at: row.created_at,
        lines,
    }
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
