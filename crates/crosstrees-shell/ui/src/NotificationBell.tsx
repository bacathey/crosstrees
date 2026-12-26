// Notifications: the operator's "needs attention" surface. The poll hook
// drives the pending feed (blockers, review gates, plan approvals) and the
// OS desktop channel; the bell in the sidebar header toggles the docked
// right panel; the feed itself renders inside that panel. Command approvals
// (ADR 0028, `ask` level) are decided right in the feed — resolving the
// underlying condition acknowledges the notification, so the feed shrinks
// on its own.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  fetchPendingNotifications,
  resolveCommandApproval,
  type NotificationRow,
} from "./api";
import {
  DesktopChannel,
  desktopNotificationsEnabled,
  kindLabel,
} from "./desktopChannel";

const POLL_MS = 5000;

/**
 * Polls the pending notification feed and fires OS desktop notifications
 * for new events (baseline on the first tick), independent of whether the
 * panel is open.
 */
export function usePendingNotifications() {
  const [items, setItems] = useState<NotificationRow[]>([]);
  const [desktop, setDesktop] = useState(() => desktopNotificationsEnabled());
  const channelRef = useRef<DesktopChannel | null>(null);
  if (channelRef.current === null) channelRef.current = new DesktopChannel();

  const poll = useCallback(async () => {
    try {
      const rows = await fetchPendingNotifications();
      setItems(rows);
      await (channelRef.current as DesktopChannel).check(rows);
    } catch {
      /* transient errors keep the last known feed; the next tick retries */
    }
  }, []);

  useEffect(() => {
    void poll();
    const timer = setInterval(() => void poll(), POLL_MS);
    return () => clearInterval(timer);
  }, [poll]);

  // Command approvals are decided here: the notification's source_id is the
  // approval row. The decision resolves the notification, so the next poll
  // drops the item from the feed.
  const resolveApproval = async (n: NotificationRow, approve: boolean) => {
    try {
      await resolveCommandApproval(n.source_id, approve);
      await poll();
    } catch {
      /* the feed retries on the next tick */
    }
  };

  return { items, poll, resolveApproval, desktop, setDesktop };
}

/**
 * The sidebar's bell: a badge-carrying toggle for the docked panel.
 */
export function NotificationBell({
  count,
  onToggle,
}: {
  count: number;
  onToggle: () => void;
}) {
  return (
    <button
      className="notif-bell"
      data-testid="notif-bell"
      aria-label={
        count === 0
          ? "No pending notifications"
          : `${count} pending notification${count === 1 ? "" : "s"}`
      }
      onClick={onToggle}
    >
      🔔
      {count > 0 && (
        <span className="notif-count" data-testid="notif-count">
          {count}
        </span>
      )}
    </button>
  );
}

/**
 * The feed content of the docked right panel: pending events with their
 * inline actions (approve/deny command approvals, jump to a linked work
 * order) and the desktop-notification toggle.
 */
export function NotificationFeed({
  items,
  onApproval,
  onOpenWorkOrder,
  desktop,
  onDesktopChange,
}: {
  items: NotificationRow[];
  onApproval: (n: NotificationRow, approve: boolean) => void;
  onOpenWorkOrder: (workOrderId: number) => void;
  desktop: boolean;
  onDesktopChange: (enabled: boolean) => void;
}) {
  return (
    <div className="notif-feed" data-testid="notif-feed">
      {items.length === 0 ? (
        <p className="notif-empty" data-testid="notif-empty">
          Nothing needs attention.
        </p>
      ) : (
        <ul className="notif-list">
          {items.map((n) => (
            <li key={n.id} className="notif-item" data-testid={`notif-${n.id}`}>
              <span className="notif-kind">{kindLabel(n.kind)}</span>
              <span className="notif-detail">{n.detail}</span>
              {n.source_kind === "command_approval" && (
                <>
                  <button
                    data-testid={`notif-approve-${n.id}`}
                    onClick={() => onApproval(n, true)}
                  >
                    Approve
                  </button>
                  <button
                    data-testid={`notif-deny-${n.id}`}
                    onClick={() => onApproval(n, false)}
                  >
                    Deny
                  </button>
                </>
              )}
              {n.work_order_id !== null && (
                <button
                  data-testid={`notif-open-${n.id}`}
                  onClick={() => onOpenWorkOrder(n.work_order_id as number)}
                >
                  Open
                </button>
              )}
            </li>
          ))}
        </ul>
      )}
      <label className="notif-desktop-toggle">
        <input
          type="checkbox"
          data-testid="notif-desktop-toggle"
          checked={desktop}
          onChange={(e) => onDesktopChange(e.target.checked)}
        />
        desktop notifications
      </label>
    </div>
  );
}