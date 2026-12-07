# Labstash plan

One binary, one SQLite file, a REST API for front ends and MCP for AI assistants.
Version 1 is done when I can ask Claude on my phone where the 10k resistors are
and how many I have.

## Decisions
- For me and other solo makers. MIT license. Hosted on Railway.
- One shared inventory per install. No workspaces, no invites. The owner creates
  accounts for friends, and everyone sees everything.
- Tracks the whole lab: parts, materials, consumables, tools.
- P1, P2... are top-level locations with a description. Positions are children (P1-001).
- Filament: count rolls, not grams. One `quantity` item (pcs) per material + colour + roll
  size, with a minimum: "PLA black 1 kg" = 3, "PLA white 1 kg" = 1. No separate spool or
  refill items. Grams stay possible by tracking a roll as a unit. No automatic print tracking.
- Printer: Bambu Lab A1 mini with AMS.
- Values, names and attributes follow docs/CONVENTIONS.md (SI, engineering notation).
  Writes with a non-standard value are 422 with a suggested fix; searches accept loose
  input (`4k7`, `0.1u`, `10K`) and convert it before matching.
- Not in v1: bills of materials, suppliers, purchasing, OAuth, Postgres, barcodes, uploads.

## Tracking modes (per item)
- `quantity`: integers in pcs, mm, g or ml.
- `level`: 0 out, 1 low, 2 plenty, stored in stock.quantity.
- `unit`: one record per thing, with status and optional `remaining`. Location and label
  are optional (most tools are just "I own this").

A location can't be its own parent or ancestor (422).

Projects and borrowers are locations (`kind` = project or loan), so using or lending
something is an ordinary move and "free" stock means `kind` = storage.

## Data model
| Table | Columns | Rules |
|---|---|---|
| actor | id, kind, name, email, password_hash, role, disabled_at | kind: user, agent; role: owner, editor, viewer |
| api_key | id, actor_id, name, key_hash, scopes, expires_at, revoked_at | only the hash is stored |
| location | id, parent_id, code, kind, name, description | code unique; kind: storage, project, loan |
| item | id, name, description, category, tracking, measure, attributes (JSON), min_quantity, archived_at | |
| stock | item_id, location_id, quantity | quantity >= 0 |
| unit | id, item_id, location_id, label, serial, status, remaining | status: ok, broken, retired; label unique when set |
| operation | id, actor_id, request_id, reason, reverses_id, created_at | unique (actor_id, request_id) |
| movement | id, operation_id, item_id, location_id, delta | delta != 0 |
| unit_change | id, operation_id, unit_id, from_location_id, to_location_id, from_remaining, to_remaining, from_status, to_status | one row per changed unit; from/to columns nullable |

Schema conventions:
- All tables are `STRICT`. The whole M1 schema goes in one migration file.
- Timestamps are TEXT in UTC ISO-8601 (`2026-12-07T14:03:00.000Z`), defaulted in SQL with
  `strftime('%Y-%m-%dT%H:%M:%fZ','now')`. Readable in the sqlite3 shell, and comparisons
  like `expires_at > now` work as plain string comparisons.
- `api_key.scopes` is a JSON array, e.g. `["read","stock:write"]`.
- `level` items keep stock.quantity in 0..2. Enforced in `domain/stock.rs`, not in SQL,
  because a CHECK on `stock` can't see `item.tracking`.

Active item names are unique, ignoring case (migration 0002); archived names can be reused.
One location holds any number of different items.

Nothing is deleted. Items are archived, and undo is a new operation with opposite changes.

## Access
A request needs both the actor's role and the key's scopes to allow it.

| Scope | Allows | viewer | editor | owner |
|---|---|---|---|---|
| read | search, view | yes | yes | yes |
| stock:write | moves, unit changes, undo | no | yes | yes |
| catalog:write | create/edit items, units, locations | no | yes | yes |
| admin | users, other people's keys | no | no | yes |

- Keys: `inv_` + 32 random bytes as hex, shown once, stored as SHA-256 hex.
  Sent as `Authorization: Bearer inv_...`.
- A new key's scopes must be ones the calling key already has (403 otherwise), so a
  read-only key can't mint a write key. Only admin can make keys for other actors.
- Passwords: Argon2. Login returns a key that expires after 30 days, so there is one auth path.
- First owner: POST /v1/setup with BOOTSTRAP_TOKEN in the body; wrong or unset token is 401,
  refuses with 409 once any user exists. Returns the owner and a key.
- Missing, revoked, expired or disabled: 401. Not permitted: 403.
- Status codes: 404 only when the resource in the URL path doesn't exist. An unknown id
  inside the request body (parent, location, item) is 422. Unique conflicts are 409.
- Claude is its own `agent` actor: editor role, no admin scope. MCP has no delete,
  user or key tools. Every write carries a request_id.

## API
- GET /health
- POST /v1/setup, POST /v1/login
- GET, POST /v1/users; PATCH /v1/users/{id}
- GET, POST /v1/keys; DELETE /v1/keys/{id}
- GET, POST /v1/locations; GET, PATCH /v1/locations/{id} (GET includes children and
  contents of the location and everything inside it)
- GET, POST /v1/items; GET, PATCH /v1/items/{id}
- GET, POST /v1/items/{id}/units
- GET, POST /v1/operations; POST /v1/operations/{id}/undo
- GET /v1/shopping-list
- POST /mcp

A move is two lines in one operation:

    {"request_id":"7f3c0c1e","reason":"LED matrix build","lines":[
      {"item_id":12,"location_id":31,"delta":-20},
      {"item_id":12,"location_id":90,"delta":20}]}

MCP tools: list_locations, search_items, get_item, get_location (read); create_item,
create_location (catalog:write); move_stock, undo_operation (stock:write) in M5.
move_stock takes item_id, quantity, from_location_id and/or to_location_id.
Tool errors are results with isError and a message saying how to fix the call.
add_unit (catalog:write), update_unit (stock:write), shopping_list (read) in M6.

## Layout
    src/main.rs     config, router, startup
    src/error.rs    one hand-written AppError
    src/values.rs   SI value checking (strict on write) and loose search parsing
    src/auth.rs     keys, extractor, permissions
    src/domain/     items.rs, locations.rs, stock.rs (no HTTP here)
    src/http/       REST handlers
    src/mcp.rs      MCP tools
    tests/          API tests against a temporary database

Permission checks and stock rules live below both REST and MCP.

## Milestones
- M0 Skeleton: connect, migrations, GET /health, build.rs.
  Done when: curl answers and the database file exists.
- M1 Schema and locations: all tables with CHECK constraints, AppError, location create/list/patch.
  Done when: P1 and P1-001 exist, duplicate code is 409, unknown parent is 422.
- M2 Keys and permissions: Auth extractor, new_key, hash_key, require(auth, scope), setup, keys,
  users (create, list, patch role/disabled), Argon2 passwords and login. Locations refuse cycles.
  Done when: tests show 401 revoked key, 401 disabled user, 403 viewer writing.
- M3 Items and search: create/get/patch/archive; search q, category, attributes; show locations and amounts.
  Value parser: validate attribute values on write, convert loose search terms on read.
  Search q is split into words that must all match; a trailing "s" is dropped.
  Done when: searching 10k finds the item even with no stock, and 4k7 is refused with "4.7 kΩ" suggested.
- M4 Stock operations and undo.
  Done when: same request_id changes stock once, taking 99 of 20 is 409, unknown location is 422.
- M5 MCP and first deploy. Stateless Streamable HTTP (no sessions, JSON responses).
  Dockerfile pulled forward from M8.
  Done when: Claude on my phone finds the 10k resistors and the count.
- M6 Units, levels, shopping list.
  Done when: a tool with no location or label shows as owned, grams can be reduced and
  undone, parts in a project don't count as free.
- M7 CORS, OpenAPI (utoipa, not yet tested), React UI in its own repo.
  Done when: a friend can sign in from the UI and a viewer cannot change anything.
  Never pass item text to dangerouslySetInnerHTML; set a Content-Security-Policy.
- M8 Release and backups: README, LICENSE, export endpoint, CI (fmt, clippy, test).
  Done when: I can rebuild my inventory on an empty server from the README and an export.

## Gotchas (checked against a working prototype)
- Never edit a migration that has run. In early development delete labstash.db* instead.
- Stock writes start with `pool.begin_with("BEGIN IMMEDIATE")`, so two requests can't
  spend the same part.
- A foreign key error becomes 500 unless handled.
- rmcp accepts only local Host headers by default. Add the public hostname with
  `StreamableHttpServerConfig::default().with_allowed_hosts([...])`, or production gets 403.
- MCP auth: an axum middleware runs the Auth extractor and inserts Auth into the request
  extensions. Tools read it through `Extension<Parts>`
  (rmcp::handler::server::tool::Extension). `schemars` is imported from rmcp.
- CORS (tower-http) goes on the REST routes only, allowing WEB_ORIGIN.

## Railway
Volume mounted at /data (no replicas with a volume; turn on backups).
DATABASE_URL=sqlite:///data/labstash.db, PUBLIC_HOST (no https://), BOOTSTRAP_TOKEN
(remove after setup), PORT (read from env), WEB_ORIGIN (from M7).
Claude connector: https://<host>/mcp with the API key as a Bearer token.
