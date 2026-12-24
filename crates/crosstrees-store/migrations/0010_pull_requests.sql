-- Local pull requests (ADR 0023): git-native landing records, no forge.
-- Two-level hierarchy: a run's working branch PRs into the work order's
-- feature branch; the feature branch PRs into the repo's main branch when
-- the order closes (closeout gates already mean "tested in isolation").
CREATE TABLE pull_requests (
    id             INTEGER PRIMARY KEY,
    project_id     INTEGER NOT NULL REFERENCES projects (id),
    work_order_id  INTEGER REFERENCES work_orders (id),
    run_id         INTEGER REFERENCES runs (id),
    source_branch  TEXT NOT NULL,
    target_branch  TEXT NOT NULL,
    title          TEXT NOT NULL,
    status         TEXT NOT NULL DEFAULT 'open'
                       CHECK (status IN ('open', 'merged', 'closed')),
    created_at     TEXT NOT NULL DEFAULT (datetime('now')),
    merged_at      TEXT,
    merge_commit   TEXT,
    notes          TEXT NOT NULL DEFAULT ''
);

-- One open PR per (source, target) pair: re-dispatch and re-runs never
-- stack duplicate records for the same merge.
CREATE UNIQUE INDEX pull_requests_one_open
    ON pull_requests (source_branch, target_branch)
    WHERE status = 'open';

CREATE INDEX pull_requests_project ON pull_requests (project_id, status);
CREATE INDEX pull_requests_order ON pull_requests (work_order_id);