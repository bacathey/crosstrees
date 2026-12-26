-- Project sandbox and command execution levels (ADR 0028):
-- 1. `projects.repo_path` — the project's directory is its sandbox root.
--    Runs resolve their worktree from this; NULL keeps pre-ADR projects on
--    the legacy global repo-path setting until an operator assigns one.
-- 2. `projects.execution_level` — how `run_command` calls are gated for
--    this project. Fail-closed default: 'ask' (operator approves each
--    command). 'agent_review' puts commands to the coordinator model;
--    'allow_all' executes without a per-command gate (the ADR 0026
--    destructive-op guard applies at every level).
ALTER TABLE projects ADD COLUMN repo_path TEXT;
ALTER TABLE projects
    ADD COLUMN execution_level TEXT NOT NULL DEFAULT 'ask'
    CHECK (execution_level IN ('ask', 'agent_review', 'allow_all'));

-- Pending/decided command approvals for 'ask'-level projects. The tool
-- layer blocks on the decision; the shell persists requests here and the
-- UI resolves them (approve/deny) as first-class operator actions.
CREATE TABLE command_approvals (
    id           INTEGER PRIMARY KEY,
    run_id       INTEGER NOT NULL REFERENCES runs(id),
    project_id   INTEGER NOT NULL REFERENCES projects(id),
    argv         TEXT NOT NULL, -- JSON array of strings
    cwd          TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending', 'approved', 'denied', 'expired')),
    requested_at TEXT NOT NULL DEFAULT (datetime('now')),
    decided_at   TEXT
);
CREATE INDEX command_approvals_pending
    ON command_approvals (project_id, status)
    WHERE status = 'pending';