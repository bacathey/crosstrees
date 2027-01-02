-- Model runtime tuning (intelligent model loading, ADR 0035): per-model
-- runtime profiles and the log of load attempts. Profiles are keyed by
-- model path (a model's config is a fact about that file on that rig, not
-- about a project); the manager prefers a manual profile over an auto
-- recommendation. gpu_layers is the store's TEXT dialect: 'all', 'none',
-- or a bare number. rationale/extra_flags/flags are JSON arrays of strings.
CREATE TABLE model_runtime_profiles (
    id          INTEGER PRIMARY KEY,
    model_path  TEXT NOT NULL UNIQUE,
    engine_kind TEXT NOT NULL,
    ctx_size    INTEGER NOT NULL,
    gpu_layers  TEXT NOT NULL,
    threads     INTEGER NOT NULL,
    flash_attn  INTEGER NOT NULL DEFAULT 0,
    memory_lock INTEGER NOT NULL DEFAULT 0,
    mmap        INTEGER NOT NULL DEFAULT 1,
    extra_flags TEXT NOT NULL DEFAULT '[]',
    source      TEXT NOT NULL CHECK (source IN ('auto', 'manual')),
    rationale   TEXT NOT NULL DEFAULT '[]',
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Which models actually booted, and how. A 'failed' row is the evidence
-- for retry/tuning surfaces; nothing is ever deleted from this table.
CREATE TABLE model_load_history (
    id          INTEGER PRIMARY KEY,
    model_path  TEXT NOT NULL,
    engine_kind TEXT NOT NULL,
    outcome     TEXT NOT NULL CHECK (outcome IN ('ok', 'failed')),
    duration_ms INTEGER NOT NULL DEFAULT 0,
    message     TEXT NOT NULL DEFAULT '',
    flags       TEXT NOT NULL DEFAULT '[]',
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX idx_model_load_history_path
    ON model_load_history (model_path, id);