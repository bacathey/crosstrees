# 3. SQLite as the local store

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Local-first design (PLAN.md §5): one installation, one developer, rich relational data (projects, plans, work orders, runs, leases, audit log) plus append-only event streams.

## Decision

We will use **SQLite** (via `sqlx`) as the single-file store, with migrations checked into the repo. Audit log and run events are append-only tables; entity tables are derived state.

## Consequences

- Zero-ops, embeddable, transactional; good fit for one-writer local workloads.
- Cross-machine state is *not* shared through the store — the wire protocol (ADR pending) carries assignments and events between nodes instead.

## Alternatives considered

- Postgres — ops burden incompatible with a desktop app.
- Rebase4/DAT-style sync — interesting later for multi-device, rejected for v1.
- Custom flat files — no transactions or queries for the board/graph views.