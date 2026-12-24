// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock, order } from "../testHelpers";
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
    render(<ChangesView />);
    await screen.findByTestId("changes-list");
    fireEvent.click(screen.getAllByText("show diff")[0]);
    const pre = await screen.findByTestId("change-2-diff");
    expect(pre.textContent).toContain("+changed");
    const call = invokeMock.mock.calls.find(([cmd]) => cmd === "latest_run_diff");
    expect(call?.[1]).toEqual({ workOrderId: 2 });
  });

  it("shows an honest note when the run's workspace is gone", async () => {
    defaultRoute({
      latest_run_diff: async () => {
        throw new Error(
          "no live run 9 — the run's live workspace is gone (it may predate this app session)",
        );
      },
    });
    render(<ChangesView />);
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
});