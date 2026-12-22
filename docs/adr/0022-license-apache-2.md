# 22. License: Apache-2.0

- **Status:** Accepted (operator decision, grilling Round 2 Q12)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

The license was open in PLAN.md. Decisive fact: Crosstrees borrows *patterns* from Unsloth Studio (AGPL-3.0) — its Tauri/backend-supervision shapes, watchdog discipline — but **no code is linked or copied**, so AGPL compatibility is a non-issue. The choice is therefore purely about Crosstrees's own distribution posture: a control-plane tool other developers may want to embed, extend, and run headless.

## Decision

Crosstrees is licensed under **Apache-2.0**.

Rationale:
- Permissive terms maximize adoption for a tool whose value grows when others run it (and pair it into fleets).
- The explicit patent grant matters for an orchestration/scheduling/routing product — routing algorithms and dispatch policies are the kind of thing patent trolls circle.
- AGPL would match Unsloth but would constrain embedding and slow the ecosystem this project wants.

## Consequences

- The LICENSE file lands with the skeleton build-out (Phase 0); README status updates then.
- **Dependency hygiene follows the license**: no AGPL-licensed dependency may enter the runtime dependency tree. The dependency inventory (DEPENDENCIES.md) is the place to catch this at review time; a license-check CI job is a skeleton-phase candidate.