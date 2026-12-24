// Plan view: the project's plans and their revisions. Read-only — the
// operator steers and approves through the Coordinator view; this is the
// reference surface for "what did we decide to build".
import { useCallback, useEffect, useState } from "react";
import { fetchPlanBody, fetchPlans, type PlanRow } from "../api";

export default function PlanView() {
  const [plans, setPlans] = useState<PlanRow[]>([]);
  const [error, setError] = useState<string | null>(null);
  // plan id → body (fetched on demand, like order details).
  const [bodies, setBodies] = useState<Record<number, string | null>>({});
  const [open, setOpen] = useState<Record<number, boolean>>({});

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const planRows = await fetchPlans();
      setPlans(planRows ?? []);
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
    if (next && bodies[id] === undefined) {
      try {
        const body = await fetchPlanBody(id);
        setBodies((prev) => ({ ...prev, [id]: body }));
      } catch (e) {
        setBodies((prev) => ({ ...prev, [id]: null }));
        setError(String(e));
      }
    }
  };

  return (
    <section className="view plan-view">
      <h2>Plan</h2>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {plans.length === 0 ? (
        <p>No plans yet.</p>
      ) : (
        <ul className="plan-list" data-testid="plan-list">
          {plans.map((p) => (
            <li key={p.id} data-testid={`plan-${p.id}`}>
              <strong>#{p.id} {p.title}</strong> <span className="badge">{p.status}</span>{" "}
              <button onClick={() => void toggle(p.id)}>
                {open[p.id] ? "hide" : "read"}
              </button>
              {open[p.id] && (
                <pre data-testid={`plan-body-${p.id}`}>
                  {bodies[p.id] ?? "…"}
                </pre>
              )}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}