# 10. Work resource requirements and orchestrator awareness

- **Status:** Accepted (enforcement model ratified — operator decision, grilling Round 1 Q4, 2026-12-21)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Capability-based routing (ADR 0008) answers "which worker is best suited?" but not "can this work actually run?" A work order needs *resources* to complete: hardware access (e.g. GPU/accelerators), access to local resources (files, engines, ports), access to project-shared resources (repositories, datasets, managed workspaces), and network access (offline, LAN-only, or internet with a stated egress scope). Without explicit awareness of these, dispatch fails late — mid-run, on the worker — which is both expensive and invisible on the bird's-eye view.

## Decision

1. **Work orders declare resource requirements.** Every work order carries a declarative requirements block covering: hardware needs, local resource needs, project-shared resources, and network access class.
2. **The orchestrator folds requirements into readiness.** Work orders are released to the scheduler only when their requirements are satisfiable. Unsatisfiable requirements surface as a `resource wait` **blocker** on the bird's-eye view (ADR 0008) — not as a mid-run failure.
3. **Requirements participate in routing.** The policy engine matches requirements against node capabilities alongside capability profiles, cost, and locality; the deciding signals are recorded in the dispatch log.
4. **Workers receive their requirements.** The work packet delivered to a worker states what resources are available and what the run may use; workers never guess.

## Ratification (grilling Q4)

The open enforcement question is settled: **hard dispatch gate by default**. The scheduler refuses to dispatch a work order whose declared resource requirements are unsatisfiable; the condition surfaces as a `resource wait` blocker (ADR 0008). The operator may **explicitly override** a hard gate; overrides are logged with provenance in the dispatch log like every dispatch decision, and the override itself is visible on the bird's-eye view. Advisory-only dispatch is rejected: it converts orchestration failures into wasted runs.

## Consequences

- Requirements must be declared somewhere the pipeline manager and orchestrator agent can both read; declaration authoring becomes part of plan decomposition and re-evaluation (rework work orders inherit or amend requirements).
- "Satisfiable" requires an honest view of node resources at dispatch time — capability advertising (ADR 0008) must cover resource classes, not just skills.
- Open items (grilling frontier): declaration syntax, hard-gate vs. advisory enforcement, and how resource availability is probed on peer/cloud nodes.

## Alternatives considered

- **Advisory-only requirements** — dispatch proceeds regardless and lets the worker fail; cheaper upfront, but converts orchestration failures into wasted runs and noisy boards.
- **Implicit requirements inferred at dispatch** — the orchestrator guesses what a task needs; fragile, unauditable, and it hides the assumption from the operator instead of surfacing it.