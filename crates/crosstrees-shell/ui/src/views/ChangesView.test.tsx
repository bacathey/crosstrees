// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock, order, pullRequest } from "../testHelpers";
import { RightPanelHost } from "../components/RightPanel";
import ChangesView from "./ChangesView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("ChangesView", () => {
  it("lists only in-flight work orders (dispatched, running, review)", async () => {
    render(<ChangesView />);
    const list = await screen.findByTestId("changes-list");
    // ORDERS: done(1) running(2) approved(3) review(4) dispatched(6).
    expect(list.textContent).toContain("build the lexer");
    expect(list.textContent).toContain("polish the docs");
    expect(list.textContent).toContain("wire up the REPL");
    expect(list.textContent).not.toContain("scaffold the parser");
    expect(list.textContent).not.toContain("write the grammar tests");
  });

  it("fetches the latest implement diff on demand", async () => {
    render(
      <RightPanelHost>
        <ChangesView />
      </RightPanelHost>,
    );
    await screen.findByTestId("changes-list");
    fireEvent.click(screen.getAllByText("show diff")[0]);
    const pre = await screen.findByTestId("change-2-diff");
    expect(pre.textContent).toContain("+changed");
    const call = invokeMock.mock.calls.find(([cmd]) => cmd === "latest_run_diff");
    expect(call?.[1]).toEqual({ workOrderId: 2 });
  });

  it("hides the docked diff with its toggle", async () => {
    render(
      <RightPanelHost>
        <ChangesView />
      </RightPanelHost>,
    );
    await screen.findByTestId("changes-list");
    fireEvent.click(screen.getAllByText("show diff")[0]);
    await screen.findByTestId("change-2-diff");
    // The docked panel is minimized from the card's own toggle…
    fireEvent.click(screen.getAllByText("hide diff")[0]);
    // …the diff is gone and the card offers to show it again.
    expect(screen.queryByTestId("change-2-diff")).toBeNull();
    expect(screen.getAllByText("show diff").length).toBeGreaterThan(0);
  });

  it("shows an honest note when the run's workspace is gone", async () => {
    defaultRoute({
      latest_run_diff: async () => {
        throw new Error(
          "no live run 9 — the run's live workspace is gone (it may predate this app session)",
        );
      },
    });
    render(
      <RightPanelHost>
        <ChangesView />
      </RightPanelHost>,
    );
    await screen.findByTestId("changes-list");
    fireEvent.click(screen.getAllByText("show diff")[0]);
    await waitFor(() =>
      expect(screen.getByTestId("change-2-unavailable")).toBeTruthy(),
    );
  });

  it("says so when nothing is in flight", async () => {
    defaultRoute({
      board: async () => [order(1, "scaffold the parser", "done")],
    });
    render(<ChangesView />);
    expect(
      await screen.findByText(/no work in flight/i),
    ).toBeTruthy();
  });

  it("lists open pull requests with merge and close actions", async () => {
    defaultRoute({
      pull_requests: async () => [
        pullRequest(
          1,
          "land the lexer",
          "crosstrees/run-9",
          "crosstrees/feature-2",
        ),
      ],
    });
    render(<ChangesView />);
    const list = await screen.findByTestId("pr-list");
    expect(list.textContent).toContain("land the lexer");
    expect(screen.getByTestId("pr-1-branches").textContent).toContain(
      "crosstrees/run-9 \u2192 crosstrees/feature-2",
    );
    fireEvent.click(screen.getByTestId("pr-1-merge"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("merge_pull_request", { id: 1 }),
    );
  });

  it("surfaces a merge conflict and keeps the PR open", async () => {
    defaultRoute({
      pull_requests: async () => [
        pullRequest(
          1,
          "land the lexer",
          "crosstrees/run-9",
          "crosstrees/feature-2",
        ),
      ],
      merge_pull_request: async () => {
        throw new Error(
          "merge conflict: crosstrees/feature-2 vs crosstrees/run-9",
        );
      },
    });
    render(<ChangesView />);
    await screen.findByTestId("pr-list");
    fireEvent.click(screen.getByTestId("pr-1-merge"));
    await waitFor(() =>
      expect(screen.getByTestId("pr-error").textContent).toContain(
        "conflict",
      ),
    );
    // The PR stayed open (still listed) and was never closed.
    expect(screen.getByTestId("pr-list").textContent).toContain(
      "land the lexer",
    );
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "close_pull_request"),
    ).toBe(false);
  });

  it("closing a PR refreshes it out of the open list", async () => {
    let closed = false;
    defaultRoute({
      pull_requests: async () =>
        closed
          ? []
          : [
              pullRequest(
                1,
                "land the lexer",
                "crosstrees/run-9",
                "crosstrees/feature-2",
              ),
            ],
      close_pull_request: async () => {
        closed = true;
      },
    });
    render(<ChangesView />);
    await screen.findByTestId("pr-list");
    fireEvent.click(screen.getByTestId("pr-1-close"));
    await waitFor(() =>
      expect(
        screen.queryByTestId("pr-list"),
      ).toBeNull(),
    );
    expect(screen.getByText(/no open pull requests/i)).toBeTruthy();
  });

  it("shows landed history under a collapsible summary", async () => {
    defaultRoute({
      pull_requests: async () => [
        pullRequest(
          1,
          "land the lexer",
          "crosstrees/run-9",
          "crosstrees/feature-2",
          "merged",
        ),
      ],
    });
    render(<ChangesView />);
    const history = await screen.findByTestId("pr-history");
    expect(history.textContent).toContain("land the lexer");
    expect(history.textContent).toContain("c0ffee1");
  });

  it("reports branch-policy compliance (ADR 0025)", async () => {
    defaultRoute({
      branch_policy_report: async () => ({
        trunk: "main",
        merges_checked: 2,
        violations: [],
        compliant: true,
      }),
    });
    render(<ChangesView />);
    const ok = await screen.findByTestId("policy-compliant");
    expect(ok.textContent).toContain("2 trunk merges traceable to a PR");
    expect(screen.queryByTestId("policy-violations")).toBeNull();
  });

  it("surfaces trunk merges that did not arrive via a PR", async () => {
    defaultRoute({
      branch_policy_report: async () => ({
        trunk: "main",
        merges_checked: 3,
        violations: [
          {
            commit: "deadbeefcafe1234567890abcdef1234567890ab",
            subject: "Merge branch 'scratch'",
          },
        ],
        compliant: false,
      }),
    });
    render(<ChangesView />);
    const alert = await screen.findByTestId("policy-violations");
    expect(alert.textContent).toContain("1 of 3 trunk merges");
    const list = screen.getByTestId("policy-violation-list");
    expect(list.textContent).toContain("deadbee");
    expect(list.textContent).toContain("Merge branch 'scratch'");
  });

  it("shows an honest gap when no branch-policy report exists yet", async () => {
    defaultRoute({
      branch_policy_report: async () => {
        throw new Error("no repo path recorded — start a run first");
      },
    });
    render(<ChangesView />);
    expect(await screen.findByTestId("policy-unavailable")).toBeTruthy();
    expect(screen.queryByTestId("policy-compliant")).toBeNull();
  });

  it("lists the PR/sync/merge audit trail", async () => {
    defaultRoute({
      pr_audit_trail: async () => [
        {
          id: 3,
          at: "2026-01-02T00:00:00Z",
          actor: "operator",
          kind: "pr_merged",
          payload: JSON.stringify({
            pull_request_id: 1,
            source: "crosstrees/feature-2",
            target: "main",
            commit: "c0ffee1234567890abcdef1234567890abcdef12",
          }),
        },
        {
          id: 1,
          at: "2026-01-01T00:00:00Z",
          actor: "system",
          kind: "pr_opened",
          payload: JSON.stringify({
            pull_request_id: 1,
            source: "crosstrees/run-9",
            target: "crosstrees/feature-2",
          }),
        },
      ],
    });
    render(<ChangesView />);
    const trail = await screen.findByTestId("pr-trail");
    expect(trail.textContent).toContain("PR / sync / merge history (2)");
    const merged = screen.getByTestId("trail-3");
    expect(merged.textContent).toContain("PR merged");
    expect(merged.textContent).toContain("PR #1");
    expect(merged.textContent).toContain("crosstrees/feature-2 \u2192 main");
    expect(merged.textContent).toContain("c0ffee1");
    const opened = screen.getByTestId("trail-1");
    expect(opened.textContent).toContain("PR opened");
    // The trail requests a bounded number of entries.
    expect(invokeMock).toHaveBeenCalledWith("pr_audit_trail", { limit: 10 });
  });
});