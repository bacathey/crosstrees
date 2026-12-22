# Crosstrees — Project Plan

Status: Draft v0.2 · Last updated: 2026-12-21

## 1. Vision

A desktop control plane for agentic coding, in which the developer manages a **fleet of coding agents** from the **crosstrees** — the ship's highest vantage point, where the lookout sees the whole deck, reads the weather, and signals orders down to the crew: assigning watches, issuing work orders, inspecting progress, and stepping in when the line needs tending.

The primary interface is **not** a chat window. It is a mission-control surface: boards, plans, dispatch queues, and fleet status. Chat with any individual agent remains available, but as a drill-down tool, not the cockpit.

## 2. Problem statement

Today's agentic coding tools are chat-first:

- **One agent, one conversation, one task at a time.** Parallelism means opening more chat windows and becoming the message router yourself.
- **Plans live in prose.** Context, decisions, and task breakdowns are buried in transcripts rather than existing as reviewable, versioned artifacts.
- **Execution is local and singular.** There is no uniform way to run work on a second workstation, a homelab node, or a cloud agent provider.
- **Intervention is manual.** Nothing dispatches, retries, or gates work; the human is the scheduler.

Crosstrees replaces the message router role with an actual scheduler, and replaces chat archaeology with a live task graph.

## 3. Product pillars

### 3.1 Project management first
The default view is a **kanban / sprint board** of work orders: state, priority, dependencies, assignees (human or agent), and links to plans, commits, runs, and PRs. Progress is readable at a glance without opening a single transcript.

The operator's two primary surfaces are the **board** (state at a glance) and a **conversation with the orchestrator agent** (intent and directives). Individual worker agents are spectatable — their reasoning streams live — but commands flow through the chain of command, not around it (§6, ADR 0007).

### 3.2 Planning as a first-class artifact
A **plan** is a structured document: goals, task breakdown, dependencies, acceptance criteria, and risk notes. Plans are:
- authored or drafted *with* agent assistance,
- versioned and diffable,
- gated by human approval before dispatch,
- bound to the work orders they generate, so execution traces back to approved intent,
- **re-evaluated during execution** — when a phase completes and reality disagrees with the plan ("this slice needs further breakdown", "this bug requires rework"), the orchestrator agent re-assesses before more work is dispatched (§3.3, ADR 0005).

### 3.3 Automation & orchestration
The **orchestrator agent** owns the work pipeline end to end (ADR 0008):
- **Pipeline management**: converts system documents (specs, requirements, vision docs) into phases, milestones, spikes, and tasks; grooms them and delivers work to workers at the appropriate time — when dependencies are satisfied and readiness gates pass.
- **Capability-based routing**: dispatch policies route each work order to the worker best suited by capability profile and demonstrated strengths, constrained by cost, load, and locality.
- **Triggers**: events (git push, issue labeled, plan approved, timer) that create or advance work.
- **Checkpoints**: automated pause points requiring human review (e.g., before opening a PR, before destructive operations).
- **Review & closeout**: the orchestrator coordinates review assignment, merge gating, and closes out work items once acceptance criteria are met with evidence attached.
- **Recovery**: retry, reassign, or escalate stuck runs; **blockers** are surfaced, not buried.
- **Clarification requests**: when intent is ambiguous, the orchestrator asks the operator — clarification is a first-class UI event, and work blocks safely on it.
- **Re-evaluation**: a dedicated orchestrator agent reviews outcomes at every phase completion. New information — a slice that needs further breakdown, a bug that demands rework — feeds plan amendments and re-dispatch instead of grinding on through a stale plan (ADR 0005).
- **Reviewed landing**: all work happens in feature branches; merging requires a pull request, and the review policy prefers dissimilar models for adversarial review (ADR 0006).
- **Resource-requirement awareness**: every work order declares the resources it needs — hardware, local resources, project-shared resources, network access. Unsatisfiable needs surface as `resource wait` blockers on the bird's-eye view instead of mid-run failures (ADR 0010).
- **Blast-aware continuation**: a blocker localizes. The orchestrator keeps dispatching work that is outside the blocked item's blast radius and assessed as low collision risk — a clarification request never halts the whole project (ADR 0013).
- **Model-backed judgment, bounded by policy**: the orchestrator's judgment calls (decomposition, re-evaluation, collision risk, risk reckoning) are made by a model, inside deterministic guardrails — budgets, PR gating, and security rules are enforced by code, never overridable by a model (ADR 0014).
- **Periodic stocktaking**: the orchestrator takes stock of the project on a cadence — event-driven and periodic — and reports status indicators proactively rather than waiting to be asked (ADR 0014).
- **Delivery observability**: an honest reckoning of outstanding effort vs. actual results — burn-down charts, project risk levels with evidence, and overall worker performance — derived from the dispatch log and available at any time (ADR 0012).
- **Quality gates**: tests are required for features; code *and* tests are reviewed by models dissimilar from the author's; tests are reviewed for coverage, efficacy, and gaps, and test gaps generate **Defects** — top-level project-management items tracked to resolution (ADR 0017).

### 3.4 Distributed agents, first class
Every executor is a **node** speaking one protocol:
- **Local agent** — a child process on this machine (CLI agent like Claude Code / Codex, or a Crosstrees-native runtime).
- **Peer node** — another Crosstrees instance, on the LAN or internet, contributing its machines and models.
- **Cloud node** — an adapter over a provider's agent API.

Nodes register, advertise capabilities, accept work assignments, stream status, and report results. The orchestrator does not care which kind it is talking to.

Two non-negotiables govern this layer:

- **Transport security is mandatory** (ADR 0016): every fleet channel is encrypted and mutually authenticated; pairing establishes revocable node identities; no plaintext mode, no anonymous nodes, LAN or WAN alike.
- **Local-first posture, cloud-capable** (ADR 0015): local engines are the default execution target. Cloud providers are first-class — including for cross-model review — using operator-owned accounts: credentials live in the OS keychain, each configuration is labeled with its account identity for cost attribution, and per-provider KYC requirements are documented honestly. Crosstrees never brokers accounts or billing.

## 4. Target users

- Solo developers running multiple long-lived tasks across repos who are drowning in chat tabs.
- Small teams coordinating a mix of human and agent labor with review gates.
- Tinkerers with heterogeneous hardware (gaming PC, homelab, cloud credits) who want one control plane over it all.

## 5. Non-goals (for now)

- **Model training / fine-tuning.** Crosstrees runs and routes inference; it does not train. (That is Unsloth's world.)
- **Being an IDE.** No code editor ambitions; Crosstrees launches and observes, it does not replace the editor. Deep git forking happens in worktrees managed for agents.
- **Being a chatbot arena.** No model benchmarking UI, no media generation.
- **A hosted multi-tenant SaaS.** Local-first; a coordination/relay service for NAT traversal may come later, but the control plane lives on the developer's machine.
- **Mobile.** Desktop only (Windows/macOS/Linux via Tauri).

## 6. Key user surfaces

1. **Kanban / sprint board** (home) — work orders *and tracked Defects* as cards by state, dependency graph view, plan binding, PR status.
2. **Orchestrator conversation** — the operator's directive channel: ask for status, issue directives, answer clarification requests, receive re-evaluation verdicts and approval requests. Directives never go straight to workers; they flow through the chain of command (ADR 0007).
3. **Pipeline & bird's-eye view** — all in-flight work across phases, milestones, spikes, and tasks, with **blockers visible at a glance**; steering and clarification are primary functions here (ADR 0008).
4. **Fleet view** — nodes (local, peers, cloud), their status, current load, capabilities, and cost burn.
5. **Plan workspace** — authoring, diffing, approving plans; drafting with agent assistance.
6. **Run console & spectate view** — per-run detail: live reasoning/thinking stream, tool calls, diffs produced, checkpoints. Pause/kill are immediate operator powers; redirect/reassign requests go through the orchestrator.
7. **Dispatch log** — the "ship's log": an append-only audit of what was assigned, when, to whom, and why (policy provenance).
8. **Delivery observability** — burn-down, estimates-vs-actuals, project risk levels, and worker performance; a standing view reachable from anywhere, never a generated report (ADR 0012).

## 7. Success criteria (v1)

- A developer can define a plan, have agents decompose it into work orders, approve, and watch N agents execute in parallel across at least one peer node — with all output traceable to the plan.
- Killing or pausing a run has immediate, visible effect.
- The dispatch log answers "why did this task go to that agent?" for every assignment.
- When execution discovers rework, the orchestrator re-evaluates: the plan is amended or rework work orders appear — without losing plan↔execution traceability.
- No work order reaches a protected branch except through a PR reviewed by a model dissimilar from the implementer's — and features land with tests that a dissimilar model has reviewed for coverage, efficacy, and gaps; any test gap is a tracked Defect, not a comment.
- When a work order blocks on a clarification or resource wait, unaffected low-collision-risk work continues around it, visibly, on the bird's-eye view.
- At any moment the operator can see an honest reckoning: outstanding estimated effort vs. delivered actuals, project risk with its evidence, and worker track records.

## 8. Open questions

*None. The grilling phase (ADR 0009) concluded 2026-12-21 with an empty frontier after Round 2.*

Settled since v0.1: peer-node authentication is mandatory mutual authentication via pairing-established node identities (ADR 0016); local-first posture with operator-owned cloud accounts (ADR 0015); per-project operational data scoping (ADR 0011); frontend framework — React + TypeScript (ADR 0019); wire protocol — WebSocket + JSON-RPC 2.0 with TLS + node-identity challenge-response (ADR 0020); resource-requirement enforcement — hard gate with logged operator override (ADR 0010, ratified Q4); WAN pairing — manual endpoint+token with no relay service in v1 (Q3); multi-project concurrency default — single active project for v1, parallel lanes as a later policy flip (ADR 0011, Q5); estimation methodology — time-boxed effort-hours calibrated against run telemetry, confidence-labeled (ADR 0012, Q6); orchestrator model — operator-configured per installation with documented degradation behavior (ADR 0014, Q7); dependency inventory format — markdown registry for v1, CI version checks at skeleton (Q8). Round 2 settled: ADR 0020 crypto mechanism ratified (Q9); Vite/Vitest/recharts ratified (Q10); external-agent context honesty — persist only what is observed (ADR 0021, Q11); license — Apache-2.0 (ADR 0022, Q12); ADRs 0001–0003/0005–0009 sweep-ratified (Q13).