// Typed skin over the Tauri IPC commands exposed by crosstrees-shell.
import { invoke } from "@tauri-apps/api/core";

export interface RunEvent {
  id: number;
  seq: number;
  kind: string;
  payload: string; // JSON, tagged with "kind"
}

/** Which provider dialect the endpoint speaks. */
export type ProviderKind = "openai" | "anthropic";

export interface StartRunArgs {
  goal: string;
  provider?: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
  repoPath: string;
  tokenBudget?: number | null;
  /** External CLI agent command (e.g. `claude`, `codex`); omit for native. */
  cliCommand?: string | null;
  /** Whitespace-separated arguments before the goal. */
  cliArgs?: string | null;
}

export function startRun(args: StartRunArgs): Promise<number> {
  return invoke<number>("start_run", {
    goal: args.goal,
    provider: args.provider ?? "openai",
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
    repoPath: args.repoPath,
    tokenBudget: args.tokenBudget ?? null,
    cliCommand: args.cliCommand ?? null,
    cliArgs: args.cliArgs ?? null,
  });
}

/** Provider health, as reported by the backend probe. */
export type ProviderHealth =
  | { Healthy: { detail: string } }
  | { Unhealthy: { reason: string } };

export function providerHealth(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
}): Promise<ProviderHealth> {
  return invoke<ProviderHealth>("provider_health", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
  });
}

/** A model offered by a provider endpoint. */
export interface ModelInfo {
  id: string;
  display_name: string | null;
}

export function providerModels(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
}): Promise<ModelInfo[]> {
  return invoke<ModelInfo[]>("provider_models", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
  });
}

/** The result of probing a model endpoint with automatic interface
 * detection: which harness dialect answered, health, and whether the
 * requested model is served. */
export interface EndpointProbe {
  /** Detected harness interface (`openai-compat` or `anthropic`). */
  interface: string;
  healthy: boolean;
  detail: string;
  /** Whether the requested model is offered; null when unknown. */
  model_found: boolean | null;
  models: ModelInfo[];
}

/** Probe an endpoint, auto-determining the harness interface. */
export function probeModelEndpoint(args: {
  baseUrl: string;
  apiKey?: string | null;
  model: string;
}): Promise<EndpointProbe> {
  return invoke<EndpointProbe>("probe_model_endpoint", {
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
  });
}

// ---------------------------------------------------------- Hugging Face

/** A model repository found on the Hugging Face Hub. */
export interface HfModel {
  /** Repository id, e.g. `bartowski/Llama-3.2-1B-Instruct-GGUF`. */
  id: string;
  downloads: number;
  likes: number;
  description: string | null;
}

/** One hostable model file in a Hub repository. */
export interface HfModelFile {
  /** Path within the repository. */
  path: string;
  /** Size in bytes. */
  size: number;
}

/** Search the Hugging Face Hub (most-downloaded first). */
export function hfSearchModels(query: string): Promise<HfModel[]> {
  return invoke<HfModel[]>("hf_search_models", { query });
}

/** The GGUF/GGML files in a Hub repository, smallest first. */
export function hfModelFiles(repoId: string): Promise<HfModelFile[]> {
  return invoke<HfModelFile[]>("hf_model_files", { repoId });
}

export function pauseRun(runId: number): Promise<void> {
  return invoke<void>("pause_run", { runId });
}

export function resumeRun(runId: number): Promise<void> {
  return invoke<void>("resume_run", { runId });
}

export function cancelRun(runId: number): Promise<void> {
  return invoke<void>("cancel_run", { runId });
}

export function fetchEvents(runId: number, afterSeq: number): Promise<RunEvent[]> {
  return invoke<RunEvent[]>("run_events", { runId, afterSeq });
}

export function fetchDiff(runId: number): Promise<string> {
  return invoke<string>("run_diff", { runId });
}

/** The diff of a work order's latest implementing run (the Changes view). */
export function latestRunDiff(workOrderId: number): Promise<string> {
  return invoke<string>("latest_run_diff", { workOrderId });
}
// ---------------------------------------------------------- projects

/** A project row (the sidebar's project list). */
export interface ProjectRow {
  id: number;
  name: string;
  is_active: boolean;
}

/** Every project, oldest first. */
export function fetchProjects(): Promise<ProjectRow[]> {
  return invoke<ProjectRow[]>("projects_list");
}

/** Create a project and make it active (ADR 0011). */
export function createProject(name: string): Promise<ProjectRow> {
  return invoke<ProjectRow>("project_create", { name });
}

/** Switch the active project (ADR 0011: exactly one active at a time). */
export function activateProject(id: number): Promise<ProjectRow> {
  return invoke<ProjectRow>("project_activate", { id });
}

// ---------------------------------------------------------- control plane

/** A full work-order row (kanban board card). */
export interface WorkOrderDetail {
  id: number;
  project_id: number;
  plan_id: number | null;
  title: string;
  body: string;
  acceptance_criteria: string[];
  status: string;
  priority: number;
  depends_on: number[];
  resource_requirements: string;
  /** Standing effort estimate in working-hours (ADR 0012); null = unestimated. */
  estimated_hours: number | null;
  estimate_confidence: string | null;
  /** Pipeline milestone (ADR 0008); null = ungrouped. */
  milestone_id?: number | null;
  /** Pipeline kind: "task" or "spike" (ADR 0008). */
  kind?: string;
}

/**
 * Does the work order declare itself a major module (ADR 0027)? The flag
 * lives in the `resource_requirements` blob; garbage degrades to false.
 */
export function isMajorModule(order: WorkOrderDetail): boolean {
  try {
    const v = JSON.parse(order.resource_requirements);
    return v?.major_module === true;
  } catch {
    return false;
  }
}

/** A milestone with derived progress (ADR 0008 §1). */
export interface MilestoneProgress {
  id: number;
  plan_id: number | null;
  title: string;
  body: string;
  total_orders: number;
  done_orders: number;
  done: boolean;
}

/** A plan row. */
export interface PlanRow {
  id: number;
  project_id: number;
  title: string;
  status: string;
}

/** A structured blocker (bird's-eye view). */
export interface BlockerRow {
  id: number;
  kind: string;
  work_order_id: number | null;
  run_id: number | null;
  detail: string;
  resolved: boolean;
}

/** Per-worker delivery record from the dispatch log (ADR 0012). */
export interface WorkerDelivery {
  name: string;
  dispatched: number;
  closed: number;
  failed: number;
}

/** The standing delivery reckoning — all derived from persisted state. */
export interface DeliverySummary {
  open_orders: number;
  done_orders: number;
  open_blockers: number;
  oldest_blocker_hours: number | null;
  open_defects: number;
  estimated_open_hours: number;
  unestimated_open_orders: number;
  actual_run_hours: number;
  runs_finished: number;
  runs_failed: number;
  workers: WorkerDelivery[];
  risk: string;
  risk_signals: string[];
}

/** The persisted orchestrator connection. */
export interface OrchestratorSettingsRow {
  provider: ProviderKind;
  base_url: string;
  api_key: string | null;
  model: string;
  /** Path to a local model file (the model name is the file's stem). */
  model_path: string | null;
}

export function fetchBoard(): Promise<WorkOrderDetail[]> {
  return invoke<WorkOrderDetail[]>("board");
}

/** A structured notification event: an operator-actionable condition,
 * emitted decoupled from any delivery channel (ROADMAP backlog). */
export interface NotificationRow {
  id: number;
  kind: string;
  detail: string;
  work_order_id: number | null;
  run_id: number | null;
  source_kind: string;
  source_id: number;
  delivered: boolean;
}

export function fetchBlockers(): Promise<BlockerRow[]> {
  return invoke<BlockerRow[]>("blockers");
}

/** Pending (undelivered) notifications — the operator's "needs attention"
 * feed. Resolving the underlying condition acknowledges its notification. */
export function fetchPendingNotifications(): Promise<NotificationRow[]> {
  return invoke<NotificationRow[]>("pending_notifications");
}

export function resolveBlocker(id: number): Promise<void> {
  return invoke<void>("resolve_blocker", { id });
}

/** One command-approval request and its outcome (ADR 0028). */
export interface CommandApproval {
  id: number;
  run_id: number;
  project_id: number;
  /** The requested command, argv as supplied by the model. */
  argv: string[];
  /** Working directory the command would run in (already sandboxed). */
  cwd: string;
  /** `pending` | `approved` | `denied` | `expired`. */
  status: string;
  requested_at: string;
  decided_at: string | null;
}

/** The active project's command execution level (ADR 0028): `ask`,
 * `agent_review`, or `allow_all`. */
export function fetchExecutionLevel(): Promise<string> {
  return invoke<string>("execution_level");
}

/** Set the active project's command execution level (ADR 0028, audited). */
export function setExecutionLevel(level: string): Promise<void> {
  return invoke<void>("set_execution_level", { level });
}

/** Command approvals awaiting the operator (`ask` level, ADR 0028). */
export function fetchPendingCommandApprovals(): Promise<CommandApproval[]> {
  return invoke<CommandApproval[]>("pending_command_approvals");
}

/** Record the operator's decision on a pending command approval. */
export function resolveCommandApproval(approvalId: number, approve: boolean): Promise<void> {
  return invoke<void>("resolve_command_approval", { approvalId, approve });
}

/** Point a project at an existing directory — its sandbox root (ADR 0028). */
export function setProjectDir(id: number, path: string): Promise<void> {
  return invoke<void>("project_set_dir", { id, path });
}

/** One piece of closeout evidence attached to a work order. */
export interface EvidenceRow {
  id: number;
  work_order_id: number;
  kind: string;
  label: string;
  payload: string;
}

/** The evidence attached to a work order — what the close gate sees. */
export function fetchEvidence(workOrderId: number): Promise<EvidenceRow[]> {
  return invoke<EvidenceRow[]>("evidence", { workOrderId });
}

/** Set a standing effort estimate in working-hours (ADR 0012, audited). */
export function estimateWorkOrder(args: {
  workOrderId: number;
  hours: number;
  confidence: string;
}): Promise<void> {
  return invoke<void>("estimate_work_order", args);
}

/** The operator attaches a piece of closeout evidence directly (audited). */
export function attachEvidenceNote(args: {
  workOrderId: number;
  kind: string;
  label: string;
  payload: string;
}): Promise<void> {
  return invoke<void>("attach_evidence_note", args);
}

/** A non-terminal defect awaiting operator triage (ADR 0017). */
export interface DefectRow {
  id: number;
  project_id: number;
  title: string;
  detail: string;
  severity: string;
  status: string;
  source_run_id: number | null;
  work_order_id: number | null;
}

/** The defect triage view: non-terminal defects of the active project. */
export function fetchDefects(): Promise<DefectRow[]> {
  return invoke<DefectRow[]>("defects");
}

/** Triage a defect: "triage" (assess as real) or "wont_fix" (accept unfixed). */
export function triageDefect(id: number, verdict: string): Promise<void> {
  return invoke<void>("triage_defect", { id, verdict });
}

/** Resolve a scheduled defect once its rework order is verified. */
export function resolveDefect(id: number): Promise<void> {
  return invoke<void>("resolve_defect", { id });
}

/** Operator override of the resource-wait hard gate (ADR 0010). */
export function overrideResourceGate(workOrderId: number): Promise<void> {
  return invoke<void>("override_resource_gate", { workOrderId });
}

/** Operator override of the design-review hard gate (ADR 0027). */
export function overrideDesignGate(workOrderId: number): Promise<void> {
  return invoke<void>("override_design_gate", { workOrderId });
}

/**
 * Launch a design review run for a major-module work order (ADR 0027).
 * The reviewer must be dissimilar from the design author (the coordinator
 * model) unless `allowSameModel` explicitly permits self-review.
 */
export function launchDesignReview(args: {
  workOrderId: number;
  provider?: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
  repoPath: string;
  allowSameModel: boolean;
}): Promise<number> {
  return invoke<number>("launch_design_review", {
    workOrderId: args.workOrderId,
    provider: args.provider ?? "openai",
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
    repoPath: args.repoPath,
    tokenBudget: null,
    allowSameModel: args.allowSameModel,
  });
}

/**
 * Launch a sizing-poker run for a plan's unsized work orders (ADR 0033).
 * The reviewer is the resolved adversarial-reviewer choice and the run uses
 * the active project's repo — the caller only names the plan.
 */
export function launchSizingRun(planId: number): Promise<number> {
  return invoke<number>("launch_sizing_run", { planId });
}

/** One planning-pipeline stage on the dashboard strip (ADR 0033). */
export interface PipelineStage {
  key: string;
  label: string;
  done: boolean;
  detail: string;
}

/** The five tracked initialization stages (ADR 0033). */
export interface PipelineState {
  stages: PipelineStage[];
  unsized_orders: number;
  disputed_orders: number[];
}

/** One card in the sprint view (ADR 0033). */
export interface SprintCard {
  id: number;
  title: string;
  status: string;
  priority: number;
  tshirt_size: string | null;
  poker_points: number | null;
  disputed: boolean;
}

/** The active milestone's cards (ADR 0033). */
export interface SprintView {
  milestone: MilestoneProgress | null;
  cards: SprintCard[];
}

/** The planning-pipeline stage strip (ADR 0033). */
export function fetchPlanningPipeline(): Promise<PipelineState> {
  return invoke<PipelineState>("planning_pipeline");
}

/** The sprint/iteration view (ADR 0033). */
export function fetchSprintView(): Promise<SprintView> {
  return invoke<SprintView>("sprint_view");
}

/**
 * Launch a plan-level architecture review run (ADR 0033). The reviewer is
 * the resolved adversarial-reviewer choice; `allowSameModel` explicitly
 * permits self-review for small setups (audited).
 */
export function launchArchitectureReview(
  planId: number,
  allowSameModel: boolean,
): Promise<number> {
  return invoke<number>("launch_architecture_review", {
    planId,
    allowSameModel,
  });
}

/**
 * Operator override of the architecture-review hard gate (ADR 0033):
 * approve a plan without a decided approved adversarial architecture
 * review. Audited.
 */
export function overrideArchitectureGate(planId: number): Promise<void> {
  return invoke<void>("override_architecture_gate", { planId });
}

/** The operator answers a clarification question (ADR 0013). */
export function answerClarification(blockerId: number, answer: string): Promise<void> {
  return invoke<void>("answer_clarification", { blockerId, answer });
}

/** The operator decides a pre-PR review gate: approve or request changes. */
export function reviewGateDecision(
  checkpointId: number,
  approve: boolean,
  note: string | null,
): Promise<void> {
  return invoke<void>("review_gate_decision", { checkpointId, approve, note });
}

/** The delivery reckoning (ADR 0012): derived, never hand-entered. */
export function fetchDelivery(): Promise<DeliverySummary> {
  return invoke<DeliverySummary>("delivery_summary");
}

/** One point on the burn-down: remaining estimated hours at a moment. */
export interface BurnDownPoint {
  at: string;
  remaining_hours: number;
}

/** The burn-down chart (ADR 0012): remaining estimated work over time. */
export interface BurnDown {
  points: BurnDownPoint[];
  total_hours: number;
  remaining_hours: number;
  done_hours: number;
  unestimated_open: number;
}

export function fetchBurnDown(): Promise<BurnDown> {
  return invoke<BurnDown>("burn_down");
}

/** The pipeline view (ADR 0008 §1): milestones with derived progress. */
export function fetchMilestones(): Promise<MilestoneProgress[]> {
  return invoke<MilestoneProgress[]>("milestones");
}

/** The operator's trigger settings (timer + git-ref watch). */
export interface TriggerSettings {
  /** Timer interval in seconds; 0 = disabled. */
  timer_secs: number;
  /** Watched repository path; empty = watch disabled. */
  watch_repo: string;
}

export function fetchTriggerSettings(): Promise<TriggerSettings> {
  return invoke<TriggerSettings>("get_trigger_settings");
}

export function saveTriggerSettings(args: {
  timerSecs: number;
  watchRepo: string;
}): Promise<void> {
  return invoke<void>("set_trigger_settings", {
    timerSecs: args.timerSecs,
    watchRepo: args.watchRepo,
  });
}

export function fetchPlans(): Promise<PlanRow[]> {
  return invoke<PlanRow[]>("plans");
}

export function fetchPlanBody(planId: number): Promise<string | null> {
  return invoke<string | null>("plan_body", { planId });
}

export function approvePlan(planId: number): Promise<void> {
  return invoke<void>("approve_plan", { planId });
}

export function fetchOrchestratorSettings(): Promise<OrchestratorSettingsRow | null> {
  return invoke<OrchestratorSettingsRow | null>("get_orchestrator_settings");
}

export function saveOrchestratorSettings(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey: string | null;
  model: string;
  /** Local model file path; null for cloud models (clears any stale path). */
  modelPath?: string | null;
}): Promise<void> {
  return invoke<void>("set_orchestrator_settings", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey,
    model: args.model,
    modelPath: args.modelPath ?? null,
  });
}

/** The resolved adversarial reviewer (ADR 0033): the separately chosen
 * review model, or the coordinator's model when no separate choice exists. */
export interface ReviewerSettingsRow {
  provider: ProviderKind;
  base_url: string;
  api_key: string | null;
  model: string;
  model_path: string | null;
  /** True when the reviewer is the coordinator's model. */
  uses_coordinator: boolean;
}

export function fetchReviewerSettings(): Promise<ReviewerSettingsRow | null> {
  return invoke<ReviewerSettingsRow | null>("reviewer_settings");
}

/** Record the adversarial-reviewer choice (ADR 0033). The "coordinator"
 * sentinel (or an empty model) restores the default. */
export function saveAdversarialSettings(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey: string | null;
  model: string;
  modelPath?: string | null;
}): Promise<void> {
  return invoke<void>("set_adversarial_settings", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey,
    model: args.model,
    modelPath: args.modelPath ?? null,
  });
}

/** The setup-conversation phase: which coordinator persona answers. */
export type SetupPhase = "grilling" | "work-plan" | "steer";

export function sendDirective(
  directive: string,
  phase?: SetupPhase,
): Promise<string> {
  return invoke<string>("orchestrator_chat", { directive, phase: phase ?? null });
}

// ------------------------------------------------ setup conversation

/** One persisted setup-chat turn (the server-side copy of the thread). */
export interface SetupChatTurnRow {
  id: number;
  project_id: number;
  /** grilling | work-plan | steer. */
  phase: string;
  /** operator | coordinator. */
  speaker: string;
  body: string;
  created_at: string;
}

/** The active project's setup conversation, oldest first (absent project: empty). */
export function fetchSetupTranscript(): Promise<SetupChatTurnRow[]> {
  return invoke<SetupChatTurnRow[]>("setup_transcript").catch(() => []);
}

// ------------------------------------------------------ setup coverage

/** One grilling-coverage row: a dimension the coordinator confirmed. */
export interface SetupCoverageRow {
  id: number;
  project_id: number;
  /** Canonical dimension (purpose, users, …). */
  dimension: string;
  /** open | covered | skipped. */
  status: string;
  /** The confirmed answer, one line. */
  summary: string;
  updated_at: string;
}

/** The active project's coverage rows (an absent project reads empty). */
export function fetchSetupCoverage(): Promise<SetupCoverageRow[]> {
  return invoke<SetupCoverageRow[]>("setup_coverage").catch(() => []);
}

export function closeWorkOrder(workOrderId: number): Promise<void> {
  return invoke<void>("close_work_order", { workOrderId });
}

// -------------------------------------------------------- pull requests

/** A local pull-request row (ADR 0023): git-native landing record. */
export interface PullRequestRow {
  id: number;
  project_id: number;
  work_order_id: number | null;
  run_id: number | null;
  source_branch: string;
  target_branch: string;
  title: string;
  /** `open` | `merged` | `closed`. */
  status: string;
  created_at: string;
  merged_at: string | null;
  merge_commit: string | null;
  notes: string;
}

/** All local PRs of the active project, newest first. */
export function fetchPullRequests(): Promise<PullRequestRow[]> {
  return invoke<PullRequestRow[]>("pull_requests");
}

/** Land a local PR by merging its source into its target; returns the merge
 * commit sha. A conflict leaves the PR open and rejects with the git error. */
export function mergePullRequest(id: number): Promise<string> {
  return invoke<string>("merge_pull_request", { id });
}

/** Close a local PR without merging (the operator declines the landing). */
export function closePullRequest(id: number): Promise<void> {
  return invoke<void>("close_pull_request", { id });
}

// ------------------------------------------------------- branch policy

/** A trunk merge that did not arrive via a recorded PR (ADR 0025). */
export interface PolicyViolation {
  commit: string;
  subject: string;
}

/** The high-level branch-policy state of the repo (ADR 0025). */
export interface BranchPolicyReport {
  trunk: string;
  merges_checked: number;
  violations: PolicyViolation[];
  compliant: boolean;
}

/** Branch-policy compliance of the repo (ADR 0025): every trunk merge
 * traceable to a recorded PR. Rejects when no repo is recorded yet. */
export function fetchBranchPolicyReport(): Promise<BranchPolicyReport> {
  return invoke<BranchPolicyReport>("branch_policy_report");
}

/** One PR/sync/merge audit-trail entry (ADR 0025). */
export interface AuditTrailEntry {
  id: number;
  /** UTC timestamp. */
  at: string;
  actor: string;
  /** One of the `pr_*` kinds: opened, synced, merged, conflict, closed… */
  kind: string;
  /** JSON payload with provenance (PR id, branches, commit). */
  payload: string;
}

/** The PR/sync/merge audit trail, newest first (ADR 0025). */
export function fetchPrAuditTrail(limit?: number): Promise<AuditTrailEntry[]> {
  return invoke<AuditTrailEntry[]>("pr_audit_trail", { limit: limit ?? null });
}

// ---------------------------------------------------------------- fleet

/** A node registry row (pairing registry == allowlist, ADR 0016). */
export interface FleetNodeRow {
  id: number;
  kind: string;
  label: string;
  endpoint: string | null;
  status: string;
  node_id: string | null;
  capabilities: string;
  last_heartbeat_at: string | null;
  created_at: string;
}

/** A registry row joined with its live state (fleet view). */
export interface FleetNodeSummary {
  node: FleetNodeRow;
  connected: boolean;
  active_runs: number;
  /** SSH-style verification code for the node's identity (code pairing). */
  short_code: string | null;
}

/** The fleet view: every paired node joined with its live state. */
export function fetchFleetNodes(): Promise<FleetNodeSummary[]> {
  return invoke<FleetNodeSummary[]>("fleet_nodes");
}

/** A node discovered on the LAN via mDNS (a hint, not a credential). */
export interface DiscoveredNode {
  instance: string;
  label: string;
  node_id: string;
  /** SSH-style verification code to confirm against the node's printout. */
  short_code: string;
  addresses: string[];
  port: number;
}

/** LAN pairing candidates from mDNS discovery (empty when unavailable). */
export function fetchFleetDiscovered(): Promise<DiscoveredNode[]> {
  return invoke<DiscoveredNode[]>("fleet_discovered");
}

/** Controllers discovered on the LAN — one-click candidates for joining
 * a remote project (a hint, not a credential; a pair token is still
 * required unless the controller has already allow-listed this node). */
export function fetchDiscoveredControllers(): Promise<DiscoveredNode[]> {
  return invoke<DiscoveredNode[]>("peer_discovered_controllers");
}

/** The WebSocket URL the fleet listener bound (what peers dial). */
export function fetchFleetListenerUrl(): Promise<string> {
  return invoke<string>("fleet_listener_url");
}

/** A one-time WAN pairing token (single use, expiring). */
export interface PairTokenInfo {
  token: string;
  expires_in_secs: number;
  /** The controller's dial-in URL (wss:// when the TLS posture is on). */
  controller_url: string;
  /** The controller's node id — a wss:// peer pins it (--controller-node-id). */
  controller_node_id: string | null;
}

/** Issue a one-time WAN pairing token for a peer to dial in with. */
export function issueFleetPairToken(): Promise<PairTokenInfo> {
  return invoke<PairTokenInfo>("fleet_issue_pair_token");
}

/** Pairing tokens still valid and unspent. */
export function fetchFleetPairTokens(): Promise<PairTokenInfo[]> {
  return invoke<PairTokenInfo[]>("fleet_pair_tokens");
}

/** Pair a peer node by label + wire identity (ADR 0016). */
export function fleetPair(args: {
  label: string;
  nodeId: string;
  endpoint: string;
}): Promise<number> {
  return invoke<number>("fleet_pair", {
    label: args.label,
    nodeId: args.nodeId,
    endpoint: args.endpoint,
  });
}

/** Revoke a paired node. */
export function fleetUnpair(nodeId: string): Promise<boolean> {
  return invoke<boolean>("fleet_unpair", { nodeId });
}

/** Whether the local worker is disabled (true = disabled). Disabling keeps
 * this machine's models free for coordination and review while remote nodes
 * execute work tasks. */
export function localWorkerState(): Promise<boolean> {
  return invoke<boolean>("local_worker_state");
}

/** Enable/disable the local worker. Returns the new disabled state. */
export function setLocalWorkerEnabled(enabled: boolean): Promise<boolean> {
  return invoke<boolean>("set_local_worker_enabled", { enabled });
}

/** Peer-run defaults: repo path on the peer, preferred model, and extra
 * policy-firewall sensitive-path rules (one pattern per line).
 * NB: command *returns* keep serde's snake_case keys (only command
 * *arguments* are camelCased by Tauri), so this field is `sensitive_rules`.
 */
export interface FleetSettings {
  repo: string;
  model: string;
  sensitive_rules: string;
}

export function fetchFleetSettings(): Promise<FleetSettings> {
  return invoke<FleetSettings>("get_fleet_settings");
}

export function saveFleetSettings(args: {
  repo: string;
  model: string;
  sensitiveRules: string;
}): Promise<void> {
  return invoke<void>("set_fleet_settings", {
    repo: args.repo,
    model: args.model,
    sensitiveRules: args.sensitiveRules,
  });
}

/** One order routed to a peer by the fleet dispatch pass. */
export interface FleetDispatchRecord {
  work_order_id: number;
  run_id: number;
  node_id: string;
  node_label: string;
}

/** Route dispatched work orders to the connected peers under lease. */
export function dispatchToFleet(count: number | null): Promise<FleetDispatchRecord[]> {
  return invoke<FleetDispatchRecord[]>("dispatch_fleet", { limit: count });
}

// ------------------------------------------------------- cloud workers

/** A registered cloud worker: a provider endpoint authorized to execute
 * project work (worker setup page). */
export interface CloudWorkerRow {
  id: number;
  label: string;
  provider: ProviderKind;
  base_url: string;
  api_key: string | null;
  model: string;
  created_at: string;
}

/** Every registered cloud worker, oldest first. */
export function fetchCloudWorkers(): Promise<CloudWorkerRow[]> {
  return invoke<CloudWorkerRow[]>("cloud_workers");
}

/** Register (or refresh) a cloud worker endpoint; idempotent per
 * (provider, baseUrl, model). */
export function addCloudWorker(args: {
  label: string;
  provider: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
}): Promise<number> {
  return invoke<number>("cloud_worker_add", {
    label: args.label,
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
  });
}

/** Remove a cloud worker registration. */
export function removeCloudWorker(id: number): Promise<boolean> {
  return invoke<boolean>("cloud_worker_remove", { id });
}

export function dispatchReady(): Promise<unknown[]> {
  return invoke<unknown[]>("dispatch_ready");
}

/** Execute a dispatched work order as an agent run; returns the run id. */
export function runWorkOrder(args: {
  workOrderId: number;
  provider?: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
  repoPath: string;
  tokenBudget?: number | null;
  /** External CLI agent command; omit for the native loop. */
  cliCommand?: string | null;
  /** Whitespace-separated arguments before the goal. */
  cliArgs?: string | null;
}): Promise<number> {
  return invoke<number>("run_work_order", {
    workOrderId: args.workOrderId,
    provider: args.provider ?? "openai",
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
    repoPath: args.repoPath,
    tokenBudget: args.tokenBudget ?? null,
    cliCommand: args.cliCommand ?? null,
    cliArgs: args.cliArgs ?? null,
  });
}

/**
 * Launch a review run for a work order in review (ADR 0006). `focus` is
 * "code" (adversarial code review), "tests" (test review, ADR 0017), or
 * "security" (security audit, ADR 0033).
 * The reviewer must be dissimilar from the implementer unless
 * `allowSameModel` explicitly permits self-review for small setups.
 */
export function reviewWorkOrder(args: {
  workOrderId: number;
  focus: string;
  provider?: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
  repoPath: string;
  allowSameModel: boolean;
}): Promise<number> {
  return invoke<number>("launch_review_run", {
    workOrderId: args.workOrderId,
    focus: args.focus,
    provider: args.provider ?? "openai",
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
    repoPath: args.repoPath,
    tokenBudget: null,
    allowSameModel: args.allowSameModel,
  });
}

// ---------------------------------------------------------- peer join

/** The peer join status. */
export interface PeerStatus {
  joined: boolean;
  connected: boolean;
  controller_url: string;
  node_name: string;
}

/** Join a remote project by spawning the headless node binary. */
export function joinProject(args: {
  controllerUrl: string;
  nodeName: string;
  pairToken?: string | null;
  controllerNodeId?: string | null;
}): Promise<PeerStatus> {
  return invoke<PeerStatus>("join_project", {
    controllerUrl: args.controllerUrl,
    nodeName: args.nodeName,
    pairToken: args.pairToken ?? null,
    controllerNodeId: args.controllerNodeId ?? null,
  });
}

/** Leave the current project by killing the spawned node. */
export function leaveProject(): Promise<void> {
  return invoke<void>("leave_project");
}

/** The current peer join status. */
export function fetchPeerStatus(): Promise<PeerStatus> {
  return invoke<PeerStatus>("peer_status");
}

/** Pause all running work orders in the active project. */
export function pauseProjectWork(): Promise<number> {
  return invoke<number>("pause_project_work");
}

/** Resume all paused work orders in the active project. */
export function resumeProjectWork(): Promise<number> {
  return invoke<number>("resume_project_work");
}

/** Unload models from the orchestrator endpoint (Ollama-style best-effort). */
export function unloadModels(): Promise<void> {
  return invoke<void>("unload_models");
}

// ------------------------------------------------------- local engines

/** A stable engine key (ADR 0029). */
export type EngineKindKey = "ollama" | "llama_cpp" | "lm_studio" | "custom";

/** One engine's presence and state on this machine. */
export interface EngineStatus {
  kind: EngineKindKey;
  label: string;
  /** Version when its binary is installed; null otherwise. */
  installed_version: string | null;
  running: boolean;
  /** True when crosstrees started it (and can stop it). */
  managed: boolean;
  port: number | null;
  /** OpenAI-compatible base URL, when running. */
  base_url: string | null;
  models: ModelInfo[];
}

/** One engine's update posture (advisory; crosstrees never installs). */
export interface EngineUpdate {
  kind: EngineKindKey;
  label: string;
  installed: string | null;
  latest: string | null;
  /** Null = unknown (feed silent or versions unparseable). */
  update_available: boolean | null;
  detail: string;
}

/** The operator's local-engine choice. */
export interface LocalEngineChoice {
  kind: EngineKindKey;
  port: number | null;
}

/** Every first-class engine's status on this machine. */
export function localEnginesStatus(): Promise<EngineStatus[]> {
  return invoke<EngineStatus[]>("local_engines_status");
}

/** Start (or adopt) a local engine. */
export function startLocalEngine(args: {
  kind: EngineKindKey;
  modelPath?: string | null;
  port?: number | null;
}): Promise<EngineStatus> {
  return invoke<EngineStatus>("start_local_engine", {
    kind: args.kind,
    modelPath: args.modelPath ?? null,
    port: args.port ?? null,
  });
}

/** Stop an engine crosstrees started. */
export function stopLocalEngine(args: { kind: EngineKindKey }): Promise<void> {
  return invoke<void>("stop_local_engine", { kind: args.kind });
}

/** Advisory update checks against upstream release feeds. */
export function checkEngineUpdates(): Promise<EngineUpdate[]> {
  return invoke<EngineUpdate[]>("check_engine_updates");
}

/** Which running engine (if any) serves this model name. */
export function detectEngineForModel(args: {
  model: string;
}): Promise<string | null> {
  return invoke<string | null>("detect_engine_for_model", { model: args.model });
}

/** Opens the file manager at a path's folder (the "Open folder" link
 * beside model paths). */
export function revealPathInFolder(path: string): Promise<void> {
  return invoke<void>("reveal_path_in_folder", { path });
}

/** The operator's local-engine choice. */
export function getLocalEngine(): Promise<LocalEngineChoice> {
  return invoke<LocalEngineChoice>("get_local_engine");
}

/** Record the operator's local-engine choice. */
export function setLocalEngine(args: {
  kind: EngineKindKey;
  port?: number | null;
}): Promise<void> {
  return invoke<void>("set_local_engine", {
    kind: args.kind,
    port: args.port ?? null,
  });
}

/** The Telegram notification channel's state (ADR 0030). */
export interface TelegramStatus {
  enabled: boolean;
  configured: boolean;
  bound: boolean;
  bot_username: string | null;
  chat_id: string | null;
  error: string | null;
}

/** The channel's current state (validates the stored token live). */
export function fetchTelegramStatus(): Promise<TelegramStatus> {
  return invoke<TelegramStatus>("telegram_status");
}

/** Validate a bot token, bind the operator's chat, enable the channel. */
export function connectTelegram(token: string): Promise<TelegramStatus> {
  return invoke<TelegramStatus>("telegram_connect", { token });
}

/** Disable the channel and clear all of its settings. */
export function disconnectTelegram(): Promise<void> {
  return invoke<void>("telegram_disconnect");
}

/** The webhook notification channel's state. */
export interface WebhookStatus {
  enabled: boolean;
  configured: boolean;
  url: string | null;
  secret_configured: boolean;
  last_error: string | null;
  last_delivered_id: number | null;
}

/** The channel's current state. */
export function fetchWebhookStatus(): Promise<WebhookStatus> {
  return invoke<WebhookStatus>("webhook_status");
}

/** Store the endpoint (and optional shared secret) and enable the channel. */
export function connectWebhook(
  url: string,
  secret?: string | null,
): Promise<WebhookStatus> {
  return invoke<WebhookStatus>("webhook_connect", { url, secret: secret ?? null });
}

/** Disable the channel and clear all of its settings. */
export function disconnectWebhook(): Promise<void> {
  return invoke<void>("webhook_disconnect");
}

/** Fire a synthetic test event at the endpoint (optional URL override). */
export function testWebhook(url?: string | null): Promise<void> {
  return invoke<void>("webhook_test", { url: url ?? null });
}

/** The email notification channel's state. */
export interface EmailStatus {
  enabled: boolean;
  configured: boolean;
  smtp_host: string | null;
  from: string | null;
  to: string | null;
  auth_configured: boolean;
  last_error: string | null;
  last_delivered_id: number | null;
}

/** The channel's current state. */
export function fetchEmailStatus(): Promise<EmailStatus> {
  return invoke<EmailStatus>("email_status");
}

/**
 * Validate and store the relay configuration, then enable the channel.
 * `host` is `host` or `host:port` (port defaults to 25).
 */
export function connectEmail(
  host: string,
  from: string,
  to: string,
  username?: string | null,
  password?: string | null,
): Promise<EmailStatus> {
  return invoke<EmailStatus>("email_connect", {
    host,
    from,
    to,
    username: username ?? null,
    password: password ?? null,
  });
}

/** Disable the channel and clear all of its settings. */
export function disconnectEmail(): Promise<void> {
  return invoke<void>("email_disconnect");
}

/** Send a synthetic test message (optional relay override). */
export function testEmail(host?: string | null): Promise<void> {
  return invoke<void>("email_test", { host: host ?? null });
}

// ------------------------------------- intelligent model loading (ADR 0035)

/** A graphics device with reported video memory. */
export interface GpuInfo {
  name: string;
  vram_bytes: number;
}

/** One collection of the machine's facts. */
export interface HardwareSnapshot {
  cpu_model: string;
  cpu_cores: number;
  ram_bytes: number;
  gpu: GpuInfo | null;
  collected_at: string;
}

/** A model's identity as described by its GGUF header. */
export interface ModelFingerprint {
  path: string;
  file_bytes: number;
  tensor_count: number;
  architecture: string;
  context_length: number | null;
  block_count: number | null;
  embedding_length: number | null;
  attention_head_count: number | null;
  attention_key_length: number | null;
  attention_value_length: number | null;
  feed_forward_length: number | null;
  rope_freq_base: number | null;
}

/** The Rust `GpuLayerSetting`, in serde's representation. */
export type GpuLayerSettingSerde = "All" | { Count: number } | "Cpu";

/** Map the serde form to the store dialect: `"all"` | `"none"` | N. */
export function gpuLayerToDialect(
  setting: GpuLayerSettingSerde | string,
): string {
  if (setting === "All") return "all";
  if (setting === "Cpu") return "none";
  if (typeof setting === "object" && "Count" in setting) {
    return String(setting.Count);
  }
  return String(setting);
}

/** A friendly label for the serde form (or store dialect). */
export function gpuLayerLabel(
  setting: GpuLayerSettingSerde | string | number,
): string {
  if (typeof setting === "number") return String(setting);
  if (setting === "All" || setting === "all") return "all";
  if (setting === "Cpu" || setting === "none") return "none (CPU)";
  if (typeof setting === "object" && "Count" in setting) {
    return String(setting.Count);
  }
  return String(setting);
}

/** The recommended runtime configuration for one model on one rig. */
export interface Tuning {
  ctx_size: number;
  gpu_layers: GpuLayerSettingSerde;
  threads: number;
  flash_attn: boolean;
  memory_lock: boolean;
  mmap: boolean;
  rationale: string[];
}

/** The full tuning advice for one model file. */
export interface RuntimeAdvice {
  fingerprint: ModelFingerprint;
  hardware: HardwareSnapshot;
  tuning: Tuning;
}

/** A model's stored runtime profile. */
export interface ModelRuntimeProfile {
  id: number;
  model_path: string;
  engine_kind: string;
  ctx_size: number;
  /** `"all"` | `"none"` | a bare layer count. */
  gpu_layers: string;
  threads: number;
  flash_attn: boolean;
  memory_lock: boolean;
  mmap: boolean;
  extra_flags: string[];
  source: "auto" | "manual";
  rationale: string[];
  created_at: string;
  updated_at: string;
}

/** One recorded engine load attempt. */
export interface ModelLoadRecord {
  id: number;
  model_path: string;
  engine_kind: string;
  outcome: "ok" | "failed";
  duration_ms: number;
  message: string;
  flags: string[];
  created_at: string;
}

/** A snapshot of this machine for the tuning math. */
export function hardwareSnapshot(): Promise<HardwareSnapshot> {
  return invoke<HardwareSnapshot>("hardware_snapshot");
}

/** A GGUF model file's fingerprint. */
export function modelFingerprint(
  modelPath: string,
): Promise<ModelFingerprint> {
  return invoke<ModelFingerprint>("model_fingerprint", { modelPath });
}

/** The full tuning advice for one model file. */
export function recommendRuntimeConfig(
  modelPath: string,
): Promise<RuntimeAdvice> {
  return invoke<RuntimeAdvice>("recommend_runtime_config", { modelPath });
}

/** A model's stored runtime profile, if one exists. */
export function modelRuntimeProfile(
  modelPath: string,
): Promise<ModelRuntimeProfile | null> {
  return invoke<ModelRuntimeProfile | null>("model_runtime_profile", {
    modelPath,
  });
}

/** Save a model's runtime profile as the operator's manual tuning. */
export function saveModelRuntimeProfile(args: {
  modelPath: string;
  engineKind: string;
  ctxSize: number;
  gpuLayers: string;
  threads: number;
  flashAttn: boolean;
  memoryLock: boolean;
  mmap: boolean;
}): Promise<ModelRuntimeProfile> {
  return invoke<ModelRuntimeProfile>("save_model_runtime_profile", {
    modelPath: args.modelPath,
    engineKind: args.engineKind,
    ctxSize: args.ctxSize,
    gpuLayers: args.gpuLayers,
    threads: args.threads,
    flashAttn: args.flashAttn,
    memoryLock: args.memoryLock,
    mmap: args.mmap,
  });
}

/** A model's load history, newest first. */
export function modelLoadHistory(
  modelPath: string,
  limit?: number,
): Promise<ModelLoadRecord[]> {
  return invoke<ModelLoadRecord[]>("model_load_history", {
    modelPath,
    limit: limit ?? 20,
  });
}

/** Load attempts across every model, newest first. */
export function recentModelLoads(limit?: number): Promise<ModelLoadRecord[]> {
  return invoke<ModelLoadRecord[]>("recent_model_loads", {
    limit: limit ?? 10,
  });
}

/** Every model with a stored runtime profile. */
export function modelRuntimeProfiles(): Promise<ModelRuntimeProfile[]> {
  return invoke<ModelRuntimeProfile[]>("model_runtime_profiles");
}

/** A single Hub repository's metadata (ADR 0035 enrichment). */
export interface HfModelMetadata {
  id: string;
  downloads: number;
  likes: number;
  pipeline_tag: string | null;
  license: string | null;
  /** Total parameter count from the safetensors metadata. */
  param_count: number | null;
}

/** A Hub repository's metadata: parameter counts, tag, license. */
export function hfModelMetadata(repoId: string): Promise<HfModelMetadata> {
  return invoke<HfModelMetadata>("hf_model_metadata", { repoId });
}
