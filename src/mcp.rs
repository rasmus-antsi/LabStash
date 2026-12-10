//! MCP tools at POST /mcp, for Claude and other AI assistants.
//!
//! Stateless Streamable HTTP: every request stands alone, no sessions. An axum
//! middleware runs the same `Auth` extractor as REST and puts the result in the
//! request; tools read it from the HTTP parts rmcp passes along. Every tool calls
//! the same domain functions as REST, so permissions and rules are identical.
//! Errors come back as tool results (`isError`) so Claude can read and fix them.

use std::sync::Arc;

use axum::{
    Router,
    extract::{FromRequestParts, Request, State},
    http::request::Parts,
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{tool::Extension, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars::{self, JsonSchema},
    tool, tool_handler, tool_router,
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sqlx::PgPool;

use crate::{
    AppState,
    auth::Auth,
    domain::{
        items::{self, ItemPatch, ItemSearch, NewItem},
        locations::{self, LocationKind, LocationPatch, NewLocation},
        shopping,
        stock::{self, Line, NewOperation, Outcome, UnitChangeRequest},
        units::{self, NewUnit, UnitStatus},
    },
    error::AppError,
};

const INSTRUCTIONS: &str = "\
Labstash is the inventory of one person's DIY lab: electronic parts, modules, \
materials, consumables and tools. Use it to answer where things are and how many \
there are, and to record what was added, used or moved.

Locations: shelves are P1, P2...; positions inside them are P1-001, P1-002. One \
position holds many different items. Projects and loans are locations too, so \
using parts for a project is a move into the project's location.

Values are written in SI form, and writes are refused otherwise: number, space, \
prefix and unit, with the number from 1 to under 1000. Examples: 10 kΩ, 4.7 kΩ, \
100 nF, 4.7 µF, 10 µH, 3.3 V, 20 mA, 250 mW, 16 MHz, 2.5 Ah, 1.75 mm, 0.4 mm, \
500 g, 1 kg, 250 mL, 25 °C, ±1 %. Lengths never go below mm. Use µ (not u) and \
Ω (not ohm or R). Searches are loose: 10k, 4k7, 0.1u and 10kohm all work.

Items: one item per distinct thing. Name them '<Kind> <value> <package>', like \
'Resistor 10 kΩ 0805', 'Capacitor 100 nF 50 V 0805', 'Screw M3 × 10 ISO 4762', \
'PLA black 1 kg'. Categories are lowercase and singular (resistor, capacitor, \
module, screw, filament, tool). Attribute keys are lowercase: resistance, \
capacitance, inductance, voltage, current, power, frequency, tolerance, package, \
thread, length, material, colour, diameter, weight. SMD packages use imperial \
codes (0805). Filament is counted in rolls. Search before creating an item; \
names are unique.

Items are tracked three ways. quantity: counted (move_stock). level: out, low or \
plenty (set_level), for consumables. unit: one record per thing (add_unit, \
update_unit), for tools or rolls tracked by weight. Each item shows total and free: \
free leaves out parts in projects and loans, and broken units. shopping_list shows \
what to buy.

Clean-up: when something is used up or thrown away, take its stock out with \
move_stock (only from_location_id). archive_item hides an item but keeps its history. \
delete_item and delete_location remove things for good: always ask the user and get \
a clear yes first. A location must be empty before it can be deleted.

Every move_stock, set_level, update_unit and undo_operation needs a request_id: any new unique string. \
Reuse a request_id only to retry the exact same call; the change then happens once. \
When a call fails, the error message says how to fix it.";

/// Mounts /mcp: the key check first, then rmcp.
pub fn routes(state: &AppState) -> Router<AppState> {
    let mut hosts = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "::1".to_string(),
    ];
    hosts.extend(state.config.public_host.clone());

    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None)
        .with_allowed_hosts(hosts);
    let pool = state.pool.clone();
    let service = StreamableHttpService::new(
        move || Ok(Labstash::new(pool.clone())),
        Arc::new(NeverSessionManager::default()),
        config,
    );

    Router::new()
        .route_service("/mcp", service)
        .route_layer(middleware::from_fn_with_state(state.clone(), require_key))
}

/// Same 401 rules as REST. On success the `Auth` rides along in the request.
async fn require_key(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    match Auth::from_request_parts(&mut parts, &state).await {
        Ok(auth) => {
            parts.extensions.insert(auth);
            next.run(Request::from_parts(parts, body)).await
        }
        Err(e) => e.into_response(),
    }
}

#[derive(Clone)]
pub struct Labstash {
    pool: PgPool,
}

// ---- tool arguments (doc comments become the descriptions Claude sees) ----

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// Words that must all match: name, category, description or attribute values.
    /// Values may be loose: 10k, 4k7, 0.1u, 100nF. Empty lists everything.
    pub query: Option<String>,
    /// Only this category, e.g. resistor.
    pub category: Option<String>,
    /// Include archived items. Default false.
    pub include_archived: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ItemIdArgs {
    pub item_id: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LocationArgs {
    /// Location code, e.g. P1 or P1-001. Give this or location_id.
    pub code: Option<String>,
    pub location_id: Option<i64>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TrackingArg {
    /// Counted: pieces, mm, g or mL.
    Quantity,
    /// Rough level: 0 out, 1 low, 2 plenty.
    Level,
    /// One record per physical thing (tools).
    Unit,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MeasureArg {
    Pcs,
    Mm,
    G,
    Ml,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CreateItemArgs {
    /// '<Kind> <value> <package>', e.g. 'Resistor 10 kΩ 0805'. Unique among active items.
    pub name: String,
    /// Lowercase singular, e.g. resistor.
    pub category: Option<String>,
    pub tracking: TrackingArg,
    /// Required for quantity items; pcs for anything counted in pieces or rolls.
    pub measure: Option<MeasureArg>,
    /// Lowercase keys; values in SI form, e.g. {"resistance": "10 kΩ", "package": "0805"}.
    /// Left out (not null) when missing, so the item gets an empty object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributes: Option<Map<String, Value>>,
    /// Reorder point for the shopping list.
    pub min_quantity: Option<i64>,
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum KindArg {
    /// Shelves and positions.
    Storage,
    /// Parts in use for a project.
    Project,
    /// Lent to someone.
    Loan,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LocationIdArgs {
    pub location_id: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateLocationArgs {
    pub location_id: i64,
    /// New unique code, e.g. P3-002.
    pub code: Option<String>,
    pub name: Option<String>,
    pub kind: Option<KindArg>,
    /// Move it into this location (e.g. a position into another shelf).
    pub parent_id: Option<i64>,
    /// true: make it a top-level location (no parent).
    pub top_level: Option<bool>,
    pub description: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct CreateLocationArgs {
    /// Unique, e.g. P3 or P3-001.
    pub code: String,
    pub kind: KindArg,
    pub name: String,
    /// The shelf this position is in.
    pub parent_id: Option<i64>,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MoveArgs {
    /// New unique string per change; reuse only to retry the same call.
    pub request_id: String,
    pub item_id: i64,
    /// How many (in the item's measure), more than 0.
    pub quantity: i64,
    /// Take from here. Leave out when adding new stock.
    pub from_location_id: Option<i64>,
    /// Put here. Leave out when parts are used up or thrown away.
    pub to_location_id: Option<i64>,
    /// Why, e.g. 'LED matrix build' or 'bought from LCSC'.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum LevelArg {
    Out,
    Low,
    Plenty,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetLevelArgs {
    /// New unique string per change; reuse only to retry the same call.
    pub request_id: String,
    /// A level item (tracking "level").
    pub item_id: i64,
    pub location_id: i64,
    pub level: LevelArg,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AddUnitArgs {
    /// A unit item (tracking "unit").
    pub item_id: i64,
    /// Optional unique label, e.g. PLA-BK-01. Most tools don't need one.
    pub label: Option<String>,
    pub serial: Option<String>,
    /// Optional; leave out for "I just own it".
    pub location_id: Option<i64>,
    /// How much is left, in the item's measure (e.g. g of filament).
    pub remaining: Option<i64>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StatusArg {
    Ok,
    Broken,
    Retired,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UpdateUnitArgs {
    /// New unique string per change; reuse only to retry the same call.
    pub request_id: String,
    pub unit_id: i64,
    /// Move the unit here.
    pub location_id: Option<i64>,
    /// True: the unit is no longer in a specific place (still owned).
    pub remove_location: Option<bool>,
    pub status: Option<StatusArg>,
    /// New amount left, e.g. grams of filament after a print.
    pub remaining: Option<i64>,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct NoArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct UndoArgs {
    /// New unique string; reuse only to retry.
    pub request_id: String,
    pub operation_id: i64,
}

#[tool_router]
impl Labstash {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    #[tool(
        description = "List all locations: shelves, positions, projects and loans, with codes and parent ids."
    )]
    async fn list_locations(
        &self,
        Extension(parts): Extension<Parts>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        reply(locations::list(&self.pool, &auth).await)
    }

    #[tool(
        description = "Find items and see where they are and how many. Each result has total and stock (location code and quantity per location). Use this to answer 'where are the 10k resistors and how many do I have?'"
    )]
    async fn search_items(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SearchArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let search = ItemSearch {
            q: args.query,
            category: args.category,
            attributes: Vec::new(),
            include_archived: args.include_archived.unwrap_or(false),
        };
        reply(items::search(&self.pool, &auth, search).await)
    }

    #[tool(description = "One item with its attributes, total and stock per location.")]
    async fn get_item(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ItemIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        reply(items::get(&self.pool, &auth, args.item_id).await)
    }

    #[tool(
        description = "What's in a location: its child positions and every item stored in it or in its positions, with quantities. Use for 'what's in P1-001?' or 'what's on shelf P1?'"
    )]
    async fn get_location(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<LocationArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let result = match (args.code, args.location_id) {
            (Some(code), _) => locations::get_by_code(&self.pool, &auth, code.trim()).await,
            (None, Some(id)) => locations::get(&self.pool, &auth, id).await,
            (None, None) => Err(AppError::Unprocessable("give code or location_id".into())),
        };
        reply(result)
    }

    #[tool(
        description = "Add a new item to the catalog (no stock yet; use move_stock to add some). Search first: names are unique. Values must be in SI form; the error says how to fix one."
    )]
    async fn create_item(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CreateItemArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let new: NewItem = convert(args)?;
        reply(items::create(&self.pool, &auth, new).await)
    }

    #[tool(
        description = "Add a location: a shelf (P3), a position in a shelf (P3-001, with parent_id), a project or a loan."
    )]
    async fn create_location(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<CreateLocationArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let new: NewLocation = convert(args)?;
        reply(locations::create(&self.pool, &auth, new).await)
    }

    #[tool(
        description = "Change stock of a quantity item. Only to_location_id: add new stock. Only from_location_id: take out (used, thrown away). Both: move. Returns the operation; keep its id to undo."
    )]
    async fn move_stock(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<MoveArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        if args.quantity <= 0 {
            return reply::<()>(Err(AppError::Unprocessable(
                "quantity must be more than 0".into(),
            )));
        }
        let mut lines = Vec::new();
        if let Some(from) = args.from_location_id {
            lines.push(Line {
                item_id: args.item_id,
                location_id: from,
                delta: -args.quantity,
            });
        }
        if let Some(to) = args.to_location_id {
            lines.push(Line {
                item_id: args.item_id,
                location_id: to,
                delta: args.quantity,
            });
        }
        if lines.is_empty() {
            return reply::<()>(Err(AppError::Unprocessable(
                "give from_location_id, to_location_id or both".into(),
            )));
        }
        let new = NewOperation {
            request_id: args.request_id,
            reason: args.reason,
            lines,
            unit_changes: Vec::new(),
        };
        reply(stock::apply(&self.pool, &auth, new).await.map(operation))
    }

    #[tool(
        description = "Undo an operation from move_stock by recording the opposite change. Each operation can be undone once."
    )]
    async fn undo_operation(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<UndoArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let result = stock::undo(&self.pool, &auth, args.operation_id, args.request_id).await;
        reply(result.map(operation))
    }

    #[tool(
        description = "Set the level of a level item (consumables like alcohol or flux) at a location: out, low or plenty. Records an operation that can be undone."
    )]
    async fn set_level(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<SetLevelArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let target = match args.level {
            LevelArg::Out => 0,
            LevelArg::Low => 1,
            LevelArg::Plenty => 2,
        };
        let current = match stock::level_at(&self.pool, &auth, args.item_id, args.location_id).await
        {
            Ok(level) => level,
            Err(e) => return reply::<()>(Err(e)),
        };
        if current == target {
            return reply::<()>(Err(AppError::Unprocessable(
                format!("the level is already {:?}; nothing to change", args.level).to_lowercase(),
            )));
        }
        let new = NewOperation {
            request_id: args.request_id,
            reason: args.reason,
            lines: vec![Line {
                item_id: args.item_id,
                location_id: args.location_id,
                delta: target - current,
            }],
            unit_changes: Vec::new(),
        };
        reply(stock::apply(&self.pool, &auth, new).await.map(operation))
    }

    #[tool(
        description = "Add one physical unit of a unit item: a tool, or a filament roll tracked by weight. Location and label are optional."
    )]
    async fn add_unit(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<AddUnitArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let new = NewUnit {
            label: args.label,
            serial: args.serial,
            location_id: args.location_id,
            remaining: args.remaining,
        };
        reply(units::create(&self.pool, &auth, args.item_id, new).await)
    }

    #[tool(
        description = "Change one unit: move it, mark it broken or retired, or set how much is left (e.g. grams of filament after a print). Records an operation that can be undone."
    )]
    async fn update_unit(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<UpdateUnitArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let location_id = match (args.location_id, args.remove_location.unwrap_or(false)) {
            (Some(_), true) => {
                return reply::<()>(Err(AppError::Unprocessable(
                    "give location_id or remove_location, not both".into(),
                )));
            }
            (Some(id), false) => Some(Some(id)),
            (None, true) => Some(None),
            (None, false) => None,
        };
        let status = args.status.map(|s| match s {
            StatusArg::Ok => UnitStatus::Ok,
            StatusArg::Broken => UnitStatus::Broken,
            StatusArg::Retired => UnitStatus::Retired,
        });
        let new = NewOperation {
            request_id: args.request_id,
            reason: args.reason,
            lines: Vec::new(),
            unit_changes: vec![UnitChangeRequest {
                unit_id: args.unit_id,
                location_id,
                status,
                remaining: args.remaining.map(Some),
            }],
        };
        reply(stock::apply(&self.pool, &auth, new).await.map(operation))
    }

    #[tool(
        description = "Archive an item: it disappears from search and the shopping list but keeps its history, and its name can be reused. Use for things you no longer stock but may want to look back on.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn archive_item(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ItemIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let patch = ItemPatch {
            archived: Some(true),
            ..Default::default()
        };
        reply(items::patch(&self.pool, &auth, args.item_id, patch).await)
    }

    #[tool(
        description = "Delete an item for good, with all its stock, units and history. Can't be undone. Before calling, tell the user which item (name and stock) and get them to confirm. To only remove used or thrown-away stock, use move_stock; to hide an item but keep its history, use archive_item.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn delete_item(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<ItemIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let result = items::delete(&self.pool, &auth, args.item_id).await;
        reply(result.map(|()| serde_json::json!({"deleted_item_id": args.item_id})))
    }

    #[tool(
        description = "Change a location: code, name, kind, description, or move it into another location (parent_id) or to the top level. Only the fields given change.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn update_location(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<UpdateLocationArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let kind: Option<LocationKind> = match args.kind {
            Some(kind) => Some(convert(kind)?),
            None => None,
        };
        let parent_id = match (args.top_level, args.parent_id) {
            (Some(true), Some(_)) => {
                return reply::<()>(Err(AppError::Unprocessable(
                    "give parent_id or top_level, not both".into(),
                )));
            }
            (Some(true), None) => Some(None),
            (_, parent) => parent.map(Some),
        };
        let patch = LocationPatch {
            parent_id,
            code: args.code,
            kind,
            name: args.name,
            description: args.description.map(Some),
        };
        reply(locations::patch(&self.pool, &auth, args.location_id, patch).await)
    }

    #[tool(
        description = "Delete a location (shelf, position, project or loan) for good. It must be empty: no positions inside, no stock, no units; the error lists what's left. Before calling, tell the user which location (code and name) and get them to confirm.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn delete_location(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(args): Parameters<LocationIdArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        let result = locations::delete(&self.pool, &auth, args.location_id).await;
        reply(result.map(|()| serde_json::json!({"deleted_location_id": args.location_id})))
    }

    #[tool(
        description = "What to buy: items below their minimum (counting only free stock, not parts in projects) and consumables that are low or out, with how many are needed."
    )]
    async fn shopping_list(
        &self,
        Extension(parts): Extension<Parts>,
        Parameters(_): Parameters<NoArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let auth = caller(&parts)?;
        reply(shopping::list(&self.pool, &auth).await)
    }
}

#[tool_handler]
impl ServerHandler for Labstash {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("labstash", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// The caller, put there by `require_key`.
fn caller(parts: &Parts) -> Result<Auth, ErrorData> {
    parts.extensions.get::<Auth>().cloned().ok_or_else(|| {
        ErrorData::internal_error("request reached a tool without a key check", None)
    })
}

/// A new operation or a replayed retry look the same to Claude.
fn operation(outcome: Outcome) -> stock::Operation {
    match outcome {
        Outcome::Created(op) | Outcome::Replayed(op) => op,
    }
}

/// Tool arguments to the domain's input type, through JSON (same field names).
fn convert<A: Serialize, T: for<'de> Deserialize<'de>>(args: A) -> Result<T, ErrorData> {
    let value =
        serde_json::to_value(args).map_err(|e| ErrorData::invalid_params(e.to_string(), None))?;
    serde_json::from_value(value).map_err(|e| ErrorData::invalid_params(e.to_string(), None))
}

/// Success as pretty JSON text; a domain error as an error result with a message
/// Claude can act on.
fn reply<T: Serialize>(result: Result<T, AppError>) -> Result<CallToolResult, ErrorData> {
    match result {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value)
                .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
            Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
        }
        Err(err) => {
            let message = match err {
                AppError::Unauthorized => "the key is missing, revoked or expired".to_string(),
                AppError::Forbidden => {
                    "not allowed: this key or the user's role doesn't permit that".to_string()
                }
                AppError::NotFound => "not found".to_string(),
                AppError::Conflict(m) | AppError::Unprocessable(m) | AppError::Rejected(_, m) => m,
                AppError::Internal(m) => {
                    tracing::error!("internal error in MCP tool: {m}");
                    "internal error".to_string()
                }
            };
            Ok(CallToolResult::error(vec![ContentBlock::text(message)]))
        }
    }
}
