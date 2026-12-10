# Labstash plan

One binary and a Postgres database, a REST API for front ends and MCP for AI assistants.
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
- Not in v1: bills of materials, suppliers, purchasing, OAuth, barcodes, uploads.
- Headless: no UI in this repo. Front ends are separate projects (anyone can build one)
  against /openapi.json; the server enforces every rule whatever a UI shows.
- Postgres (switched from SQLite before the first deploy): managed backups on Railway,
  reachable over the private network, no single-instance volume limit.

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
| operation | id, actor_id, request_id, reason, reverses_id, created_at, pruned_at | unique (actor_id, request_id); pruned_at set when a delete removed some of its lines (M9) |
| movement | id, operation_id, item_id, location_id, delta | delta != 0 |
| unit_change | id, operation_id, unit_id, from_location_id, to_location_id, from_remaining, to_remaining, from_status, to_status | one row per changed unit; from/to columns nullable |

Schema conventions:
- Ids are BIGINT identity columns. Enums are TEXT with CHECK constraints.
- Timestamps are TEXT in UTC ISO-8601 (`2026-12-07T14:03:00.000Z`), made by the SQL
  function `utc_now()` (migration 0001). The API shows them as stored, and comparisons
  like `expires_at > utc_now()` work as plain string comparisons.
- `api_key.scopes` is a JSONB array, e.g. `["read","stock:write"]`; `item.attributes` is a
  JSONB object. Rust reads both as text (`::text`) and writes text cast to `::jsonb`.
- `level` items keep stock.quantity in 0..2. Enforced in `domain/stock.rs`, not in SQL,
  because a CHECK on `stock` can't see `item.tracking`.

Active item names are unique, ignoring case (migration 0002); archived names can be reused.
One location holds any number of different items.

Items are archived, and undo is a new operation with opposite changes. From M9 items and
locations can also be deleted for good (see M9 decisions); nothing else is.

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
- A new key's scopes must be ones the caller can use, role and key both (403 otherwise),
  so a read-only key can't mint a write key, nor a viewer a stock:write one. Only admin
  can make keys for other actors.
- Passwords: Argon2. Login returns a key that expires after 30 days, so there is one auth path.
- First owner: POST /v1/setup with BOOTSTRAP_TOKEN in the body; wrong or unset token is 401,
  refuses with 409 once any user exists. Returns the owner and a key.
- Missing, revoked, expired or disabled: 401. Not permitted: 403.
- Status codes: 404 only when the resource in the URL path doesn't exist. An unknown id
  inside the request body (parent, location, item) is 422. Unique conflicts are 409.
- Claude is its own `agent` actor: editor role, no admin scope. MCP has no user or key
  tools; its delete tools are marked destructive (M9). Every write carries a request_id.

## API
- GET /health
- GET /openapi.json (public)
- POST /v1/setup, POST /v1/login, POST /v1/logout (revokes the calling key)
- GET /v1/me (actor, the key used, and `permissions`: scopes both role and key allow)
- POST /v1/me/password (current_password, new_password)
- GET, POST /v1/users; PATCH /v1/users/{id}
- GET, POST /v1/keys; DELETE /v1/keys/{id}
- GET, POST /v1/locations; GET, PATCH, DELETE /v1/locations/{id} (GET includes children and
  contents of the location and everything inside it)
- GET, POST /v1/items; GET, PATCH, DELETE /v1/items/{id}
- GET, POST /v1/items/{id}/units
- GET, POST /v1/operations; POST /v1/operations/{id}/undo
- GET /v1/shopping-list (what's below its minimum or running low)
- GET /v1/export, POST /v1/import (admin)
- POST /mcp

A move is two lines in one operation:

    {"request_id":"7f3c0c1e","reason":"LED matrix build","lines":[
      {"item_id":12,"location_id":31,"delta":-20},
      {"item_id":12,"location_id":90,"delta":20}]}

MCP tools: list_locations, search_items, get_item, get_location (read); create_item,
create_location (catalog:write); move_stock, undo_operation (stock:write) in M5.
move_stock takes item_id, quantity, from_location_id and/or to_location_id.
Tool errors are results with isError and a message saying how to fix the call.
add_unit (catalog:write), update_unit and set_level (stock:write), shopping_list (read) in M6.

M6 decisions:
- Level changes are operation lines; the result must stay 0..2 (422). MCP set_level
  takes out/low/plenty and computes the delta.
- Unit changes are operations too: `unit_changes: [{unit_id, location_id?, status?,
  remaining?}]` next to `lines`. unit_change stores all three fields before and after,
  so undo restores them; undo is 409 if the unit changed again since.
- Items show `free` next to `total`: stock in storage locations only. Unit items: total
  counts units that aren't retired; free counts ok units in storage or with no location.
- Shopping list: quantity and unit items with free below min_quantity (need = min - free),
  level items at 0 or 1. Archived items never appear. Sorted by category, then name.

M7 decisions:
- CORS on the REST routes (including /health and /openapi.json), not /mcp. WEB_ORIGIN is
  a comma-separated list of origins; unset means no browser may call the API. Methods
  GET, POST, PATCH, DELETE; headers Authorization, Content-Type; no credentials (the UI
  sends a Bearer key, never cookies).
- OpenAPI 3.1 by utoipa 6, served at /openapi.json without a key. Handlers carry
  `#[utoipa::path]` with an explicit operation_id; `http/openapi.rs` lists them and adds
  bearer security plus 401/403/404/422 to every protected route. tests/openapi.rs fails
  when a route isn't documented. No Swagger UI: the server stays headless.
- The UI shows controls from GET /v1/me `permissions`; the server still checks every write.

M8 decisions (v1.0.0):
- Export (admin) is one JSON document: format "labstash", version 1, actors (no
  password hashes), locations, items, units, stock (quantity > 0) and every operation
  with its lines and unit changes. Never keys. Read in one REPEATABLE READ transaction.
- Import (admin) only on a server with no locations, items, units or operations (409
  otherwise), all in one transaction. Ids are kept and sequences moved past them.
  Actors are matched by email; the rest are created disabled without a password and
  listed in `disabled_actors`. The file is checked like any write (conventions,
  references, location cycles); stock must equal the sum of the movements and is
  rebuilt from them. A bad file is 422, including unique clashes inside it. Body limit
  256 MB. Version bumps must keep importing older versions.
- Passwords: POST /v1/me/password needs the current one (wrong: 422; agents: 422).
  PATCH /v1/users/{id} takes `password` (admin, users only). Both revoke the person's
  login keys (named "login"), except the key making the change; named keys stay.
- Every error is `{"error"}`: `http::extract::{Json, Path, Query}` wrap axum's
  extractors and keep their status (400, 413, 415, 422); unknown routes are 404 and
  wrong methods 405 through router fallbacks.
- Logging with tracing: one INFO line per request from tower-http's TraceLayer (no
  headers), internal errors at ERROR, RUST_LOG overrides. Graceful shutdown on
  SIGTERM/Ctrl-C.

M9 decisions (v1.1.0): deleting items and locations, for clean-up.
- DELETE /v1/items/{id} and DELETE /v1/locations/{id}: catalog:write, 204, unknown id 404.
- An item is deleted with everything that's its own: stock, units, its movements and the
  unit_change rows of its units. Allowed with stock left and when archived. The name and
  unit labels are free again.
- A location is deleted only when empty: no child locations, no stock above 0, no units
  in it (409 saying what's left). Its zero stock rows, its movements (they add up to 0)
  and unit_change rows that mention it are deleted. The code is free again.
- Operations that lose some lines or unit changes get `pruned_at` (migration 0003);
  undoing one is 409 ("part of it was deleted"). Operations left with nothing are
  deleted, with any undo of them.
- Stock still equals the sum of movements, so export and import keep working. Export
  carries `pruned_at` per operation; the format stays version 1 and files without it
  import as not pruned.
- MCP: archive_item (catalog:write; reversible through PATCH), delete_item and
  delete_location (catalog:write, annotations destructiveHint true, descriptions tell
  Claude to confirm with the user first), update_location (catalog:write; code, name,
  kind, parent_id, description; only given fields change).

## Layout
    src/main.rs     config, router, startup
    src/error.rs    one hand-written AppError
    src/values.rs   SI value checking (strict on write) and loose search parsing
    src/auth.rs     keys, extractor, permissions
    src/domain/     items.rs, locations.rs, stock.rs (no HTTP here)
    src/http/       REST handlers, extract.rs (JSON-error extractors), openapi.rs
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
- M7 CORS, OpenAPI, GET /v1/me, POST /v1/logout. (The React UI moved out: a separate
  project, not a milestone here.)
  Done when: a friend can sign in through the API a UI uses and a viewer cannot change
  anything (tests/session.rs). Done 2026-12-09.
- M8 Release and backups: export and import, password changes, JSON errors everywhere,
  request logging, graceful shutdown, README, LICENSE, CI (fmt, clippy, test). v1.0.0.
  Done when: I can rebuild my inventory on an empty server from the README and an
  export (tests/export.rs). Done 2026-12-09.
- M9 Deleting: item and location deletes (REST and MCP), archive_item, update_location.
  Done when: tests/deletes.rs and the M9 tests in tests/mcp.rs pass. Released as v1.1.0.

## Gotchas (checked against a working prototype)
- Never edit a migration that has run. In early development, drop and recreate the
  database instead.
- Read-check-write transactions start with `db::begin_write(pool)`, which takes an
  app-wide Postgres advisory lock, so two requests can't spend the same part.
- Tests need Postgres: each test gets its own schema in TEST_DATABASE_URL
  (default postgres://postgres:postgres@localhost:55432/postgres; port 55432 so it
  never lands in another project's database).
- A foreign key error becomes 500 unless handled.
- rmcp accepts only local Host headers by default. Add the public hostname with
  `StreamableHttpServerConfig::default().with_allowed_hosts([...])`, or production gets 403.
- MCP auth: an axum middleware runs the Auth extractor and inserts Auth into the request
  extensions. Tools read it through `Extension<Parts>`
  (rmcp::handler::server::tool::Extension). `schemars` is imported from rmcp.
- CORS (tower-http) goes on the REST routes only, allowing WEB_ORIGIN.

## Railway
A Postgres service in the same project. DATABASE_URL=${{Postgres.DATABASE_URL}}, which
points at postgres.railway.internal (private network, never public). PUBLIC_HOST
(no https://), BOOTSTRAP_TOKEN
(remove after setup), PORT (read from env), WEB_ORIGIN (from M7; the UI's origin).
Claude connector: https://<host>/mcp with the API key as a Bearer token.
