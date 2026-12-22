# 18. Modularity and clean architecture are a standing high priority

- **Status:** Accepted
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

Crosstrees is a control plane spanning several genuinely different concerns — desktop shell, orchestration, model harness, fleet transport, wire protocol, persistence — and the architecture already commits to one hard payoff of modularity: the control plane must run headless as a peer node (`crosstrees-node`), which is only possible if core crates never depend on the Tauri shell (ADR 0002, ARCHITECTURE §2). The operator has now elevated this from a structural choice to a **standing high priority**: modularity and clean architecture outrank convenience wherever they conflict during build-out.

## Decision

1. **Boundaries are the architecture.** Each crate has one job. Dependencies point inward only: shell → core/fleet/harness → store/protocol. `crosstrees-core`, `crosstrees-fleet`, `crosstrees-protocol`, and `crosstrees-store` never depend on Tauri or any UI concern — the shell is a skin (ARCHITECTURE §2, ADR 0002).
2. **Enforced by tooling, not convention.** The skeleton phase lands CI checks for crate dependency direction (workspace lint / `cargo-deny`-style boundary rules). A boundary violation fails CI like a test failure; it is not a review comment.
3. **Deep modules.** Interfaces are small relative to their capability: narrow public APIs, private internals, no leaky shortcuts across boundaries (a "just reach into that crate" is a design defect, fixed at the boundary, not patched around).
4. **Independent testability.** Every crate is testable without the GUI and without the rest of the fleet — fixtures and trait seams over providers, nodes, and the store. This is also what makes ADR 0017's test-efficacy review meaningful per-module.
5. **Architecture conformance is a review dimension.** The adversarial code review (ADR 0006/0017) explicitly checks boundary violations and interface leaks, alongside correctness and tests.

## Consequences

- Slightly slower initial scaffolding; the trade is explicitly accepted — boundary erosion discovered later costs a rewrite, boundary discipline costs a lint rule.
- The dependency inventory (DEPENDENCIES.md) records the boundary-enforcement tooling as a Phase 0 dependency.
- New capabilities have an obvious home; "which crate does this go in?" becomes a reviewable design question instead of a merge-time accident.

## Alternatives considered

- **Single crate, split later** — fastest to first window; rejected because the headless-node requirement makes crate boundaries load-bearing from day one, and retrofitting them across a working codebase is the expensive path.
- **Microkernel/plugin architecture** — maximal modularity, wrong weight for v1: the subsystem set is known and stable enough for compile-time crate boundaries; a plugin runtime can come if the plugin SDK (roadmap backlog) ever materializes.
- **Trust-based conventions (ARCHITECTURE doc only)** — conventions without CI enforcement erode under delivery pressure; this project's own thesis is that guarantees live in code (ADR 0014's deterministic layer), so boundary guarantees live in CI.