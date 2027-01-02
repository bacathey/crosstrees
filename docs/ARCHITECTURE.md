# Crosstrees — Architecture

Status: Draft v0.1 · Last updated: 2026-12-21

## 1. Shape of the system

Crosstrees is a Tauri v2 desktop application. Unlike the Unsloth Studio reference (Tauri shell → spawned Python backend → React frontend), Crosstrees's backend logic is **native Rust inside the Tauri process**, with a clear crate split so the orchestrator and protocol can later run headless on a server if needed.

```
┌────────────────────────────────────────────────────────────┐
│  Frontend (webview: React/Svelte/Leptos — TBD)             │
│ Board·Orchestrator·Pipeline·Fleet·Spectate·Log·Plans       │
└──────────────▲──────────────────────────┬──────────────────┘
               │ events (Tauri events)    │ commands (IPC)
┌──────────────┴──────────────────────────▼──────────────────┐
│  Tauri Shell (src-tauri)                                   │
│  ┌────────────┐ ┌────────────┐ ┌────────────┐              │
│  │ Orchestrator│ │  Harness   │ │ Fleet/Gateway│           │
│  │ (scheduler, │ │ (models,   │ │ (node reg,  │            │
│  │  policies,  │ │  providers,│ │  discovery, │            │
│  │  triggers,  │ │  budgets)  │ │  wire proto)│            │
│  │  checkpoints)│ └────────────┘ └────────────┘            │
│  └────────────┘                                            │
│  ┌──────────────────────────────────────────────┐          │
│  │ Store (SQLite): projects, plans, work orders, │         │
│  │ runs, events, node registry, audit log        │         │
│  └──────────────────────────────────────────────┘          │
└───────┬──────────────────┬─────────────────────┬───────────┘
        │ spawn/attach     │ wire protocol       │ provider APIs
   ┌────▼─────┐      ┌─────▼──────┐       ┌──────▼──────┐
   │ Local    │      │ Peer Crosstrees │       │ Cloud agent │
   │ agents   │      │ instances  │       │ adapters    │
   │ (CLI/    │      │ (headless  │       │ (providers  │
   │  native) │      │  mode)     │       │  TBD)       │
   └──────────┘      └────────────┘       └─────────────┘
```

## 2. Workspace layout (Cargo workspace)

| Crate | Role |
|---|---|
| `crosstrees-shell` | Tauri app: window, tray, IPC commands, event fan-out. Thin. |
| `crosstrees-core` | Orchestrator: scheduler, dispatch policies, triggers, checkpoints, run state machine. |
| `crosstrees-harness` | Model/agent harness: provider abstraction, local engine management, budgets. |
| `crosstrees-fleet` | Node registry, discovery (LAN mDNS + manual pairing), peer connections. |
| `crosstrees-protocol` | Wire types and versioned protocol shared by orchestrator, nodes, and cloud adapters. |
| `crosstrees-store` | SQLite (via `sqlx`/`diesel`) schema, migrations, event log. |
| `crosstrees-node` | Agent-runtime entrypoint: lets a Crosstrees instance run **headless as a peer node** (this is what makes "another instance of the app" a first-class executor). |
| `crosstrees-agents-*` | Per-executor adapters (e.g. `crosstrees-agents-cli` wrapping Claude Code/Codex, `crosstrees-agents-native` for Crosstrees's own loop). |

Design rule: `crosstrees-core`, `crosstrees-fleet`, `crosstrees-protocol`, and `crosstrees-store` must not depend on Tauri. The shell is a skin; the control plane can run without a GUI. Boundaries are enforced by CI (dependency-direction checks), checked in adversarial review, and are a standing high priority (ADR 0018).

## 3. Model harness

Reference study: [Unsloth Studio](https://github.com/unslothai/unsloth/tree/main/studio). Patterns worth borrowing, re-implemented natively in Rust:

| Unsloth pattern | Crosstrees adaptation |
|---|---|
| Tauri shell spawns and supervises a Python backend with health watchdog | Harness supervises **inference engines and agent processes** as managed children: spawn, health-probe, restart, graceful shutdown. Same watchdog discipline, in Rust (`tokio` supervisor tasks). |
| Engine catalog + prebuilt installers (`install_*_prebuilt.py`) | **Provider registry**: built-in adapters for cloud APIs (Anthropic, OpenAI, etc.) and local engines (Ollama, llama.cpp server, LM Studio-style OpenAI-compatible endpoints). Crosstrees does not ship engine binaries in v1; it manages and probes engines it is pointed at. |
| Local desktop auth (ephemeral token between webview and backend) | Same trick for webview↔core IPC auth, plus token-based pairing for peer nodes. |
| MCP server & client support | Crosstrees is **both**: an MCP client for tools available to its native agent loop, and an MCP server (`crosstrees-mcp`, read-only) so external tools can query the fleet. |
| Preflight checks and port arbitration before startup | Preflight on launch: store migration, port availability, orphaned agent-process cleanup. |

Key differences from the Unsloth harness:
1. **No training/export subsystem.** Inference and tool-calling only.
2. **Models are pool resources**, not the product. The harness's job is to expose `completion/tool-call` endpoints behind one provider-agnostic interface, track per-provider budgets and rate limits, and let the scheduler bind a model to a work order by policy (cost, capability, locality/privacy).
3. **Agents are the first-class workload**, not chats. A "run" is an agent loop with a goal, tool access, budget, and termination conditions — not a message thread.

### Provider abstraction (v1 sketch)

```rust
#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> ProviderId;
    async fn list_models(&self) -> Result<Vec<ModelInfo>>;
    async fn complete(&self, req: CompletionRequest) -> Result<CompletionStream>;
    async fn health(&self) -> Health;
}
```

Implemented adapters (as of 2026-12-22): an **OpenAI-compatible** adapter (cloud OpenAI and local engines — Ollama `/v1`, llama.cpp server, LM Studio — by `base_url`) and a **native Anthropic Messages API** adapter. Provider kind is chosen per run; everything above the trait speaks only provider-agnostic `StreamEvent`s.

Agent executors sit beside this, not under it: a `ModelProvider` powers Crosstrees-native agent loops; external CLI agents (Claude Code, Codex) are `AgentExecutor`s that may bring their own models.

## 4. Orchestrator

Core state machines:

- **Work order**: `draft → planned → approved → dispatched → running → review → done | failed | cancelled`
- **Run**: `pending → assigned → starting → active → checkpoint | blocked(clarification) | finished | failed → (retry|reassigned)`
- **Plan**: `draft → in-review → approved → executing → completed | amended`
- **Defect**: `open → triaged → scheduled → resolved | wontfix` — generated by test/code review (ADR 0017); managed as a top-level item with the same discipline as work orders. A Defect that **escapes** the merge gate — not caught by code review, test run, or test review — is a **Bug**: it drives rework work orders through re-evaluation (ADR 0005), and the escape rate is a delivery-observability signal (ADR 0012).

Re-evaluation ties these together: at every phase/run completion, the orchestrator agent inspects outcomes and may emit `continue`, `redecompose` (split the work order further), `rework` (spawn rework work orders), or `amend` (propose a plan revision that re-enters `in-review`). Rework work orders inherit the plan binding, so traceability survives re-planning (ADR 0005). Runs can also enter `blocked` waiting on an operator **clarification request**; the blocker — and the question itself — is surfaced on the bird's-eye view until answered (ADR 0008).

Components:

- **Scheduler** — consumes the ready-queue of work orders, applies dispatch policies, assigns runs to nodes via the fleet gateway.
- **Policy engine** — declarative rules: capability matching against worker **capability profiles** (advertised skills and demonstrated strengths), cost caps, "never send file X to cloud nodes", load balancing, affinity. Every assignment records the policy that fired (audit).
- **Trigger bus** — watches events (git refs, plan approval, timers, webhooks) and emits work orders or run transitions.
- **Pipeline manager** — decomposes approved system documents and plans into phases, milestones, spikes, and work orders; grooms the backlog; releases work orders to the scheduler when dependencies and readiness gates pass; coordinates review/merge gating and closeout (ADR 0008).
- **Re-evaluation loop (orchestrator agent)** — a planning-focused agent, distinct from executors, that consumes run events, produced diffs, and verification results at phase boundaries and emits re-evaluation decisions (continue / redecompose / rework / amend). Every decision is logged with its evidence.
- **Checkpoint broker** — pauses runs at policy-defined points and routes approval requests to the UI. Every operator-actionable event (checkpoint, clarification request, resource wait, approval) is emitted as a **structured notification event**, independent of delivery channel — in-app UI first; external channels (desktop notifications, later mobile/email/webhook) subscribe to the same stream (roadmap backlog: connectivity/notification mechanism).
- **Dispatch log** — append-only event log in the store; every scheduling decision, assignment, intervention, and result is recorded with provenance.
- **Delivery observability** — derives outstanding-effort estimates vs. actual results, burn-down charts, project risk levels, and worker performance from the dispatch log and run events; standing UI function, available at any time (ADR 0012).

### 4.1 Chain of command (directive path)

Operator directives — new work, changes, reprioritization, redirects — enter through the **orchestrator agent**, never straight to a worker. The orchestrator turns directives into plan amendments, work orders, and dispatches, and answers back through the same channel (status, re-evaluation verdicts, approval requests). Workers are **observable but not directly commandable**: the operator can spectate any run's reasoning/thinking stream live, but steering happens only via the orchestrator.

Supervisory controls are the exception: **pause and kill are direct operator powers** (safety levers that bypass the chain), while redirect/reassign requests route through the orchestrator so the plan and dispatch log stay truthful (ADR 0007).

The setup conversation — grilling, work-plan build-out, steering — is **server-side memory**: every turn persists per project, and each run is seeded with the transcript so the coordinator continues a thread instead of answering stateless. Phase personas (project manager / technical consultant for grilling and planning) live as repo assets under `prompts/` and layer onto the base control-plane role; the grilling persona works a nine-dimension **coverage checklist** (`record_coverage`) and shapes confirmed answers into system docs (`write_system_doc` / `read_system_doc`) (ADR 0033, ADR 0034).

### 4.2 Work pipeline

System documents (specs, requirements, vision docs) are decomposed by the orchestrator into **phases** and **milestones**; phases contain **spikes** (time-boxed exploration producing findings and decisions rather than merged code) and **work orders** (tasks). The pipeline manager grooms this hierarchy and releases work orders to the scheduler when dependencies and readiness gates pass — workers receive work at the appropriate time, not all at once.

Review coordination, merge gating, and closeout are orchestrator-owned: a work order closes only when its acceptance criteria are met and evidence (diffs, test results, review verdict) is attached. Every stall produces a **blocker** — dependency wait, clarification request, failed check, budget halt, or resource wait — surfaced on the bird's-eye view (ADR 0008, ADR 0010).

Blockers **localize**: the scheduler keeps dispatching work outside a blocker's blast radius that is assessed as low collision risk (ADR 0013). Review findings about test coverage/efficacy/gaps become tracked **Defects** with their own lifecycle (§4), not PR comments (ADR 0017).

### 4.3 Decision layer: model judgment inside deterministic policy (ADR 0014)

The orchestrator's judgment calls — decomposition, re-evaluation verdicts, collision-risk assessment, risk reckoning — are made by a model. Every ADR-level guarantee is enforced by code, not by the model:

| Deterministic (code-enforced, never model-overridable) | Model judgment (logged with evidence) |
|---|---|
| Budgets and cost caps | What a work order should be broken into |
| PR gating, protected branches (ADR 0006) | Re-evaluation verdicts (ADR 0005) |
| Resource-requirement gates (ADR 0010) | Collision-risk assessment (ADR 0013) |
| Chain-of-command routing (ADR 0007) | Routing rationale within policy bounds |
| Transport security (ADR 0016) | Risk-level computation inputs weighting |
| Pause/kill operator powers | Stocktaking narrative and reporting (ADR 0014) |

Degradation: when the orchestrator model is unavailable, the deterministic layer keeps already-approved dispatches moving; new judgment calls queue and the queue depth surfaces as a risk signal.

## 5. Distributed agents (the fleet)

### 5.1 Node kinds

1. **Local executor** — child process on the host machine. Two flavors:
   - *Native*: Crosstrees's own agent loop (`crosstrees-agents-native`), full telemetry.
   - *External*: wraps a third-party CLI agent (`crosstrees-agents-cli`); telemetry is whatever the CLI exposes (transcript tee, exit status, artifacts). Fidelity varies; the UI shows fidelity. Cooperative pause is unsupported for external executors (kill is the honored control).
2. **Peer node** — another Crosstrees instance started in headless/node mode (`crosstrees-node`). Peers register, advertise capabilities (GPUs, models, tools, network locality), and accept assignments over the wire protocol. A peer can itself host executors and even downstream peers (tree topology allowed, depth policy TBD).
3. **Cloud node** — adapter translating the orchestrator's run assignments into a provider's agent API. Same interface; different transport.

### 5.2 Discovery & pairing

- **LAN**: mDNS advertisement + discovery; pairing via short interactive code typed in both instances (out-of-band trust).
- **WAN**: manual endpoint + token pairing in v1; relay/NAT-traversal service is a later, optional concern. *(Confirmed by operator, grilling Q3: no Crosstrees-operated relay in v1; revisit if WAN pairing proves painful in practice at Phase 3.)*

### 5.3 Wire protocol (ADR 0020)

- Transport: **WebSocket + JSON-RPC 2.0** (ADR 0020); serde types in `crosstrees-protocol` are the single source of truth.
- Message classes: registration/hello, capability update, assignment, run-event stream (server→controller), control (pause/resume/kill), heartbeat, lease renewal.
- **Leases**: assignments carry a lease TTL; an unresponsive node's run is reclaimed and re-dispatched.
- Security (**mandatory, ADR 0016/0020**): every peer/cloud channel is encrypted and mutually authenticated — no plaintext mode, no anonymous nodes. Mechanism: TLS (`rustls`) + application-layer challenge-response against pairing-established node identity keys; the controller's identity allowlist is the revocation mechanism.

### 5.4 Isolation, feature branches, and PR-gated landing

Every agent run works in a dedicated **git worktree** (local) or provisioned workspace (remote/cloud), on its own **feature branch** — never on the user's working tree, and never committing directly to a protected branch.

Landing is PR-only (ADR 0006): a finished run opens a pull request, and the review gate is assigned by policy. The default policy is **adversarial cross-model review** — the reviewing model is dissimilar (different provider or model family) from the implementing model — with human review available or required per project policy. Runs produce artifacts (branches, diffs, test evidence, logs) bound to the work order.

**Local pull requests, no forge (ADR 0023).** v1 landing is git-native and local, under a two-level branch hierarchy: each work order owns a feature branch (`crosstrees/feature-<id>`, created at its first implement run); each run spins a working branch (`crosstrees/run-<id>`) from it and, on finishing, opens a **working → feature** PR. When the feature is complete and passes testing in isolation (the closeout gates), a **feature → main** PR opens. A PR is a record in the local store — state machine `open → merged | closed`, at most one open PR per (source, target) pair. Merges are operator actions from the Changes view and are non-invasive (`merge-tree` + `commit-tree` + `update-ref`; requires host git ≥ 2.38): the operator's checkout is never touched. Conflicts leave the PR open and are audited.

**Fleet topology (ADR 0024).** In multi-machine setups the coordinator's project repo is the fleet's authoritative **remote**: peers keep local clones, fetch the work order's feature branch before running (sync is mandatory — an unreachable remote fails the assignment rather than risking stale work), commit locally, and before pushing back they **pull remote updates into their working branch**, so code never travels upward stale. PRs for peer work are then recorded — and every merge happens — on the coordinator, exactly as in single-machine mode. Peers push only their own `crosstrees/run-*` branches (no force, never feature/`main`); the transport is plain git (v1 posture: `ssh://`).

**Branch policy enforcement (ADR 0025).** The hierarchy is enforced, not conventional: the system recognises exactly two PR shapes (`crosstrees/run-* → crosstrees/feature-*` and `crosstrees/feature-* → main|master`), refuses any other merge shape (audited `pr_merge_rejected`), and since every system merge flows through that one gate, **no merge towards the trunk happens without a PR**. PRs, syncs, and merges are tracked at a high level — `pr_opened`, `pr_synced`, `pr_merged`, `pr_merge_conflict`, `pr_closed`, `pr_merge_rejected` in the audit trail — and `branch_policy_report` flags any trunk merge not traceable to a PR (detection for out-of-app `git merge`). The Changes view surfaces the report and the `pr_*` audit trail to the operator as a standing section.

The gate covers **code and tests** (ADR 0017): tests are required for features, reviewed separately for coverage, efficacy, and gaps by a dissimilar model (the orchestrator may serve as reviewer in single/two-node setups), and test gaps generate **Defects** — top-level project-management items tracked to resolution.

The symmetry runs **backwards in time too** (ADR 0027): major-module work orders declare `major_module` in their requirements blob and cannot dispatch or start implementation until a `design_review` gate is decided — a design review *run* by a dissimilar model (from the orchestrator's) reviews the design before any code exists, with the same honest verdict stamping and operator-decided gate as the landing review.

## 6. Persistence

SQLite single-file store per installation (via `sqlx`, with migrations), scoped per **project** — any number of projects coexist; concurrency across them is scheduler policy, not architecture (ADR 0011). **v1 default (ratified, Q5): a single active project** — exactly one project dispatches at a time; others park and switch; parallel lanes are a later policy flip:

- `projects`, `work_orders`, `plans`, `plan_revisions`
- `runs`, `run_events` (transcript/tool-call stream), `checkpoints`
- `nodes`, `capabilities`, `leases`
- `audit_log` (dispatch provenance, append-only)
- `settings`, `budgets`

Event-sourcing lite: the audit log and run events are append-only; entity tables are derived state that can be rebuilt for debugging.

## 7. Frontend

**React + TypeScript** (ADR 0019; companion tooling — build/test/chart libs — selected at skeleton, tracked in DEPENDENCIES.md). The webview is presentation only; all security-relevant logic lives in the Rust layers behind IPC. Requirements: real-time event streaming (Tauri events), rich diff rendering, **kanban/sprint board views**, an **orchestrator conversation pane** (the operator's directive channel), **spectate views** streaming worker reasoning/thought events, transcript streams with virtualization, and **delivery-observability views** (burn-down, estimates-vs-actuals, risk, worker performance — ADR 0012).

**Shell structure** (operator-directed restructure, 2026-12-23): a project-scoped SPA, minimal chrome, no "control plane" label in the UI. Left column: the projects list; under the selected project, only the active sprint (name), fleet participants with status icons, and the add-worker affordance. Middle panel: with no project selected (also first run), a welcome chat wired to the coordinator; with a project selected, a read-only **dashboard** the operator navigates into — Work (kanban + run console), Changes (in-flight source diffs that haven't landed, fetched from the local live registry or the fleet peer that holds the run), Plan, Statistics, Coordinator (steering/permissions/decisions), Fleet. One worker/agent per machine; a machine never pairs with itself.

## 8. Security & trust model

- Local-first: no Crosstrees-operated cloud in v1. Peer connections are user-paired and authenticated.
- Policy firewall: sensitive-path rules enforced in the scheduler before any payload leaves a trusted node. *(Landed 2026-12-24: `crosstrees-core::firewall` — conservative default patterns (`.env`, `*.pem`, `id_rsa*`, `.ssh`, …) extended via the `sensitive_path_rules` setting; the fleet dispatch pass scans each order's payload, blocks hits with an audited `policy_firewall` blocker, and leaves the order in the pool. Local runs are trusted — the firewall guards egress to peers.)*
- External CLI agents run with the user's normal permissions but inside managed workspaces; destructive-operation checkpoints are policy-driven. *(ADR 0026, ratified 2026-12-24: the native agent's `run_command` passes through the destructive-op guard — privilege escalation, device destruction, power control, git backdoors, and curl-pipe-shell are blocked before execution, and blocked attempts raise a `dangerous_command` blocker + notification. Gate/auto/no-gate buckets per the ADR; worktree work that git tracks needs no gate.)*
- Secrets (API keys) in the OS keychain, never in the store.
- **Local-first worker posture** (ADR 0015): local engines are the default execution target; cloud providers are first-class and policy-reachable (including for cross-model adversarial review), with cloud egress always an explicit, logged policy outcome.
- **Provider identity/KYC** (ADR 0015): accounts belong to the operator; Crosstrees manages credentials (keychain), labels each provider configuration with its account identity (audit + cost attribution), monitors token health (expiry/credit/rate-limit failures surface as blockers), and documents per-provider KYC requirements honestly. No Crosstrees-brokered accounts or billing.

## 9. Unsloth reference — what we deliberately do *not* copy

- The spawned-Python-backend architecture (we are native Rust).
- Model install/training/export pipelines and their large prebuilt-install surface.
- Chat as the primary surface; media generation of any kind.