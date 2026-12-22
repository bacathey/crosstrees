-- Crosstrees store schema v1 (ARCHITECTURE §6).
-- Event-sourcing lite: audit_log and run_events are append-only; entity tables
-- are derived state. Structured payloads are JSON text until a phase needs
-- typed columns. Status strings mirror the state machines in ARCHITECTURE §4.

CREATE TABLE projects (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL,
    is_active   INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1)),
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

-- ADR 0011: exactly one active project at a time (v1 default).
CREATE UNIQUE INDEX projects_one_active
    ON projects (is_active) WHERE is_active = 1;

CREATE TABLE plans (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects (id),
    title       TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'draft',
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE plan_revisions (
    id          INTEGER PRIMARY KEY,
    plan_id     INTEGER NOT NULL REFERENCES plans (id),
    revision    INTEGER NOT NULL,
    body        TEXT NOT NULL, -- JSON plan document
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (plan_id, revision)
);

CREATE TABLE work_orders (
    id                    INTEGER PRIMARY KEY,
    project_id            INTEGER NOT NULL REFERENCES projects (id),
    plan_id               INTEGER REFERENCES plans (id), -- NULL: trigger-originated orders
    title                 TEXT NOT NULL,
    status                TEXT NOT NULL DEFAULT 'draft',
    priority              INTEGER NOT NULL DEFAULT 0,
    depends_on            TEXT NOT NULL DEFAULT '[]', -- JSON array of work-order ids
    resource_requirements TEXT NOT NULL DEFAULT '{}', -- JSON (ADR 0010)
    created_at            TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at            TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX work_orders_project_status
    ON work_orders (project_id, status);

CREATE TABLE nodes (
    id                INTEGER PRIMARY KEY,
    kind              TEXT NOT NULL CHECK (kind IN ('local', 'peer', 'cloud')),
    label             TEXT NOT NULL,
    endpoint          TEXT, -- NULL for local executors
    status            TEXT NOT NULL DEFAULT 'unknown',
    last_heartbeat_at TEXT,
    created_at        TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE runs (
    id             INTEGER PRIMARY KEY,
    work_order_id  INTEGER NOT NULL REFERENCES work_orders (id),
    node_id        INTEGER REFERENCES nodes (id), -- NULL until assigned
    status         TEXT NOT NULL DEFAULT 'pending',
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    finished_at    TEXT
);

CREATE INDEX runs_work_order ON runs (work_order_id);

-- Append-only stream of an agent run: transcript deltas, tool calls, artifacts.
CREATE TABLE run_events (
    id         INTEGER PRIMARY KEY,
    run_id     INTEGER NOT NULL REFERENCES runs (id),
    seq        INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    payload    TEXT NOT NULL DEFAULT '{}', -- JSON
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (run_id, seq)
);

-- Time-bounded assignments; expired leases are reclaimed and re-dispatched.
CREATE TABLE leases (
    id         INTEGER PRIMARY KEY,
    run_id     INTEGER NOT NULL REFERENCES runs (id),
    node_id    INTEGER NOT NULL REFERENCES nodes (id),
    expires_at TEXT NOT NULL,
    revoked    INTEGER NOT NULL DEFAULT 0 CHECK (revoked IN (0, 1)),
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX leases_node ON leases (node_id);

CREATE TABLE checkpoints (
    id             INTEGER PRIMARY KEY,
    run_id         INTEGER REFERENCES runs (id),
    work_order_id  INTEGER REFERENCES work_orders (id),
    kind           TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'pending',
    payload        TEXT NOT NULL DEFAULT '{}', -- JSON
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    resolved_at    TEXT
);

CREATE TABLE capabilities (
    id         INTEGER PRIMARY KEY,
    node_id    INTEGER NOT NULL REFERENCES nodes (id),
    name       TEXT NOT NULL,
    value      TEXT NOT NULL DEFAULT '{}', -- JSON
    UNIQUE (node_id, name)
);

-- Append-only audit: every scheduling decision with the policy that produced it.
CREATE TABLE audit_log (
    id      INTEGER PRIMARY KEY,
    at      TEXT NOT NULL DEFAULT (datetime('now')),
    actor   TEXT NOT NULL,
    kind    TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '{}' -- JSON, incl. provenance
);

CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Budgets/cost caps. Columns are provisional; Phase 1 defines enforcement.
CREATE TABLE budgets (
    id           INTEGER PRIMARY KEY,
    project_id   INTEGER REFERENCES projects (id),
    scope        TEXT NOT NULL CHECK (scope IN ('provider', 'run')),
    scope_ref    TEXT, -- provider id or run id, per scope
    token_cap    INTEGER,
    cost_cap     REAL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);