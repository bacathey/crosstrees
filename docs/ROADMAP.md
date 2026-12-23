# Crosstrees — Roadmap

Status: Draft v0.1 · Dates are relative phases, not calendar commitments.

## Phase 0 — Foundations (planning & skeleton)

- [x] Vision and plan documents (this folder).
- [x] **Grilling phase** (ADR 0009, concluded 2026-12-21): design-tree interview rounds completed — Round 1 (Q1–Q8) and Round 2 (Q9–Q13); frontier empty, all ADRs ratified. Skeleton build-out is unblocked.
- [x] ADRs: Tauri/workspace/SQLite (0001–0003), frontend (0019), wire protocol (0020).
- [x] Cargo workspace skeleton: `crosstrees-shell`, `crosstrees-core`, `crosstrees-harness`, `crosstrees-fleet`, `crosstrees-protocol`, `crosstrees-store`, `crosstrees-node` (execution plan: [docs/SKELETON.md](SKELETON.md)).
- [x] Tauri v2 app boots with an empty shell UI; build verified on Linux (CI build matrix for Windows/macOS/Linux deferred — operator directive, 2026-12-21; see [docs/SKELETON.md](SKELETON.md)).
- [x] CI boundary checks: crate dependency-direction lint enforcing the clean-architecture rule (ADR 0018) — in-repo `scripts/check_boundaries.py` + self-tests, run by `scripts/verify.sh` (CI deferred by operator directive).
- [x] Store schema v1 + migrations tooling.
- [x] **Dependency & tooling inventory** (`docs/DEPENDENCIES.md`): record every required tool, library, framework, host connection, and security prerequisite for the skeleton and for all subsequent phases; reviewed at each phase gate (operator directive, 2026-12-21).

**Exit criteria:** `cargo build` produces a windowed app (Linux verified for skeleton; all-three-OS verification deferred to when CI exists); schema migrates cleanly; dependency inventory exists, covers every roadmap phase, and has been reviewed. Skeleton must verify blocker-free before feature fleshing-out begins (orchestrator-driven Kanban workflow thereafter).

**Phase 0 status: CLOSED 2026-12-22** — operator sign-off on the dependency inventory recorded in DEPENDENCIES.md §5.

## Phase 1 — Single-node harness (make one agent trustworthy)

- [x] Provider abstraction + adapters: `ModelProvider` trait + two streaming adapters — an OpenAI-compatible one (covers cloud OpenAI **and** local engines: Ollama `/v1`, llama.cpp server, LM Studio, by `base_url`) and a **native Anthropic Messages API adapter** (added 2026-12-22: `x-api-key`/`anthropic-version` headers, system field, `tool_use`/`tool_result` blocks, `message_start`/`content_block_*`/`message_delta`/`message_stop` events). Provider kind is selected in the run console.
- [x] Native agent loop (`crosstrees-agents-native`): goal → tool-calling loop → termination (final answer / cancel / budget / iteration cap); tool set: read/write files (sandboxed to the worktree), run commands (timeout + cancel), git (allowlist without push/worktree/clean); dedicated feature branch per run in a managed worktree (ADR 0006).
- [x] Process supervision (`crosstrees-harness::supervise`): spawn, health watchdog (HTTP/TCP probes), bounded restart, clean shutdown — the Unsloth backend-watchdog pattern in Rust.
- [x] Run console & spectate view in the UI: live transcript (content + reasoning deltas, tool calls/results, token accounting), pause/resume/kill via Tauri IPC over `RunControl`, diff panel (committed + dirty + untracked).
- [x] Budgets: per-run (`RunBudget`) and per-provider (`ProviderBudget`, shared across runs) token caps charged in the agent loop — code-enforced, model-unoverridable (ADR 0014).

**Exit criteria:** define a task in the UI; a Crosstrees-native agent executes it in a worktree; user watches, pauses, kills, and sees the diff.

**Phase 1 status: CLOSED 2026-12-22.** All exit-criteria machinery is in place and covered by tests (unit + wiremock-backed E2E of the run lifecycle: start → tools → finish/cancel, with events persisted and status stamped), and the operator completed a **live end-to-end pass**: run 18 against a local Ollama engine (`qwen2.5-coder:7b`) — task defined in the UI, agent executed in a worktree, operator watched the streamed transcript, and the run finished with persisted usage and a stamped terminal status (operator confirmation same day). The Anthropic adapter's live auth path was proven on the same evening (structured API responses through the native adapter). Observed and noted, not blocking: a small local model may emit tool calls as JSON *text* instead of native tool-calling; the harness handles it correctly (the turn ends as a final answer), but a tool-capable model exercises the full loop.

## Phase 2 — Projects, plans, orchestration (the control plane)

- [ ] Kanban / sprint board: work orders as cards — states, dependencies, assignment, PR status.
- [ ] Orchestrator conversation surface: operator directives flow through the orchestrator agent (chain of command, ADR 0007); pause/kill remain direct.
- [ ] Pipeline manager: system documents → phases/milestones/spikes/work orders; staged release on readiness gates (ADR 0008).
- [ ] Capability profiles + strength-based routing in dispatch policies.
- [ ] Clarification request flow: orchestrator ↔ operator Q&A; runs block safely; blockers surfaced inline.
- [ ] Bird's-eye pipeline view: all in-flight work with blockers front and center.
- [ ] Delivery observability: honest outstanding-effort estimates vs. actual results, burn-down charts, project risk levels, and overall worker performance — derived from the dispatch log, available at any time (ADR 0012).
- [ ] Resource-requirement awareness: work orders declare hardware/local-resource/shared-resource/network needs; `resource wait` blockers gate dispatch (ADR 0010).
- [ ] Multi-project scoping: all operational data scoped per project; v1 default is a **single active project** (ADR 0011, ratified Q5) — parallel lanes are a later policy flip.
- [ ] Review/merge coordination + closeout: work items close only with acceptance criteria met and evidence attached.
- [ ] Plan artifacts: authoring, revision/diff, approval gating; agent-assisted decomposition of a plan into work orders.
- [ ] Scheduler + first dispatch policies (capability match, cost cap, manual-assign-only).
- [ ] Triggers: plan-approved dispatch, git-ref watch, timers.
- [ ] Checkpoints: pre-PR and destructive-op review gates.
- [ ] Orchestrator agent re-evaluation loop: continue / re-decompose / rework / amend at phase completion (ADR 0005).
- [ ] PR-gated landing enforcement + adversarial cross-model review gate (ADR 0006).
- [ ] Mandatory tests + test review gate: code and test review by dissimilar models (orchestrator may review in small setups); test gaps generate tracked Defects (ADR 0017).
- [ ] Dispatch log with policy provenance ("why this agent?").

**Exit criteria:** the v1 success scenario from PLAN.md §7, minus remote nodes: approve a plan → pipeline decomposes it → N work orders routed by strength → parallel local runs on the board → PRs reviewed by dissimilar models → items closed out with evidence; a discovered bug becomes a rework work order via re-evaluation without manual triage; and a blocked run shows its blocker (and clarification question) on the bird's-eye view until resolved.

## Phase 3 — The fleet (distributed agents)

- [ ] Wire protocol v1 (hello/capabilities/assignment/run-events/control/heartbeat/lease) over WebSocket + JSON-RPC 2.0 (ADR 0020), TLS + identity challenge-response (ADR 0016/0020).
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
- **Connectivity/notification mechanism**: push operator-actionable events — checkpoints, clarification requests, resource waits, approval requests — to delivery channels so the operator can be prompted to unblock work away from the keyboard. Desktop notifications first; mobile companion, email, or webhook channels later. (Future feature; day-one requirement: all operator-actionable events are emitted as structured notification events, decoupled from any channel.)
- Mobile companion for checkpoint approvals (first candidate external channel for the notification mechanism above).
- Plugin SDK for custom dispatch policies and node types.