# 2. Cargo workspace crate split

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

The distributed-agent pillar requires the orchestrator, fleet logic, protocol, and store to be reusable in a headless `crosstrees-node` binary. A single binary crate would tempt logic into Tauri-coupled code.

## Decision

We will use a Cargo workspace with crates: `crosstrees-shell` (thin Tauri app), `crosstrees-core`, `crosstrees-harness`, `crosstrees-fleet`, `crosstrees-protocol`, `crosstrees-store`, `crosstrees-node` (headless entrypoint), and `crosstrees-agents-*` adapter crates. Dependency rule: only `crosstrees-shell` may depend on Tauri.

## Consequences

- Clear seams; each layer testable in isolation; peer nodes reuse core crates verbatim.
- More crates to manage from day one.

## Alternatives considered

- Single crate with modules — faster start, but the Tauri/headless boundary would erode.
- Separate repos per crate — premature; one repo keeps protocol/store changes atomic.