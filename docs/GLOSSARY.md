# Crosstrees — Glossary

One home per term. Nautical-flavored names are intentional; definitions are not.

## People & roles

- **Crosstrees** — (1) the application; (2) the spars high in the rigging where the lookout stands — metaphorically, the operator's vantage point over the whole fleet. See ADR 0004 for the naming history.
- **Operator** — the human using the app: approves plans, assigns work, handles checkpoints.
- **Agent** — an AI worker that executes a run: a goal-bounded tool-calling loop, either Crosstrees-native or an external CLI agent.

## Fleet

- **Node** — any registerable executor endpoint: a local machine, a peer Crosstrees instance, or a cloud adapter. Nodes have capabilities and a heartbeat.
- **Peer node** — another Crosstrees instance running in headless mode, paired with this one.
- **Cloud node** — an adapter that translates run assignments into a cloud provider's agent API.
- **Capability** — an advertised node attribute (models available, tools enabled, GPU present, network locality, trust level).
- **Pairing** — the authenticated handshake that admits a node to a fleet (code-based on LAN, token-based on WAN).
- **Node identity** — the cryptographic keypair established at pairing; all fleet channels are encrypted and mutually authenticated against it, and it is revocable by unpairing (ADR 0016).
- **Lease** — a time-bounded assignment; expired leases are reclaimed and re-dispatched.

## Work

- **Project** — a container for plans, work orders, repositories, and settings.
- **Plan** — a structured, versioned, approvable document: goals, task breakdown, dependencies, acceptance criteria. Plans generate work orders.
- **Work order** — a unit of dispatched work derived from a plan (or a trigger). Carries state, priority, dependencies, and assignment.
- **Run** — one agent's execution of a work order on one node: transcript, tool calls, artifacts, checkpoints.
- **In-flight changes** — the unlanded source diffs a dispatched/running/review work order's latest implement run holds, in a live worktree on this machine or on the fleet peer that ran it; the Changes view surfaces them (a run whose workspace predates the app session is reported honestly as unavailable, not silently empty).
- **Checkpoint** — a policy-defined pause requiring operator approval to proceed.
- **Notification event** — a structured emission of any operator-actionable condition (checkpoint, clarification request, resource wait, approval) that delivery channels can subscribe to; the channel is pluggable, the event is the contract (roadmap backlog: connectivity/notification mechanism).
- **Resource requirements** — the resources a work order needs to complete: hardware access, local resources, project-shared resources, and network access class. Gates readiness and participates in routing (ADR 0010).
- **Defect** — a gap found before landing: missing or inadequate tests, uncovered behavior, review findings. Managed as a top-level project-management item with its own lifecycle until resolved (ADR 0017).
- **Bug** — a Defect that **escaped** the feature branch and subsequent merge: not caught by code review, test run, or test review. Escapes are the honest failure signal of the review gate; bugs are tracked as top-level items and drive rework work orders via re-evaluation (ADR 0005). Escape rate feeds delivery observability (ADR 0012).
- **Test review** — review of a PR's tests for coverage, functional compliance, efficacy, security coverage, and gaps by a model dissimilar from the test's author, alongside code review (ADR 0017; checklist strengthened by ADR 0033).
- **Security review** — a dedicated review focus that audits a change against a security checklist (injection, secrets, path traversal, privilege); findings file "security findings on" defects (ADR 0033).
- **Sizing** — T-shirt size plus poker points voted on a work-order card by a proposer/adversarial model pair; consensus settles the size, a wide spread flags the card (ADR 0033).
- **Disputed card** — a sized card whose two votes spread beyond consensus tolerance; flagged in the sprint view until it is re-voted or accepted (ADR 0033).

## Control plane

- **Orchestrator** — the component that schedules ready work orders onto nodes per policy and drives the re-evaluation loop.
- **Orchestrator agent** — the planning-focused agent that re-evaluates at each phase completion: continue, re-decompose, rework, or amend (ADR 0005).
- **Re-evaluation** — the orchestrator agent's review of fresh outcomes at a phase boundary; may spawn rework or a plan amendment.
- **Stocktaking** — the orchestrator's periodic, model-backed take-stock pass over the board, runs, blockers, estimates, and risk; updates status indicators and drives proactive reporting (ADR 0014).
- **Rework work order** — a work order created by re-evaluation to fix or redo prior work; inherits the plan binding so traceability survives re-planning.
- **Chain of command** — operator directives flow through the orchestrator agent and land as plans, work orders, or dispatches — never straight to a worker. Pause/kill remain direct safety levers (ADR 0007).
- **Pipeline** — the orchestrator-maintained hierarchy: system documents → phases → milestones → spikes and work orders, groomed and released when dependencies and readiness gates pass (ADR 0008).
- **System docs** — the markdown artifacts under `docs/system/` in the project sandbox that the grilling shapes and the work plan follows (ADR 0033).
- **Setup conversation** — the server-side, per-project transcript of the grilling and work-plan build-out; each orchestrator run is seeded with it so the coordinator continues a thread (ADR 0034).
- **Coordinator persona** — the role the orchestrator's model plays in a setup phase: project manager / senior technical consultant for grilling and planning, layered onto the base control-plane role from `prompts/` (ADR 0034).
- **Coverage dimension** — one of the nine aspects of a project description the grilling must confirm (purpose, users, capabilities, domain & data, integrations, platform & constraints, non-functional requirements, risks, out of scope); the coordinator records coverage per dimension (ADR 0034).
- **Architecture review gate** — the plan-level adversarial review of the solution as a whole (system docs plus plan) that must be approved — or explicitly overridden, audited — before the plan may be approved (ADR 0033).
- **Adversarial-reviewer choice** — the operator's configured reviewer model for adversarial reviews (code, test, security, design, architecture, sizing): the chosen review model, defaulting to the coordinator's model (ADR 0033).
- **Capability profile** — a worker's advertised skills and demonstrated strengths, used for strength-based routing.
- **Blocker** — a surfaced condition preventing progress: dependency wait, clarification request, failed check, or budget halt. Blockers are visible on the bird's-eye view, never buried.
- **Clarification request** — a question from the orchestrator to the operator; runs block safely on it until answered (ADR 0008).
- **Closeout** — the terminal step of a work order: acceptance criteria met, evidence attached, PR merged, item closed.
- **Dispatch policy** — a rule mapping work-order requirements to eligible nodes (capability, cost, locality, load).
- **Operator override** — an explicit operator bypass of a hard dispatch gate (e.g. a resource-requirement gate); always logged with provenance and visible on the bird's-eye view (ADR 0010).
- **Trigger** — an event source (git ref, plan approval, timer, webhook) that creates or advances work.
- **Dispatch log** — append-only audit of every scheduling decision with the policy that produced it.
- **Delivery observability** — the orchestrator-derived reckoning of the project: outstanding-effort estimates vs. actual results, burn-down, project risk levels, and worker performance — available at any time, never hand-entered (ADR 0012).
- **Risk level** — the orchestrator's computed, evidence-backed assessment of delivery risk for a project or phase; surfaced with its reasoning, not as a bare number (ADR 0012).
- **Worker performance** — per-agent track record derived from run outcomes: success rate, rework rate, throughput, cost; feeds capability profiles (ADR 0008, ADR 0012).
- **Dependency inventory** — the per-phase record of required tools, libraries, frameworks, host connections, and security prerequisites; a phase-gate artifact covering the skeleton and all subsequent phases.
- **Blast radius** — the scope a blocker touches: work orders, files/workspaces, and pipeline segments affected by it. Work outside a blocker's blast radius, at low collision risk, continues (ADR 0013).
- **Collision risk** — the computed overlap between a candidate dispatch and in-flight work (files, branches, workspaces, dependency graph); low risk gates parallel continuation around blockers (ADR 0013).
- **Harness** — the subsystem managing models/providers and agent-process lifecycles (supervision, health, budgets).
- **Provider** — a model source behind the `ModelProvider` trait: cloud API or local engine endpoint.
- **Provider account** — the operator's account with a cloud provider. Crosstrees stores its credentials (keychain) and labels each provider configuration with its account identity for audit and cost attribution; identity verification/KYC is the operator's responsibility (ADR 0015).

## Mechanics

- **Sandbox root** — a project's own directory; all of the project's runs work inside it and file manipulation is confined to it. Every new project gets one under `~/.crosstrees/projects/`, git-initialised; the operator may point a project at an existing repo instead (ADR 0028).
- **Execution level** — a project-scoped gate on `run_command`: *ask every time* (default, fail closed — the operator approves each command), *review with agent* (the coordinator model issues an APPROVE/DENY verdict), or *allow all* (ungated). The destructive-op guard applies at every level (ADR 0028).
- **Command approval** — a persisted request for the operator's decision on a gated command, surfaced first-class in the notifications panel; the tool layer blocks on the decision, and the store row is the source of truth so decisions survive restarts (ADR 0028).
- **Spike** — a time-boxed exploratory work order that produces findings and decisions rather than merged code (ADR 0008).
- **Worktree** — a dedicated git worktree per run; agents never touch the operator's working tree.
- **Feature branch policy** — every run commits to its own feature branch in a managed worktree; protected branches accept merges only via pull request (ADR 0006).
- **Pull request (local)** — a git-native landing record in the Crosstrees store, not a forge object (ADR 0023): a run's working branch PRs back into its work order's feature branch; a finished feature PRs into main. State machine `open → merged | closed`; merges are non-invasive (the operator's checkout is never touched) and conflicts leave the PR open.
- **PR/sync/merge audit trail** — the high-level record of every landing action (`pr_opened`, `pr_synced`, `pr_merged`, `pr_merge_conflict`, `pr_closed`, `pr_merge_rejected`), surfaced as a standing section of the Changes view next to the branch-policy report (ADR 0025).
- **Adversarial review** — PR review by a model dissimilar from the implementer's (different provider/family), run as its own budgeted run, to catch failure modes the authoring model is blind to (ADR 0006).
- **Spectate view** — live observation of a worker agent's reasoning/thinking stream, tool calls, and diffs. Observation only; it carries no directive authority (ADR 0007).
- **Run events** — the streamed record of an agent run (transcript deltas, tool calls, artifacts).
- **Telemetry fidelity** — how much of an external agent's internal state we can honestly observe; labeled in the UI.