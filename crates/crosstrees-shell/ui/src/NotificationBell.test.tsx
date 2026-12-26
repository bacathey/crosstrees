// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "./testHelpers";
import {
  NotificationBell,
  NotificationFeed,
  usePendingNotifications,
} from "./NotificationBell";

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

// Mirrors how the app composes the pieces: the hook polls, the bell carries
// the count, and the feed (docked in the right panel) lists the events.
function Harness({ onOpenWorkOrder }: { onOpenWorkOrder: (id: number) => void }) {
  const n = usePendingNotifications();
  return (
    <>
      <NotificationBell count={n.items.length} onToggle={() => {}} />
      <NotificationFeed
        items={n.items}
        onApproval={(row, approve) => void n.resolveApproval(row, approve)}
        onOpenWorkOrder={onOpenWorkOrder}
        desktop={n.desktop}
        onDesktopChange={() => {}}
      />
    </>
  );
}

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("NotificationBell", () => {
  it("shows no badge when there is nothing pending", () => {
    render(<NotificationBell count={0} onToggle={() => {}} />);
    const bell = screen.getByTestId("notif-bell");
    expect(bell.getAttribute("aria-label")).toBe("No pending notifications");
    expect(screen.queryByTestId("notif-count")).toBeNull();
  });

  it("carries the pending count on the badge", () => {
    render(<NotificationBell count={2} onToggle={() => {}} />);
    const bell = screen.getByTestId("notif-bell");
    expect(bell.getAttribute("aria-label")).toBe("2 pending notifications");
    expect(screen.getByTestId("notif-count").textContent).toBe("2");
  });

  it("the bell toggles the docked panel", () => {
    let toggled = 0;
    render(<NotificationBell count={1} onToggle={() => (toggled += 1)} />);
    fireEvent.click(screen.getByTestId("notif-bell"));
    expect(toggled).toBe(1);
  });
});

describe("NotificationFeed", () => {
  it("lists the pending events from the poll", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    render(<Harness onOpenWorkOrder={() => {}} />);
    const feed = await screen.findByTestId("notif-feed");
    expect(feed.textContent).toContain("Clarification needed");
    expect(feed.textContent).toContain("Plan awaiting approval");
    // The detail text is visible for the operator (the away-from-keyboard feed).
    expect(feed.textContent).toContain("which storage backend");
    expect(screen.getByTestId("notif-count").textContent).toBe("2");
  });

  it("says so when nothing needs attention", async () => {
    render(<Harness onOpenWorkOrder={() => {}} />);
    expect(await screen.findByTestId("notif-empty")).toBeTruthy();
  });

  it("jumps to a linked work order", async () => {
    defaultRoute({ pending_notifications: async () => NOTIFS });
    const opened: number[] = [];
    render(<Harness onOpenWorkOrder={(id) => opened.push(id)} />);
    await screen.findByTestId("notif-feed");
    fireEvent.click(await screen.findByTestId("notif-open-1"));
    await waitFor(() => expect(opened).toEqual([6]));
  });

  // Command approvals (ADR 0028) are decided from the feed.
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
    render(<Harness onOpenWorkOrder={() => {}} />);
    const feed = await screen.findByTestId("notif-feed");
    expect(feed.textContent).toContain("rm -rf build");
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
    render(<Harness onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-feed");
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
    render(<Harness onOpenWorkOrder={() => {}} />);
    await screen.findByTestId("notif-count");
    // A failing tick keeps the previous feed instead of blanking the UI.
    expect(screen.getByTestId("notif-count").textContent).toBe("2");
  });
});