# 27. Design-time adversarial review

- **Status:** Accepted (operator directive, 2026-12-25)
- **Date:** 2026-12-25
- **Deciders:** Brad

## Context

Operator directive (2026-12-25): "Adversarial review (using a different model)
of major module design is required before work on said module, just as an
adversarial review is required of work during the PR/test/merge process."

The landing side of that symmetry already exists: ADR 0006/0017 enforce a
dissimilar-model review at delivery time. The design side is where a wrong
turn is cheapest to catch — a bad module design that is only discovered after
implementation has wasted the entire implement budget and left a branch full
of code nobody should merge. What "major module" means and how the gate binds
were undefined; this ADR fixes both.

## Decision

### What counts as a major module

The work order **declares** it: `"major_module": true` inside the
`resource_requirements` JSON blob — the order's existing free-form
requirements document (capabilities / cost cap / resources), so no schema
change is needed. The orchestrator sets the flag when it decomposes a plan
(`create_work_order` already carries the blob); the operator can set or clear
it too. A pure core helper (`is_major_module`) is the single reader of the
flag.

No path-count or directory-size heuristics in v1: a heuristic that silently
misclassifies is worse than a declaration someone owns. Heuristic *assistance*
("this looks like a major module — flag it?") stays a backlog idea.

### The gate

A major-module order cannot **dispatch** (`approved → dispatched`) and cannot
**start an implement run** until a `design_review` checkpoint exists for the
order and has been decided **approved**. Enforcement mirrors the resource-wait
gate (ADR 0010) exactly:

- The dispatch pass refuses the order and raises a deduplicated `design_review`
  blocker — a first-class operator notification, order stays in the pool.
- Starting an implement run without a decided gate is refused with the same
  rationale (this covers the manual board path).
- The operator may override anyway (`override_design_gate`), audited
  `design_gate_override`, mirroring `override_resource_gate`.

### The review

Design review is a review **run** — the landing-review machinery, mirrored:

- New review focus `"design"` (run kind `design_review`), launched against the
  repo's default branch (there is no implementer branch yet — the design is
  what's under review, not code).
- The reviewer must be **dissimilar** (`models_are_dissimilar`) from the design
  author. In v1 the author is the configured orchestrator model; when no
  orchestrator is configured, any real reviewer counts as dissimilar (same
  empty-implementer convention as ADR 0006). Same-model review requires the
  explicit small-setups allowance, audited
  `design_review_same_model_override`.
- The verdict protocol is the landing review's: `REVIEW: LGTM` attaches a
  `design_review` evidence item; `CHANGES REQUESTED` files an open defect
  ("design findings on #N") for the operator; anything else is honestly
  recorded as `unclear`.
- The verdict is stamped by the system; the **operator decides** the
  `design_review` gate (same posture as the pre-PR gate). Approving unlocks
  dispatch; rejecting resolves the gate `rejected` and forces no transition —
  the order simply has not started, so there is nothing to rework except the
  design itself. The gate-decision surface accepts both `review_gate` and
  `design_review` checkpoints.

### Audit events

`design_review_run_started`, `design_review_same_model_override`,
`review_verdict` (reused — the run kind distinguishes design from code/test
reviews), `design_review_gate_approved` / `design_review_gate_rejected`,
`design_gate_override`.

## Alternatives considered

- **Heuristic major-module detection** (touched-path breadth, file counts):
  deferred — unreliable before an implementation exists, and a silent
  misclassification is worse than an owned declaration.
- **Gate at plan approval** instead of dispatch: rejected — design review is
  per-module and happens after decomposition, when the modules are known.
- **A separate design-document artifact** committed to the repo as the review
  subject: v1 reviews the design as recorded on the work order (title/body/
  acceptance criteria) plus the plan; the run works from the repo's default
  branch. A first-class design-artifact slot can follow if it earns its keep.

## Consequences

- New checkpoint kind `design_review`, joining `review_gate`, `clarification`,
  `policy_firewall`, `resource_wait`, and `dangerous_command` as an
  operator-actionable blocker; raise/resolve notifications come free from the
  existing checkpoint plumbing.
- A major-module order without a decided gate sits visibly in the pool with
  its blocker — the same "work blocks safely" posture as open clarification
  questions (ADR 0013).
- Single-machine setups pay a model-swap penalty per major module, consistent
  with the reviewer-swap cost already accepted at landing time.
- No new dependencies. One new pure core gate helper and one blob reader; the
  rest is dispatch-pass and manager wiring reusing existing machinery.