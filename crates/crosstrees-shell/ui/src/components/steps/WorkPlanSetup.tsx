// Final setup step: building the work plan. The grilling conversation
// shaped the project into application documentation; here the coordinator
// decomposes it into phases (milestones), features as small work orders,
// with priorities, ordering and estimates — the data that populates the
// project boards once implementation starts. Clarifying questions from the
// build-out land in the same chat.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  approvePlan,
  fetchBoard,
  fetchMilestones,
  fetchOrchestratorSettings,
  fetchPlans,
  fetchReviewerSettings,
  sendDirective,
  type MilestoneProgress,
  type PlanRow,
  type WorkOrderDetail,
} from "../../api";
import { useCoordinatorStatus } from "../../coordinatorPresence";

interface ChatLine {
  role: "you" | "coordinator";
  text: string;
}

export default function WorkPlanSetup({ onComplete }: { onComplete: () => void }) {
  const [lines, setLines] = useState<ChatLine[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [configured, setConfigured] = useState(false);
  // The models this step runs against: the coordinator (planning) and, when
  // a separate adversarial reviewer is chosen, the plan-review model.
  const [modelLabel, setModelLabel] = useState<string | null>(null);
  const [reviewModel, setReviewModel] = useState<string | null>(null);
  // Control-plane state the step renders and gates on.
  const [plan, setPlan] = useState<PlanRow | null>(null);
  const [milestones, setMilestones] = useState<MilestoneProgress[]>([]);
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  // The live status line while the coordinator works (engine start, model
  // load, generation).
  const statusText = useCoordinatorStatus(busy);
  const bottomRef = useRef<HTMLDivElement>(null);

  const refresh = useCallback(async () => {
    try {
      const [plans, miles, board] = await Promise.all([
        fetchPlans(),
        fetchMilestones(),
        fetchBoard(),
      ]);
      setPlan(plans.length > 0 ? plans[plans.length - 1] : null);
      setMilestones(miles);
      setOrders(board);
    } catch {
      // A failed refresh leaves the last known state in place.
    }
  }, []);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null && s.model.trim() !== "") {
          setConfigured(true);
          setModelLabel(s.model.trim());
        }
        // A separately chosen adversarial reviewer gets its own line; when
        // the review runs on the coordinator's model the line is redundant.
        const r = await fetchReviewerSettings();
        if (r !== null && !r.uses_coordinator && r.model.trim() !== "") {
          setReviewModel(r.model.trim());
        }
      } catch {
        // Ignore
      }
    })();
    void refresh();
  }, [refresh]);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);

  const onSend = async () => {
    const text = input.trim();
    if (text === "" || busy || !configured) return;
    setBusy(true);
    setError(null);
    setLines((prev) => [...prev, { role: "you", text }]);
    setInput("");
    try {
      const answer = await sendDirective(text);
      setLines((prev) => [...prev, { role: "coordinator", text: answer }]);
      // The build-out may have produced or revised plans, milestones and
      // orders: pull the latest state so the summary stays honest.
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const onApprove = async () => {
    if (plan === null) return;
    setBusy(true);
    setError(null);
    try {
      await approvePlan(plan.id);
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!configured) {
    return (
      <div className="workplan-step" data-testid="workplan-step">
        <p className="error">
          Coordinator model not configured. Use Back to return to the first step and
          choose a model.
        </p>
      </div>
    );
  }

  const unestimated = orders.filter((o) => o.estimated_hours === null).length;
  const estimatedHours = orders.reduce(
    (sum, o) => sum + (o.estimated_hours ?? 0),
    0,
  );
  const canComplete = plan !== null && (milestones.length > 0 || orders.length > 0);

  return (
    <div className="workplan-step" data-testid="workplan-step">
      <p className="view-note">
        <strong>Build the work plan.</strong> The coordinator decomposes the project
        into phases, features and ordered work items with priorities and estimates.
        Questions along the way appear here as clarifications — answer them to steer
        the plan.
      </p>
      {modelLabel !== null && (
        <p className="view-note model-note" data-testid="workplan-model">
          Coordinator model: <strong>{modelLabel}</strong>
        </p>
      )}
      {reviewModel !== null && (
        <p className="view-note model-note" data-testid="workplan-review-model">
          Plan review model: <strong>{reviewModel}</strong>
        </p>
      )}

      <div data-testid="workplan-summary">
        {plan === null ? (
          <p className="view-note" data-testid="workplan-empty">
            No plan yet. Describe priorities or constraints in the chat, or ask the
            coordinator to build the plan from the project docs.
          </p>
        ) : (
          <div className="workplan-plan-card">
            <p className="workplan-plan-title">
              <strong data-testid="workplan-status">
                {plan.title} ({plan.status})
              </strong>
              {plan.status === "in_review" && (
                <button
                  type="button"
                  data-testid="workplan-approve"
                  disabled={busy}
                  onClick={() => void onApprove()}
                >
                  Approve plan
                </button>
              )}
            </p>
            {milestones.length > 0 && (
              <ul data-testid="workplan-phases">
                {milestones.map((m) => (
                  <li key={m.id} data-testid={`workplan-milestone-${m.id}`}>
                    {m.title} — {m.done_orders}/{m.total_orders} done
                  </li>
                ))}
              </ul>
            )}
            <p className="view-note" data-testid="workplan-stats">
              {orders.length} work order{orders.length === 1 ? "" : "s"} ·{" "}
              {estimatedHours} estimated hours · {unestimated} unestimated
            </p>
          </div>
        )}
      </div>

      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="chat-log" data-testid="workplan-chat-log">
        {lines.map((line, i) => (
          <p key={i} className={`chat-line chat-${line.role}`}>
            <strong>{line.role === "you" ? "You:" : "Coordinator:"}</strong> {line.text}
          </p>
        ))}
        {busy && statusText !== null && (
          <p className="chat-line chat-status" role="status" data-testid="chat-status">
            {statusText}
          </p>
        )}
        <div ref={bottomRef} />
      </div>

      <form
        className="chat-form"
        onSubmit={(e) => {
          e.preventDefault();
          void onSend();
        }}
      >
        <textarea
          aria-label="Message"
          data-testid="workplan-chat-input"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder="Steer the work plan — priorities, ordering, estimates…"
          rows={3}
        />
        <div className="chat-footer">
          <button
            type="submit"
            data-testid="workplan-chat-send"
            disabled={busy || input.trim() === ""}
          >
            {busy ? "Thinking…" : "Send"}
          </button>
        </div>
      </form>

      <div className="workplan-complete-row">
        {!canComplete && (
          <p className="view-note">
            The boards cannot populate until there is at least one phase or work
            order in the plan.
          </p>
        )}
        <button
          type="button"
          className="wizard-nav-primary"
          data-testid="workplan-complete"
          disabled={!canComplete || busy}
          onClick={onComplete}
        >
          Complete setup
        </button>
      </div>
    </div>
  );
}