// Changes view: the in-flight source changes that haven't landed yet. One
// entry per work order whose implement run is still in flight (dispatched,
// running, or in review); the diff of each order's latest implement run is
// fetched on demand. Runs whose workspace predates this app session get an
// honest note instead of pretending the changes exist.
import { useCallback, useEffect, useState } from "react";
import { fetchBoard, latestRunDiff, type WorkOrderDetail } from "../api";

/** Work order statuses that mean "an implement run may hold live changes". */
const IN_FLIGHT = new Set(["dispatched", "running", "review"]);

export default function ChangesView() {
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  const [error, setError] = useState<string | null>(null);
  // work order id → diff text (fetched on demand), or "" once known-unavailable.
  const [diffs, setDiffs] = useState<Record<number, string | null>>({});
  const [open, setOpen] = useState<Record<number, boolean>>({});

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const board = await fetchBoard();
      setOrders((board ?? []).filter((o) => IN_FLIGHT.has(o.status)));
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const toggle = async (id: number) => {
    const next = !open[id];
    setOpen((prev) => ({ ...prev, [id]: next }));
    if (next && diffs[id] === undefined) {
      try {
        const diff = await latestRunDiff(id);
        setDiffs((prev) => ({ ...prev, [id]: diff }));
      } catch (e) {
        setDiffs((prev) => ({ ...prev, [id]: null }));
      }
    }
  };

  return (
    <section className="view changes-view">
      <h2>Changes</h2>
      <p className="view-note">
        In-flight source changes that haven't landed yet.
      </p>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {orders.length === 0 ? (
        <p>No work in flight — nothing is changing right now.</p>
      ) : (
        <ul className="changes-list" data-testid="changes-list">
          {orders.map((o) => (
            <li key={o.id} data-testid={`change-${o.id}`}>
              <strong>#{o.id} {o.title}</strong> <span className="badge">{o.status}</span>{" "}
              <button onClick={() => void toggle(o.id)}>
                {open[o.id] ? "hide diff" : "show diff"}
              </button>
              {open[o.id] &&
                (diffs[o.id] === undefined ? (
                  <p className="view-note">loading diff…</p>
                ) : diffs[o.id] === null ? (
                  <p className="view-note" data-testid={`change-${o.id}-unavailable`}>
                    No live workspace for this change — its run predates the
                    current app session (or the peer node holding it is gone).
                  </p>
                ) : (
                  <pre className="diff" data-testid={`change-${o.id}-diff`}>
                    {diffs[o.id]}
                  </pre>
                ))}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}