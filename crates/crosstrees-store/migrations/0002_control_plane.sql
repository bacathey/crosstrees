-- Crosstrees store schema v2 (Phase 2 control plane, ARCHITECTURE §4).
-- Work orders grow authoring fields; defects, evidence, and worker profiles
-- join. Blockers intentionally get NO new table: they reuse `checkpoints`
-- (kind = blocker kind, payload JSON {"detail": ...}). Dispatch policies are
-- operator settings in the existing `settings` table (key 'dispatch_policy').

-- Work-order authoring fields (plan decomposition / orchestrator output).
ALTER TABLE work_orders ADD COLUMN body TEXT NOT NULL DEFAULT '';
-- JSON array of acceptance-criterion strings.
ALTER TABLE work_orders ADD COLUMN acceptance_criteria TEXT NOT NULL DEFAULT '[]';

-- Defects: bugs and test gaps. A defect that escapes the merge gate is a Bug
-- (ADR 0017); scheduling one produces a rework work order.
CREATE TABLE defects (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects (id),
    title         TEXT NOT NULL,
    detail        TEXT NOT NULL DEFAULT '',
    severity      TEXT NOT NULL DEFAULT 'unknown',
    status        TEXT NOT NULL DEFAULT 'open',
    source_run_id INTEGER REFERENCES runs (id), -- NULL: reported without a run
    work_order_id INTEGER REFERENCES work_orders (id), -- rework order, when scheduled
    created_at    TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX defects_project_status ON defects (project_id, status);

-- Evidence attached at closeout: test output, logs, PR links, screenshots.
CREATE TABLE evidence (
    id            INTEGER PRIMARY KEY,
    work_order_id INTEGER NOT NULL REFERENCES work_orders (id),
    kind          TEXT NOT NULL,
    label         TEXT NOT NULL DEFAULT '',
    payload       TEXT NOT NULL DEFAULT '{}', -- JSON
    created_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX evidence_work_order ON evidence (work_order_id);

-- Worker capability profiles (ARCHITECTURE §4.3). v1 workers are the local
-- model/provider installations; fleet nodes join the same shape in Phase 3.
CREATE TABLE worker_profiles (
    id            INTEGER PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE,
    capabilities  TEXT NOT NULL DEFAULT '[]', -- JSON array of strings
    strengths     TEXT NOT NULL DEFAULT '[]', -- JSON array of strings
    cost_per_mtok REAL, -- NULL: unmetered/local
    enabled       INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    created_at    TEXT NOT NULL DEFAULT (datetime('now'))
);