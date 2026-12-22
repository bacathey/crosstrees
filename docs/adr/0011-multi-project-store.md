# 11. Multi-project operation and per-project operational data

- **Status:** Accepted (concurrency default ratified — operator decision, grilling Round 1 Q5, 2026-12-21)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Crosstrees manages more than one project at a time. All project-management operational data — plans, work orders, board state, runs, checkpoints, dispatch provenance — must be stored and scoped per project. How many projects may *execute* concurrently was deliberately left open by the operator: multiple projects exist side by side, but they do not necessarily run concurrently.

## Decision

1. **Backing store is mandatory.** Each installation has a backing database (SQLite, ADR 0003) holding all project-management operational data, scoped per project: projects, plans, work orders, runs, events, checkpoints, and audit logs.
2. **Multiple projects coexist.** Any number of projects may exist in one installation simultaneously; board, pipeline, and bird's-eye views are project-scoped with cross-project rollup at the top.
3. **Concurrency is policy, not architecture.** Whether multiple projects dispatch work concurrently is governed by scheduler policy (per-project lanes and global resource ceilings — ADR 0010 requirements are the contention mechanism). The architecture must not assume one-project-at-a-time, but v1 may choose to run projects serially as a default policy.

   **Ratified default (grilling Q5): v1 ships with a single active project.** Exactly one project dispatches work at a time; others are parked and switchable. Enabling parallel lanes is a policy change backed by real evidence once the fleet machinery is proven (revisit at Phase 3), not an architectural change.

## Consequences

- Every store table that holds project data carries a `project_id`; cross-project queries are deliberate (rollup views, fleet load), never incidental.
- Serial-execution default (if chosen) keeps resource contention simple for v1: the scheduler runs one active project's lane at a time, with others parked.
- Open item (grilling frontier): v1 default — single active project vs. parallel lanes with global ceilings.

## Alternatives considered

- **One database per project (separate files)** — stronger isolation, but cross-project rollup, fleet load balancing, and migration management get harder; SQLite multi-table scoping is sufficient for v1.
- **Hard architectural ban on concurrent projects** — bakes today's simplification into the data model; rejected in favor of policy-level control.