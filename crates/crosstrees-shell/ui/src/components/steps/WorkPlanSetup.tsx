// Final setup step: building the work plan. The grilling conversation
// shaped the project into application documentation; here the coordinator
// decomposes it into phases (milestones), features as small work orders,
// with priorities, ordering and estimates — the data that populates the
// project boards once implementation starts. Clarifying questions from the
// build-out land in the same chat window the grilling used (shared setup
// conversation) — the thread never breaks between the two steps.
import { useCallback, useEffect, useState } from "react";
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
import CoordinatorChat from "../CoordinatorChat";
import CoverageChecklist from "../CoverageChecklist";
import { appendSetupChatLine } from "../../setupChat";

export default function WorkPlanSetup({ onComplete }: { onComplete: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Bumped after every exchange so the coverage checklist re-reads what
  // the coordinator recorded during the build-out (clarifying questions
  // can close gaps the grilling left open).
  const [coverageKey, setCoverageKey] = useState(0);
  const [configured, setConfigured] = useState(false);
  // The models this step runs against: the coordinator (planning) and, when
  // a separate adversarial reviewer is chosen, the plan-review model. Both
  // show as chips in the composer footer where model feedback lives.
  const [modelLabel, setModelLabel] = useState<string | null>(null);
  const [reviewModel, setReviewModel] = useState<string | null>(null);
  // Control-plane state the step renders and gates on.
  const [plan, setPlan] = useState<PlanRow | null>(null);
  const [milestones, setMilestones] = useState<MilestoneProgress[]>([]);
  const [orders, setOrders] = useState<WorkOrderDetail[]>([]);
  // The live status line while the coordinator works (engine start, model
  // load, generation).
  const statusText = useCoordinatorStatus(busy);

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
        // A separately chosen adversarial reviewer gets its own chip; when
        // the review runs on the coordinator's model the chip is redundant.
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

  const onSend = async (text: string) => {
    if (busy || !configured) return;
    setBusy(true);
    setError(null);
    appendSetupChatLine({ role: "you", text });
    try {
      const answer = await sendDirective(text, "work-plan");
      appendSetupChatLine({ role: "coordinator", text: answer });
      setCoverageKey((k) => k + 1);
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
      <div data-testid="workplan-summary">
        {plan === null ? (
          <p className="view-note" data-testid="workplan-empty">
            No plan yet. Ask the coordinator in the chat below to build the plan
            from the project docs, or steer priorities and constraints.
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

      <CoverageChecklist refreshKey={coverageKey} />

      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <CoordinatorChat
        logTestId="workplan-chat-log"
        inputTestId="workplan-chat-input"
        sendTestId="workplan-chat-send"
        placeholder="Steer the work plan — priorities, ordering, estimates…"
        busy={busy}
        statusText={statusText}
        chips={
          <>
            {modelLabel !== null ? (
              <span className="composer-chip" data-testid="workplan-model">
                {modelLabel}
              </span>
            ) : null}
            {reviewModel !== null ? (
              <span
                className="composer-chip"
                data-testid="workplan-review-model"
                title="Adversarial plan-review model"
              >
                review: {reviewModel}
              </span>
            ) : null}
          </>
        }
        onSend={(text) => void onSend(text)}
      />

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