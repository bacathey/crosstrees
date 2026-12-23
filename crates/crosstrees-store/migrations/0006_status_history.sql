-- Status-transition history (ADR 0012 burn-down): every write through
-- set_work_order_status — the single chokepoint — records the transition.
-- Burn-down derives "when did this order become done" from here; orders
-- that reached `done` before this migration fall back to updated_at.
CREATE TABLE status_history (
    id            INTEGER PRIMARY KEY,
    work_order_id INTEGER NOT NULL REFERENCES work_orders (id),
    status        TEXT NOT NULL,
    at            TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX status_history_work_order ON status_history (work_order_id, at);