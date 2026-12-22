# 17. Mandatory tests, adversarial test review, and defects as top-level items

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

ADR 0006 established the PR gate with adversarial cross-model review of *code*. The operator has now widened the requirement: features ship with tests, the review gate covers *tests* as a review dimension in its own right, reviewers must be dissimilar from the authoring model for both code and tests, and — critically — review findings about missing test coverage do not evaporate as PR comments. They become **Defects**: top-level project-management items that are tracked and managed to resolution.

## Decision

1. **Tests are required for features.** A feature PR without accompanying tests does not pass the landing gate. Tests are first-class PR artifacts alongside source.
2. **Review covers code and tests, by separate agents.** Code review and test review are distinct review activities, each performed by another agent per policy. In single-node or two-node setups, **the orchestrator may serve as reviewer** — the requirement is a *different agent*, not necessarily a different machine.
3. **Dissimilarity extends to tests.** The reviewing model must differ (provider and/or model family) from the model that generated the PR — for both source and test review, per ADR 0006's adversarial principle.
4. **Tests are reviewed, not just run.** Test review examines three dimensions: **coverage** (which paths/behaviors the tests exercise), **efficacy** (whether assertions are meaningful — would this test actually catch a plausible regression?), and **gaps** (behavior shipped untested or under-tested).
5. **Gaps become Defects.** Missing or inadequate tests generate a **Defect** — managed as a top-level project-management item with its own lifecycle (board-visible, assignable, closeable with evidence), not a review comment. Defects are managed with the same discipline as work orders until resolved.

## Consequences

- The review gate is a multi-run process: an implementation run, a code-review run, and a test-review run — each budgeted, logged, and bound to the work order.
- Defects inherit plan bindings like rework work orders (ADR 0005) so traceability survives re-planning; defect age and count feed risk levels and delivery observability (ADR 0012).
- Test efficacy metrics (defects-per-PR trend, coverage-gap rate) become observable signals of authoring-model quality — useful input to capability profiles (ADR 0008).
- In single-node setups where the orchestrator reviews, review load competes with orchestration load; the scheduler must account for reviewer-orchestrator contention (collision-risk rules, ADR 0013, apply).

## Alternatives considered

- **Self-review by the authoring agent** — cheapest, but shares the author's blind spots; defeats the adversarial premise. Rejected.
- **Test gaps as PR comments** — they go stale the moment the PR merges; a comment has no lifecycle, no owner, no closeout evidence. Rejected in favor of Defect items.
- **Coverage-percentage thresholds as the gate** — a number that incentivizes assertion-free coverage padding; efficacy review by a dissimilar model is the honest instrument. Kept as a derived metric, not the gate.