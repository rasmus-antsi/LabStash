//! The shopping list: what's below its minimum or running low.

use serde::Serialize;
use sqlx::PgPool;

use super::items::{self, Item, ItemSearch, Measure, Tracking};
use crate::{
    auth::{self, Auth, Scope},
    error::AppError,
};

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ShoppingEntry)]
pub struct Entry {
    pub item_id: i64,
    pub name: String,
    pub category: Option<String>,
    pub tracking: Tracking,
    pub measure: Option<Measure>,
    pub min_quantity: Option<i64>,
    /// Available now (see Item::free). For levels: 0 out, 1 low.
    pub free: i64,
    /// How many to get to reach the minimum. None for levels.
    pub need: Option<i64>,
}

/// Quantity and unit items below `min_quantity` (counting only free stock), and
/// level items that are low or out. Archived items never appear.
/// Sorted by category, then name.
pub async fn list(pool: &PgPool, auth: &Auth) -> Result<Vec<Entry>, AppError> {
    auth::require(auth, Scope::Read)?;
    let all = items::search(pool, auth, ItemSearch::default()).await?;
    let mut entries: Vec<Entry> = all.into_iter().filter_map(entry).collect();
    entries.sort_by_key(|e| {
        (
            e.category.as_deref().unwrap_or("").to_lowercase(),
            e.name.to_lowercase(),
        )
    });
    Ok(entries)
}

fn entry(item: Item) -> Option<Entry> {
    let need = match item.tracking {
        Tracking::Level if item.free <= 1 => None,
        Tracking::Level => return None,
        Tracking::Quantity | Tracking::Unit => {
            let min = item.min_quantity?;
            if item.free >= min {
                return None;
            }
            Some(min - item.free)
        }
    };
    Some(Entry {
        item_id: item.id,
        name: item.name,
        category: item.category,
        tracking: item.tracking,
        measure: item.measure,
        min_quantity: item.min_quantity,
        free: item.free,
        need,
    })
}
