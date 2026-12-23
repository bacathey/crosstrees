// Control plane: the kanban board, the bird's-eye blocker view, plan
// approval, and the orchestrator chat (ROADMAP Phase 2).
import { useCallback, useEffect, useState } from "react";
import {
  approvePlan,
  attachEvidenceNote,
  closeWorkOrder,
  dispatchReady,
  estimateWorkOrder,
  fetchBlockers,
  fetchBoard,
  fetchBurnDown,
  fetchDefects,
  fetchDelivery,
  fetchEvidence,
  dispatchToFleet,
  fetchFleetDiscovered,
  fetchFleetListenerUrl,
  fetchFleetNodes,
  fetchFleetPairTokens,
  fetchFleetSettings,
  issueFleetPairToken,
  fetchMilestones,
  fleetPair,
  fleetUnpair,
  saveFleetSettings,
  fetchOrchestratorSettings,
  fetchPlans,
  fetchTriggerSettings,
  saveTriggerSettings,
  answerClarification,
  overrideResourceGate,
  resolveBlocker,
  resolveDefect,
  reviewGateDecision,
  reviewWorkOrder,
  saveOrchestratorSettings,
  sendDirective,
  triageDefect,
  type BlockerRow,
  type DefectRow,
  type BurnDown,
  type DeliverySummary,
  type EvidenceRow,
  type DiscoveredNode,
  type FleetNodeSummary,
  type PairTokenInfo,
  type MilestoneProgress,
  type PlanRow,
  runWorkOrder,
  type ProviderKind,
  type WorkOrderDetail,
} from "./api";
import { loadRunSettings } from "./runSettings";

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
            />{" "}
            <input
              aria-label="Evidence label"
              placeholder="label (optional)"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
            />{" "}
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

// A peer's advertised capabilities, as persisted JSON. Unparseable or empty
// advertises render as nothing — the row still shows status and load.
interface NodeCaps {
  capabilities: string[];
  strengths: string[];
  models: string[];
  locality?: string | null;
}

function parseCapabilities(json: string): NodeCaps | null {
  try {
    const parsed = JSON.parse(json) as Partial<NodeCaps>;
    if (typeof parsed !== "object" || parsed === null) return null;
    const caps: NodeCaps = {
      capabilities: parsed.capabilities ?? [],
      strengths: parsed.strengths ?? [],
      models: parsed.models ?? [],
      locality: parsed.locality ?? null,
    };
    const empty =
      caps.capabilities.length === 0 &&
      caps.strengths.length === 0 &&
      caps.models.length === 0 &&
      (caps.locality === null || caps.locality === undefined || caps.locality === "");
    return empty ? null : caps;
  } catch {
    return null;
  }
}

// Kanban columns: lifecycle states grouped for a bird's-eye glance.
const COLUMNS: { label: string; statuses: string[] }[] = [
  { label: "Draft", statuses: ["draft"] },
  { label: "Ready", statuses: ["planned", "approved"] },
  { label: "In flight", statuses: ["dispatched", "running"] },
  { label: "Review", statuses: ["review"] },
  { label: "Closed", statuses: ["done", "failed", "cancelled"] },
];

export default function ControlPlane() {
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  const [blockers, setBlockers] = useState<BlockerRow[]>([]);
  const [defects, setDefects] = useState<DefectRow[]>([]);
  const [plans, setPlans] = useState<PlanRow[]>([]);
  const [delivery, setDelivery] = useState<DeliverySummary | null>(null);
  const [burnDown, setBurnDown] = useState<BurnDown | null>(null);
  const [milestones, setMilestones] = useState<MilestoneProgress[]>([]);
  const [error, setError] = useState<string | null>(null);
  // Fleet view (Phase 3): paired nodes, live state, listener URL, pair form.
  const [fleetNodes, setFleetNodes] = useState<FleetNodeSummary[]>([]);
  const [fleetDiscovered, setFleetDiscovered] = useState<DiscoveredNode[]>([]);
  const [fleetListenerUrl, setFleetListenerUrl] = useState("");
  const [pairTokens, setPairTokens] = useState<PairTokenInfo[]>([]);
  const [fleetLabel, setFleetLabel] = useState("");
  const [fleetNodeId, setFleetNodeId] = useState("");
  const [fleetEndpoint, setFleetEndpoint] = useState("");
  const [fleetMsg, setFleetMsg] = useState<string | null>(null);
  // Peer-run defaults (repo path on the peer + preferred model) and the
  // fleet dispatch pass (route dispatched orders to peers).
  const [fleetRepo, setFleetRepo] = useState("");
  const [fleetModel, setFleetModel] = useState("");
  const [fleetDispatchCount, setFleetDispatchCount] = useState("");
  // Trigger bus settings (timer + git-ref watch).
  const [timerSecs, setTimerSecs] = useState("0");
  const [watchRepo, setWatchRepo] = useState("");
  const [triggersMsg, setTriggersMsg] = useState<string | null>(null);

  // Orchestrator pane.
  const [provider, setProvider] = useState<ProviderKind>("openai");
  const [baseUrl, setBaseUrl] = useState("http://localhost:11434/v1");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  const [settingsMsg, setSettingsMsg] = useState<string | null>(null);
  // Per-blocker answer drafts (clarification Q&A, ADR 0013).
  const [answers, setAnswers] = useState<Record<number, string>>({});
  // Explicit allowance for same-model review (ADR 0006, small setups).
  const [allowSameModel, setAllowSameModel] = useState(false);
  const [directive, setDirective] = useState("");
  const [answer, setAnswer] = useState<string | null>(null);
  const [chatting, setChatting] = useState(false);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const [board, blockerRows, planRows, deliverySummary, burn, milestoneRows, defectRows] =
        await Promise.all([
          fetchBoard(),
          fetchBlockers(),
          fetchPlans(),
          fetchDelivery(),
          fetchBurnDown(),
          fetchMilestones(),
          fetchDefects(),
        ]);
      setOrders(board ?? []);
      setBlockers(blockerRows ?? []);
      setDefects(defectRows ?? []);
      setPlans(planRows ?? []);
      setDelivery(deliverySummary ?? null);
      setBurnDown(burn ?? null);
      setMilestones(milestoneRows ?? []);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  // The fleet view is a thin skin over FleetHost: nodes, live state, and
  // pairing (registry == allowlist, ADR 0016). Loaded on its own cadence so
  // a fleet hiccup never breaks the board, and the board never breaks the fleet.
  const refreshFleet = useCallback(async () => {
    try {
      const [nodes, listenerUrl, settings, discovered, tokens] =
        await Promise.all([
          fetchFleetNodes(),
          fetchFleetListenerUrl(),
          fetchFleetSettings(),
          fetchFleetDiscovered(),
          fetchFleetPairTokens(),
        ]);
      setFleetNodes(nodes ?? []);
      setFleetDiscovered(discovered ?? []);
      setFleetListenerUrl(listenerUrl ?? "");
      setFleetRepo(settings?.repo ?? "");
      setFleetModel(settings?.model ?? "");
      setPairTokens(tokens ?? []);
    } catch {
      /* the fleet host may not be running; the section says so */
      setFleetNodes([]);
      setFleetDiscovered([]);
      setPairTokens([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
    // Restore saved orchestrator settings, if any.
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s) {
          setProvider(s.provider);
          if (s.base_url) setBaseUrl(s.base_url);
          setApiKey(s.api_key ?? "");
          setModel(s.model);
        }
      } catch {
        /* settings pane stays at defaults */
      }
    })();
    // Restore saved trigger settings, if any.
    void (async () => {
      try {
        const t = await fetchTriggerSettings();
        setTimerSecs(String(t.timer_secs));
        setWatchRepo(t.watch_repo);
      } catch {
        /* trigger pane stays at defaults */
      }
    })();
    void refreshFleet();
  }, [refresh, refreshFleet]);

  const onPairNode = async () => {
    setFleetMsg(null);
    setError(null);
    try {
      await fleetPair({
        label: fleetLabel.trim(),
        nodeId: fleetNodeId.trim(),
        endpoint: fleetEndpoint.trim(),
      });
      setFleetLabel("");
      setFleetNodeId("");
      setFleetEndpoint("");
      setFleetMsg("paired");
      await refreshFleet();
    } catch (e) {
      setError(String(e));
    }
  };

  const onSaveFleetSettings = async () => {
    setFleetMsg(null);
    setError(null);
    try {
      await saveFleetSettings({ repo: fleetRepo.trim(), model: fleetModel.trim() });
      setFleetMsg("saved");
    } catch (e) {
      setError(String(e));
    }
  };

  // The fleet dispatch pass: route dispatched orders to the connected peers
  // under lease. The board refreshes because routed orders leave the pool.
  const onFleetDispatch = async () => {
    setFleetMsg(null);
    setError(null);
    try {
      const count = fleetDispatchCount.trim() === "" ? null : Number(fleetDispatchCount);
      const records = await dispatchToFleet(count);
      setFleetDispatchCount("");
      setFleetMsg(
        records.length === 0
          ? "no orders routed"
          : `routed ${records.length} order(s) to the fleet`,
      );
      await refresh();
      await refreshFleet();
    } catch (e) {
      setError(String(e));
    }
  };

  // One-click pairing of an mDNS-discovered candidate: the fingerprint in
  // the list is the one being paired, so the manual form's fields are
  // redundant. Endpoint stays empty — the node dials this controller.
  const onPairDiscovered = async (d: DiscoveredNode) => {
    setFleetMsg(null);
    setError(null);
    try {
      await fleetPair({ label: d.label, nodeId: d.node_id, endpoint: "" });
      setFleetMsg(`paired ${d.label}`);
      await refreshFleet();
    } catch (e) {
      setError(String(e));
    }
  };

  // Issue a one-time WAN pairing token: the operator pastes it onto a peer,
  // whose node dials in and is auto-paired on the spot.
  const onIssuePairToken = async () => {
    setFleetMsg(null);
    try {
      const info = await issueFleetPairToken();
      setPairTokens((prev) => [...prev, info]);
      setFleetMsg(`token issued (valid ${info.expires_in_secs}s)`);
    } catch (e) {
      setFleetMsg(String(e));
    }
  };

  const onUnpairNode = async (nodeId: string) => {
    setFleetMsg(null);
    setError(null);
    try {
      await fleetUnpair(nodeId);
      setFleetMsg("unpaired");
      await refreshFleet();
    } catch (e) {
      setError(String(e));
    }
  };

  const onResolve = async (id: number) => {
    await resolveBlocker(id);
    await refresh();
  };

  // Defect triage (ADR 0017): assess as real, accept unfixed, or resolve a
  // scheduled defect once its rework order is verified.
  const onDefectTriage = async (id: number, verdict: string) => {
    setError(null);
    try {
      if (verdict === "resolve") {
        await resolveDefect(id);
      } else {
        await triageDefect(id, verdict);
      }
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // The operator answers a clarification question: resolves the blocker and
  // unblocks the work (audited backend-side).
  const onAnswer = async (b: BlockerRow) => {
    const text = (answers[b.id] ?? "").trim();
    if (text === "") return;
    setError(null);
    try {
      await answerClarification(b.id, text);
      setAnswers((prev) => ({ ...prev, [b.id]: "" }));
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Operator override of a resource-wait gate (ADR 0010): dispatch the
  // gated order anyway; the override is audited backend-side.
  const onOverride = async (workOrderId: number) => {
    setError(null);
    try {
      await overrideResourceGate(workOrderId);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Pre-PR review gate decision: approve lets the order close; reject
  // requests changes and re-enters the rework loop (audited backend-side).
  const onGateDecision = async (b: BlockerRow, approve: boolean) => {
    setError(null);
    try {
      const note = (answers[b.id] ?? "").trim();
      await reviewGateDecision(b.id, approve, note === "" ? null : note);
      setAnswers((prev) => ({ ...prev, [b.id]: "" }));
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onApprove = async (id: number) => {
    try {
      await approvePlan(id);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onSaveSettings = async () => {
    setSettingsMsg(null);
    setError(null);
    try {
      await saveOrchestratorSettings({
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey.trim(),
        model: model.trim(),
      });
      setSettingsMsg("saved");
    } catch (e) {
      setError(String(e));
    }
  };

  const onDirective = async () => {
    if (directive.trim() === "") return;
    setChatting(true);
    setError(null);
    try {
      setAnswer(await sendDirective(directive));
      setDirective("");
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setChatting(false);
    }
  };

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
        "No run settings yet — configure the repository and endpoint in the Run tab first.",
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
      });
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Adversarial review (ADR 0006): the reviewer is the orchestrator's
  // configured model (dissimilar from the implementer by construction in most
  // setups); the repository comes from the shared run settings.
  const onReview = async (id: number, focus: string) => {
    setError(null);
    if (model.trim() === "") {
      setError(
        "No reviewer model — set the orchestrator (reviewer) model in Orchestrator settings first.",
      );
      return;
    }
    const s = loadRunSettings();
    if (s === null || s.repoPath.trim() === "") {
      setError(
        "No run settings yet — configure the repository and endpoint in the Run tab first.",
      );
      return;
    }
    try {
      await reviewWorkOrder({
        workOrderId: id,
        focus,
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey.trim(),
        model: model.trim(),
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

  const onSaveTriggers = async () => {
    setTriggersMsg(null);
    setError(null);
    try {
      await saveTriggerSettings({
        timerSecs: Number(timerSecs) || 0,
        watchRepo: watchRepo.trim(),
      });
      setTriggersMsg("saved");
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <section className="console control-plane">
      <h2>Control plane</h2>

      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="board-toolbar">
        <button onClick={() => void refresh()}>Refresh</button>
        <button onClick={() => void onDispatch()}>Dispatch pass</button>
        <label>
          <input
            type="checkbox"
            checked={allowSameModel}
            onChange={(e) => setAllowSameModel(e.target.checked)}
          />{" "}
          Allow same-model review (small setups)
        </label>
      </div>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          void onSaveTriggers();
        }}
        className="trigger-settings"
      >
        <label>
          Timer (seconds, 0 = off)
          <input
            aria-label="Timer interval seconds"
            value={timerSecs}
            onChange={(e) => setTimerSecs(e.target.value)}
          />
        </label>
        <label>
          Watched repo (empty = off)
          <input
            aria-label="Watched repo"
            value={watchRepo}
            onChange={(e) => setWatchRepo(e.target.value)}
            placeholder="/path/to/repo"
          />
        </label>
        <button type="submit">Save triggers</button>
        {triggersMsg !== null && <span role="status">{triggersMsg}</span>}
      </form>

      {milestones.length > 0 && (
        <div data-testid="pipeline">
          <h3>Pipeline</h3>
          <ul>
            {milestones.map((m) => (
              <li key={m.id} data-testid={`milestone-${m.id}`}>
                {m.done ? "✅" : "⬜"} <strong>#{m.id} {m.title}</strong> —{" "}
                {m.done_orders}/{m.total_orders} orders done
              </li>
            ))}
          </ul>
        </div>
      )}

      <h3>Board</h3>
      <div className="board" data-testid="board">
        {COLUMNS.map((col) => {
          const cards = orders.filter((o) => col.statuses.includes(o.status));
          return (
            <div key={col.label} className="board-column" data-column={col.label}>
              <h4>
                {col.label} <span className="count">({cards.length})</span>
              </h4>
              {cards.map((o) => (
                <article key={o.id} className="card">
                  <strong>#{o.id} {o.title}</strong>
                  <span className="card-status">{o.status}</span>
                  {o.kind === "spike" && <span className="card-spike">spike</span>}
                  {o.estimated_hours !== null && (
                    <span className="card-estimate">
                      ~{o.estimated_hours}h est · {o.estimate_confidence}
                    </span>
                  )}
                  <OrderDetails order={o} onChanged={refresh} />
                  {o.status === "dispatched" && (
                    <button onClick={() => void onRunOrder(o.id)}>Run</button>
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

      <h3>Fleet</h3>
      <div data-testid="fleet">
        {fleetListenerUrl !== "" && (
          <p>
            Listener: <code data-testid="fleet-listener-url">{fleetListenerUrl}</code>
          </p>
        )}
        <div data-testid="fleet-tokens">
          <h4>WAN pairing tokens</h4>
          <button
            data-testid="issue-pair-token"
            onClick={() => void onIssuePairToken()}
          >
            Issue token
          </button>
          {pairTokens.length === 0 ? (
            <p>No active tokens.</p>
          ) : (
            <ul data-testid="pair-token-list">
              {pairTokens.map((t) => (
                <li key={t.token} data-testid={`pair-token-${t.token}`}>
                  <code data-testid={`pair-token-value-${t.token}`}>
                    {t.token}
                  </code>{" "}
                  <span>({t.expires_in_secs}s left)</span>{" "}
                  <code data-testid={`pair-token-cmd-${t.token}`}>
                    crosstrees-node --controller {fleetListenerUrl || "ws://HOST:PORT"} --name
                    PEER --base-url URL --pair-token {t.token}
                  </code>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div data-testid="fleet-discovered">
          <h4>Discovered on the LAN</h4>
          {fleetDiscovered.length === 0 ? (
            <p>No nodes discovered (mDNS off, or none advertising).</p>
          ) : (
            <ul data-testid="fleet-discovered-list">
              {fleetDiscovered.map((d) => {
                const paired = fleetNodes.some(
                  (n) => n.node.node_id === d.node_id,
                );
                return (
                  <li key={d.node_id} data-testid={`fleet-discovered-${d.node_id}`}>
                    <strong>{d.label}</strong>{" "}
                    <code title={d.node_id}>{d.node_id.slice(0, 12)}…</code>{" "}
                    <span data-testid={`fleet-discovered-code-${d.node_id}`}>
                      code {d.short_code}
                    </span>{" "}
                    {d.addresses.length > 0 && (
                      <span data-testid={`fleet-discovered-addr-${d.node_id}`}>
                        ({d.addresses.join(", ")})
                      </span>
                    )}{" "}
                    {paired ? (
                      <span className="badge">paired</span>
                    ) : (
                      <button
                        data-testid={`fleet-discover-pair-${d.node_id}`}
                        onClick={() => void onPairDiscovered(d)}
                      >
                        Pair
                      </button>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
        {fleetNodes.length === 0 ? (
          <p>No paired nodes.</p>
        ) : (
          <ul className="fleet-list" data-testid="fleet-list">
            {fleetNodes.map((n) => {
              const caps = parseCapabilities(n.node.capabilities);
              const capParts: string[] = [];
              if (caps !== null) {
                if (caps.models.length > 0) capParts.push(caps.models.join(", "));
                if (caps.capabilities.length > 0) capParts.push(caps.capabilities.join(", "));
                if (caps.locality) capParts.push(caps.locality);
              }
              return (
                <li key={n.node.id} data-testid={`fleet-node-${n.node.id}`}>
                  <strong>{n.node.label}</strong>{" "}
                  <span
                    className="badge"
                    data-testid={`fleet-status-${n.node.id}`}
                  >
                    {n.connected ? "online" : n.node.status}
                  </span>{" "}
                  {n.node.node_id !== null && (
                    <code title={n.node.node_id}>
                      {n.node.node_id.slice(0, 12)}…
                    </code>
                  )}{" "}
                  {n.short_code !== null && (
                    <span data-testid={`fleet-code-${n.node.id}`}>
                      code {n.short_code}
                    </span>
                  )}{" "}
                  <span data-testid={`fleet-active-${n.node.id}`}>
                    active runs: {n.active_runs}
                  </span>{" "}
                  {capParts.length > 0 && (
                    <span data-testid={`fleet-caps-${n.node.id}`}>
                      ({capParts.join(" · ")})
                    </span>
                  )}{" "}
                  {n.node.node_id !== null && (
                    <button
                      onClick={() =>
                        void onUnpairNode(n.node.node_id as string)
                      }
                    >
                      Unpair
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        )}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onPairNode();
          }}
          className="pair-form"
        >
          <label>
            Label
            <input
              aria-label="Node label"
              data-testid="pair-label"
              value={fleetLabel}
              onChange={(e) => setFleetLabel(e.target.value)}
              placeholder="e.g. workshop-laptop"
            />
          </label>{" "}
          <label>
            Node ID
            <input
              aria-label="Node id"
              data-testid="pair-node-id"
              value={fleetNodeId}
              onChange={(e) => setFleetNodeId(e.target.value)}
              placeholder="64-hex identity from the node"
            />
          </label>{" "}
          <label>
            Endpoint
            <input
              aria-label="Node endpoint"
              data-testid="pair-endpoint"
              value={fleetEndpoint}
              onChange={(e) => setFleetEndpoint(e.target.value)}
              placeholder="ws://host:port"
            />
          </label>{" "}
          <button
            type="submit"
            data-testid="pair-submit"
            disabled={
              fleetLabel.trim() === "" ||
              fleetNodeId.trim() === "" ||
              fleetEndpoint.trim() === ""
            }
          >
            Pair node
          </button>{" "}
          {fleetMsg !== null && (
            <span role="status" data-testid="fleet-msg">
              {fleetMsg}
            </span>
          )}
        </form>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onSaveFleetSettings();
          }}
          className="fleet-settings"
        >
          <label>
            Peer repo path
            <input
              aria-label="Fleet repo path"
              data-testid="fleet-repo"
              value={fleetRepo}
              onChange={(e) => setFleetRepo(e.target.value)}
              placeholder="/path/to/repo on the peer machine"
            />
          </label>{" "}
          <label>
            Peer model
            <input
              aria-label="Fleet model"
              data-testid="fleet-model"
              value={fleetModel}
              onChange={(e) => setFleetModel(e.target.value)}
              placeholder="empty = node default"
            />
          </label>{" "}
          <button type="submit" data-testid="fleet-settings-save">
            Save fleet settings
          </button>
        </form>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onFleetDispatch();
          }}
          className="fleet-dispatch"
        >
          <label>
            Orders to route
            <input
              aria-label="Fleet dispatch count"
              data-testid="fleet-dispatch-count"
              value={fleetDispatchCount}
              onChange={(e) => setFleetDispatchCount(e.target.value)}
              placeholder="empty = all"
            />
          </label>{" "}
          <button type="submit" data-testid="fleet-dispatch-go">
            Dispatch to fleet
          </button>
        </form>
        <button onClick={() => void refreshFleet()}>Refresh fleet</button>
      </div>

      <h3>Blockers</h3>
      {blockers.length === 0 ? (
        <p>No open blockers.</p>
      ) : (
        <ul className="blocker-list">
          {blockers.map((b) => (
            <li key={b.id}>
              <span className="badge">{b.kind}</span>{" "}
              {b.work_order_id !== null && <span>work order #{b.work_order_id}: </span>}
              {b.detail}{" "}
              {b.kind === "clarification" && (
                <>
                  <input
                    aria-label={`Answer to question ${b.id}`}
                    value={answers[b.id] ?? ""}
                    onChange={(e) =>
                      setAnswers((prev) => ({ ...prev, [b.id]: e.target.value }))
                    }
                    placeholder="Your answer…"
                  />{" "}
                  <button onClick={() => void onAnswer(b)}>Answer</button>{" "}
                </>
              )}
              {b.kind === "resource_wait" && b.work_order_id !== null && (
                <button onClick={() => void onOverride(b.work_order_id as number)}>
                  Override
                </button>
              )}
              {b.kind === "review_gate" && (
                <>
                  <input
                    aria-label={`Review note for gate ${b.id}`}
                    value={answers[b.id] ?? ""}
                    onChange={(e) =>
                      setAnswers((prev) => ({ ...prev, [b.id]: e.target.value }))
                    }
                    placeholder="Review note (optional)…" />{" "}
                  <button onClick={() => void onGateDecision(b, true)}>Approve</button>{" "}
                  <button onClick={() => void onGateDecision(b, false)}>Request changes</button>{" "}
                </>
              )}{" "}
              <button onClick={() => void onResolve(b.id)}>Resolve</button>
            </li>
          ))}
        </ul>
      )}

      <h3>Defects</h3>
      {defects.length === 0 ? (
        <p>No open defects.</p>
      ) : (
        <ul data-testid="defects">
          {defects.map((d) => (
            <li key={d.id} data-testid={`defect-${d.id}`}>
              <strong>#{d.id} {d.title}</strong>{" "}
              <span className="badge">{d.severity}</span>{" "}
              <span className="badge">{d.status}</span>{" "}
              {d.work_order_id !== null && <span>rework order #{d.work_order_id} </span>}
              {(d.status === "open" || d.status === "triaged") && (
                <>
                  {d.status === "open" && (
                    <button onClick={() => void onDefectTriage(d.id, "triage")}>Triage</button>
                  )}{" "}
                  <button onClick={() => void onDefectTriage(d.id, "wont_fix")}>
                    Won't fix
                  </button>
                </>
              )}{" "}
              {d.status === "scheduled" && (
                <button onClick={() => void onDefectTriage(d.id, "resolve")}>Resolve</button>
              )}
            </li>
          ))}
        </ul>
      )}

      <h3>Plans</h3>
      {plans.length === 0 ? (
        <p>No plans yet.</p>
      ) : (
        <ul className="plan-list">
          {plans.map((p) => (
            <li key={p.id}>
              <strong>#{p.id} {p.title}</strong> <span className="badge">{p.status}</span>{" "}
              {p.status === "in_review" && (
                <button onClick={() => void onApprove(p.id)}>Approve</button>
              )}
            </li>
          ))}
        </ul>
      )}

      <h3>Delivery</h3>
      {delivery === null ? (
        <p>No delivery data.</p>
      ) : (
        <div className="delivery" data-testid="delivery">
          <p>
            <span className={`badge risk-${delivery.risk}`}>risk: {delivery.risk}</span>{" "}
            {delivery.open_orders} open / {delivery.done_orders} done orders{" "}
            · {delivery.open_blockers} open blocker(s) · {delivery.open_defects} open
            defect(s) · runs: {delivery.runs_finished} finished, {delivery.runs_failed} failed
          </p>
          <p data-testid="effort-reckoning">
            outstanding ≈{delivery.estimated_open_hours.toFixed(1)}h estimated ({' '}
            {delivery.unestimated_open_orders} unestimated) vs ≈{delivery.actual_run_hours.toFixed(1)}h{' '}
            actual run time
          </p>
          {delivery.risk_signals.length > 0 && (
            <ul data-testid="risk-signals">
              {delivery.risk_signals.map((s) => (
                <li key={s}>{s}</li>
              ))}
            </ul>
          )}
          {burnDown !== null && burnDown.points.length > 0 && (
            <BurnDownChart burn={burnDown} />
          )}
          {delivery.workers.length > 0 && (
            <table className="worker-table">
              <thead>
                <tr>
                  <th>Worker</th>
                  <th>Dispatched</th>
                  <th>Closed</th>
                  <th>Failed</th>
                </tr>
              </thead>
              <tbody>
                {delivery.workers.map((w) => (
                  <tr key={w.name}>
                    <td>{w.name}</td>
                    <td>{w.dispatched}</td>
                    <td>{w.closed}</td>
                    <td>{w.failed}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
        </div>
      )}

      <h3>Orchestrator</h3>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void onSaveSettings();
        }}
        className="orchestrator-settings"
      >
        <label>
          Provider
          <select
            aria-label="Orchestrator provider"
            value={provider}
            onChange={(e) => setProvider(e.target.value as ProviderKind)}
          >
            <option value="openai">openai</option>
            <option value="anthropic">anthropic</option>
          </select>
        </label>
        <label>
          Base URL
          <input
            aria-label="Orchestrator base URL"
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
          />
        </label>
        <label>
          API key
          <input
            aria-label="Orchestrator API key"
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
          />
        </label>
        <label>
          Model
          <input
            aria-label="Orchestrator model"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            placeholder="e.g. qwen2.5-coder:7b"
          />
        </label>
        <button type="submit">Save settings</button>
        {settingsMsg !== null && <span role="status">{settingsMsg}</span>}
      </form>

      <form
        onSubmit={(e) => {
          e.preventDefault();
          void onDirective();
        }}
        className="directive-form"
      >
        <label>
          Directive
          <input
            aria-label="Directive"
            value={directive}
            onChange={(e) => setDirective(e.target.value)}
            placeholder="e.g. decompose the renderer refactor into work orders"
          />
        </label>
        <button type="submit" disabled={chatting || directive.trim() === ""}>
          {chatting ? "Thinking…" : "Send"}
        </button>
      </form>
      {answer !== null && (
        <div className="orchestrator-answer" data-testid="orchestrator-answer">
          <strong>Orchestrator:</strong> {answer}
        </div>
      )}
    </section>
  );
}

// Burn-down chart (ADR 0012): a dependency-free SVG step chart of remaining
// estimated hours over time. Honest by construction: every point comes from
// persisted state; unestimated orders are named, not guessed.
function BurnDownChart({ burn }: { burn: BurnDown }) {
  const W = 480;
  const H = 120;
  const PAD = 6;
  const pts = burn.points;
  const maxH = Math.max(...pts.map((p) => p.remaining_hours), 1);
  const x = (i: number) =>
    PAD + (pts.length === 1 ? W / 2 - PAD : (i * (W - 2 * PAD)) / (pts.length - 1));
  const y = (h: number) => H - PAD - (h / maxH) * (H - 2 * PAD);
  // Step-after polyline: value holds until the next event moves it.
  const path = pts
    .map((p, i) => `${i === 0 ? "M" : "L"} ${x(i).toFixed(1)} ${y(p.remaining_hours).toFixed(1)}`)
    .join(" ");
  const first = pts[0];
  const last = pts[pts.length - 1];
  return (
    <div className="burn-down" data-testid="burn-down">
      <svg width={W} height={H} role="img" aria-label="Burn-down chart">
        <line x1={PAD} y1={H - PAD} x2={W - PAD} y2={H - PAD} stroke="#999" strokeWidth="1" />
        <path d={path} fill="none" stroke="#2a7" strokeWidth="2" />
      </svg>
      <p>
        burn-down: {first.remaining_hours.toFixed(1)}h → {last.remaining_hours.toFixed(1)}h
        remaining of {burn.total_hours.toFixed(1)}h estimated ({burn.done_hours.toFixed(1)}h
        burned){" "}
        {burn.unestimated_open > 0
          ? `· ${burn.unestimated_open} unestimated open order(s) not charted`
          : ""}
      </p>
    </div>
  );
}