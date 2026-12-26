// Changes view: the in-flight source changes that haven't landed yet. One
// entry per work order whose implement run is still in flight (dispatched,
// running, or in review); the diff of each order's latest implement run is
// fetched on demand. Runs whose workspace predates this app session get an
// honest note instead of pretending the changes exist. Below that sits the
// local pull-request queue (ADR 0023): open PRs with merge/close actions
// and the landed history, then the branch-policy report and the PR/sync/
// merge audit trail (ADR 0025) — the high-level landing record.
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useRightPanel } from "../components/RightPanel";
import {
  closePullRequest,
  fetchBoard,
  fetchBranchPolicyReport,
  fetchPrAuditTrail,
  fetchPullRequests,
  latestRunDiff,
  mergePullRequest,
  type AuditTrailEntry,
  type BranchPolicyReport,
  type PullRequestRow,
  type WorkOrderDetail,
} from "../api";

/** Work order statuses that mean "an implement run may hold live changes". */
const IN_FLIGHT = new Set(["dispatched", "running", "review"]);

/** Poll cadence (same convention as the notification bell): PRs open on
 * their own when runs finish, so the view keeps itself current. */
const POLL_MS = 5000;

/** How many audit-trail entries the collapsible history shows. */
const TRAIL_LIMIT = 10;

/** Human labels for the `pr_*` audit kinds (ADR 0025). */
const TRAIL_LABEL: Record<string, string> = {
  pr_opened: "PR opened",
  pr_open_failed: "PR open failed",
  pr_synced: "PR synced",
  pr_merged: "PR merged",
  pr_merge_conflict: "merge conflict",
  pr_merge_rejected: "merge refused",
  pr_closed: "PR closed",
};

/** A one-line human summary of an audit entry's JSON payload: PR number,
 * branch pair, commit — or the error when there is nothing else to show. */
function trailDetail(entry: AuditTrailEntry): string {
  let p: Record<string, unknown>;
  try {
    p = JSON.parse(entry.payload) as Record<string, unknown>;
  } catch {
    return entry.payload.slice(0, 80);
  }
  const parts: string[] = [];
  if (p.pull_request_id != null) parts.push(`PR #${p.pull_request_id}`);
  if (typeof p.source === "string" && typeof p.target === "string") {
    parts.push(`${p.source} \u2192 ${p.target}`);
  }
  if (typeof p.commit === "string" && p.commit.length > 0) {
    parts.push(p.commit.slice(0, 7));
  }
  if (parts.length === 0 && typeof p.error === "string") {
    parts.push(p.error.slice(0, 80));
  }
  return parts.join(" \u00b7 ");
}

export default function ChangesView() {
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  const [error, setError] = useState<string | null>(null);
  // work order id → diff text (fetched on demand), or null once known-unavailable.
  const [diffs, setDiffs] = useState<Record<number, string | null>>({});
  // The diff shows in the docked right panel: which work order's diff is on
  // display, or null when it is hidden.
  const [drawerId, setDrawerId] = useState<number | null>(null);
  const { setDiffSection } = useRightPanel();
  const [prs, setPrs] = useState<PullRequestRow[]>([]);
  // PR action feedback (merge conflicts, close failures); null when quiet.
  const [prActionError, setPrActionError] = useState<string | null>(null);
  // Branch policy (ADR 0025): null until a report arrives (or ever, when no
  // repo is recorded yet); the trail is the pr_* audit history.
  const [report, setReport] = useState<BranchPolicyReport | null>(null);
  const [trail, setTrail] = useState<AuditTrailEntry[]>([]);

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
    try {
      setReport(await fetchBranchPolicyReport());
    } catch {
      // No repo recorded yet (no run started): an honest gap, not an alarm.
      setReport(null);
    }
    try {
      setTrail(await fetchPrAuditTrail(TRAIL_LIMIT));
    } catch {
      setTrail([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = setInterval(() => void refresh(), POLL_MS);
    return () => clearInterval(timer);
  }, [refresh]);

  const toggle = async (id: number) => {
    if (drawerId === id) {
      setDrawerId(null);
      return;
    }
    setDrawerId(id);
    if (diffs[id] === undefined) {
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

  // The displayed diff is registered with the dock whenever its identity or
  // content changes; leaving the view clears it.
  useEffect(() => {
    if (drawerId === null) {
      setDiffSection(null);
      return;
    }
    const title = `#${drawerId} ${orders.find((o) => o.id === drawerId)?.title ?? ""}`.trim();
    let body: ReactNode;
    if (diffs[drawerId] === undefined) {
      body = <p className="view-note">loading diff…</p>;
    } else if (diffs[drawerId] === null) {
      body = (
        <p className="view-note" data-testid={`change-${drawerId}-unavailable`}>
          No live workspace for this change — its run predates the current
          app session (or the peer node holding it is gone).
        </p>
      );
    } else {
      body = (
        <pre className="diff" data-testid={`change-${drawerId}-diff`}>
          {diffs[drawerId]}
        </pre>
      );
    }
    setDiffSection({ title, body });
  }, [drawerId, diffs, orders, setDiffSection]);

  useEffect(() => () => setDiffSection(null), [setDiffSection]);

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
                {drawerId === o.id ? "hide diff" : "show diff"}
              </button>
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

      <h3>Branch policy</h3>
      {report === null ? (
        <p className="view-note" data-testid="policy-unavailable">
          No branch-policy report yet — it appears once a run records the repo.
        </p>
      ) : (
        <>
          <p className="view-note">
            Merges into {report.trunk} arrive only through recorded pull
            requests; anything else is detected, never silent.
          </p>
          {report.compliant ? (
            <p data-testid="policy-compliant">
              {report.merges_checked === 0
                ? `No merges into ${report.trunk} yet — nothing to check.`
                : `✓ Compliant — all ${report.merges_checked} trunk ${
                    report.merges_checked === 1 ? "merge" : "merges"
                  } traceable to a PR.`}
            </p>
          ) : (
            <p role="alert" className="error" data-testid="policy-violations">
              ⚠ {report.violations.length} of {report.merges_checked} trunk
              merges did not arrive via a pull request:
            </p>
          )}
          {report.violations.length > 0 && (
            <ul className="changes-list" data-testid="policy-violation-list">
              {report.violations.map((v) => (
                <li key={v.commit} data-testid={`violation-${v.commit.slice(0, 7)}`}>
                  <code>{v.commit.slice(0, 7)}</code> {v.subject}
                </li>
              ))}
            </ul>
          )}
        </>
      )}
      <details data-testid="pr-trail">
        <summary>PR / sync / merge history ({trail.length})</summary>
        {trail.length === 0 ? (
          <p className="view-note">Nothing recorded yet.</p>
        ) : (
          <ul>
            {trail.map((e) => (
              <li key={e.id} data-testid={`trail-${e.id}`}>
                <span className="badge">{TRAIL_LABEL[e.kind] ?? e.kind}</span>{" "}
                {trailDetail(e)} <span className="view-note">{e.at}</span>
              </li>
            ))}
          </ul>
        )}
      </details>
    </section>
  );
}