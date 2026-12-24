-- Notification mechanism, day-one requirement (ROADMAP backlog): every
-- operator-actionable event is emitted as a structured notification event,
-- decoupled from any delivery channel. Desktop notifications, mobile, email,
-- or webhooks are future channels that consume this log — nothing here knows
-- how (or whether) a notification gets delivered.
--
-- `source_kind`/`source_id` link the notification back to the fact that
-- raised it (`checkpoint` rows or `plan` rows), so resolving the underlying
-- condition acknowledges the notification instead of leaving it pending
-- forever.
CREATE TABLE notifications (
    id           INTEGER PRIMARY KEY,
    kind         TEXT NOT NULL,          -- blocker kind, or 'plan_approval'
    detail       TEXT NOT NULL DEFAULT '',
    work_order_id INTEGER REFERENCES work_orders (id),
    run_id       INTEGER REFERENCES runs (id),
    source_kind  TEXT NOT NULL,          -- 'checkpoint' | 'plan'
    source_id    INTEGER NOT NULL,
    created_at   TEXT NOT NULL DEFAULT (datetime('now')),
    delivered_at TEXT                    -- NULL: not delivered to any channel
);

CREATE INDEX notifications_pending ON notifications (delivered_at);
CREATE INDEX notifications_source ON notifications (source_kind, source_id);