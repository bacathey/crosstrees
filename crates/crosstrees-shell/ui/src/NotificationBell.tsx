// Notifications: the operator's "needs attention" surface. Polls the pending
// notification log (blockers, review gates, plan approvals), shows a count
// badge, and opens a list of the events. Items linked to a work order can
// jump to the board. Resolving the underlying condition acknowledges the
// notification, so the feed shrinks on its own.
import { useCallback, useEffect, useState } from "react";
import { fetchPendingNotifications, type NotificationRow } from "./api";

const POLL_MS = 5000;

const KIND_LABEL: Record<string, string> = {
  clarification: "Clarification needed",
  resource_wait: "Waiting on resource",
  review_gate: "Review gate",
  dependency_wait: "Waiting on dependency",
  budget_halt: "Budget halted",
  failed_check: "Check failed",
  plan_approval: "Plan awaiting approval",
};

export default function NotificationBell({
  onOpenWorkOrder,
}: {
  onOpenWorkOrder: (workOrderId: number) => void;
}) {
  const [items, setItems] = useState<NotificationRow[]>([]);
  const [open, setOpen] = useState(false);

  const poll = useCallback(async () => {
    try {
      setItems(await fetchPendingNotifications());
    } catch {
      /* transient errors keep the last known feed; the next tick retries */
    }
  }, []);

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
          {count === 0 ? (
            <p className="notif-empty" data-testid="notif-empty">
              Nothing needs attention.
            </p>
          ) : (
            <ul className="notif-list">
              {items.map((n) => (
                <li key={n.id} className="notif-item" data-testid={`notif-${n.id}`}>
                  <span className="notif-kind">{KIND_LABEL[n.kind] ?? n.kind}</span>
                  <span className="notif-detail">{n.detail}</span>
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
        </div>
      )}
    </span>
  );
}