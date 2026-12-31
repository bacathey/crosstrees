// Dashboard view: the project at a glance — pipeline progress, delivery
// reckoning, burn-down, and whatever waits on a decision (which routes to
// the Coordinator view). Read-only observability by design.
import { useCallback, useEffect, useState } from "react";
import {
  fetchBoard,
  fetchBlockers,
  fetchBurnDown,
  fetchDelivery,
  fetchMilestones,
  fetchPlans,
  fetchPlanningPipeline,
  fetchSprintView,
  fetchTriggerSettings,
  saveTriggerSettings,
  type BlockerRow,
  type BurnDown,
  type DeliverySummary,
  type MilestoneProgress,
  type PipelineState,
  type PlanRow,
  type SprintView,
} from "../api";
import BurnDownChart from "./BurnDownChart";

export default function DashboardView({
  onNavigate,
}: {
  /** Route to another project view (e.g. "coordinator" for pending decisions). */
  onNavigate: (view: string) => void;
}) {
  const [delivery, setDelivery] = useState<DeliverySummary | null>(null);
  const [burnDown, setBurnDown] = useState<BurnDown | null>(null);
  const [milestones, setMilestones] = useState<MilestoneProgress[]>([]);
  const [blockers, setBlockers] = useState<BlockerRow[]>([]);
  const [plans, setPlans] = useState<PlanRow[]>([]);
  // Planning pipeline (ADR 0033): stage strip + active sprint's cards.
  const [pipeline, setPipeline] = useState<PipelineState | null>(null);
  const [sprint, setSprint] = useState<SprintView | null>(null);
  // In-flight work (orders with a run that may hold live changes).
  const [inFlightCount, setInFlightCount] = useState(0);
  const [error, setError] = useState<string | null>(null);
  // Trigger bus settings (timer + git-ref watch): project-flow automation.
  const [timerSecs, setTimerSecs] = useState("0");
  const [watchRepo, setWatchRepo] = useState("");
  const [triggersMsg, setTriggersMsg] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const [deliverySummary, burn, milestoneRows, blockerRows, planRows, board, pipelineState, sprintView] =
        await Promise.all([
          fetchDelivery(),
          fetchBurnDown(),
          fetchMilestones(),
          fetchBlockers(),
          fetchPlans(),
          fetchBoard(),
          fetchPlanningPipeline(),
          fetchSprintView(),
        ]);
      setDelivery(deliverySummary ?? null);
      setBurnDown(burn ?? null);
      setMilestones(milestoneRows ?? []);
      setBlockers(blockerRows ?? []);
      setPlans(planRows ?? []);
      setPipeline(pipelineState ?? null);
      setSprint(sprintView ?? null);
      setInFlightCount(
        (board ?? []).filter((o) =>
          ["dispatched", "running", "review"].includes(o.status),
        ).length,
      );
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    void (async () => {
      try {
        const t = await fetchTriggerSettings();
        setTimerSecs(String(t.timer_secs));
        setWatchRepo(t.watch_repo);
      } catch {
        /* trigger pane stays at defaults */
      }
    })();
  }, [refresh]);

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

  const pendingDecisions =
    blockers.length +
    plans.filter((p) => p.status === "in_review").length;

  return (
    <section className="view dashboard-view">
      <h2>Dashboard</h2>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      {pendingDecisions > 0 && (
        <p className="decisions-attention" data-testid="decisions-attention">
          <span className="badge risk-high">{pendingDecisions} waiting on you</span>{" "}
          <button onClick={() => onNavigate("coordinator")}>
            Open Coordinator
          </button>
        </p>
      )}

      <p data-testid="in-flight">
        <span className="badge">{inFlightCount} in flight</span>{" "}
        <button onClick={() => onNavigate("changes")}>View changes</button>
      </p>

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

      {pipeline !== null && (
        <div data-testid="planning-pipeline">
          <h3>Planning pipeline</h3>
          <ul className="stage-strip">
            {pipeline.stages.map((s) => (
              <li
                key={s.key}
                data-testid={`stage-${s.key}`}
                className={s.done ? "stage done" : "stage"}
              >
                {s.done ? "✅" : "⬜"} <strong>{s.label}</strong> — {s.detail}
              </li>
            ))}
          </ul>
        </div>
      )}

      {sprint !== null && sprint.milestone !== null && (
        <div data-testid="sprint">
          <h3>Sprint — {sprint.milestone.title}</h3>
          <ul>
            {sprint.cards.map((c) => (
              <li key={c.id} data-testid={`sprint-card-${c.id}`}>
                {c.disputed && <span title="sizing disputed">⚑ </span>}
                <strong>#{c.id} {c.title}</strong>{" "}
                {c.tshirt_size !== null ? (
                  <span className="badge" data-testid={`size-chip-${c.id}`}>
                    {c.tshirt_size}/{c.poker_points}
                  </span>
                ) : (
                  <span className="badge">unsized</span>
                )}{" "}
                <span className="badge">{c.status}</span>
              </li>
            ))}
          </ul>
        </div>
      )}

      <h3>Delivery</h3>
      {delivery === null ? (
        <p>No delivery data.</p>
      ) : (
        <div className="delivery" data-testid="delivery">
          <p>
            <span className={`badge risk-${delivery.risk}`}>risk: {delivery.risk}</span>{" "}
            {delivery.open_orders} open / {delivery.done_orders} done orders ·{" "}
            {delivery.open_blockers} open blocker(s) · {delivery.open_defects} open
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
        </div>
      )}

      {burnDown !== null && burnDown.points.length > 0 && (
        <BurnDownChart burn={burnDown} />
      )}

      <h3>Automation</h3>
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
    </section>
  );
}