// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import CoverageChecklist from "./CoverageChecklist";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("CoverageChecklist", () => {
  it("lists all nine dimensions, unsettled ones open", async () => {
    render(<CoverageChecklist refreshKey={0} />);
    const summary = await screen.findByTestId("coverage-summary");
    await screen.findByTestId("coverage-purpose");
    expect(summary.textContent).toContain("0/9");

    // Every canonical dimension renders, open by default.
    for (const dim of [
      "purpose",
      "users",
      "capabilities",
      "domain_data",
      "integrations",
      "platform_constraints",
      "non_functional",
      "risks",
      "out_of_scope",
    ]) {
      const item = screen.getByTestId(`coverage-${dim}`);
      expect(item.getAttribute("data-status")).toBe("open");
      expect(item.querySelector(".coverage-icon")?.textContent).toBe("○");
    }
  });

  it("counts covered and skipped as settled, and shows the summary line", async () => {
    defaultRoute({
      setup_coverage: async () => [
        {
          id: 1,
          project_id: 1,
          dimension: "purpose",
          status: "covered",
          summary: "a 2D game engine with ECS",
          updated_at: "2027-01-01 00:00:00",
        },
        {
          id: 2,
          project_id: 1,
          dimension: "users",
          status: "skipped",
          summary: "single-operator tool",
          updated_at: "2027-01-01 00:00:00",
        },
      ],
    });
    render(<CoverageChecklist refreshKey={0} />);
    const summary = await screen.findByTestId("coverage-summary");
    await screen.findByTestId("coverage-purpose");
    expect(summary.textContent).toContain("2/9");

    const purpose = screen.getByTestId("coverage-purpose");
    expect(purpose.getAttribute("data-status")).toBe("covered");
    expect(purpose.textContent).toContain("a 2D game engine with ECS");

    const users = screen.getByTestId("coverage-users");
    expect(users.getAttribute("data-status")).toBe("skipped");
    expect(users.querySelector(".coverage-icon")?.textContent).toBe("–");

    // An unrecorded dimension stays open.
    expect(
      screen.getByTestId("coverage-risks").getAttribute("data-status"),
    ).toBe("open");
  });

  it("re-reads when the refresh key changes", async () => {
    let calls = 0;
    defaultRoute({
      setup_coverage: async () => {
        calls += 1;
        return calls === 1
          ? []
          : [
              {
                id: 1,
                project_id: 1,
                dimension: "risks",
                status: "covered",
                summary: "build times",
                updated_at: "2027-01-01 00:00:00",
              },
            ];
      },
    });
    const { rerender } = render(<CoverageChecklist refreshKey={0} />);
    await screen.findByTestId("coverage-risks");
    rerender(<CoverageChecklist refreshKey={1} />);
    await screen.findByTestId("coverage-summary");
    // The second read landed: the risk is now covered.
    await new Promise((r) => setTimeout(r, 0));
    expect(
      screen.getByTestId("coverage-risks").getAttribute("data-status"),
    ).toBe("covered");
  });
});