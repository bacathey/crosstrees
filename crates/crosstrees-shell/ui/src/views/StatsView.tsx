// Statistics view: the delivery reckoning in depth (ADR 0012) — derived
// numbers only, never hand-entered: effort estimate vs actual, risk signals,
// burn-down, and per-worker delivery.
import { useCallback, useEffect, useState } from "react";
import {
  fetchBurnDown,
  fetchDelivery,
  type BurnDown,
  type DeliverySummary,
} from "../api";
import BurnDownChart from "./BurnDownChart";

export default function StatsView() {
  const [delivery, setDelivery] = useState<DeliverySummary | null>(null);
  const [burnDown, setBurnDown] = useState<BurnDown | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const [deliverySummary, burn] = await Promise.all([
        fetchDelivery(),
        fetchBurnDown(),
      ]);
      setDelivery(deliverySummary ?? null);
      setBurnDown(burn ?? null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  return (
    <section className="view stats-view">
      <h2>Statistics</h2>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <button onClick={() => void refresh()}>Refresh</button>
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
    </section>
  );
}