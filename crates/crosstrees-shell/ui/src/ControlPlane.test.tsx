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
import type { BlockerRow, PlanRow, WorkOrderDetail } from "./api";

function order(id: number, title: string, status: string): WorkOrderDetail {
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
  };
}

const ORDERS: WorkOrderDetail[] = [
  order(1, "scaffold the parser", "done"),
  order(2, "build the lexer", "running"),
  order(3, "write the grammar tests", "approved"),
  order(4, "polish the docs", "review"),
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
    get_orchestrator_settings: async () => null,
    resolve_blocker: async () => null,
    approve_plan: async () => null,
    dispatch_ready: async () => [],
    close_work_order: async () => null,
    set_orchestrator_settings: async () => null,
    orchestrator_chat: async () => "decomposed into three work orders",
    ...overrides,
  });
}

describe("ControlPlane", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    defaultRoute();
  });
  afterEach(cleanup);

  it("renders the kanban board grouped by lifecycle", async () => {
    render(<ControlPlane />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    expect(inFlight?.textContent).toContain("build the lexer");
    const ready = board.querySelector('[data-column="Ready"]');
    expect(ready?.textContent).toContain("write the grammar tests");
    const closed = board.querySelector('[data-column="Closed"]');
    expect(closed?.textContent).toContain("scaffold the parser");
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