// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock, order } from "../../testHelpers";
import { resetSetupChat } from "../../setupChat";
import WorkPlanSetup from "./WorkPlanSetup";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  resetSetupChat();
  defaultRoute();
});
afterEach(cleanup);

// This step needs a configured coordinator model to leave the error state.
const CONFIGURED = {
  get_orchestrator_settings: async () => ({
    provider: "openai",
    base_url: "http://localhost:11434/v1",
    api_key: null,
    model: "test-model",
  }),
};

describe("WorkPlanSetup", () => {
  it("summarizes the latest plan, its milestones and order stats", async () => {
    defaultRoute({
      ...CONFIGURED,
      // Defaults: plans → PLANS (id 5, "Parser pipeline", in_review),
      // board → ORDERS (5 orders, one estimated at 6h).
      milestones: async () => [
        {
          id: 9,
          plan_id: 5,
          title: "Phase 1: foundations",
          body: "",
          total_orders: 3,
          done_orders: 1,
          done: false,
        },
      ],
    });
    render(<WorkPlanSetup onComplete={() => {}} />);
    expect((await screen.findByTestId("workplan-status")).textContent).toContain(
      "Parser pipeline",
    );
    expect(screen.getByTestId("workplan-phases").textContent).toContain(
      "Phase 1: foundations — 1/3 done",
    );
    expect(screen.getByTestId("workplan-stats").textContent).toContain(
      "5 work orders",
    );
    expect(screen.getByTestId("workplan-stats").textContent).toContain(
      "6 estimated hours",
    );
    expect(screen.getByTestId("workplan-stats").textContent).toContain("4 unestimated");
  });

  it("sends chat directives and refreshes the plan state afterwards", async () => {
    defaultRoute({
      ...CONFIGURED,
      plans: async () => [],
      orchestrator_chat: async () => "decomposed into three work orders",
    });
    render(<WorkPlanSetup onComplete={() => {}} />);
    // No plan yet: the empty note shows and completion is impossible.
    expect(await screen.findByTestId("workplan-empty")).toBeTruthy();
    fireEvent.change(screen.getByTestId("workplan-chat-input"), {
      target: { value: "prioritize the parser first" },
    });
    fireEvent.click(screen.getByTestId("workplan-chat-send"));
    expect(await screen.findByText(/decomposed into three work orders/)).toBeTruthy();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("orchestrator_chat", {
        directive: "prioritize the parser first",
        phase: "work-plan",
      }),
    );
    // The refresh after the reply re-reads the (still empty) plan list.
    await waitFor(() => {
      const plansCalls = invokeMock.mock.calls.filter((c) => c[0] === "plans").length;
      expect(plansCalls).toBeGreaterThanOrEqual(2);
    });
    expect(screen.getByTestId("workplan-empty")).toBeTruthy();
    expect((screen.getByTestId("workplan-complete") as HTMLButtonElement).disabled).toBe(
      true,
    );
  });

  it("shows the coverage checklist and re-reads it after each exchange", async () => {
    let coveredPurpose = false;
    defaultRoute({
      ...CONFIGURED,
      plans: async () => [],
      orchestrator_chat: async () => "noted",
      setup_coverage: async () =>
        coveredPurpose
          ? [
              {
                project_id: 1,
                dimension: "purpose",
                status: "covered",
                summary: "a game engine",
              },
            ]
          : [],
    });
    render(<WorkPlanSetup onComplete={() => {}} />);
    // The checklist is on the work-plan step too: gaps the grilling left
    // open stay visible while the coordinator decomposes the work.
    expect(await screen.findByTestId("coverage-checklist")).toBeTruthy();
    expect(screen.getByTestId("coverage-summary").textContent).toContain("0/9");
    // An exchange re-reads it: whatever the coordinator recorded during
    // the build-out shows up without a reload.
    coveredPurpose = true;
    fireEvent.change(screen.getByTestId("workplan-chat-input"), {
      target: { value: "what about the renderer?" },
    });
    fireEvent.click(screen.getByTestId("workplan-chat-send"));
    await waitFor(() =>
      expect(screen.getByTestId("coverage-summary").textContent).toContain("1/9"),
    );
    expect(screen.getByTestId("coverage-purpose").getAttribute("data-status")).toBe(
      "covered",
    );
  });

  it("offers to approve a plan that is in review", async () => {
    defaultRoute(CONFIGURED);
    render(<WorkPlanSetup onComplete={() => {}} />);
    const approve = await screen.findByTestId("workplan-approve");
    fireEvent.click(approve);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("approve_plan", { planId: 5 }),
    );
  });

  it("enables completion only once a plan exists alongside phases or orders", async () => {
    let hasContent = false;
    const onComplete = vi.fn();
    defaultRoute({
      ...CONFIGURED,
      plans: async () =>
        hasContent ? [{ id: 5, project_id: 1, title: "Parser pipeline", status: "draft" }] : [],
      board: async () => (hasContent ? [order(1, "scaffold the parser", "todo", 4, "high")] : []),
      milestones: async () => [],
    });
    render(<WorkPlanSetup onComplete={onComplete} />);
    // Empty project: nothing to complete.
    await screen.findByTestId("workplan-empty");
    expect((screen.getByTestId("workplan-complete") as HTMLButtonElement).disabled).toBe(
      true,
    );
    hasContent = true;
    // Re-mount with content: plan + work orders → the operator may finish.
    cleanup();
    defaultRoute({
      ...CONFIGURED,
      plans: async () => [{ id: 5, project_id: 1, title: "Parser pipeline", status: "draft" }],
      board: async () => [order(1, "scaffold the parser", "todo", 4, "high")],
      milestones: async () => [],
    });
    render(<WorkPlanSetup onComplete={onComplete} />);
    await screen.findByTestId("workplan-status");
    await waitFor(() =>
      expect((screen.getByTestId("workplan-complete") as HTMLButtonElement).disabled).toBe(
        false,
      ),
    );
    fireEvent.click(screen.getByTestId("workplan-complete"));
    expect(onComplete).toHaveBeenCalled();
  });
});