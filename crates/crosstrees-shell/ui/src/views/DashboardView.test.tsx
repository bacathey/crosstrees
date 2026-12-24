// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import DashboardView from "./DashboardView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("DashboardView", () => {
  it("shows the pipeline with derived milestone progress (ADR 0008)", async () => {
    defaultRoute({
      milestones: async () => [
        {
          id: 1,
          plan_id: 5,
          title: "M1: parser",
          body: "",
          total_orders: 2,
          done_orders: 1,
          done: false,
        },
      ],
    });
    render(<DashboardView onNavigate={() => {}} />);
    const pipeline = await screen.findByTestId("pipeline");
    expect(pipeline.textContent).toContain("M1: parser");
    expect(pipeline.textContent).toContain("1/2 orders done");
  });

  it("shows in-flight work and routes to the Changes view", async () => {
    const navigate = vi.fn();
    render(<DashboardView onNavigate={navigate} />);
    // The default fixtures carry three in-flight orders (running, review, dispatched).
    const strip = await screen.findByTestId("in-flight");
    expect(strip.textContent).toContain("3 in flight");
    fireEvent.click(within(strip).getByRole("button", { name: "View changes" }));
    expect(navigate).toHaveBeenCalledWith("changes");
  });

  it("routes pending decisions to the coordinator", async () => {
    const navigate = vi.fn();
    render(<DashboardView onNavigate={navigate} />);
    // The default fixtures carry an open blocker and an in-review plan.
    const attention = await screen.findByTestId("decisions-attention");
    expect(attention.textContent).toContain("waiting on you");
    fireEvent.click(
      within(attention).getByRole("button", { name: "Open Coordinator" }),
    );
    expect(navigate).toHaveBeenCalledWith("coordinator");
  });

  it("renders the delivery reckoning with risk signals and effort", async () => {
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
        workers: [],
        risk: "high",
        risk_signals: [
          "oldest blocker open 30h",
          "2 open blocker(s)",
          "run failure rate 50% (1 of 2)",
        ],
      }),
    });
    render(<DashboardView onNavigate={() => {}} />);
    const delivery = await screen.findByTestId("delivery");
    expect(delivery.textContent).toContain("risk: high");
    expect(delivery.textContent).toContain("3 open / 1 done orders");
    const signals = screen.getByTestId("risk-signals");
    expect(signals.textContent).toContain("oldest blocker open 30h");
    // The effort reckoning juxtaposes outstanding estimates with actuals.
    const effort = screen.getByTestId("effort-reckoning");
    expect(effort.textContent).toContain("14.5h estimated");
    expect(effort.textContent).toContain("1 unestimated");
    expect(effort.textContent).toContain("2.3h actual run time");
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
    render(<DashboardView onNavigate={() => {}} />);
    const chart = await screen.findByTestId("burn-down");
    expect(chart.querySelector("svg")).not.toBeNull();
    expect(chart.textContent).toContain("5.0h → 3.0h");
    expect(chart.textContent).toContain(
      "1 unestimated open order(s) not charted",
    );
  });

  it("saves trigger settings for the trigger bus", async () => {
    render(<DashboardView onNavigate={() => {}} />);
    await screen.findByTestId("delivery");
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
    expect((await screen.findByRole("status")).textContent).toContain("saved");
  });
});