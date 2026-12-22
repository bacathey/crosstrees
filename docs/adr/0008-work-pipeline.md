# 8. Work pipeline: decomposition, strength-based routing, and operator visibility

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

An orchestrator that only dispatches ready work is a queue manager. The product requires the orchestrator to *build* the queue: turn system documents (specs, requirements, vision docs) into an executable pipeline, route each piece to the worker best suited to it, shepherd the result through review and merge, and close the item out — while keeping the operator able to see everything, steer, and clarify.

## Decision

1. **Pipeline hierarchy.** The orchestrator decomposes system documents and approved plans into **phases** and **milestones**; phases contain **spikes** (time-boxed exploration producing findings/decisions, not merged code) and **work orders** (tasks). The pipeline manager grooms this hierarchy continuously — re-evaluation (ADR 0005) can redecompose, add spikes, or spawn rework at any level.
2. **Staged delivery.** Work orders are released to the scheduler only when dependencies are satisfied and readiness gates pass. Workers receive work at the appropriate time — not the entire backlog at once.
3. **Capability-based routing.** Workers maintain **capability profiles** (advertised skills plus demonstrated strengths from past runs). The policy engine routes each work order to the best-suited worker, constrained by cost, load, and locality; every routing decision records the profile signals that drove it.
4. **Review, merge, and closeout are orchestrator-owned.** The orchestrator assigns reviews per the adversarial cross-model policy (ADR 0006), gates merges, and closes work items only when acceptance criteria are met with evidence (diffs, test results, review verdict) attached.
5. **Operator visibility and steering are main UI functions.** A **bird's-eye view** shows all in-flight pipeline work with **blockers** — dependency waits, clarification requests, failed checks, budget halts — surfaced at a glance. **Clarification requests** are first-class: when intent is ambiguous, the orchestrator asks, the run blocks safely, and the question is answered in the orchestrator conversation, not guessed at.

## Consequences

- The orchestrator agent is the system's brain: it needs the strongest reasoning budget in the fleet, durable state (pipeline structure survives restarts), and idempotent re-runs.
- Capability profiles need a data source: advertised config at node registration, plus outcomes history from the store. Strength inference must be honest — small sample sizes are noisy; label confidence.
- Blockers create a support load on the operator; the orchestrator should batch and prioritize questions rather than interrupting per-event.
- Spike-type work orders need distinct exit semantics: they close with a findings document that may amend the plan, not with a merged diff.

## Alternatives considered

- **Flat task lists (no phases/milestones/spikes)** — simpler, but loses the structure that makes large documents executable and makes bird's-eye visibility shallow.
- **Static skill tags only** — cheaper than outcome-based strength inference, but misses what workers are actually good at; kept as the initial bootstrap for profiles.
- **Letting workers ask the operator directly** — fragments intent and bypasses the chain of command (ADR 0007); all questions route through the orchestrator.