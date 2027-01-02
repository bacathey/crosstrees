-- Setup coverage (the grilling checklist): the coordinator records, per
-- project and per canonical dimension (purpose, users, capabilities,
-- domain_data, integrations, platform_constraints, non_functional, risks,
-- out_of_scope — see crosstrees_core::coverage), whether the grilling has
-- confirmed a concrete answer. One row per (project, dimension): the latest
-- status wins; the UI renders the checklist from these rows.
CREATE TABLE setup_coverage (
    id         INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects (id),
    dimension  TEXT NOT NULL,
    status     TEXT NOT NULL CHECK (status IN ('open', 'covered', 'skipped')),
    summary    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (project_id, dimension)
);