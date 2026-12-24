// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import StatsView from "./StatsView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("StatsView", () => {
  it("renders the delivery reckoning with per-worker stats", async () => {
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
        workers: [{ name: "rusty", dispatched: 2, closed: 1, failed: 1 }],
        risk: "high",
        risk_signals: ["oldest blocker open 30h"],
      }),
    });
    render(<StatsView />);
    const delivery = await screen.findByTestId("delivery");
    expect(delivery.textContent).toContain("risk: high");
    expect(delivery.textContent).toContain("rusty");
    // The per-worker delivery table lays out name + dispatched/closed/failed.
    const table = delivery.querySelector("table");
    expect(table).not.toBeNull();
    const row = table?.querySelector("tbody tr");
    const cells = Array.from(row?.querySelectorAll("td") ?? []).map((td) =>
      td.textContent,
    );
    expect(cells).toEqual(["rusty", "2", "1", "1"]);
  });

  it("omits the worker table when no worker has dispatched", async () => {
    // The default delivery fixture has an empty worker list.
    render(<StatsView />);
    const delivery = await screen.findByTestId("delivery");
    expect(delivery.querySelector("table")).toBeNull();
  });
});