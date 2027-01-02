// Shared fixtures and the invoke router for view tests. Every view test
// mocks @tauri-apps/api/core with this router; defaultRoute covers every
// command so a view only overrides what its test needs.
import { vi } from "vitest";
import type {
  BlockerRow,
  DeliverySummary,
  PlanRow,
  PullRequestRow,
  WorkOrderDetail,
} from "./api";

export const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

export function order(
  id: number,
  title: string,
  status: string,
  estimated_hours: number | null = null,
  estimate_confidence: string | null = null,
): WorkOrderDetail {
  return {
    id,
    project_id: 1,
    plan_id: null,
    title,
    body: "",
    acceptance_criteria: [],
    status,
    priority: 0,
    depends_on: [],
    resource_requirements: "{}",
    estimated_hours,
    estimate_confidence,
  };
}

export const ORDERS: WorkOrderDetail[] = [
  order(1, "scaffold the parser", "done"),
  order(2, "build the lexer", "running", 6, "medium"),
  order(3, "write the grammar tests", "approved"),
  order(4, "polish the docs", "review"),
  order(6, "wire up the REPL", "dispatched"),
];

export const BLOCKERS: BlockerRow[] = [
  {
    id: 11,
    kind: "clarification",
    work_order_id: 2,
    run_id: null,
    detail: "Should the lexer track line numbers?",
    resolved: false,
  },
];

export const PLANS: PlanRow[] = [
  { id: 5, project_id: 1, title: "Parser pipeline", status: "in_review" },
];

export const BURN_DOWN_EMPTY = {
  points: [],
  total_hours: 0,
  remaining_hours: 0,
  done_hours: 0,
  unestimated_open: 0,
};

export const DELIVERY_OK: DeliverySummary = {
  open_orders: 0,
  done_orders: 0,
  open_blockers: 0,
  oldest_blocker_hours: null,
  open_defects: 0,
  estimated_open_hours: 0,
  unestimated_open_orders: 0,
  actual_run_hours: 0,
  runs_finished: 0,
  runs_failed: 0,
  workers: [],
  risk: "ok",
  risk_signals: [],
};

export function pullRequest(
  id: number,
  title: string,
  source: string,
  target: string,
  status: "open" | "merged" | "closed" = "open",
): PullRequestRow {
  return {
    id,
    project_id: 1,
    work_order_id: null,
    run_id: null,
    source_branch: source,
    target_branch: target,
    title,
    status,
    created_at: "2026-01-01T00:00:00Z",
    merged_at: status === "merged" ? "2026-01-02T00:00:00Z" : null,
    merge_commit:
      status === "merged" ? "c0ffee1234567890abcdef1234567890abcdef12" : null,
    notes: "",
  };
}

export function route(handlers: Record<string, (args?: any) => unknown>) {
  invokeMock.mockImplementation(async (cmd: string, args?: any) => {
    const h = handlers[cmd];
    if (!h) throw new Error(`unexpected command ${cmd}`);
    return h(args);
  });
}

export function defaultRoute(
  overrides: Record<string, (args?: any) => unknown> = {},
) {
  route({
    // projects
    projects_list: async () => [],
    project_create: async (args: any) => ({
      id: 2,
      name: args.name,
      is_active: true,
    }),
    project_activate: async (args: any) => ({
      id: args.id,
      name: `project ${args.id}`,
      is_active: true,
    }),
    // control plane
    board: async () => ORDERS,
    pending_notifications: async () => [],
    blockers: async () => BLOCKERS,
    plans: async () => PLANS,
    delivery_summary: async () => DELIVERY_OK,
    burn_down: async () => BURN_DOWN_EMPTY,
    milestones: async () => [],
    defects: async () => [],
    triage_defect: async () => null,
    resolve_defect: async () => null,
    evidence: async () => [],
    attach_evidence_note: async () => null,
    estimate_work_order: async () => null,
    get_orchestrator_settings: async () => null,
    get_trigger_settings: async () => ({ timer_secs: 0, watch_repo: "" }),
    set_trigger_settings: async () => null,
    resolve_blocker: async () => null,
    // local engines (ADR 0029)
    local_engines_status: async () => [],
    start_local_engine: async (args: any) => ({
      kind: args.kind,
      label: args.kind,
      installed_version: null,
      running: true,
      managed: true,
      port: args.port ?? 8931,
      base_url: `http://127.0.0.1:${args.port ?? 8931}/v1`,
      models: [],
    }),
    stop_local_engine: async () => null,
    check_engine_updates: async () => [],
    detect_engine_for_model: async () => null,
    get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
    set_local_engine: async () => null,
    reveal_path_in_folder: async () => null,
    // project sandbox + execution levels (ADR 0028)
    execution_level: async () => "ask",
    set_execution_level: async () => null,
    pending_command_approvals: async () => [],
    resolve_command_approval: async () => null,
    // telegram notification channel (ADR 0030)
    telegram_status: async () => ({
      enabled: false,
      configured: false,
      bound: false,
      bot_username: null,
      chat_id: null,
      error: null,
    }),
    telegram_connect: async () => ({
      enabled: false,
      configured: false,
      bound: false,
      bot_username: null,
      chat_id: null,
      error: null,
    }),
    telegram_disconnect: async () => null,
    project_set_dir: async () => null,
    approve_plan: async () => null,
    plan_body: async () => "the plan body",
    dispatch_ready: async () => [],
    run_work_order: async () => 42,
    latest_run_diff: async () => "diff --git a/x b/x\n+changed",
    override_resource_gate: async () => null,
    answer_clarification: async () => null,
    review_gate_decision: async () => null,
    launch_review_run: async () => 77,
    launch_design_review: async () => 78,
    launch_sizing_run: async () => 79,
    launch_architecture_review: async () => 80,
    override_architecture_gate: async () => null,
    planning_pipeline: async () => ({
      stages: [
        { key: "system_docs", label: "System docs", done: true, detail: "2 system doc(s)" },
        { key: "decomposition", label: "Decomposition", done: true, detail: "1 plan(s), 1 milestone(s), 3 card(s)" },
        { key: "sizing", label: "Sizing", done: false, detail: "1 unsized" },
        { key: "architecture_review", label: "Architecture review", done: false, detail: "0 approved review(s)" },
        { key: "queued", label: "Queued", done: false, detail: "nothing queued yet" },
      ],
      unsized_orders: 1,
      disputed_orders: [],
    }),
    sprint_view: async () => ({ milestone: null, cards: [] }),
    close_work_order: async () => null,
    // pull requests (ADR 0023)
    pull_requests: async () => [],
    merge_pull_request: async () => "c0ffee1234567890abcdef1234567890abcdef12",
    close_pull_request: async () => null,
    // branch policy (ADR 0025)
    branch_policy_report: async () => ({
      trunk: "main",
      merges_checked: 0,
      violations: [],
      compliant: true,
    }),
    pr_audit_trail: async () => [],
    set_orchestrator_settings: async () => null,
    orchestrator_chat: async () => "decomposed into three work orders",
    // grilling coverage checklist + server-side setup conversation
    setup_coverage: async () => [],
    setup_transcript: async () => [],
    // adversarial reviewer (ADR 0033)
    reviewer_settings: async () => null,
    set_adversarial_settings: async () => null,
    // fleet
    fleet_nodes: async () => [],
    fleet_discovered: async () => [],
    peer_discovered_controllers: async () => [],
    fleet_listener_url: async () => "ws://127.0.0.1:8710",
    fleet_pair_tokens: async () => [],
    fleet_issue_pair_token: async () => ({
      token: "abcd1234ef567890",
      expires_in_secs: 900,
      controller_url: "ws://127.0.0.1:8710",
      controller_node_id: null,
    }),
    fleet_pair: async () => 1,
    fleet_unpair: async () => true,
    // local worker disable/enable
    local_worker_state: async () => false,
    set_local_worker_enabled: async (args: any) => !args.enabled,
    // webhook notification channel
    webhook_status: async () => ({
      enabled: false,
      configured: false,
      url: null,
      secret_configured: false,
      last_error: null,
      last_delivered_id: null,
    }),
    webhook_connect: async () => ({
      enabled: false,
      configured: false,
      url: null,
      secret_configured: false,
      last_error: null,
      last_delivered_id: null,
    }),
    webhook_disconnect: async () => null,
    webhook_test: async () => null,
    // email notification channel
    email_status: async () => ({
      enabled: false,
      configured: false,
      smtp_host: null,
      from: null,
      to: null,
      auth_configured: false,
      last_error: null,
      last_delivered_id: null,
    }),
    email_connect: async () => ({
      enabled: false,
      configured: false,
      smtp_host: null,
      from: null,
      to: null,
      auth_configured: false,
      last_error: null,
      last_delivered_id: null,
    }),
    email_disconnect: async () => null,
    email_test: async () => null,
    get_fleet_settings: async () => ({ repo: "", model: "", sensitive_rules: "" }),
    set_fleet_settings: async () => null,
    dispatch_fleet: async () => [],
    // cloud workers (worker setup page)
    cloud_workers: async () => [],
    cloud_worker_add: async () => 1,
    cloud_worker_remove: async () => true,
    provider_health: async () => ({ Healthy: { detail: "endpoint reachable" } }),
    probe_model_endpoint: async () => ({
      interface: "openai-compat",
      healthy: true,
      detail: "2 models",
      model_found: true,
      models: [],
    }),
    // Hugging Face Hub discovery (local model picker)
    hf_search_models: async () => [],
    hf_model_files: async () => [],
    hf_model_metadata: async () => ({
      id: "",
      downloads: 0,
      likes: 0,
      pipeline_tag: null,
      license: null,
      param_count: null,
    }),
    // peer join (left-column fleet controls)
    join_project: async () => ({
      joined: true,
      connected: true,
      controller_url: "ws://10.0.0.2:8710",
      node_name: "workshop",
    }),
    leave_project: async () => null,
    peer_status: async () => ({
      joined: false,
      connected: false,
      controller_url: "",
      node_name: "",
    }),
    pause_project_work: async () => 2,
    resume_project_work: async () => 1,
    unload_models: async () => null,
    // intelligent model loading (ADR 0035)
    hardware_snapshot: async () => ({
      cpu_model: "AMD Ryzen 9 5950X 16-Core Processor",
      cpu_cores: 16,
      ram_bytes: 64 * 1024 * 1024 * 1024,
      gpu: { name: "NVIDIA GeForce RTX 4090", vram_bytes: 24 * 1024 * 1024 * 1024 },
      collected_at: "2026-01-01 00:00:00",
    }),
    model_fingerprint: async (args: any) => ({
      path: args.modelPath,
      file_bytes: 8 * 1024 * 1024 * 1024,
      tensor_count: 291,
      architecture: "llama",
      context_length: 8192,
      block_count: 32,
      embedding_length: 4096,
      attention_head_count: 32,
      attention_key_length: 128,
      attention_value_length: 128,
      feed_forward_length: 11008,
      rope_freq_base: 10000,
    }),
    recommend_runtime_config: async (args: any) => ({
      fingerprint: {
        path: args.modelPath,
        file_bytes: 8 * 1024 * 1024 * 1024,
        tensor_count: 291,
        architecture: "llama",
        context_length: 8192,
        block_count: 32,
        embedding_length: 4096,
        attention_head_count: 32,
        attention_key_length: 128,
        attention_value_length: 128,
        feed_forward_length: 11008,
        rope_freq_base: 10000,
      },
      hardware: {
        cpu_model: "AMD Ryzen 9 5950X 16-Core Processor",
        cpu_cores: 16,
        ram_bytes: 64 * 1024 * 1024 * 1024,
        gpu: { name: "NVIDIA GeForce RTX 4090", vram_bytes: 24 * 1024 * 1024 * 1024 },
        collected_at: "2026-01-01 00:00:00",
      },
      tuning: {
        ctx_size: 8192,
        gpu_layers: "All",
        threads: 16,
        flash_attn: true,
        memory_lock: true,
        mmap: true,
        rationale: ["8 GiB weights + 8k KV fit in 24 GiB VRAM."],
      },
    }),
    model_runtime_profile: async () => null,
    save_model_runtime_profile: async (args: any) => ({
      id: 1,
      model_path: args.modelPath,
      engine_kind: args.engineKind,
      ctx_size: args.ctxSize,
      gpu_layers: args.gpuLayers,
      threads: args.threads,
      flash_attn: args.flashAttn,
      memory_lock: args.memoryLock,
      mmap: args.mmap,
      extra_flags: [],
      source: "manual",
      rationale: ["Tuned manually by the operator."],
      created_at: "2026-01-01 00:00:00",
      updated_at: "2026-01-01 00:00:00",
    }),
    model_load_history: async () => [],
    recent_model_loads: async () => [],
    model_runtime_profiles: async () => [],
    ...overrides,
  });
}