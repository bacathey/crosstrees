# 19. Frontend: React + TypeScript

- **Status:** Accepted (operator decision, grilling Round 1 Q2, 2026-12-21)
- **Date:** 2026-12-21
- **Deciders:** Brad

## Context

The webview is Crosstrees's densest surface area: kanban/sprint boards with drag-and-drop, orchestrator conversation, spectate views streaming reasoning/thinking events, virtualized transcripts, diff rendering, and delivery-observability charts (burn-down, estimates-vs-actuals, risk). Candidates were React + TypeScript (ecosystem depth), Svelte (smaller bundle, thinner widget ecosystem), and Leptos (all-Rust purity, slowest v1 ecosystem velocity). The stack commitment remains Rust/Tauri with no Python anywhere; the frontend language choice does not violate that spirit — the control plane is native Rust, and the webview is presentation only.

## Decision

1. **React + TypeScript** is the frontend framework. TypeScript in strict mode; the webview is presentation, not a trust boundary — all security-relevant logic (chain of command enforcement, gate checks, pause/kill authority) lives in the Rust layers behind IPC (ADR 0014's deterministic layer).
2. **The frontend is subject to the full quality regime**: tests required for features, adversarial review by a dissimilar model, architecture-conformance review including boundary discipline (ADR 0017, ADR 0018).
3. **Companion tooling** (build tool, test runner, chart library) is selected during skeleton build-out and recorded in `docs/DEPENDENCIES.md` with recommendations; these are execution choices within the React+TS decision, not architecture decisions.

## Rationale

- Ecosystem depth exactly where this app lives: board DnD (dnd-kit), virtualized streams (react-window/react-virtualized), diff/syntax rendering (shiki and friends), charts (recharts/visx).
- All three candidates are writeable by coding agents; the deciding factor is off-the-shelf components for the app's signature widgets, and that is where React is deepest.
- Bundle size is irrelevant on desktop; Leptos's purity gain does not pay for its v1 ecosystem drag on this surface area.

## Consequences

- Node.js/pnpm enter the toolchain and dependency inventory as confirmed Phase 0 dependencies.
- Frontend state must mirror backend event streams (Tauri events); event-sourcing-lite in the store (§6) doubles as the frontend's source of truth on reconnect.
- If ecosystem needs ever outgrow React's fit for a specific widget, that widget is a local decision — the framework choice does not harden.