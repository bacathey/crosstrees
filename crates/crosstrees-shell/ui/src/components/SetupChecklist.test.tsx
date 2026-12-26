// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import SetupChecklist, { type SetupStep } from "./SetupChecklist";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("SetupChecklist", () => {
  it("shows the active-step arrow on the left and never a check beside it", async () => {
    render(
      <SetupChecklist
        currentStep="coordinator-model"
        completedSteps={new Set<SetupStep>(["coordinator-model"])}
      />,
    );
    const current = await screen.findByTestId("checklist-coordinator-model");
    await waitFor(() =>
      expect(current.querySelector(".step-icon")?.textContent).toBe("▶"),
    );
    // Completion is shown on the right edge, away from the arrow.
    const check = current.querySelector(".step-check");
    expect(check?.textContent).toBe("✓");
    expect(current.classList.contains("current")).toBe(true);
  });

  it("marks completed steps with a right-side check and pending ones with an open circle", async () => {
    render(
      <SetupChecklist
        currentStep="grilling"
        completedSteps={new Set<SetupStep>(["coordinator-model", "work-model"])}
      />,
    );
    const coordinator = await screen.findByTestId("checklist-coordinator-model");
    await waitFor(() =>
      expect(coordinator.querySelector(".step-check")?.textContent).toBe("✓"),
    );
    expect(coordinator.querySelector(".step-icon")?.textContent).toBe("○");

    const grilling = screen.getByTestId("checklist-grilling");
    expect(grilling.querySelector(".step-check")).toBeNull();
    expect(grilling.querySelector(".step-icon")?.textContent).toBe("▶");
  });

  it("includes the work-plan build-out step after grilling", async () => {
    render(
      <SetupChecklist
        currentStep="work-plan"
        completedSteps={new Set<SetupStep>(["grilling"])}
      />,
    );
    const workPlan = await screen.findByTestId("checklist-work-plan");
    expect(workPlan.textContent).toContain("Build work plan");
    expect(workPlan.querySelector(".step-icon")?.textContent).toBe("▶");
  });
});