//! Business rules and database access. Nothing here knows about HTTP,
//! so REST handlers and MCP tools can share it. Functions that act for a
//! caller take `&Auth` and check permissions themselves.

pub mod backup;
pub mod items;
pub mod keys;
pub mod locations;
pub mod shopping;
pub mod stock;
pub mod units;
pub mod users;

use serde::{Deserialize, Deserializer};

/// For PATCH fields that can be cleared. With `#[serde(default)]`:
/// field missing -> `None` (leave alone), `null` -> `Some(None)` (clear),
/// a value -> `Some(Some(v))` (set).
pub(crate) fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}
