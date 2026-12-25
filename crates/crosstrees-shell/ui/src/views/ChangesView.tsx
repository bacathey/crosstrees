// Changes view: the in-flight source changes that haven't landed yet. One
// entry per work order whose implement run is still in flight (dispatched,
// running, or in review); the diff of each order's latest implement run is
// fetched on demand. Runs whose workspace predates this app session get an
// honest note instead of pretending the changes exist. Below that sits the
// local pull-request queue (ADR 0023): open PRs with merge/close actions
// and the landed history.
import { useCallback, useEffect, useState } from "react";
import {
  closePullRequest,
  fetchBoard,
  fetchPullRequests,
  latestRunDiff,
  mergePullRequest,
  type PullRequestRow,
  type WorkOrderDetail,
} from "../api";

/** Work order statuses that mean "an implement run may hold live changes". */
const IN_FLIGHT = new Set(["dispatched", "running", "review"]);

/** Poll cadence (same convention as the notification bell): PRs open on
 * their own when runs finish, so the view keeps itself current. */
const POLL_MS = 5000;

export default function ChangesView() {
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  const [error, setError] = useState<string | null>(null);
  // work order id → diff text (fetched on demand), or "" once known-unavailable.
  const [diffs, setDiffs] = useState<Record<number, string | null>>({});
  const [open, setOpen] = useState<Record<number, boolean>>({});
  const [prs, setPrs] = useState<PullRequestRow[]>([]);
  // PR action feedback (merge conflicts, close failures); null when quiet.
  const [prActionError, setPrActionError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const board = await fetchBoard();
      setOrders((board ?? []).filter((o) => IN_FLIGHT.has(o.status)));
    } catch (e) {
      setError(String(e));
    }
    try {
      setPrs(await fetchPullRequests());
    } catch {
      setPrs([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(timer);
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

  const onMerge = async (id: number) => {
    setPrActionError(null);
    try {
      await mergePullRequest(id);
      await refresh();
    } catch (e) {
      // A conflict leaves the PR open; the message says why.
      setPrActionError(String(e));
    }
  };

  const onClose = async (id: number) => {
    setPrActionError(null);
    try {
      await closePullRequest(id);
      await refresh();
    } catch (e) {
      setPrActionError(String(e));
    }
  };

  const openPrs = prs.filter((pr) => pr.status === "open");
  const mergedPrs = prs.filter((pr) => pr.status === "merged").slice(0, 10);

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

      <h3>Pull requests</h3>
      <p className="view-note">
        Local landing queue: a run's working branch PRs back into its work
        order's feature branch; finished features PR into main. Merges never
        touch your checkout.
      </p>
      {prActionError !== null && (
        <p role="alert" className="error" data-testid="pr-error">
          {prActionError}
        </p>
      )}
      {openPrs.length === 0 ? (
        <p>No open pull requests.</p>
      ) : (
        <ul className="changes-list" data-testid="pr-list">
          {openPrs.map((pr) => (
            <li key={pr.id} data-testid={`pr-${pr.id}`}>
              <strong>#{pr.id} {pr.title}</strong>{" "}
              <span className="badge" data-testid={`pr-${pr.id}-branches`}>
                {pr.source_branch} → {pr.target_branch}
              </span>{" "}
              <button
                data-testid={`pr-${pr.id}-merge`}
                onClick={() => void onMerge(pr.id)}
              >
                merge
              </button>{" "}
              <button
                data-testid={`pr-${pr.id}-close`}
                onClick={() => void onClose(pr.id)}
              >
                close
              </button>
            </li>
          ))}
        </ul>
      )}
      {mergedPrs.length > 0 && (
        <details data-testid="pr-history">
          <summary>Landed ({mergedPrs.length})</summary>
          <ul>
            {mergedPrs.map((pr) => (
              <li key={pr.id}>
                #{pr.id} {pr.title} — {pr.target_branch}{" "}
                <code>{pr.merge_commit?.slice(0, 7)}</code>
              </li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}