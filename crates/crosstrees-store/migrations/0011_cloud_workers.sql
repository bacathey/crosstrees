-- Cloud worker registrations (worker setup, project initialization): a
-- cloud provider endpoint the operator has authorized to execute project
-- work. Kept separate from the `nodes` pairing registry: cloud endpoints
-- have no wire identity to anchor (ADR 0016 is about paired machines), so
-- they get their own honest table. The API key is stored locally, matching
-- the orchestrator-settings posture (ADR 0015); keychain storage remains a
-- candidate upgrade.
CREATE TABLE cloud_workers (
    id         INTEGER PRIMARY KEY,
    label      TEXT NOT NULL,
    provider   TEXT NOT NULL CHECK (provider IN ('openai', 'anthropic')),
    base_url   TEXT NOT NULL,
    api_key    TEXT, -- NULL: endpoints that need no auth (local/LAN relays)
    model      TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    -- The same endpoint+model is never registered twice; re-adding refreshes
    -- the label and key instead of duplicating (pairing-style idempotence).
    UNIQUE (provider, base_url, model)
);