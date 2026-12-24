// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import PlanView from "./PlanView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("PlanView", () => {
  it("lists plans and reads a plan body on demand", async () => {
    render(<PlanView />);
    expect(await screen.findByTestId("plan-5")).toBeTruthy();
    // The body is fetched only once the operator opens it.
    expect(screen.queryByTestId("plan-body-5")).toBeNull();
    fireEvent.click(
      within(screen.getByTestId("plan-5")).getByRole("button", { name: "read" }),
    );
    await screen.findByTestId("plan-body-5");
    await waitFor(() =>
      expect(screen.getByTestId("plan-body-5").textContent).toBe("the plan body"),
    );
    expect(invokeMock).toHaveBeenCalledWith("plan_body", { planId: 5 });
  });

  it("says so when there are no plans", async () => {
    defaultRoute({ plans: async () => [] });
    render(<PlanView />);
    expect(await screen.findByText("No plans yet.")).toBeTruthy();
  });
});