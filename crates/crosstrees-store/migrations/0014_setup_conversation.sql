-- The setup conversation (grilling + work-plan build-out + steering) is
-- server-side state, not just a client transcript: every turn is persisted
-- per project so the coordinator model can be given the conversation as
-- context on each run, and so the thread survives a window reload or a
-- project switch (absolute isolation: turns are scoped by project_id).
-- `phase` records which step produced the turn; `speaker` is operator
-- (the human's message) or coordinator (the model's answer).
CREATE TABLE setup_chat_turns (
    id         INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects (id),
    phase      TEXT NOT NULL CHECK (phase IN ('grilling', 'work-plan', 'steer')),
    speaker    TEXT NOT NULL CHECK (speaker IN ('operator', 'coordinator')),
    body       TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX setup_chat_project ON setup_chat_turns (project_id, id);