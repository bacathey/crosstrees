# 33. The planning pipeline: system docs, sizing poker, architecture review

- **Status:** Accepted (operator direction, 2026-12-31)
- **Date:** 2026-12-31
- **Deciders:** Brad (operator directive: "focus on the last step in project
  initialization, planning")

## Context

Project initialization ends at the work-plan build-out. Today that step is
one chat: the grilling shapes application documentation *in the plan body*,
and the coordinator decomposes into milestones and work orders with
hour-based estimates. The operator directed a fuller pipeline:

1. The grilling must **yield system docs as markdown files** — durable
   artifacts that guide the work plan, not prose trapped in a plan body.
2. Work breaks down in two passes: **phases first, then further breakdown**
   before implementation starts.
3. Breakdown items get **T-shirt sized and poker-voted using adversarial
   (different-model) review** — Agile sizing practice, but the second
   voter is deliberately a dissimilar model.
4. The **solution architecture gets its own adversarial review**, because
   it is foundational and must be right before work queues.
5. Right-sized tasks become **cards, prioritized a final time and queued**.
6. The **dashboard reflects the pipeline stages**, with a sprint/iteration
   view of the cards.
7. Worker **PRs are reviewed adversarially** — code *and* tests, with
   security/functional/gap testing.
8. The operator must be able to **choose the adversarial model**: the
   coordinator's own model, or one marked for Crosstrees worker use.

## Decision

Implement the pipeline as a staged flow over the existing control plane,
reusing checkpoints/gates and review-run mechanics rather than new
machinery where possible.

### Pipeline stages (dashboard-visible)

A project's initialization progresses through five tracked stages, each
derivable from store state (no separate stage table):

1. **System docs** — the grilling produces markdown files under
   `docs/system/` in the project sandbox (`projects.repo_path`). A new
   orchestrator tool (`write_system_doc`) writes them; the stage is
   satisfied when at least one system doc exists.
2. **Decomposition** — plan + milestones (phases) + work orders exist
   (already the case).
3. **Sizing** — every work order carries a T-shirt size and a poker number
   (Fibonacci: 1, 2, 3, 5, 8, 13, 21), voted by a proposer (coordinator
   model) and an adversarial voter (dissimilar model). Spread beyond one
   step flags the card for discussion instead of silently averaging.
4. **Architecture review** — a plan-level adversarial review run: the
   adversarial model reviews the system docs + plan as a whole. The gate
   is a `checkpoint` of kind `architecture_review` (work_order_id NULL,
   reusing the checkpoint gate mechanics); the plan may not leave review
   for approval until the gate is approved (or explicitly overridden,
   audited, mirroring ADR 0027's small-setups allowance).
5. **Queued** — sized, reviewed cards are prioritized and enter the ready
   queue via the existing approved→dispatched path.

### Sizing model

- **T-shirt scale:** XS, S, M, L, XL (ordinal).
- **Poker numbers:** Fibonacci 1, 2, 3, 5, 8, 13, 21.
- **Two voters:** the proposer (coordinator model, via a new orchestrator
  tool `propose_sizing`) and the adversarial voter (a sizing run launched
  by the manager, whose verdicts are parsed from the event stream in the
  established `REVIEW:`-line style: `SIZE: #<id> tshirt=<S> points=<5> —
  <rationale>`).
- **Consensus rule (`crosstrees_core::sizing`):** when both votes land, a
  spread of ≤1 ordinal step adopts the adversarial vote (the reviewer is
  the conservative check); a larger spread flags the card
  (`size_disputed`) for operator/coordinator discussion. Final size/points
  persist on the work order; every vote is kept in `sizing_votes` with its
  rationale and voter identity.
- Hour estimates (ADR 0012) remain; T-shirt/poker are the planning
  vocabulary layered on top.

### Adversarial model selection

A settings-backed choice, read by every adversarial surface (design
reviews, PR/code/test reviews, sizing runs, architecture reviews):

- `adversarial_model` — `"coordinator"` (default) or a model identifier.
- When a dedicated model is chosen: `adversarial_provider`,
  `adversarial_base_url`, `adversarial_api_key` (empty = same engine as
  the coordinator).

The UI (work-model step) offers "use the coordinator's model" or picks a
worker-marked model (local model file or cloud worker). Launch surfaces
default the reviewer params to this choice; the explicit
same-model-override audit (ADR 0017/0027) still applies when the chosen
adversarial model is not actually dissimilar.

### PR review strengthening

Review-run goals (code and tests) gain an explicit checklist: functional
compliance with acceptance criteria, security considerations (injection,
secrets, path traversal, privilege), and gap testing (missing cases the
implementer's own tests do not cover). A third review focus, `security`,
launches a `security_review` run with a security-audit goal.

## Consequences

- Migration 0013: `work_orders.tshirt_size` / `work_orders.poker_points`
  (nullable until sized) and the `sizing_votes` table.
- New core module `crosstrees_core::sizing` (scale, consensus, dispute
  rules) — pure logic, fully unit-tested.
- New store APIs: sizing vote recording/finalization, architecture-review
  gate counting, system-doc listing.
- New manager functions: `launch_sizing_run`, `launch_architecture_review`,
  adversarial-model settings get/set; review focus `security`.
- New orchestrator tools: `write_system_doc`, `propose_sizing`.
- Dashboard gains a planning-pipeline stage strip; a sprint view lists the
  active milestone's cards with size chips and dispute flags.
- Docs: TUTORIAL initialization section and ROADMAP updated per stage.