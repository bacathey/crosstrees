// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import type { DefectRow } from "../api";
import CoordinatorView from "./CoordinatorView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("CoordinatorView", () => {
  it("answers a clarification question", async () => {
    render(<CoordinatorView />);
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
    render(<CoordinatorView />);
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
    render(<CoordinatorView />);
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

  it("decides a design-review gate", async () => {
    defaultRoute({
      blockers: async () => [
        {
          id: 41,
          kind: "design_review",
          work_order_id: 9,
          run_id: null,
          detail: "design review required before work starts",
          resolved: false,
        },
      ],
    });
    render(<CoordinatorView />);
    const note = await screen.findByLabelText("Design note for gate 41");
    const gateRow = note.closest("li") as HTMLElement;
    fireEvent.change(note, { target: { value: "sound design" } });
    fireEvent.click(within(gateRow).getByRole("button", { name: "Approve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("review_gate_decision", {
        checkpointId: 41,
        approve: true,
        note: "sound design",
      }),
    );
  });

  it("overrides a design-review gate", async () => {
    defaultRoute({
      blockers: async () => [
        {
          id: 42,
          kind: "design_review",
          work_order_id: 9,
          run_id: null,
          detail: "design review required before work starts",
          resolved: false,
        },
      ],
    });
    render(<CoordinatorView />);
    await screen.findByLabelText("Design note for gate 42");
    fireEvent.click(screen.getByRole("button", { name: "Override" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("override_design_gate", {
        workOrderId: 9,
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
    render(<CoordinatorView />);
    expect(await screen.findByText("work order needs gpu×2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Override" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("override_resource_gate", {
        workOrderId: 6,
      }),
    );
  });

  it("lists blockers and resolves them", async () => {
    render(<CoordinatorView />);
    expect(
      await screen.findByText("Should the lexer track line numbers?"),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Resolve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("resolve_blocker", { id: 11 }),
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
    render(<CoordinatorView />);
    const list = await screen.findByTestId("defects");
    expect(list.textContent).toContain("test gaps on #4");
    expect(list.textContent).toContain("rework order #9");

    fireEvent.click(within(screen.getByTestId("defect-21")).getByRole("button", { name: "Triage" }));
    await waitFor(() => expect(triaged).toEqual(["21:triage"]));

    fireEvent.click(within(screen.getByTestId("defect-22")).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(defects[1].status).toBe("resolved"));
  });

  it("approves a plan that is in review", async () => {
    render(<CoordinatorView />);
    expect(await screen.findByTestId("pending-plan-5")).toBeTruthy();
    fireEvent.click(within(screen.getByTestId("pending-plan-5")).getByRole("button", { name: "Approve" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("approve_plan", { planId: 5 }),
    );
  });

  it("says so when nothing waits on the operator", async () => {
    defaultRoute({
      blockers: async () => [],
      defects: async () => [],
      plans: async () => [],
    });
    render(<CoordinatorView />);
    expect(await screen.findByText("Nothing waiting on you.")).toBeTruthy();
  });

  it("sends a directive and shows the coordinator answer", async () => {
    render(<CoordinatorView />);
    const input = await screen.findByLabelText("Directive");
    fireEvent.change(input, { target: { value: "decompose the parser" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    const answer = await screen.findByTestId("orchestrator-answer");
    expect(answer.textContent).toContain("decomposed into three work orders");
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("orchestrator_chat", {
        directive: "decompose the parser",
        phase: null,
      }),
    );
  });

  it("saves coordinator settings", async () => {
    render(<CoordinatorView />);
    fireEvent.change(await screen.findByLabelText("Orchestrator model"), {
      target: { value: "qwen2.5-coder:7b" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save settings" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_orchestrator_settings", {
        provider: "openai",
        baseUrl: "http://127.0.0.1:8931/v1",
        apiKey: null,
        model: "qwen2.5-coder:7b",
        modelPath: null,
      }),
    );
    expect(await screen.findByText("saved")).toBeTruthy();
  });

  it("restores saved coordinator settings", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "anthropic",
        base_url: "https://api.anthropic.com",
        api_key: "sk-x",
        model: "claude-sonnet-4-5",
      }),
    });
    render(<CoordinatorView />);
    await waitFor(() =>
      expect(
        (screen.getByLabelText("Orchestrator model") as HTMLInputElement).value,
      ).toBe("claude-sonnet-4-5"),
    );
    expect(
      (screen.getByLabelText("Orchestrator provider") as HTMLSelectElement).value,
    ).toBe("anthropic");
  });

  // Command execution levels (ADR 0028).

  it("shows the execution level selector at the project's saved level", async () => {
    defaultRoute({ execution_level: async () => "agent_review" });
    render(<CoordinatorView />);
    const agent = (await screen.findByLabelText("Review with agent")) as HTMLInputElement;
    await waitFor(() => expect(agent.checked).toBe(true));
  });

  it("changes the command execution level", async () => {
    render(<CoordinatorView />);
    const allow = await screen.findByLabelText("Allow all");
    fireEvent.click(allow);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_execution_level", { level: "allow_all" }),
    );
    expect(await screen.findByText("saved")).toBeTruthy();
  });
});
