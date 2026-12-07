//! Database helpers shared by the domain modules.

use sqlx::{PgPool, Postgres, Transaction};

/// Any number; it only has to be the same everywhere.
const WRITE_LOCK: i64 = 0x1AB5_7A54;

/// Starts a transaction that holds the app-wide write lock until it commits or
/// rolls back. Write transactions take turns, so read-check-write sequences
/// (enough stock? last owner? a cycle?) can't interleave. Plenty fast for one
/// lab, and it gives the same guarantee SQLite's BEGIN IMMEDIATE did.
pub async fn begin_write(pool: &PgPool) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(WRITE_LOCK)
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}
