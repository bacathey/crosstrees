# 5. Re-evaluation-driven orchestration by an orchestrator agent

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Plans go stale on contact with reality. Execution surfaces new information constantly: a slice turns out to need further breakdown, a bug demands re-work, a dependency was missed. Chat-first tools handle this by re-prompting a human; static trackers handle it by ignoring it. Crosstrees' thesis is plan↔execution traceability — so re-planning must be a first-class, logged event, not an ad-hoc workaround.

## Decision

A dedicated **orchestrator agent** — a planning-focused agent, distinct from executor agents — runs at every phase/run completion boundary. It ingests run events, produced diffs, and verification results, and emits exactly one disposition:

- `continue` — the plan holds; dispatch the next ready work.
- `redecompose` — split the current work order into finer work orders.
- `rework` — spawn rework work orders to fix or redo completed work.
- `amend` — propose a plan revision, which re-enters the approval gate like any plan change.

Every disposition and its evidence is recorded in the dispatch log. Rework work orders inherit the plan binding. Plan amendments pass the same human approval gate as initial plans by default; auto-approval of minor amendments may become a policy option later.

## Consequences

- Extra agent cost per phase boundary — bounded by running re-evaluation on a cheaper/medium model per policy.
- The audit trail explains *why the plan changed*, matching the dispatch log's "why this agent" guarantee.
- Phase 2 must build plan-revision and rework machinery (already scheduled).
- Thrash risk: an over-eager re-evaluator could churn plans. Mitigations: re-evaluation budgets, and hysteresis (e.g., require corroborating evidence before a major amendment).

## Alternatives considered

- **Human-only re-planning** — doesn't scale to N parallel runs; loses the automation pillar.
- **Silent auto-amendment** — fast, but destroys the "approved intent" contract that makes plans trustworthy.
- **Re-planning only on failure** — misses the common case: partial success with new information (slice too big, latent bug).