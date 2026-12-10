# Labstash

A headless inventory server for a DIY lab: electronic parts, modules, materials,
consumables and tools. One Rust binary and a Postgres database, with a REST API
for front ends and an [MCP](https://modelcontextprotocol.io) server so AI
assistants like Claude can answer *"where are the 10k resistors and how many do
I have?"*, and record what you used, from your phone.

Built for solo makers: one shared inventory per install, the owner creates
accounts for friends, and everyone sees everything.

## Features

- **Locations as a tree.** Shelves (`P1`) hold positions (`P1-001`), and one
  position holds any number of different items. Projects and loans are
  locations too, so using parts for a build is an ordinary move.
- **Stock as operations.** Every change is an operation with lines; nothing is
  edited in place. Undo records the opposite change. Items and empty locations
  can be deleted for clean-up; history they leave half-removed can't be undone. Retries with
  the same `request_id` apply once, and concurrent requests can't spend the
  same parts.
- **SI values, enforced.** Attribute values must be written properly
  (`10 kΩ`, `100 nF`, `0.4 mm`, `±1 %`); `4k7` or `0.1uF` is refused with the
  correct form suggested. Search is loose: `10k`, `4k7`, `0.1u` all find the
  right thing. See [docs/CONVENTIONS.md](docs/CONVENTIONS.md).
- **Search that shows where and how many,** across names, categories and
  attributes, with category and `attr.<key>` filters.
- **Three ways to track.** Counted parts (`quantity`), consumables by rough
  level (`level`: out, low, plenty), and tools or rolls one by one (`unit`, with
  optional location, label and amount left). Items show `total` and `free`;
  parts in projects or on loan aren't free.
- **A shopping list** from minimum quantities and low levels.
- **MCP for AI assistants.** Twelve tools over stateless Streamable HTTP, using
  the same permission checks and rules as REST. Errors come back as messages
  the assistant can act on.
- **Keys and roles.** API keys are shown once and stored hashed. A request
  needs both the user's role (owner, editor, viewer) and the key's scopes
  (`read`, `stock:write`, `catalog:write`, `admin`). Passwords use Argon2;
  people change their own, and the owner can reset anyone's.
- **Export and restore.** One JSON file holds the whole inventory and its
  history, without passwords or keys. Import it on a fresh server and
  everything comes back with the same ids, history and undo.
- **Bring your own front end.** The server is headless. `GET /openapi.json`
  describes the whole REST API (OpenAPI 3.1), CORS lets a browser UI on your
  domain call it, and `GET /v1/me` tells a UI what the signed-in person may do.

## Stack

Rust (edition 2024), [axum](https://github.com/tokio-rs/axum) 0.8,
[SQLx](https://github.com/launchbadge/sqlx) 0.9 with Postgres,
[rmcp](https://github.com/modelcontextprotocol/rust-sdk) for MCP.

## Running locally

You need Rust and a Postgres server. With Docker:

```sh
docker run -d --name labstash-db -e POSTGRES_PASSWORD=postgres -p 55432:5432 postgres:17
docker exec labstash-db psql -U postgres -c "CREATE DATABASE labstash"

DATABASE_URL=postgres://postgres:postgres@localhost:55432/labstash \
BOOTSTRAP_TOKEN=$(openssl rand -hex 32) \
cargo run
```

Migrations run on startup. Then create the first owner account (see
[First owner](#first-owner)) against `http://localhost:3000`.

### Configuration

| Variable | Required | Meaning |
|---|---|---|
| `DATABASE_URL` | yes | Postgres connection URL. |
| `PORT` | no | Port to listen on. Default 3000 (8080 in the Docker image). |
| `BOOTSTRAP_TOKEN` | for setup | Allows `POST /v1/setup` to create the first owner. Remove it afterwards. |
| `PUBLIC_HOST` | for MCP in production | Your public hostname, without `https://`. `/mcp` only accepts `localhost` otherwise. |
| `WEB_ORIGIN` | for a browser UI | Origins allowed to call the REST API from a browser (CORS), comma-separated, e.g. `https://ui.example.com,http://localhost:5173`. Unset: none. |
| `RUST_LOG` | no | Log filter. Default `labstash=info,tower_http=info`: startup, one line per request (method, path, status, time; never headers or keys) and internal errors. |

The binary has no TLS client, so use a database reachable without TLS, such as a
private network.

### Tests

CI runs `cargo fmt --check`, `cargo clippy -- -D warnings` and the tests on every
push. Locally:

```sh
docker run -d --name labstash-test-db -e POSTGRES_PASSWORD=postgres -p 55432:5432 postgres:17
cargo test
```

Each test gets its own schema in `TEST_DATABASE_URL`, which defaults to
`postgres://postgres:postgres@localhost:55432/postgres`. The tests are API
tests: they send real HTTP and MCP requests through the router.

## Deploying (Railway)

1. Create a project from this repository; Railway builds the `Dockerfile`.
2. Add a PostgreSQL service to the same project.
3. Generate a domain for the app service, with port `8080`.
4. Set the app's variables:
   - `DATABASE_URL=${{Postgres.DATABASE_URL}}` (the private network address)
   - `PUBLIC_HOST=<your domain>`
   - `WEB_ORIGIN=https://<your UI's domain>` (only with a browser UI)
   - `BOOTSTRAP_TOKEN=<openssl rand -hex 32>`
   - `PORT=8080`
5. Create the first owner, then remove `BOOTSTRAP_TOKEN`.

Any host that runs a container and provides Postgres works the same way. On a
redeploy the server finishes the requests in flight before it stops (SIGTERM).

### First owner

```sh
curl -X POST https://<host>/v1/setup -H 'content-type: application/json' \
  -d '{"token":"<BOOTSTRAP_TOKEN>","name":"<name>","email":"<email>","password":"<8+ characters>"}'
```

The response contains the owner's API key. It's shown once.

## Users and passwords

The owner creates accounts for friends; there are no invites or sign-ups.

```sh
curl -X POST https://<host>/v1/users -H "authorization: Bearer <owner key>" \
  -H 'content-type: application/json' \
  -d '{"kind":"user","name":"Alex","email":"alex@example.com","role":"viewer","password":"<8+ characters>"}'
```

Roles: `viewer` reads, `editor` also changes stock and the catalog, `owner` also
manages users and other people's keys. People sign in with `POST /v1/login` and
change their own password with `POST /v1/me/password`
(`{"current_password": "...", "new_password": "..."}`). The owner resets one
with `PATCH /v1/users/{id}` and `{"password": "..."}`. Either way the person's
other sign-ins end; named API keys keep working.

## Backups and restoring

Railway's Postgres has its own backups. For a file you keep yourself, or to move
to another server, export everything (needs an owner key):

```sh
curl -H "authorization: Bearer <owner key>" https://<host>/v1/export -o labstash-export.json
```

The file has every location, item, unit, the current stock and the whole history,
with user names, emails and roles. It never contains passwords or keys.

**Restoring on an empty server:**

1. Deploy a new server (see [Deploying](#deploying-railway)) and create the
   first owner with `POST /v1/setup`. Use the same email as before, so the
   history stays credited to you.
2. Import the file. It only works while the server has no inventory, and
   either everything is restored or nothing is:

   ```sh
   curl -X POST https://<new host>/v1/import -H "authorization: Bearer <new owner key>" \
     -H 'content-type: application/json' --data-binary @labstash-export.json
   ```

3. The response lists `disabled_actors`: everyone except you. They come back
   without a password, disabled. For each person, set a password and turn
   them on:

   ```sh
   curl -X PATCH https://<new host>/v1/users/<id> -H "authorization: Bearer <new owner key>" \
     -H 'content-type: application/json' -d '{"password":"<8+ characters>","disabled":false}'
   ```

   For Claude's agent, send `{"disabled":false}`, create a new key (see
   [Connecting Claude](#connecting-claude)) and update the connector.
4. Remove `BOOTSTRAP_TOKEN`.

Ids are kept, so links and history still point at the right things. The import
checks the file like any write: values must follow the conventions, every
reference must exist, and the stock must add up to the history.

## Connecting Claude

Give Claude its own actor, so history shows which changes it made:

```sh
curl -X POST https://<host>/v1/users -H "authorization: Bearer <owner key>" \
  -H 'content-type: application/json' -d '{"kind":"agent","name":"Claude","role":"editor"}'

curl -X POST https://<host>/v1/keys -H "authorization: Bearer <owner key>" \
  -H 'content-type: application/json' \
  -d '{"name":"claude-connector","actor_id":<agent id>,"scopes":["read","stock:write","catalog:write"]}'
```

In Claude, add a custom connector with the URL `https://<host>/mcp`. Turn
sign-in (OAuth) off, and add the request header `authorization` with the value
`Bearer <Claude's key>`. Connectors added on the web are available in the
mobile apps.

**MCP tools:** `list_locations`, `search_items`, `get_item`, `get_location`,
`shopping_list`, `create_item`, `create_location`, `update_location`, `add_unit`,
`move_stock`, `set_level`, `update_unit`, `undo_operation`, `archive_item`,
`delete_item`, `delete_location`. The delete tools are marked destructive, so
Claude asks before running them. There are no user or key tools.

## REST API

All endpoints except `/health`, `/openapi.json`, `/v1/setup` and `/v1/login` need
`Authorization: Bearer <key>`. `GET /openapi.json` describes every endpoint (OpenAPI 3.1);
generate a typed client from it, e.g. `npx openapi-typescript https://<host>/openapi.json`.

| Endpoint | |
|---|---|
| `GET /health` | Liveness and database check |
| `POST /v1/setup` | Create the first owner (needs `BOOTSTRAP_TOKEN`) |
| `GET /openapi.json` | The OpenAPI description of this API |
| `POST /v1/login` | Email and password → a key that expires in 30 days |
| `POST /v1/logout` | Revoke the key this request uses |
| `GET /v1/me` | The caller, their key, and what they may do (`permissions`) |
| `POST /v1/me/password` | Change your own password |
| `GET, POST /v1/users`, `PATCH /v1/users/{id}` | Manage users and agents (admin) |
| `GET, POST /v1/keys`, `DELETE /v1/keys/{id}` | Create, list and revoke keys |
| `GET, POST /v1/locations`, `GET, PATCH, DELETE /v1/locations/{id}` | Locations; `GET` by id includes everything stored in it and below it; `DELETE` only when empty |
| `GET, POST /v1/items`, `GET, PATCH, DELETE /v1/items/{id}` | Items, search with `q`, `category`, `attr.<key>`, `include_archived`; `DELETE` removes the item with its stock and history |
| `GET, POST /v1/items/{id}/units` | Units of a unit item |
| `GET, POST /v1/operations`, `POST /v1/operations/{id}/undo` | Stock and unit changes, and history |
| `GET /v1/shopping-list` | What's below its minimum or running low |
| `GET /v1/export`, `POST /v1/import` | Everything as one file; restore it on an empty server (admin) |

A move is one operation with two lines:

```json
{"request_id": "7f3c0c1e", "reason": "LED matrix build", "lines": [
  {"item_id": 12, "location_id": 31, "delta": -20},
  {"item_id": 12, "location_id": 90, "delta": 20}]}
```

Every error is `{"error": "..."}`: 400 for a body or URL that can't be read,
401 for a missing, revoked or expired key, 403 when the role or key doesn't
allow it, 404 when the resource in the URL (or the route) doesn't exist, 405 for
a method the route doesn't have, 409 for conflicts (duplicates, not enough
stock), 415 without `Content-Type: application/json`, and 422 for invalid input,
including unknown ids in the request body. The message says what to fix.

## Building a front end

Labstash has no UI of its own; build one in anything that speaks HTTP.

- **Types:** generate them from `GET /openapi.json`, e.g.
  `npx openapi-typescript https://<host>/openapi.json -o src/api.d.ts`. Every
  operation has an `operationId` (`searchItems`, `createOperation`, ...).
- **CORS:** set `WEB_ORIGIN` to your UI's origin (several, comma-separated, for
  development). `/mcp` never answers browsers.
- **Signing in:** `POST /v1/login` returns a key that lasts 30 days; send it as
  `Authorization: Bearer <key>`. `POST /v1/logout` revokes it. No cookies.
- **What to show:** `GET /v1/me` returns the person and `permissions`, the scopes
  both their role and key allow. Hide what isn't there; the server checks every
  request anyway, so a viewer can't change anything whatever the UI shows.
- **Safety:** item names and descriptions are user text. Render them as text
  (never as HTML) and serve the UI with a Content-Security-Policy.

## Releasing

Versions follow [semantic versioning](https://semver.org), and the git tag
always matches `version` in `Cargo.toml`:

1. Set the new `version` in `Cargo.toml` and run `cargo check` (updates `Cargo.lock`).
2. Commit: `git commit -am "Release v1.0.0"`.
3. Tag and push: `git tag -a v1.0.0 -m "v1.0.0" && git push origin master v1.0.0`.

The release workflow then checks the tag against `Cargo.toml`, publishes the
Docker image as `ghcr.io/<owner>/labstash:<version>` and creates the GitHub
release with generated notes.

## Project layout

```
src/main.rs       config and startup
src/lib.rs        router and shared state
src/auth.rs       keys, the Auth extractor, permissions
src/domain/       business rules and database access (no HTTP)
src/http/         REST handlers
src/mcp.rs        MCP tools
src/values.rs     SI value checking and loose search parsing
src/db.rs         write transactions
migrations/       SQL migrations, compiled into the binary
tests/            API tests
docs/             writing conventions
```

[docs/PLAN.md](docs/PLAN.md) holds the design decisions and milestones.

## Status

Version 1.0: complete and deployed. Locations, items, search, stock operations
with undo, units and levels, the shopping list, users, passwords and keys, MCP,
CORS and OpenAPI for front ends, and export and restore. The REST API under
`/v1` and the export format (version 1) stay compatible through 1.x.

## License

[MIT](LICENSE)
