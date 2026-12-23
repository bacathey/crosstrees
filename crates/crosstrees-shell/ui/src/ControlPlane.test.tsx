// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import App from "./App";
import ControlPlane from "./ControlPlane";
import type {
  BlockerRow,
  DefectRow,
  DeliverySummary,
  PlanRow,
  WorkOrderDetail,
} from "./api";

function order(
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

const ORDERS: WorkOrderDetail[] = [
  order(1, "scaffold the parser", "done"),
  order(2, "build the lexer", "running", 6, "medium"),
  order(3, "write the grammar tests", "approved"),
  order(4, "polish the docs", "review"),
  order(6, "wire up the REPL", "dispatched"),
];

const BLOCKERS: BlockerRow[] = [
  {
    id: 11,
    kind: "clarification",
    work_order_id: 2,
    run_id: null,
    detail: "Should the lexer track line numbers?",
    resolved: false,
  },
];

const PLANS: PlanRow[] = [
  { id: 5, project_id: 1, title: "Parser pipeline", status: "in_review" },
];

const BURN_DOWN_EMPTY = {
  points: [],
  total_hours: 0,
  remaining_hours: 0,
  done_hours: 0,
  unestimated_open: 0,
};

const DELIVERY_OK: DeliverySummary = {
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

function route(handlers: Record<string, (args?: any) => unknown>) {
  invokeMock.mockImplementation(async (cmd: string, args?: any) => {
    const h = handlers[cmd];
    if (!h) throw new Error(`unexpected command ${cmd}`);
    return h(args);
  });
}

function defaultRoute(overrides: Record<string, (args?: any) => unknown> = {}) {
  route({
    board: async () => ORDERS,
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
    approve_plan: async () => null,
    dispatch_ready: async () => [],
    run_work_order: async () => 42,
    override_resource_gate: async () => null,
    answer_clarification: async () => null,
    review_gate_decision: async () => null,
    launch_review_run: async () => 77,
    close_work_order: async () => null,
    set_orchestrator_settings: async () => null,
    orchestrator_chat: async () => "decomposed into three work orders",
    fleet_nodes: async () => [],
    fleet_discovered: async () => [],
    fleet_listener_url: async () => "ws://127.0.0.1:8710",
    fleet_pair_tokens: async () => [],
    fleet_issue_pair_token: async () => ({ token: "abcd1234ef567890", expires_in_secs: 900 }),
    fleet_pair: async () => 1,
    fleet_unpair: async () => true,
    get_fleet_settings: async () => ({ repo: "", model: "" }),
    set_fleet_settings: async () => null,
    dispatch_fleet: async () => [],
    ...overrides,
  });
}

describe("ControlPlane", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    localStorage.clear();
    defaultRoute();
  });
  afterEach(cleanup);

  it("shows the pipeline with derived milestone progress (ADR 0008)", async () => {
    defaultRoute({
      milestones: async () => [
        { id: 1, plan_id: 5, title: "M1: parser", body: "", total_orders: 2, done_orders: 1, done: false },
      ],
      board: async () => [
        { ...order(7, "spike the grammar", "running"), kind: "spike", milestone_id: 1 },
        { ...order(8, "spike the wire format", "review"), kind: "spike", milestone_id: 1 },
      ],
    });
    render(<ControlPlane />);
    const pipeline = await screen.findByTestId("pipeline");
    expect(pipeline.textContent).toContain("M1: parser");
    expect(pipeline.textContent).toContain("1/2 orders done");
    const inFlight = screen
      .getByTestId("board")
      .querySelector('[data-column="In flight"]');
    expect(inFlight?.textContent).toContain("spike");
    // A spike in review closes on findings + the gate decision — code-review
    // buttons would only waste budget, so they are not offered.
    const spikeCard = (await screen.findByTestId("details-8")).closest("article");
    expect(spikeCard?.textContent).not.toContain("Review");
    expect(spikeCard?.textContent).toContain("Close");
  });

  it("shows a work order's evidence on demand (close gate window)", async () => {
    defaultRoute({
      evidence: async (args: any) => {
        if (args.workOrderId === 4) {
          return [
            {
              id: 31,
              work_order_id: 4,
              kind: "test_review",
              label: "test review (qwen)",
              payload: "Coverage is adequate.\nREVIEW: LGTM",
            },
          ];
        }
        return [];
      },
    });
    render(<ControlPlane />);
    // Wait for the board to actually load before interacting.
    await screen.findByTestId("details-4");
    // Order 4 ("polish the docs", in review): evidence loads on demand.
    fireEvent.click(within(screen.getByTestId("details-4")).getByText("details"));
    const shown = await screen.findByTestId("details-4");
    await waitFor(() => expect(shown.textContent).toContain("test_review"));
    expect(shown.textContent).toContain("Coverage is adequate.");

    // An order without evidence honestly says so — never silent.
    fireEvent.click(within(screen.getByTestId("details-1")).getByText("details"));
    const none = await screen.findByTestId("details-1");
    await waitFor(() =>
      expect(none.textContent).toContain("No evidence attached."),
    );
  });

  it("lets the operator attach evidence directly (audited)", async () => {
    const calls: any[] = [];
    defaultRoute({
      evidence: async () => [],
      attach_evidence_note: async (args: any) => {
        calls.push(args);
      },
    });
    render(<ControlPlane />);
    await screen.findByTestId("details-2");
    fireEvent.click(within(screen.getByTestId("details-2")).getByText("details"));
    const card = screen.getByTestId("details-2");
    const kindInput = await within(card).findByLabelText("Evidence kind");
    const payloadInput = within(card).getByLabelText("Evidence payload");
    const attachBtn = within(card).getByText("Attach") as HTMLButtonElement;
    // The Attach button stays disabled until kind and payload are filled.
    expect(attachBtn.disabled).toBe(true);
    fireEvent.change(kindInput, { target: { value: "test_output" } });
    fireEvent.change(payloadInput, { target: { value: "12 passed" } });
    fireEvent.click(attachBtn);
    await waitFor(() =>
      expect(calls).toEqual([
        { workOrderId: 2, kind: "test_output", label: "", payload: "12 passed" },
      ]),
    );
  });

  it("lets the operator set a standing estimate (ADR 0012)", async () => {
    const calls: any[] = [];
    defaultRoute({
      estimate_work_order: async (args: any) => {
        calls.push(args);
      },
    });
    render(<ControlPlane />);
    await screen.findByTestId("details-3");
    fireEvent.click(within(screen.getByTestId("details-3")).getByText("details"));
    const card = screen.getByTestId("details-3");
    const hoursInput = await within(card).findByLabelText("Estimate hours");
    const estimateBtn = within(card).getByText("Estimate") as HTMLButtonElement;
    // Empty hours: the Estimate button stays disabled.
    expect(estimateBtn.disabled).toBe(true);
    fireEvent.change(hoursInput, { target: { value: "6" } });
    fireEvent.change(within(card).getByLabelText("Estimate confidence"), {
      target: { value: "high" },
    });
    fireEvent.click(estimateBtn);
    await waitFor(() =>
      expect(calls).toEqual([{ workOrderId: 3, hours: 6, confidence: "high" }]),
    );
  });

  it("triages open defects inline (ADR 0017)", async () => {
    const defects: DefectRow[] = [
      {
        id: 21,
        project_id: 1,
        title: "test gaps on #4: no tests for the error path",
        detail: "1. error path untested",
        severity: "unknown",
        status: "open",
        source_run_id: null,
        work_order_id: null,
      },
      {
        id: 22,
        project_id: 1,
        title: "review findings on #2",
        detail: "1. unhandled panic",
        severity: "high",
        status: "scheduled",
        source_run_id: null,
        work_order_id: 9,
      },
    ];
    let triaged: string[] = [];
    defaultRoute({
      defects: async () => defects,
      triage_defect: async (args: any) => {
        triaged.push(`${args.id}:${args.verdict}`);
        defects[0] = { ...defects[0], status: "triaged" };
      },
      resolve_defect: async (args: any) => {
        defects[1] = { ...defects[1], status: "resolved" };
        expect(args.id).toBe(22);
      },
    });
    render(<ControlPlane />);
    const list = await screen.findByTestId("defects");
    expect(list.textContent).toContain("test gaps on #4");
    expect(list.textContent).toContain("rework order #9");

    // Triage a fresh defect: the row re-renders with the Won't-fix path.
    fireEvent.click(within(screen.getByTestId("defect-21")).getByText("Triage"));
    await waitFor(() => expect(triaged).toEqual(["21:triage"]));

    // A scheduled defect resolves once its rework order is verified.
    fireEvent.click(within(screen.getByTestId("defect-22")).getByText("Resolve"));
    await waitFor(() => expect(defects[1].status).toBe("resolved"));
  });

  it("charts the burn-down when the derived series exists (ADR 0012)", async () => {
    defaultRoute({
      burn_down: async () => ({
        points: [
          { at: "2026-01-01 00:00:00", remaining_hours: 5 },
          { at: "2026-01-02 00:00:00", remaining_hours: 3 },
        ],
        total_hours: 5,
        remaining_hours: 3,
        done_hours: 2,
        unestimated_open: 1,
      }),
    });
    render(<ControlPlane />);
    const chart = await screen.findByTestId("burn-down");
    expect(chart.querySelector("svg")).not.toBeNull();
    expect(chart.textContent).toContain("5.0h → 3.0h");
    expect(chart.textContent).toContain("1 unestimated open order(s) not charted");
  });

  it("renders the kanban board grouped by lifecycle", async () => {
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    expect(inFlight?.textContent).toContain("build the lexer");
    const ready = board.querySelector('[data-column="Ready"]');
    expect(ready?.textContent).toContain("write the grammar tests");
    const closed = board.querySelector('[data-column="Closed"]');
    expect(closed?.textContent).toContain("scaffold the parser");
    // The standing effort estimate rides on the card (ADR 0012).
    expect(inFlight?.textContent).toContain("~6h est · medium");
  });

  it("renders the delivery reckoning with risk signals and worker stats", async () => {
    defaultRoute({
      delivery_summary: async () => ({
        open_orders: 3,
        done_orders: 1,
        open_blockers: 2,
        oldest_blocker_hours: 30.5,
        open_defects: 1,
        estimated_open_hours: 14.5,
        unestimated_open_orders: 1,
        actual_run_hours: 2.25,
        runs_finished: 1,
        runs_failed: 1,
        workers: [
          { name: "rusty", dispatched: 2, closed: 1, failed: 1 },
        ],
        risk: "high",
        risk_signals: [
          "oldest blocker open 30h",
          "2 open blocker(s)",
          "run failure rate 50% (1 of 2)",
        ],
      }),
    });
    render(<ControlPlane />);
    const delivery = await screen.findByTestId("delivery");
    expect(delivery.textContent).toContain("risk: high");
    expect(delivery.textContent).toContain("3 open / 1 done orders");
    const signals = screen.getByTestId("risk-signals");
    expect(signals.textContent).toContain("oldest blocker open 30h");
    expect(delivery.textContent).toContain("rusty");
    // The effort reckoning juxtaposes outstanding estimates with actuals.
    const effort = screen.getByTestId("effort-reckoning");
    expect(effort.textContent).toContain("14.5h estimated");
    expect(effort.textContent).toContain("1 unestimated");
    expect(effort.textContent).toContain("2.3h actual run time");
  });

  it("saves trigger settings for the trigger bus", async () => {
    render(<ControlPlane />);
    await screen.findByTestId("board");
    fireEvent.change(screen.getByLabelText("Timer interval seconds"), {
      target: { value: "60" },
    });
    fireEvent.change(screen.getByLabelText("Watched repo"), {
      target: { value: "/home/op/src/game" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save triggers" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_trigger_settings", {
        timerSecs: 60,
        watchRepo: "/home/op/src/game",
      }),
    );
    expect(screen.getByRole("status").textContent).toContain("saved");
  });

  it("closes a work order that is in review", async () => {
    defaultRoute({
      close_work_order: async () => {
        throw new Error("closeout gate: attach evidence before closing");
      },
    });
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(within(review as HTMLElement).getByRole("button", { name: "Close" }));
    // The closeout gate error surfaces instead of closing.
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("closeout gate");
  });

  it("starts a run for a dispatched work order using saved run settings", async () => {
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(
      within(inFlight as HTMLElement).getByRole("button", { name: "Run" }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "run_work_order",
        expect.objectContaining({
          workOrderId: 6,
          model: "qwen2.5-coder:7b",
          repoPath: "/home/op/src/game",
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("launches an adversarial review with the orchestrator's settings", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(
      within(review as HTMLElement).getByRole("button", { name: "Review" }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_review_run",
        expect.objectContaining({
          workOrderId: 4,
          focus: "code",
          provider: "anthropic",
          model: "claude-sonnet-4-5",
          repoPath: "/home/op/src/game",
          allowSameModel: false,
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("launches a test review with focus tests (ADR 0017)", async () => {
    // Same setup as the code-review test: run settings + orchestrator model.
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(
      within(review as HTMLElement).getByRole("button", { name: "Test review" }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_review_run",
        expect.objectContaining({
          workOrderId: 4,
          focus: "tests",
          allowSameModel: false,
        }),
      ),
    );
  });

  it("refuses to review without a configured reviewer model", async () => {
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(
      within(review as HTMLElement).getByRole("button", { name: "Review" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No reviewer model");
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "launch_review_run"),
    ).toBe(false);
  });

  it("refuses to run a work order without run settings", async () => {
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(
      within(inFlight as HTMLElement).getByRole("button", { name: "Run" }),
    );
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No run settings");
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "run_work_order"),
    ).toBe(false);
  });

  it("answers a clarification question", async () => {
    render(<ControlPlane />);
    const input = await screen.findByLabelText("Answer to question 11");
    fireEvent.change(input, { target: { value: "Linux only" } });
    fireEvent.click(screen.getByRole("button", { name: "Answer" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("answer_clarification", {
        blockerId: 11,
        answer: "Linux only",
      }),
    );
  });

  it("decides a pre-PR review gate", async () => {
    defaultRoute({
      blockers: async () => [
        {
          id: 31,
          kind: "review_gate",
          work_order_id: 4,
          run_id: 7,
          detail: "review before landing",
          resolved: false,
        },
      ],
    });
    render(<ControlPlane />);
    const note = await screen.findByLabelText("Review note for gate 31");
    const gateRow = note.closest("li") as HTMLElement;
    fireEvent.change(note, { target: { value: "looks good" } });
    fireEvent.click(within(gateRow).getByRole("button", { name: "Approve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("review_gate_decision", {
        checkpointId: 31,
        approve: true,
        note: "looks good",
      }),
    );
  });

  it("requests changes on a review gate", async () => {
    defaultRoute({
      blockers: async () => [
        {
          id: 32,
          kind: "review_gate",
          work_order_id: 4,
          run_id: 8,
          detail: "review before landing",
          resolved: false,
        },
      ],
    });
    render(<ControlPlane />);
    await screen.findByLabelText("Review note for gate 32");
    fireEvent.click(screen.getByRole("button", { name: "Request changes" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("review_gate_decision", {
        checkpointId: 32,
        approve: false,
        note: null,
      }),
    );
  });

  it("overrides a resource-wait blocker", async () => {
    defaultRoute({
      blockers: async () => [
        {
          id: 21,
          kind: "resource_wait",
          work_order_id: 6,
          run_id: null,
          detail: "work order needs gpu×2",
          resolved: false,
        },
      ],
    });
    render(<ControlPlane />);
    expect(await screen.findByText("work order needs gpu×2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Override" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("override_resource_gate", {
        workOrderId: 6,
      }),
    );
  });

  it("lists blockers and resolves them", async () => {
    render(<ControlPlane />);
    expect(
      await screen.findByText("Should the lexer track line numbers?"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("resolve_blocker", { id: 11 }),
    );
  });

  it("approves a plan that is in review", async () => {
    render(<ControlPlane />);
    expect(await screen.findByText(/Parser pipeline/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("approve_plan", { planId: 5 }),
    );
  });

  it("sends a directive and shows the orchestrator answer", async () => {
    render(<ControlPlane />);
    const input = await screen.findByLabelText("Directive");
    fireEvent.change(input, { target: { value: "decompose the parser" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    const answer = await screen.findByTestId("orchestrator-answer");
    expect(answer.textContent).toContain("decomposed into three work orders");
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("orchestrator_chat", {
        directive: "decompose the parser",
      }),
    );
  });

  it("saves orchestrator settings", async () => {
    render(<ControlPlane />);
    fireEvent.change(await screen.findByLabelText("Orchestrator model"), {
      target: { value: "qwen2.5-coder:7b" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_orchestrator_settings", {
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: null,
        model: "qwen2.5-coder:7b",
      }),
    );
    expect(await screen.findByText("saved")).toBeTruthy();
  });

  it("shows the fleet view with listener url and paired nodes", async () => {
    defaultRoute({
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop-laptop",
            endpoint: "ws://192.168.1.50:8711",
            status: "online",
            node_id: "ab".repeat(32),
            capabilities: JSON.stringify({
              models: ["qwen2.5-coder:7b"],
              capabilities: ["refactor"],
              locality: "same LAN",
            }),
            last_heartbeat_at: "2026-12-23 10:00:00",
            created_at: "2026-12-22 09:00:00",
          },
          connected: true,
          active_runs: 2,
          short_code: "1234-5678",
        },
        {
          node: {
            id: 4,
            kind: "peer",
            label: "studio-desktop",
            endpoint: null,
            status: "paired",
            node_id: "cd".repeat(32),
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
          short_code: null,
        },
      ],
    });
    render(<ControlPlane />);
    const fleet = await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-listener-url").textContent).toBe(
      "ws://127.0.0.1:8710",
    );
    // The verification code shows on paired rows that have an identity.
    expect(screen.getByTestId("fleet-code-3").textContent).toContain(
      "1234-5678",
    );
    expect(screen.queryByTestId("fleet-code-4")).toBeNull();
    expect(fleet.textContent).toContain("workshop-laptop");
    expect(screen.getByTestId("fleet-status-3").textContent).toBe("online");
    expect(screen.getByTestId("fleet-active-3").textContent).toContain(
      "active runs: 2",
    );
    expect(screen.getByTestId("fleet-status-4").textContent).toBe("paired");
    // Advertised capabilities + locality render on the node row.
    const caps = screen.getByTestId("fleet-caps-3").textContent;
    expect(caps).toContain("qwen2.5-coder:7b");
    expect(caps).toContain("refactor");
    expect(caps).toContain("same LAN");
    // An unadvertised node shows no capabilities span at all.
    expect(screen.queryByTestId("fleet-caps-4")).toBeNull();
  });

  it("pairs a node from the fleet form", async () => {
    const nodes: { id: number; label: string; node_id: string | null }[] = [];
    let counter = 0;
    defaultRoute({
      fleet_nodes: async () =>
        nodes.map((n) => ({
          node: {
            id: n.id,
            kind: "peer",
            label: n.label,
            endpoint: null,
            status: "paired",
            node_id: n.node_id,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        })),
      fleet_pair: async (args: any) => {
        counter += 1;
        nodes.push({ id: counter, label: args.label, node_id: args.nodeId });
        return counter;
      },
    });
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("pair-label"), {
      target: { value: "workshop-laptop" },
    });
    fireEvent.change(screen.getByTestId("pair-node-id"), {
      target: { value: "ef".repeat(32) },
    });
    fireEvent.change(screen.getByTestId("pair-endpoint"), {
      target: { value: "ws://192.168.1.50:8711" },
    });
    fireEvent.click(screen.getByTestId("pair-submit"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "workshop-laptop",
        nodeId: "ef".repeat(32),
        endpoint: "ws://192.168.1.50:8711",
      }),
    );
    // The refreshed list shows the newly paired node.
    expect(await screen.findByText("workshop-laptop")).toBeTruthy();
    expect(screen.getByTestId("fleet-msg").textContent).toBe("paired");
  });

  it("pairs a discovered LAN candidate with one click", async () => {
    const id = "ab".repeat(32);
    defaultRoute({
      fleet_discovered: async () => [
        {
          instance: "workshop",
          label: "workshop-laptop",
          node_id: id,
          short_code: "a1b2-c3d4",
          addresses: ["192.168.1.50"],
          port: 0,
        },
      ],
    });
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    // The candidate shows its label, fingerprint hint, and address.
    expect(screen.getByTestId(`fleet-discovered-${id}`).textContent).toContain(
      "workshop-laptop",
    );
    // The pairing code is visible for out-of-band confirmation.
    expect(
      screen.getByTestId(`fleet-discovered-code-${id}`).textContent,
    ).toContain("a1b2-c3d4");
    expect(screen.getByTestId(`fleet-discovered-addr-${id}`).textContent).toContain(
      "192.168.1.50",
    );
    fireEvent.click(screen.getByTestId(`fleet-discover-pair-${id}`));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "workshop-laptop",
        nodeId: id,
        endpoint: "",
      }),
    );
    expect(await screen.findByText("paired workshop-laptop")).toBeTruthy();
  });

  it("marks discovered candidates that are already paired", async () => {
    const id = "cd".repeat(32);
    defaultRoute({
      fleet_discovered: async () => [
        {
          instance: "studio",
          label: "studio-desktop",
          node_id: id,
          short_code: "e5f6-a7b8",
          addresses: [],
          port: 0,
        },
      ],
      fleet_nodes: async () => [
        {
          node: {
            id: 1,
            kind: "peer",
            label: "studio-desktop",
            endpoint: null,
            status: "paired",
            node_id: id,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        },
      ],
    });
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId(`fleet-discovered-${id}`).textContent).toContain(
      "paired",
    );
    expect(screen.queryByTestId(`fleet-discover-pair-${id}`)).toBeNull();
  });

  it("issues a WAN pairing token with a copyable node command", async () => {
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-tokens").textContent).toContain(
      "No active tokens",
    );
    fireEvent.click(screen.getByTestId("issue-pair-token"));
    const token = await screen.findByTestId("pair-token-value-abcd1234ef567890");
    expect(token.textContent).toBe("abcd1234ef567890");
    // The command hint carries the listener URL and the token.
    const cmd = screen.getByTestId("pair-token-cmd-abcd1234ef567890");
    expect(cmd.textContent).toContain("--pair-token abcd1234ef567890");
    expect(cmd.textContent).toContain("--controller ws://127.0.0.1:8710");
    const msg = await screen.findByTestId("fleet-msg");
    await waitFor(() =>
      expect(msg.textContent).toBe("token issued (valid 900s)"),
    );
    expect(invokeMock).toHaveBeenCalledWith("fleet_issue_pair_token");
  });

  it("lists already-active pairing tokens on load", async () => {
    defaultRoute({
      fleet_pair_tokens: async () => [{ token: "deadbeef", expires_in_secs: 42 }],
    });
    render(<ControlPlane />);
    const token = await screen.findByTestId("pair-token-value-deadbeef");
    expect(token.textContent).toBe("deadbeef");
    expect(screen.getByTestId("pair-token-deadbeef").textContent).toContain(
      "42s left",
    );
  });

  it("says so when no nodes are discovered on the LAN", async () => {
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-discovered").textContent).toContain(
      "No nodes discovered",
    );
  });

  it("routes dispatched orders to the fleet", async () => {
    defaultRoute({
      dispatch_fleet: async (args: any) => {
        expect(args.limit).toBe(2);
        return [
          { work_order_id: 6, run_id: 90, node_id: "ab", node_label: "workshop" },
          { work_order_id: 3, run_id: 91, node_id: "ab", node_label: "workshop" },
        ];
      },
    });
    render(<ControlPlane />);
    const input = await screen.findByTestId("fleet-dispatch-count");
    fireEvent.change(input, { target: { value: "2" } });
    fireEvent.click(screen.getByTestId("fleet-dispatch-go"));
    const msg = await screen.findByTestId("fleet-msg");
    await waitFor(() =>
      expect(msg.textContent).toBe("routed 2 order(s) to the fleet"),
    );
    expect(invokeMock).toHaveBeenCalledWith("dispatch_fleet", { limit: 2 });
  });

  it("saves the peer repo path and model", async () => {
    render(<ControlPlane />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("fleet-repo"), {
      target: { value: "/home/builder/game" },
    });
    fireEvent.change(screen.getByTestId("fleet-model"), {
      target: { value: "qwen2.5-coder:7b" },
    });
    fireEvent.click(screen.getByTestId("fleet-settings-save"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_fleet_settings", {
        repo: "/home/builder/game",
        model: "qwen2.5-coder:7b",
      }),
    );
  });

  it("unpairs a node from the fleet list", async () => {
    const nodeId = "ab".repeat(32);
    defaultRoute({
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop-laptop",
            endpoint: null,
            status: "paired",
            node_id: nodeId,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        },
      ],
    });
    render(<ControlPlane />);
    const nodeRow = await screen.findByTestId("fleet-node-3");
    fireEvent.click(within(nodeRow).getByRole("button", { name: "Unpair" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_unpair", { nodeId }),
    );
    expect(screen.getByTestId("fleet-msg").textContent).toBe("unpaired");
  });

  it("restores saved orchestrator settings", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "anthropic",
        base_url: "https://api.anthropic.com",
        api_key: "sk-x",
        model: "claude-sonnet-4-5",
      }),
    });
    render(<ControlPlane />);
    await waitFor(() =>
      expect(
        (screen.getByLabelText("Orchestrator model") as HTMLInputElement).value,
      ).toBe("claude-sonnet-4-5"),
    );
    expect(
      (screen.getByLabelText("Orchestrator provider") as HTMLSelectElement).value,
    ).toBe("anthropic");
  });
});

describe("App tabs", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    defaultRoute();
  });
  afterEach(cleanup);

  it("switches to the control plane", async () => {
    render(<App />);
    expect(screen.getByRole("heading", { name: /run console/i })).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "Control plane" }));
    expect(
      await screen.findByRole("heading", { name: /control plane/i }),
    ).toBeTruthy();
    await screen.findByTestId("board");
  });
});