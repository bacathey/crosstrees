// Notifications: the operator's "needs attention" surface. Polls the pending
// notification log (blockers, review gates, plan approvals), shows a count
// badge, and opens a list of the events. Items linked to a work order can
// jump to the board. Resolving the underlying condition acknowledges the
// notification, so the feed shrinks on its own.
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
  setDesktopNotificationsEnabled,
} from "./desktopChannel";

const POLL_MS = 5000;

export default function NotificationBell({
  onOpenWorkOrder,
}: {
  onOpenWorkOrder: (workOrderId: number) => void;
}) {
  const [items, setItems] = useState<NotificationRow[]>([]);
  const [open, setOpen] = useState(false);
  const [desktop, setDesktop] = useState(() => desktopNotificationsEnabled());
  // The desktop delivery channel rides the same poll: new events fire OS
  // notifications (baseline on first tick), independent of whether the
  // panel is open.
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

  // Command approvals (ADR 0028, `ask` level) are decided right here: the
  // notification's source_id is the approval row. The decision resolves the
  // notification, so the next poll drops the item from the feed.
  const onApproval = async (n: NotificationRow, approve: boolean) => {
    try {
      await resolveCommandApproval(n.source_id, approve);
      await poll();
    } catch {
      /* the feed retries on the next tick */
    }
  };

  useEffect(() => {
    void poll();
    const timer = setInterval(() => void poll(), POLL_MS);
    return () => clearInterval(timer);
  }, [poll]);

  const count = items.length;

  return (
    <span className="notif-bell-wrap" data-testid="notif-bell-wrap">
      <button
        className="notif-bell"
        data-testid="notif-bell"
        aria-expanded={open}
        aria-label={
          count === 0
            ? "No pending notifications"
            : `${count} pending notification${count === 1 ? "" : "s"}`
        }
        onClick={() => setOpen((v) => !v)}
      >
        🔔
        {count > 0 && (
          <span className="notif-count" data-testid="notif-count">
            {count}
          </span>
        )}
      </button>
      {open && (
        <div className="notif-panel" data-testid="notif-panel" role="dialog" aria-label="Pending notifications">
          <div className="notif-panel-header">
            <strong>Notifications</strong>
            <button
              data-testid="notif-close"
              aria-label="Minimize notifications"
              onClick={() => setOpen(false)}
            >
              ×
            </button>
          </div>
          {count === 0 ? (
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
                        onClick={() => void onApproval(n, true)}
                      >
                        Approve
                      </button>
                      <button
                        data-testid={`notif-deny-${n.id}`}
                        onClick={() => void onApproval(n, false)}
                      >
                        Deny
                      </button>
                    </>
                  )}
                  {n.work_order_id !== null && (
                    <button
                      data-testid={`notif-open-${n.id}`}
                      onClick={() => {
                        setOpen(false);
                        onOpenWorkOrder(n.work_order_id as number);
                      }}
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
              onChange={(e) => {
                setDesktopNotificationsEnabled(e.target.checked);
                setDesktop(e.target.checked);
              }}
            />
            desktop notifications
          </label>
        </div>
      )}
    </span>
  );
}