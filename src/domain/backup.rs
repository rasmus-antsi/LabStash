//! Export and import: the whole inventory and its history as one JSON document.
//!
//! The export has everything except secrets: no password hashes, no keys. Import
//! restores it on a server that has no inventory yet, keeping every id, so history,
//! undo and anything that remembers an id keep working. People are matched by email
//! (the owner who just ran setup is one of them); everyone else comes back disabled,
//! without a password, until an admin sets one.
//!
//! Import checks the file as strictly as the API checks single writes: values follow
//! docs/CONVENTIONS.md, every reference points at something in the file, locations
//! have no cycles, and the stock adds up to the history's movements.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::{AssertSqlSafe, FromRow, PgPool, Postgres, Transaction};

use super::{
    items::{self, Measure, Tracking},
    locations::LocationKind,
    stock::{Line, MAX_LEVEL, UnitChange},
    units::{self, UnitStatus},
    users::{Actor, ActorKind},
};
use crate::{
    auth::{self, Auth, Role, Scope},
    error::AppError,
};

/// The `format` field, so other JSON files are refused.
pub const FORMAT: &str = "labstash";
/// The `version` field. Bump it when the shape changes, and keep importing old ones.
pub const VERSION: i64 = 1;

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Export {
    /// Always "labstash".
    pub format: String,
    /// The export format version, 1.
    pub version: i64,
    /// When it was made (UTC). Ignored on import.
    #[serde(default)]
    pub exported_at: String,
    /// The Labstash version that made it. Ignored on import.
    #[serde(default)]
    pub server_version: String,
    /// People and agents, without passwords.
    pub actors: Vec<ExportActor>,
    pub locations: Vec<ExportLocation>,
    pub items: Vec<ExportItem>,
    pub units: Vec<ExportUnit>,
    /// Current quantities, only where above zero. Must equal the sum of the movements.
    pub stock: Vec<ExportStock>,
    /// The whole history, oldest first.
    pub operations: Vec<ExportOperation>,
}

#[derive(Debug, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct ExportActor {
    pub id: i64,
    pub kind: ActorKind,
    pub name: String,
    pub email: Option<String>,
    pub role: Role,
    pub disabled_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct ExportLocation {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub code: String,
    pub kind: LocationKind,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ExportItem {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub tracking: Tracking,
    pub measure: Option<Measure>,
    #[serde(default)]
    pub attributes: Map<String, Value>,
    pub min_quantity: Option<i64>,
    pub archived_at: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct ExportUnit {
    pub id: i64,
    pub item_id: i64,
    pub location_id: Option<i64>,
    pub label: Option<String>,
    pub serial: Option<String>,
    pub status: UnitStatus,
    pub remaining: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize, FromRow, utoipa::ToSchema)]
pub struct ExportStock {
    pub item_id: i64,
    pub location_id: i64,
    pub quantity: i64,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ExportOperation {
    pub id: i64,
    pub actor_id: i64,
    pub request_id: String,
    pub reason: Option<String>,
    pub reverses_id: Option<i64>,
    pub created_at: String,
    /// Set when a delete removed part of it; it can't be undone. Missing in files
    /// from before v1.1.0, which means not pruned.
    #[serde(default)]
    pub pruned_at: Option<String>,
    #[serde(default)]
    pub lines: Vec<Line>,
    #[serde(default)]
    pub unit_changes: Vec<UnitChange>,
}

/// What POST /v1/import restored.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ImportSummary {
    pub locations: usize,
    pub items: usize,
    pub units: usize,
    pub operations: usize,
    /// People and agents restored without a password, disabled. Give each a password
    /// (people) or a key (agents) and set `disabled: false` with PATCH /v1/users/{id}.
    pub disabled_actors: Vec<Actor>,
}

// ---- export ----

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

#[derive(FromRow)]
struct MovementRow {
    operation_id: i64,
    item_id: i64,
    location_id: i64,
    delta: i64,
}

#[derive(FromRow)]
struct UnitChangeRow {
    operation_id: i64,
    unit_id: i64,
    from_location_id: Option<i64>,
    to_location_id: Option<i64>,
    from_status: UnitStatus,
    to_status: UnitStatus,
    from_remaining: Option<i64>,
    to_remaining: Option<i64>,
}

/// GET /v1/export (admin). One consistent snapshot: it reads inside one transaction.
pub async fn export(pool: &PgPool, auth: &Auth) -> Result<Export, AppError> {
    auth::require(auth, Scope::Admin)?;
    let mut tx = pool.begin().await?;
    // Every query below sees the same moment, even while others write.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *tx)
        .await?;

    let exported_at: String = sqlx::query_scalar("SELECT utc_now()")
        .fetch_one(&mut *tx)
        .await?;
    let actors = sqlx::query_as::<_, ExportActor>(
        "SELECT id, kind, name, email, role, disabled_at FROM actor ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let locations = sqlx::query_as::<_, ExportLocation>(
        "SELECT id, parent_id, code, kind, name, description FROM location ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let items = sqlx::query_as::<_, ItemRow>(
        "SELECT id, name, description, category, tracking, measure, attributes::text AS attributes,
                min_quantity, archived_at
         FROM item ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|r| {
        let attributes = serde_json::from_str(&r.attributes)
            .map_err(|e| AppError::Internal(format!("bad attributes on item {}: {e}", r.id)))?;
        Ok(ExportItem {
            id: r.id,
            name: r.name,
            description: r.description,
            category: r.category,
            tracking: r.tracking,
            measure: r.measure,
            attributes,
            min_quantity: r.min_quantity,
            archived_at: r.archived_at,
        })
    })
    .collect::<Result<Vec<_>, AppError>>()?;
    let units = sqlx::query_as::<_, ExportUnit>(
        "SELECT id, item_id, location_id, label, serial, status, remaining FROM unit ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let stock = sqlx::query_as::<_, ExportStock>(
        "SELECT item_id, location_id, quantity FROM stock WHERE quantity > 0
         ORDER BY item_id, location_id",
    )
    .fetch_all(&mut *tx)
    .await?;

    let mut lines: HashMap<i64, Vec<Line>> = HashMap::new();
    for m in sqlx::query_as::<_, MovementRow>(
        "SELECT operation_id, item_id, location_id, delta FROM movement ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        lines.entry(m.operation_id).or_default().push(Line {
            item_id: m.item_id,
            location_id: m.location_id,
            delta: m.delta,
        });
    }
    let mut changes: HashMap<i64, Vec<UnitChange>> = HashMap::new();
    for c in sqlx::query_as::<_, UnitChangeRow>(
        "SELECT operation_id, unit_id, from_location_id, to_location_id, from_status, to_status,
                from_remaining, to_remaining
         FROM unit_change ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?
    {
        changes.entry(c.operation_id).or_default().push(UnitChange {
            unit_id: c.unit_id,
            from_location_id: c.from_location_id,
            to_location_id: c.to_location_id,
            from_status: c.from_status,
            to_status: c.to_status,
            from_remaining: c.from_remaining,
            to_remaining: c.to_remaining,
        });
    }
    let operations = sqlx::query_as::<_, OperationRow>(
        "SELECT id, actor_id, request_id, reason, reverses_id, created_at, pruned_at FROM operation ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|o| ExportOperation {
        lines: lines.remove(&o.id).unwrap_or_default(),
        unit_changes: changes.remove(&o.id).unwrap_or_default(),
        id: o.id,
        actor_id: o.actor_id,
        request_id: o.request_id,
        reason: o.reason,
        reverses_id: o.reverses_id,
        created_at: o.created_at,
        pruned_at: o.pruned_at,
    })
    .collect();
    tx.commit().await?;

    Ok(Export {
        format: FORMAT.to_string(),
        version: VERSION,
        exported_at,
        server_version: env!("CARGO_PKG_VERSION").to_string(),
        actors,
        locations,
        items,
        units,
        stock,
        operations,
    })
}

// ---- import ----

fn invalid(message: String) -> AppError {
    AppError::Unprocessable(message)
}

/// POST /v1/import (admin). All or nothing: one transaction.
pub async fn import(pool: &PgPool, auth: &Auth, file: Export) -> Result<ImportSummary, AppError> {
    auth::require(auth, Scope::Admin)?;
    if file.format != FORMAT {
        return Err(invalid(format!(
            "format must be \"{FORMAT}\"; this isn't a Labstash export"
        )));
    }
    if file.version != VERSION {
        return Err(invalid(format!(
            "version {} isn't supported; this server reads version {VERSION}",
            file.version
        )));
    }
    let items = check(&file)?;

    let mut tx = crate::db::begin_write(pool).await?;
    let used: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM location) OR EXISTS (SELECT 1 FROM item)
             OR EXISTS (SELECT 1 FROM unit) OR EXISTS (SELECT 1 FROM operation)",
    )
    .fetch_one(&mut *tx)
    .await?;
    if used {
        return Err(AppError::Conflict(
            "this server already has inventory; import needs a freshly set-up server".into(),
        ));
    }

    // A unique rule broken inside the file (two locations with one code) is a bad
    // file, not a clash with the server, so 422 rather than 409.
    let summary = restore(&mut tx, &file, items).await.map_err(|e| match e {
        AppError::Conflict(m) => invalid(format!("the file breaks a unique rule: {m}")),
        other => other,
    })?;
    tx.commit().await?;
    Ok(summary)
}

/// Checks the file without touching the database. Returns the items with their
/// attributes in stored form.
fn check(file: &Export) -> Result<Vec<ExportItem>, AppError> {
    let actor_ids: HashSet<i64> = file.actors.iter().map(|a| a.id).collect();
    let location_ids: HashSet<i64> = file.locations.iter().map(|l| l.id).collect();
    let item_tracking: HashMap<i64, (Tracking, bool)> = file
        .items
        .iter()
        .map(|i| (i.id, (i.tracking, i.measure.is_some())))
        .collect();
    let unit_ids: HashSet<i64> = file.units.iter().map(|u| u.id).collect();
    let location = |id: i64, what: &str| {
        if location_ids.contains(&id) {
            Ok(())
        } else {
            Err(invalid(format!(
                "{what} refers to location {id}, which isn't in the file"
            )))
        }
    };
    let item = |id: i64, what: &str| {
        item_tracking.get(&id).copied().ok_or_else(|| {
            invalid(format!(
                "{what} refers to item {id}, which isn't in the file"
            ))
        })
    };

    // Locations: parents exist and no location is inside itself.
    let parents: HashMap<i64, Option<i64>> =
        file.locations.iter().map(|l| (l.id, l.parent_id)).collect();
    for l in &file.locations {
        if let Some(parent) = l.parent_id {
            location(parent, &format!("location {}", l.code))?;
        }
        let mut seen = HashSet::from([l.id]);
        let mut next = l.parent_id;
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err(invalid(format!("location {} is inside itself", l.code)));
            }
            next = parents.get(&id).copied().flatten();
        }
    }

    // Items: the same rules as POST /v1/items.
    let mut checked = Vec::with_capacity(file.items.len());
    for i in &file.items {
        let attributes = items::check_item(&i.name, i.category.as_deref(), i.attributes.clone())
            .map_err(|e| match e {
                AppError::Unprocessable(m) => invalid(format!("item {}: {m}", i.id)),
                other => other,
            })?;
        if i.tracking == Tracking::Quantity && i.measure.is_none() {
            return Err(invalid(format!(
                "item {}: quantity items need a measure",
                i.id
            )));
        }
        checked.push(ExportItem {
            id: i.id,
            name: i.name.clone(),
            description: i.description.clone(),
            category: i.category.clone(),
            tracking: i.tracking,
            measure: i.measure,
            attributes,
            min_quantity: i.min_quantity,
            archived_at: i.archived_at.clone(),
        });
    }

    for u in &file.units {
        let (tracking, has_measure) = item(u.item_id, &format!("unit {}", u.id))?;
        if tracking != Tracking::Unit {
            return Err(invalid(format!(
                "unit {}: item {} isn't tracked as units",
                u.id, u.item_id
            )));
        }
        if let Some(l) = u.location_id {
            location(l, &format!("unit {}", u.id))?;
        }
        units::check_remaining(u.remaining, has_measure)
            .map_err(|_| invalid(format!("unit {}: bad remaining", u.id)))?;
    }

    // History: references, and stock that adds up.
    let op_ids: HashSet<i64> = file.operations.iter().map(|o| o.id).collect();
    let mut sums: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for o in &file.operations {
        let what = format!("operation {}", o.id);
        if !actor_ids.contains(&o.actor_id) {
            return Err(invalid(format!(
                "{what} refers to actor {}, who isn't in the file",
                o.actor_id
            )));
        }
        if let Some(r) = o.reverses_id
            && !op_ids.contains(&r)
        {
            return Err(invalid(format!(
                "{what} undoes operation {r}, which isn't in the file"
            )));
        }
        for line in &o.lines {
            item(line.item_id, &what)?;
            location(line.location_id, &what)?;
            *sums.entry((line.item_id, line.location_id)).or_default() += line.delta;
        }
        for c in &o.unit_changes {
            if !unit_ids.contains(&c.unit_id) {
                return Err(invalid(format!(
                    "{what} refers to unit {}, which isn't in the file",
                    c.unit_id
                )));
            }
            for l in [c.from_location_id, c.to_location_id].into_iter().flatten() {
                location(l, &what)?;
            }
        }
    }
    sums.retain(|_, q| *q != 0);
    let mut stock: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    for s in &file.stock {
        if s.quantity != 0 {
            stock.insert((s.item_id, s.location_id), s.quantity);
        }
    }
    if let Some(((item_id, location_id), _)) = stock
        .iter()
        .chain(sums.iter())
        .find(|(k, _)| stock.get(k) != sums.get(k))
    {
        let listed = stock.get(&(*item_id, *location_id)).unwrap_or(&0);
        let history = sums.get(&(*item_id, *location_id)).unwrap_or(&0);
        return Err(invalid(format!(
            "stock of item {item_id} at location {location_id} is {listed} in the file, \
             but its operations add up to {history}"
        )));
    }
    for ((item_id, location_id), quantity) in &sums {
        let (tracking, _) = item(*item_id, "stock")?;
        if *quantity < 0 || (tracking == Tracking::Level && *quantity > MAX_LEVEL) {
            return Err(invalid(format!(
                "stock of item {item_id} at location {location_id} would be {quantity}"
            )));
        }
    }
    Ok(checked)
}

async fn restore(
    tx: &mut Transaction<'static, Postgres>,
    file: &Export,
    items: Vec<ExportItem>,
) -> Result<ImportSummary, AppError> {
    // People: match by email; create the rest disabled, without a password.
    let mut actor_map: HashMap<i64, i64> = HashMap::new();
    let mut disabled_actors = Vec::new();
    for a in &file.actors {
        let existing: Option<i64> = match &a.email {
            Some(email) => {
                sqlx::query_scalar("SELECT id FROM actor WHERE email = $1")
                    .bind(email)
                    .fetch_optional(&mut **tx)
                    .await?
            }
            None => None,
        };
        let id = match existing {
            Some(id) => id,
            None => {
                let actor = sqlx::query_as::<_, Actor>(
                    "INSERT INTO actor (kind, name, email, role, disabled_at)
                     VALUES ($1, $2, $3, $4, COALESCE($5, utc_now()))
                     RETURNING id, kind, name, email, role, disabled_at",
                )
                .bind(a.kind)
                .bind(&a.name)
                .bind(&a.email)
                .bind(a.role)
                .bind(&a.disabled_at)
                .fetch_one(&mut **tx)
                .await?;
                let id = actor.id;
                disabled_actors.push(actor);
                id
            }
        };
        actor_map.insert(a.id, id);
    }

    // Locations without parents first, so the foreign key never sees a missing one.
    for l in &file.locations {
        sqlx::query(
            "INSERT INTO location (id, code, kind, name, description) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(l.id)
        .bind(&l.code)
        .bind(l.kind)
        .bind(&l.name)
        .bind(&l.description)
        .execute(&mut **tx)
        .await?;
    }
    for l in file.locations.iter().filter(|l| l.parent_id.is_some()) {
        sqlx::query("UPDATE location SET parent_id = $1 WHERE id = $2")
            .bind(l.parent_id)
            .bind(l.id)
            .execute(&mut **tx)
            .await?;
    }

    for i in &items {
        sqlx::query(
            "INSERT INTO item (id, name, description, category, tracking, measure, attributes,
                               min_quantity, archived_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, $8, $9)",
        )
        .bind(i.id)
        .bind(&i.name)
        .bind(&i.description)
        .bind(&i.category)
        .bind(i.tracking)
        .bind(i.measure)
        .bind(Value::Object(i.attributes.clone()).to_string())
        .bind(i.min_quantity)
        .bind(&i.archived_at)
        .execute(&mut **tx)
        .await?;
    }

    for u in &file.units {
        sqlx::query(
            "INSERT INTO unit (id, item_id, location_id, label, serial, status, remaining)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(u.id)
        .bind(u.item_id)
        .bind(u.location_id)
        .bind(&u.label)
        .bind(&u.serial)
        .bind(u.status)
        .bind(u.remaining)
        .execute(&mut **tx)
        .await?;
    }

    // Oldest first, so an undo always comes after the operation it undoes.
    let mut operations: Vec<&ExportOperation> = file.operations.iter().collect();
    operations.sort_by_key(|o| o.id);
    for o in operations {
        sqlx::query(
            "INSERT INTO operation (id, actor_id, request_id, reason, reverses_id, created_at,
                                    pruned_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(o.id)
        .bind(actor_map[&o.actor_id])
        .bind(&o.request_id)
        .bind(&o.reason)
        .bind(o.reverses_id)
        .bind(&o.created_at)
        .bind(&o.pruned_at)
        .execute(&mut **tx)
        .await?;
        for line in &o.lines {
            sqlx::query(
                "INSERT INTO movement (operation_id, item_id, location_id, delta)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(o.id)
            .bind(line.item_id)
            .bind(line.location_id)
            .bind(line.delta)
            .execute(&mut **tx)
            .await?;
        }
        for c in &o.unit_changes {
            sqlx::query(
                "INSERT INTO unit_change (operation_id, unit_id, from_location_id, to_location_id,
                     from_status, to_status, from_remaining, to_remaining)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(o.id)
            .bind(c.unit_id)
            .bind(c.from_location_id)
            .bind(c.to_location_id)
            .bind(c.from_status)
            .bind(c.to_status)
            .bind(c.from_remaining)
            .bind(c.to_remaining)
            .execute(&mut **tx)
            .await?;
        }
    }

    // Stock from the history (check() made sure the file's stock agrees).
    sqlx::query(
        "INSERT INTO stock (item_id, location_id, quantity)
         SELECT item_id, location_id, SUM(delta) FROM movement
         GROUP BY item_id, location_id HAVING SUM(delta) <> 0",
    )
    .execute(&mut **tx)
    .await?;

    // Ids were given explicitly, so move each sequence past the highest one.
    // The table names are this fixed list, never input.
    for table in ["location", "item", "unit", "operation"] {
        sqlx::query(AssertSqlSafe(format!(
            "SELECT setval(pg_get_serial_sequence('{table}', 'id'),
                           COALESCE((SELECT MAX(id) FROM {table}), 0) + 1, false)"
        )))
        .execute(&mut **tx)
        .await?;
    }

    Ok(ImportSummary {
        locations: file.locations.len(),
        items: items.len(),
        units: file.units.len(),
        operations: file.operations.len(),
        disabled_actors,
    })
}
