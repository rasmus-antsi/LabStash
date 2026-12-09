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
  edited in place or deleted. Undo records the opposite change. Retries with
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
  (`read`, `stock:write`, `catalog:write`, `admin`). Passwords use Argon2.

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

Any host that runs a container and provides Postgres works the same way.

### First owner

```sh
curl -X POST https://<host>/v1/setup -H 'content-type: application/json' \
  -d '{"token":"<BOOTSTRAP_TOKEN>","name":"<name>","email":"<email>","password":"<8+ characters>"}'
```

The response contains the owner's API key. It's shown once.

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
`shopping_list`, `create_item`, `create_location`, `add_unit`, `move_stock`,
`set_level`, `update_unit`, `undo_operation`. There are no delete, user or key
tools.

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
| `GET, POST /v1/users`, `PATCH /v1/users/{id}` | Manage users and agents (admin) |
| `GET, POST /v1/keys`, `DELETE /v1/keys/{id}` | Create, list and revoke keys |
| `GET, POST /v1/locations`, `GET, PATCH /v1/locations/{id}` | Locations; `GET` by id includes everything stored in it and below it |
| `GET, POST /v1/items`, `GET, PATCH /v1/items/{id}` | Items, search with `q`, `category`, `attr.<key>`, `include_archived` |
| `GET, POST /v1/items/{id}/units` | Units of a unit item |
| `GET, POST /v1/operations`, `POST /v1/operations/{id}/undo` | Stock and unit changes, and history |
| `GET /v1/shopping-list` | What's below its minimum or running low |

A move is one operation with two lines:

```json
{"request_id": "7f3c0c1e", "reason": "LED matrix build", "lines": [
  {"item_id": 12, "location_id": 31, "delta": -20},
  {"item_id": 12, "location_id": 90, "delta": 20}]}
```

Errors are `{"error": "..."}`: 401 for a missing, revoked or expired key,
403 when the role or key doesn't allow it, 404 when the resource in the URL
doesn't exist, 409 for conflicts (duplicates, not enough stock), and 422 for
invalid input, including unknown ids in the request body.

## Releasing

Versions follow [semantic versioning](https://semver.org), and the git tag
always matches `version` in `Cargo.toml`:

1. Set the new `version` in `Cargo.toml` and run `cargo check` (updates `Cargo.lock`).
2. Commit: `git commit -am "Release v0.2.0"`.
3. Tag and push: `git tag -a v0.2.0 -m "v0.2.0" && git push origin master v0.2.0`.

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

Working and deployed: locations, items, search, stock operations with undo,
units and levels, the shopping list, users and keys, and MCP. Next: CORS, an
OpenAPI description and a separate React web UI.

## License

[MIT](LICENSE)
