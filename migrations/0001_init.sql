-- Labstash schema v1. See PLAN.md "Data model".
-- Never edit this file once it has run anywhere that matters; add 0002_... instead.
-- Timestamps are UTC ISO-8601 TEXT, e.g. 2026-12-07T14:03:00.000Z.

CREATE TABLE actor (
    id            INTEGER PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN ('user', 'agent')),
    name          TEXT NOT NULL,
    email         TEXT UNIQUE,
    password_hash TEXT,
    role          TEXT NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    disabled_at   TEXT
) STRICT;

CREATE TABLE api_key (
    id         INTEGER PRIMARY KEY,
    actor_id   INTEGER NOT NULL REFERENCES actor (id),
    name       TEXT NOT NULL,
    key_hash   TEXT NOT NULL UNIQUE,
    scopes     TEXT NOT NULL CHECK (json_valid(scopes) AND json_type(scopes) = 'array'),
    expires_at TEXT,
    revoked_at TEXT
) STRICT;

CREATE TABLE location (
    id          INTEGER PRIMARY KEY,
    parent_id   INTEGER REFERENCES location (id),
    code        TEXT NOT NULL UNIQUE,
    kind        TEXT NOT NULL CHECK (kind IN ('storage', 'project', 'loan')),
    name        TEXT NOT NULL,
    description TEXT
) STRICT;

CREATE TABLE item (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    description  TEXT,
    category     TEXT,
    tracking     TEXT NOT NULL CHECK (tracking IN ('quantity', 'level', 'unit')),
    measure      TEXT CHECK (measure IN ('pcs', 'mm', 'g', 'ml')),
    attributes   TEXT NOT NULL DEFAULT '{}'
                 CHECK (json_valid(attributes) AND json_type(attributes) = 'object'),
    min_quantity INTEGER CHECK (min_quantity >= 0),
    archived_at  TEXT,
    -- quantity items need a measure; unit items may use one for `remaining`.
    CHECK (tracking <> 'quantity' OR measure IS NOT NULL)
) STRICT;

CREATE TABLE stock (
    item_id     INTEGER NOT NULL REFERENCES item (id),
    location_id INTEGER NOT NULL REFERENCES location (id),
    quantity    INTEGER NOT NULL CHECK (quantity >= 0),
    PRIMARY KEY (item_id, location_id)
) STRICT;

CREATE TABLE unit (
    id          INTEGER PRIMARY KEY,
    item_id     INTEGER NOT NULL REFERENCES item (id),
    location_id INTEGER REFERENCES location (id),
    label       TEXT UNIQUE, -- SQLite allows many NULLs in a UNIQUE column
    serial      TEXT,
    status      TEXT NOT NULL DEFAULT 'ok' CHECK (status IN ('ok', 'broken', 'retired')),
    remaining   INTEGER CHECK (remaining >= 0)
) STRICT;

CREATE TABLE operation (
    id          INTEGER PRIMARY KEY,
    actor_id    INTEGER NOT NULL REFERENCES actor (id),
    request_id  TEXT NOT NULL,
    reason      TEXT,
    reverses_id INTEGER UNIQUE REFERENCES operation (id), -- an operation can be undone once
    created_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (actor_id, request_id)
) STRICT;

CREATE TABLE movement (
    id           INTEGER PRIMARY KEY,
    operation_id INTEGER NOT NULL REFERENCES operation (id),
    item_id      INTEGER NOT NULL REFERENCES item (id),
    location_id  INTEGER NOT NULL REFERENCES location (id),
    delta        INTEGER NOT NULL CHECK (delta <> 0)
) STRICT;

CREATE TABLE unit_change (
    id               INTEGER PRIMARY KEY,
    operation_id     INTEGER NOT NULL REFERENCES operation (id),
    unit_id          INTEGER NOT NULL REFERENCES unit (id),
    from_location_id INTEGER REFERENCES location (id),
    to_location_id   INTEGER REFERENCES location (id),
    from_remaining   INTEGER,
    to_remaining     INTEGER,
    from_status      TEXT CHECK (from_status IN ('ok', 'broken', 'retired')),
    to_status        TEXT CHECK (to_status IN ('ok', 'broken', 'retired')),
    UNIQUE (operation_id, unit_id)
) STRICT;
