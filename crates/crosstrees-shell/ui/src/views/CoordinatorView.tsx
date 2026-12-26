// Coordinator view: the operator's steering surface. The coordinator runs
// the project flow; control passes back to the operator here for decisions —
// clarifications, review gates, resource overrides, defect triage, plan
// approval — and for directive chat. Everything else in the app is
// observability of what the coordinator is doing.
import { useCallback, useEffect, useState } from "react";
import {
  answerClarification,
  approvePlan,
  fetchBlockers,
  fetchDefects,
  fetchExecutionLevel,
  fetchOrchestratorSettings,
  fetchPlans,
  resolveBlocker,
  resolveDefect,
  reviewGateDecision,
  saveOrchestratorSettings,
  sendDirective,
  setExecutionLevel,
  triageDefect,
  overrideResourceGate,
  overrideDesignGate,
  type BlockerRow,
  type DefectRow,
  type PlanRow,
  type ProviderKind,
} from "../api";

/** The three command execution levels (ADR 0028). */
const EXECUTION_LEVELS: { value: string; label: string; hint: string }[] = [
  {
    value: "ask",
    label: "Ask every time",
    hint: "You approve each command before it runs (safest; the default).",
  },
  {
    value: "agent_review",
    label: "Review with agent",
    hint: "The coordinator model judges each command; unclear cases come to you.",
  },
  {
    value: "allow_all",
    label: "Allow all",
    hint: "Commands run without a per-command gate. The destructive-op guard still applies.",
  },
];

export default function CoordinatorView() {
  const [blockers, setBlockers] = useState<BlockerRow[]>([]);
  const [defects, setDefects] = useState<DefectRow[]>([]);
  const [plans, setPlans] = useState<PlanRow[]>([]);
  const [error, setError] = useState<string | null>(null);
  // Orchestrator (coordinator) connection: the model that steers the project.
  const [provider, setProvider] = useState<ProviderKind>("openai");
  // Prefill only; the saved settings (engine-derived, ADR 0029) win on load.
  const [baseUrl, setBaseUrl] = useState("http://127.0.0.1:8931/v1");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  // A local model's file path: preserved across saves from this pane (the
  // file picker lives in project setup, not here).
  const [modelPath, setModelPath] = useState("");
  const [settingsMsg, setSettingsMsg] = useState<string | null>(null);
  // Per-blocker answer drafts (clarification Q&A, ADR 0013).
  const [answers, setAnswers] = useState<Record<number, string>>({});
  const [directive, setDirective] = useState("");
  const [answer, setAnswer] = useState<string | null>(null);
  const [chatting, setChatting] = useState(false);
  // Project-scoped command execution level (ADR 0028).
  const [execLevel, setExecLevel] = useState("ask");
  const [execLevelMsg, setExecLevelMsg] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setError(null);
    try {
      const [blockerRows, defectRows, planRows] = await Promise.all([
        fetchBlockers(),
        fetchDefects(),
        fetchPlans(),
      ]);
      setBlockers(blockerRows ?? []);
      setDefects(defectRows ?? []);
      setPlans(planRows ?? []);
    } catch (e) {
      setError(String(e));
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
          setModelPath(s.model_path ?? "");
        }
      } catch {
        /* settings pane stays at defaults */
      }
    })();
    // Restore the active project's execution level (ADR 0028).
    void (async () => {
      try {
        setExecLevel(await fetchExecutionLevel());
      } catch {
        /* the selector stays at the fail-closed default */
      }
    })();
  }, [refresh]);

  const onExecLevel = async (level: string) => {
    setExecLevelMsg(null);
    setError(null);
    try {
      await setExecutionLevel(level);
      setExecLevel(level);
      setExecLevelMsg("saved");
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

  // Operator override of the design-review gate (ADR 0027): dispatch a
  // major-module order without a decided design review; audited backend-side.
  const onDesignOverride = async (workOrderId: number) => {
    setError(null);
    try {
      await overrideDesignGate(workOrderId);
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

  const onApprovePlan = async (id: number) => {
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
        modelPath: modelPath.trim() === "" ? null : modelPath.trim(),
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

  const pendingPlans = plans.filter((p) => p.status === "in_review");

  return (
    <section className="view coordinator-view">
      <h2>Coordinator</h2>
      <p className="view-note">
        The coordinator runs the project flow. Control returns to you here for
        decisions and steering; the rest of the app is observability.
      </p>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <h3>Decisions</h3>
      {pendingPlans.length > 0 && (
        <ul className="plan-list" data-testid="pending-plans">
          {pendingPlans.map((p) => (
            <li key={p.id} data-testid={`pending-plan-${p.id}`}>
              <strong>#{p.id} {p.title}</strong>{" "}
              <span className="badge">{p.status}</span>{" "}
              <button onClick={() => void onApprovePlan(p.id)}>Approve</button>
            </li>
          ))}
        </ul>
      )}
      {blockers.length === 0 && defects.length === 0 && pendingPlans.length === 0 ? (
        <p>Nothing waiting on you.</p>
      ) : (
        <>
          {blockers.length > 0 && (
            <ul className="blocker-list" data-testid="blockers">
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
                  {b.kind === "design_review" && (
                    <>
                      <input
                        aria-label={`Design note for gate ${b.id}`}
                        value={answers[b.id] ?? ""}
                        onChange={(e) =>
                          setAnswers((prev) => ({ ...prev, [b.id]: e.target.value }))
                        }
                        placeholder="Design note (optional)…" />{" "}
                      <button onClick={() => void onGateDecision(b, true)}>Approve</button>{" "}
                      <button onClick={() => void onGateDecision(b, false)}>
                        Request changes
                      </button>{" "}
                      {b.work_order_id !== null && (
                        <button onClick={() => void onDesignOverride(b.work_order_id as number)}>
                          Override
                        </button>
                      )}
                    </>
                  )}
                  {b.kind === "review_gate" && (
                    <>
                      <input
                        aria-label={`Review note for gate ${b.id}`}
                        value={answers[b.id] ?? ""}
                        onChange={(e) =>
                          setAnswers((prev) => ({ ...prev, [b.id]: e.target.value }))
                        }
                        placeholder="Review note (optional)…"
                      />{" "}
                      <button onClick={() => void onGateDecision(b, true)}>Approve</button>{" "}
                      <button onClick={() => void onGateDecision(b, false)}>
                        Request changes
                      </button>{" "}
                    </>
                  )}{" "}
                  <button onClick={() => void onResolve(b.id)}>Resolve</button>
                </li>
              ))}
            </ul>
          )}
          {defects.length > 0 && (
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
                        <button onClick={() => void onDefectTriage(d.id, "triage")}>
                          Triage
                        </button>
                      )}{" "}
                      <button onClick={() => void onDefectTriage(d.id, "wont_fix")}>
                        Won't fix
                      </button>
                    </>
                  )}{" "}
                  {d.status === "scheduled" && (
                    <button onClick={() => void onDefectTriage(d.id, "resolve")}>
                      Resolve
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </>
      )}

      <h3>Steer</h3>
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
          <strong>Coordinator:</strong> {answer}
        </div>
      )}

      <h3>Project settings</h3>
      <fieldset className="exec-level" data-testid="exec-level">
        <legend>Command execution level</legend>
        {EXECUTION_LEVELS.map((l) => (
          <label key={l.value}>
            <input
              type="radio"
              name="execution-level"
              value={l.value}
              checked={execLevel === l.value}
              onChange={() => void onExecLevel(l.value)}
              aria-label={l.label}
            />{" "}
            {l.label}
            <span className="view-note"> — {l.hint}</span>
          </label>
        ))}
        {execLevelMsg !== null && <span role="status">{execLevelMsg}</span>}
      </fieldset>

      <h3>Coordinator model</h3>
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
    </section>
  );
}