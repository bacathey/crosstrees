-- Effort estimates (ADR 0012, ratified Q6): time-boxed working-hours
-- estimates per work order with a confidence label. NULL = never estimated.
-- Revisions are never quiet: every recorded estimate is audited
-- (audit_log kind 'estimate_recorded') with its previous value; these
-- columns hold the standing (latest) estimate only.
ALTER TABLE work_orders ADD COLUMN estimated_hours REAL;
ALTER TABLE work_orders ADD COLUMN estimate_confidence TEXT; -- low|medium|high, NULL when unestimated
