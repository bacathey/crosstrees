// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "./testHelpers";
import NotificationBell from "./NotificationBell";

const NOTIFS = [
  {
    id: 1,
    kind: "clarification",
    detail: "Worker asks: which storage backend should we use?",
    work_order_id: 6,
    run_id: 9,
    source_kind: "blocker",
    source_id: 3,
    delivered: false,
  },
  {
    id: 2,
    kind: "plan_approval",
    detail: "Plan 'auth rewrite' awaits approval",
    work_order_id: null,
    run_id: null,
    source_kind: "plan",
    source_id: 2,
    delivered: false,
  },
];

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("NotificationBell", () => {
  it("shows no badge when the pending feed is empty", async () => {
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    const bell = await screen.findByTestId("notif-bell");
    expect(bell.getAttribute("aria-label")).toBe("No pending notifications");
    expect(screen.queryByTestId("notif-count")).toBeNull();
  });

  it("shows the pending count and lists the events on click", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    const count = await screen.findByTestId("notif-count");
    expect(count.textContent).toBe("2");
    fireEvent.click(screen.getByTestId("notif-bell"));
    const panel = await screen.findByTestId("notif-panel");
    expect(panel.textContent).toContain("Clarification needed");
    expect(panel.textContent).toContain("Plan awaiting approval");
    // The detail text is visible for the operator (the away-from-keyboard feed).
    expect(panel.textContent).toContain("which storage backend");
  });

  it("jumps to a linked work order and closes the panel", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    const opened: number[] = [];
    render(<NotificationBell onOpenWorkOrder={(id) => opened.push(id)} />);
    await screen.findByTestId("notif-count");
    fireEvent.click(screen.getByTestId("notif-bell"));
    fireEvent.click(await screen.findByTestId("notif-open-1"));
    await waitFor(() => expect(opened).toEqual([6]));
    expect(screen.queryByTestId("notif-panel")).toBeNull();
  });

  it("the right-hand column minimizes with its close button", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-count");
    fireEvent.click(screen.getByTestId("notif-bell"));
    expect(await screen.findByTestId("notif-panel")).toBeTruthy();
    fireEvent.click(screen.getByTestId("notif-close"));
    expect(screen.queryByTestId("notif-panel")).toBeNull();
    // The bell reopens the column.
    fireEvent.click(screen.getByTestId("notif-bell"));
    expect(await screen.findByTestId("notif-panel")).toBeTruthy();
  });

  // Command approvals (ADR 0028) are decided from the notifications panel.

  it("approves and denies command approvals inline", async () => {
    defaultRoute({
      pending_notifications: async () => [
        {
          id: 7,
          kind: "command_approval",
          detail: "Command approval required: rm -rf build",
          work_order_id: 6,
          run_id: 9,
          source_kind: "command_approval",
          source_id: 42,
          delivered: false,
        },
      ],
    });
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-count");
    fireEvent.click(screen.getByTestId("notif-bell"));
    const panel = await screen.findByTestId("notif-panel");
    expect(panel.textContent).toContain("rm -rf build");
    fireEvent.click(screen.getByTestId("notif-approve-7"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("resolve_command_approval", {
        approvalId: 42,
        approve: true,
      }),
    );
    fireEvent.click(screen.getByTestId("notif-deny-7"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("resolve_command_approval", {
        approvalId: 42,
        approve: false,
      }),
    );
  });

  it("leaves non-approval notifications without decision buttons", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-count");
    fireEvent.click(screen.getByTestId("notif-bell"));
    await screen.findByTestId("notif-panel");
    expect(screen.queryByTestId("notif-approve-1")).toBeNull();
    expect(screen.queryByTestId("notif-deny-2")).toBeNull();
  });

  it("keeps the last known feed when polling fails", async () => {
    let calls = 0;
    defaultRoute({
      pending_notifications: async () => {
        calls += 1;
        if (calls === 1) return NOTIFS;
        throw new Error("db hiccup");
      },
    });
    render(<NotificationBell onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-count");
    // A failing tick keeps the previous feed instead of blanking the UI.
    expect(screen.getByTestId("notif-count").textContent).toBe("2");
  });
});