# 13. Blast-aware continuation: keep working around blockers

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

A blocker — a clarification request awaiting operator input, a resource wait (ADR 0010), a failed check — stalls specific work. If a blocker idles the whole project, the fleet sits and phases slip on questions the operator may answer hours later. But naive "keep everything moving" is worse: parallel work orders that touch overlapping files, branches, or subsystems collide, and collision rework is exactly the failure mode the orchestrator exists to prevent.

## Decision

1. **Blockers localize.** Every blocker names its **blast radius**: the work orders, files/workspaces, and pipeline scope it touches.
2. **Unaffected work continues.** The scheduler keeps dispatching work orders that are (a) outside any active blocker's blast radius and (b) assessed as **low collision risk** against in-flight work.
3. **Collision risk is computed, not guessed.** The overlap assessment uses in-flight work-order scopes, the work-order dependency graph, and file/branch/workspace overlap. Every "safe to proceed in parallel" determination is logged with its rationale, like all dispatch decisions.
4. **Clarification never halts the project.** Blocked work parks safely with its question surfaced (ADR 0008); the operator answers through the orchestrator conversation whenever convenient; other lanes proceed meanwhile.
5. **Conservative tie-break.** When collision risk is uncertain, serialize. Rework caused by an optimistic parallel call is charged to that dispatch decision in the log — the audit trail keeps the scheduler honest.

## Consequences

- Work orders carry **scope declarations** (files/subsystems expected to be touched) alongside resource requirements (ADR 0010); re-evaluation (ADR 0005) updates blast radii when it re-decomposes.
- The bird's-eye view shows blocked work *and* the lanes deliberately proceeding around it — the operator sees why parallelism is or isn't happening.
- Collision-avoidance serialization becomes an input to risk levels (ADR 0012): a project serialized by collision pressure is telling the operator something.

## Alternatives considered

- **Freeze-on-blocker** — simplest state machine, but converts every clarification request into a project-wide stall; rejected.
- **Operator-judged parallelism** — the operator manually decides what's safe to run around a blocker; defeats the purpose of an orchestrator that is supposed to keep the board clean and moving.
- **Optimistic full parallelism with merge-conflict cleanup** — pushes collision costs to PR/merge time, where they're most expensive; rejected in favor of dispatch-time overlap analysis.