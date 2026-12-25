// Work view: the kanban board and the actions on it — execute a dispatched
// order, launch reviews, close, attach evidence, set estimates — plus the
// run console for spectating in-flight work. The board is observability;
// decisions live in the Coordinator view.
import { useCallback, useEffect, useState } from "react";
import {
  attachEvidenceNote,
  closeWorkOrder,
  dispatchReady,
  estimateWorkOrder,
  fetchBoard,
  fetchEvidence,
  fetchOrchestratorSettings,
  isMajorModule,
  launchDesignReview,
  reviewWorkOrder,
  runWorkOrder,
  type EvidenceRow,
  type ProviderKind,
  type WorkOrderDetail,
} from "../api";
import { loadRunSettings } from "../runSettings";
import RunConsole from "../RunConsole";

// Per-card details: the order body plus the evidence attached to it — the
// operator's window into what the close gate is looking at. Fetched on demand
// so the board stays light.
function OrderDetails({
  order,
  onChanged,
}: {
  order: WorkOrderDetail;
  /** Board-level refresh (estimates land on cards and the burn-down). */
  onChanged: () => Promise<void>;
}) {
  const [open, setOpen] = useState(false);
  const [items, setItems] = useState<EvidenceRow[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Operator-attached evidence: kind + optional label + payload (audited).
  const [kind, setKind] = useState("");
  const [label, setLabel] = useState("");
  const [payload, setPayload] = useState("");
  // Standing effort estimate (ADR 0012): hours + confidence label.
  const [hours, setHours] = useState("");
  const [confidence, setConfidence] = useState("medium");
  const toggle = async () => {
    const next = !open;
    setOpen(next);
    if (next && items === null) {
      try {
        setItems(await fetchEvidence(order.id));
      } catch (e) {
        setErr(String(e));
      }
    }
  };
  const attach = async () => {
    setErr(null);
    try {
      await attachEvidenceNote({ workOrderId: order.id, kind, label, payload });
      setKind("");
      setLabel("");
      setPayload("");
      setItems(await fetchEvidence(order.id));
    } catch (e) {
      setErr(String(e));
    }
  };
  const estimate = async () => {
    setErr(null);
    try {
      await estimateWorkOrder({
        workOrderId: order.id,
        hours: Number(hours),
        confidence,
      });
      setHours("");
      await onChanged();
    } catch (e) {
      setErr(String(e));
    }
  };
  return (
    <span data-testid={`details-${order.id}`}>
      <button onClick={() => void toggle()}>{open ? "hide details" : "details"}</button>
      {open && (
        <span>
          {err !== null && <em>{err}</em>}
          {order.body !== "" && <p>{order.body}</p>}
          {items !== null &&
            (items.length === 0 ? (
              <p>No evidence attached.</p>
            ) : (
              <ul>
                {items.map((ev) => (
                  <li key={ev.id}>
                    <span className="badge">{ev.kind}</span> {ev.label}
                    <br />
                    <code>
                      {ev.payload.length > 200
                        ? `${ev.payload.slice(0, 200)}…`
                        : ev.payload}
                    </code>
                  </li>
                ))}
              </ul>
            ))}
          <form
            className="evidence-form"
            onSubmit={(e) => {
              e.preventDefault();
              void attach();
            }}
          >
            <input
              aria-label="Evidence kind"
              placeholder="kind (e.g. test_output)"
              value={kind}
              onChange={(e) => setKind(e.target.value)}
            />
            <input
              aria-label="Evidence label"
              placeholder="label (optional)"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />
            <input
              aria-label="Evidence payload"
              placeholder="payload (recorded output, link, summary…)"
              value={payload}
              onChange={(e) => setPayload(e.target.value)}
            />{" "}
            <button type="submit" disabled={kind.trim() === "" || payload.trim() === ""}>
              Attach
            </button>
          </form>
          <form
            className="estimate-form"
            onSubmit={(e) => {
              e.preventDefault();
              void estimate();
            }}
          >
            <input
              aria-label="Estimate hours"
              placeholder="estimate (working-hours)"
              value={hours}
              onChange={(e) => setHours(e.target.value)}
            />{" "}
            <select
              aria-label="Estimate confidence"
              value={confidence}
              onChange={(e) => setConfidence(e.target.value)}
            >
              <option value="low">low</option>
              <option value="medium">medium</option>
              <option value="high">high</option>
            </select>{" "}
            <button type="submit" disabled={hours.trim() === ""}>
              Estimate
            </button>
          </form>
        </span>
      )}
    </span>
  );
}

// Kanban columns: lifecycle states grouped for a bird's-eye glance.
const COLUMNS: { label: string; statuses: string[] }[] = [
  { label: "Draft", statuses: ["draft"] },
  { label: "Ready", statuses: ["planned", "approved"] },
  { label: "In flight", statuses: ["dispatched", "running"] },
  { label: "Review", statuses: ["review"] },
  { label: "Closed", statuses: ["done", "failed", "cancelled"] },
];

export default function WorkView({
  focusWorkOrderId,
}: {
  /** Deep-link target (e.g. from a notification): highlight + scroll to the card. */
  focusWorkOrderId?: number | null;
}) {
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  const [error, setError] = useState<string | null>(null);
  // Explicit allowance for same-model review (ADR 0006, small setups).
  const [allowSameModel, setAllowSameModel] = useState(false);
  // The coordinator's connection reviews the work (dissimilar model by
  // construction): provider + endpoint + key + model all come from it.
  const [orchestrator, setOrchestrator] = useState<{
    provider: ProviderKind;
    baseUrl: string;
    apiKey: string;
    model: string;
  } | null>(null);
  const [showConsole, setShowConsole] = useState(false);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const board = await fetchBoard();
      setOrders(board ?? []);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  // Scroll the deep-linked card into view once the board has it.
  useEffect(() => {
    if (focusWorkOrderId == null) return;
    const el = document.querySelector(`[data-testid="card-${focusWorkOrderId}"]`);
    el?.scrollIntoView?.({ block: "nearest" });
  }, [focusWorkOrderId, orders]);

  useEffect(() => {
    void refresh();
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s) {
          setOrchestrator({
            provider: s.provider,
            baseUrl: s.base_url,
            apiKey: s.api_key ?? "",
            model: s.model,
          });
        }
      } catch {
        /* review refuses with a clear error when unset */
      }
    })();
  }, [refresh]);

  const onClose = async (id: number) => {
    setError(null);
    try {
      await closeWorkOrder(id);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Execute a dispatched work order on the last-used run settings (saved
  // by the run console); the board refreshes to show it in flight.
  const onRunOrder = async (id: number) => {
    setError(null);
    const s = loadRunSettings();
    if (s === null || s.repoPath.trim() === "") {
      setError(
        "No run settings yet — open the console and configure the repository and endpoint first.",
      );
      return;
    }
    const cli = s.executor === "cli";
    if (cli && (s.cliCommand ?? "").trim() === "") {
      setError(
        "CLI executor selected but no command configured — set it in the run console first.",
      );
      return;
    }
    try {
      await runWorkOrder({
        workOrderId: id,
        provider: s.provider,
        baseUrl: s.baseUrl,
        apiKey: s.apiKey.trim() === "" ? null : s.apiKey.trim(),
        model: s.model,
        repoPath: s.repoPath,
        tokenBudget: null,
        cliCommand: cli ? (s.cliCommand ?? "").trim() : null,
        cliArgs: cli ? (s.cliArgs ?? "").trim() : null,
      });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Adversarial review (ADR 0006): the reviewer is the coordinator's
  // configured model (dissimilar from the implementer by construction in most
  // setups); the repository comes from the shared run settings.
  const onReview = async (id: number, focus: string) => {
    setError(null);
    if (orchestrator === null || orchestrator.model.trim() === "") {
      setError(
        "No reviewer model — set the coordinator model in the Coordinator view first.",
      );
      return;
    }
    const s = loadRunSettings();
    if (s === null || s.repoPath.trim() === "") {
      setError(
        "No run settings yet — open the console and configure the repository and endpoint first.",
      );
      return;
    }
    try {
      await reviewWorkOrder({
        workOrderId: id,
        focus,
        provider: orchestrator.provider,
        baseUrl: orchestrator.baseUrl,
        apiKey:
          orchestrator.apiKey.trim() === "" ? null : orchestrator.apiKey.trim(),
        model: orchestrator.model.trim(),
        repoPath: s.repoPath,
        allowSameModel,
      });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Design review (ADR 0027): major-module orders are reviewed *before*
  // implementation starts. The reviewer must be dissimilar from the design
  // author (the coordinator model), so the reviewer model comes from the run
  // console's settings, not the coordinator's.
  const onDesignReview = async (id: number) => {
    setError(null);
    const s = loadRunSettings();
    if (s === null || s.repoPath.trim() === "") {
      setError(
        "No run settings yet — open the console and configure the repository and endpoint first.",
      );
      return;
    }
    try {
      await launchDesignReview({
        workOrderId: id,
        provider: s.provider,
        baseUrl: s.baseUrl,
        apiKey: s.apiKey.trim() === "" ? null : s.apiKey.trim(),
        model: s.model,
        repoPath: s.repoPath,
        allowSameModel,
      });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onDispatch = async () => {
    try {
      await dispatchReady();
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <section className="view work-view">
      <h2>Work</h2>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="board-toolbar">
        <button onClick={() => void refresh()}>Refresh</button>
        <button onClick={() => void onDispatch()}>Dispatch pass</button>
        <button onClick={() => setShowConsole((v) => !v)}>
          {showConsole ? "Hide console" : "Run console"}
        </button>
        <label>
          <input
            type="checkbox"
            checked={allowSameModel}
            onChange={(e) => setAllowSameModel(e.target.checked)}
          />{" "}
          Allow same-model review (small setups)
        </label>
      </div>

      <div className="board" data-testid="board">
        {COLUMNS.map((col) => {
          const cards = orders.filter((o) => col.statuses.includes(o.status));
          return (
            <div key={col.label} className="board-column" data-column={col.label}>
              <h4>
                {col.label} <span className="count">({cards.length})</span>
              </h4>
              {cards.map((o) => (
                <article
                  key={o.id}
                  className={o.id === focusWorkOrderId ? "card card-focused" : "card"}
                  data-testid={`card-${o.id}`}
                >
                  <strong>#{o.id} {o.title}</strong>
                  <span className="card-status">{o.status}</span>
                  {o.kind === "spike" && <span className="card-spike">spike</span>}
                  {isMajorModule(o) && (
                    <span className="card-spike" data-testid={`major-${o.id}`}>
                      major module
                    </span>
                  )}
                  {o.estimated_hours !== null && (
                    <span className="card-estimate">
                      ~{o.estimated_hours}h est · {o.estimate_confidence}
                    </span>
                  )}
                  <OrderDetails order={o} onChanged={refresh} />
                  {o.status === "dispatched" && (
                    <button onClick={() => void onRunOrder(o.id)}>Run</button>
                  )}
                  {(o.status === "planned" || o.status === "approved") &&
                    isMajorModule(o) && (
                      <button onClick={() => void onDesignReview(o.id)}>
                        Design review
                      </button>
                    )}
                  {o.status === "review" && (
                    <>
                      {/* Spikes deliver findings, not code (ADR 0008) — a code
                          review run over them is wasted budget; they close on
                          findings evidence + the review-gate decision. */}
                      {o.kind !== "spike" && (
                        <>
                          <button onClick={() => void onReview(o.id, "code")}>Review</button>{" "}
                          <button onClick={() => void onReview(o.id, "tests")}>Test review</button>{" "}
                        </>
                      )}
                      <button onClick={() => void onClose(o.id)}>Close</button>
                    </>
                  )}
                </article>
              ))}
            </div>
          );
        })}
      </div>

      {showConsole && (
        <div className="console-embed" data-testid="console-embed">
          <RunConsole />
        </div>
      )}
    </section>
  );
}