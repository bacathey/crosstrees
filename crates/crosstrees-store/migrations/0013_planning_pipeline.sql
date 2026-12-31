-- Planning pipeline (ADR 0033): T-shirt sizing + planning poker.
-- 1. `work_orders.tshirt_size` / `work_orders.poker_points` — the final,
--    consensus-adopted size of a card. NULL = never sized.
-- 2. `sizing_votes` — every recorded vote with its voter identity and
--    rationale. The proposer (coordinator model) and the adversarial voter
--    (dissimilar model) each land one vote per order; consensus and dispute
--    are derived from the votes (crosstrees_core::sizing), never stored.
-- 3. `checkpoints.plan_id` — plan-scoped gates (ADR 0033): the solution
--    architecture review is a plan-level gate, not attached to a work order.
ALTER TABLE checkpoints ADD COLUMN plan_id INTEGER REFERENCES plans (id);
ALTER TABLE work_orders ADD COLUMN tshirt_size TEXT
    CHECK (tshirt_size IS NULL OR tshirt_size IN ('xs', 's', 'm', 'l', 'xl'));
ALTER TABLE work_orders ADD COLUMN poker_points INTEGER
    CHECK (poker_points IS NULL OR poker_points IN (1, 2, 3, 5, 8, 13, 21));

CREATE TABLE sizing_votes (
    id             INTEGER PRIMARY KEY,
    work_order_id  INTEGER NOT NULL REFERENCES work_orders (id),
    voter_role     TEXT NOT NULL CHECK (voter_role IN ('proposer', 'adversarial')),
    voter_model    TEXT NOT NULL DEFAULT '',
    tshirt_size    TEXT NOT NULL CHECK (tshirt_size IN ('xs', 's', 'm', 'l', 'xl')),
    poker_points   INTEGER NOT NULL CHECK (poker_points IN (1, 2, 3, 5, 8, 13, 21)),
    rationale      TEXT NOT NULL DEFAULT '',
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX sizing_votes_order ON sizing_votes (work_order_id, voter_role);
CREATE INDEX checkpoints_plan ON checkpoints (plan_id, kind)
    WHERE plan_id IS NOT NULL;