-- Crosstrees store schema v5 (Phase 2, ADR 0006): runs record who ran them
-- (provider kind + model) and what role they played (implement vs adversarial
-- review). This powers the dissimilar-model review-gate check and honest
-- reviewer attribution in delivery observability.
ALTER TABLE runs ADD COLUMN provider_kind TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN model TEXT NOT NULL DEFAULT '';
ALTER TABLE runs ADD COLUMN kind TEXT NOT NULL DEFAULT 'implement';