# Crosstrees — Project Plan

Status: Draft v0.1 · Last updated: 2026-12-21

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

### 3.4 Distributed agents, first class
Every executor is a **node** speaking one protocol:
- **Local agent** — a child process on this machine (CLI agent like Claude Code / Codex, or a Crosstrees-native runtime).
- **Peer node** — another Crosstrees instance, on the LAN or internet, contributing its machines and models.
- **Cloud node** — an adapter over a provider's agent API.

Nodes register, advertise capabilities, accept work assignments, stream status, and report results. The orchestrator does not care which kind it is talking to.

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

1. **Kanban / sprint board** (home) — work orders as cards by state, dependency graph view, plan binding, PR status.
2. **Orchestrator conversation** — the operator's directive channel: ask for status, issue directives, answer clarification requests, receive re-evaluation verdicts and approval requests. Directives never go straight to workers; they flow through the chain of command (ADR 0007).
3. **Pipeline & bird's-eye view** — all in-flight work across phases, milestones, spikes, and tasks, with **blockers visible at a glance**; steering and clarification are primary functions here (ADR 0008).
4. **Fleet view** — nodes (local, peers, cloud), their status, current load, capabilities, and cost burn.
5. **Plan workspace** — authoring, diffing, approving plans; drafting with agent assistance.
6. **Run console & spectate view** — per-run detail: live reasoning/thinking stream, tool calls, diffs produced, checkpoints. Pause/kill are immediate operator powers; redirect/reassign requests go through the orchestrator.
7. **Dispatch log** — the "ship's log": an append-only audit of what was assigned, when, to whom, and why (policy provenance).

## 7. Success criteria (v1)

- A developer can define a plan, have agents decompose it into work orders, approve, and watch N agents execute in parallel across at least one peer node — with all output traceable to the plan.
- Killing or pausing a run has immediate, visible effect.
- The dispatch log answers "why did this task go to that agent?" for every assignment.
- When execution discovers rework, the orchestrator re-evaluates: the plan is amended or rework work orders appear — without losing plan↔execution traceability.
- No work order reaches a protected branch except through a PR reviewed by a model dissimilar from the implementer's.

## 8. Open questions

- [ ] Wire protocol for node↔orchestrator: JSON-RPC over WebSocket vs. gRPC vs. MCP-extensions. (Tracked as an ADR.)
- [ ] How much of an agent's context do we persist vs. tee out to external CLI agents we don't control?
- [ ] Auth model for peer nodes: pairing codes vs. invite tokens vs. provider-issued identity.
- [ ] Licensing (AGPL? MIT/Apache? — note the Unsloth reference codebase is AGPL-3.0; we must not link its code if we ship under a permissive license).
- [ ] Frontend framework choice (React vs. Svelte vs. Leptos) — see ADR template in docs/adr/.