# Crosstrees — Roadmap

Status: Draft v0.1 · Dates are relative phases, not calendar commitments.

## Phase 0 — Foundations (planning & skeleton)

- [x] Vision and plan documents (this folder).
- [ ] ADRs for: Tauri v2, Rust workspace split, SQLite store, wire protocol, frontend framework.
- [ ] Cargo workspace skeleton: `crosstrees-shell`, `crosstrees-core`, `crosstrees-harness`, `crosstrees-fleet`, `crosstrees-protocol`, `crosstrees-store`, `crosstrees-node`.
- [ ] Tauri v2 app boots with an empty shell UI; CI builds Windows/macOS/Linux.
- [ ] Store schema v1 + migrations tooling.

**Exit criteria:** `cargo build` produces a windowed app on all three OSes; schema migrates cleanly.

## Phase 1 — Single-node harness (make one agent trustworthy)

- [ ] Provider abstraction + first adapters: one cloud (Anthropic or OpenAI) + one local (Ollama / OpenAI-compatible endpoint).
- [ ] Native agent loop (`crosstrees-agents-native`): goal → tool-calling loop → termination; tool set: read/edit files, run commands, git (worktree-scoped).
- [ ] Process supervision: spawn, health watchdog, restart, clean shutdown (the pattern borrowed from Unsloth's backend watchdog).
- [ ] Run console in the UI: live transcript, tool calls, produced diffs; pause/kill works for real.
- [ ] Budgets: per-provider and per-run token/cost caps that actually stop runs.

**Exit criteria:** define a task in the UI; a Crosstrees-native agent executes it in a worktree; user watches, pauses, kills, and sees the diff.

## Phase 2 — Projects, plans, orchestration (the control plane)

- [ ] Project board: work orders, states, dependencies, assignment.
- [ ] Plan artifacts: authoring, revision/diff, approval gating; agent-assisted decomposition of a plan into work orders.
- [ ] Scheduler + first dispatch policies (capability match, cost cap, manual-assign-only).
- [ ] Triggers: plan-approved dispatch, git-ref watch, timers.
- [ ] Checkpoints: pre-PR and destructive-op review gates.
- [ ] Dispatch log with policy provenance ("why this agent?").

**Exit criteria:** the v1 success scenario from PLAN.md §7, minus remote nodes: approve a plan → N work orders → parallel local runs → reviewed diffs → logged decisions.

## Phase 3 — The fleet (distributed agents)

- [ ] Wire protocol v1 (hello/capabilities/assignment/run-events/control/heartbeat/lease).
- [ ] `crosstrees-node` headless mode: run a Crosstrees instance as a peer executor.
- [ ] Pairing UX: LAN mDNS discovery + code pairing; manual WAN pairing with token.
- [ ] Fleet view: nodes, load, capabilities, locality.
- [ ] Cross-node dispatch: work orders assigned to peer nodes; lease-based reclaim on node loss.
- [ ] External CLI agent adapter (Claude Code or Codex first) with honest telemetry-fidelity labeling.

**Exit criteria:** two Crosstrees instances on a LAN; a plan dispatches half its work orders to the peer; killing the peer mid-run triggers reclaim and re-dispatch.

## Phase 4 — Cloud nodes & polish

- [ ] First cloud agent-provider adapter.
- [ ] Policy firewall (sensitive-path rules enforced before payloads leave trusted nodes).
- [ ] External MCP exposure: let other tools query the fleet.
- [ ] Packaging, auto-update, signing; settings sync (optional).
- [ ] Docs site + tutorial ("your first work order").

## Backlog / parking lot

- Relay/NAT-traversal service for WAN pairing.
- Multi-user / team coordination on one fleet.
- Mobile companion for checkpoint approvals.
- Plugin SDK for custom dispatch policies and node types.