-- Pipeline hierarchy (ADR 0008 §1): plans decompose into milestones;
-- milestones group the spikes and work orders they contain. Spike =
-- time-boxed exploration producing findings/decisions, not merged code.
-- Milestone "done" is derived (all its work orders done), never stored —
-- one less state to keep honest.
CREATE TABLE milestones (
    id            INTEGER PRIMARY KEY,
    project_id    INTEGER NOT NULL REFERENCES projects (id),
    plan_id       INTEGER REFERENCES plans (id), -- NULL: project-level milestone
    title         TEXT NOT NULL,
    body          TEXT NOT NULL DEFAULT '',
    created_at    TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX milestones_project ON milestones (project_id);

-- Work orders join the hierarchy and declare their pipeline kind.
ALTER TABLE work_orders ADD COLUMN milestone_id INTEGER REFERENCES milestones (id);
ALTER TABLE work_orders ADD COLUMN kind TEXT NOT NULL DEFAULT 'task'; -- task|spike