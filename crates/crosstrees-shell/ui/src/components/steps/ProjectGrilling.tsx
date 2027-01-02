// Step 5: Project grilling — the chat interface for describing the project.
// The most "traditional chat window" moment of setup: the operator describes
// the project, the coordinator shapes the answers into application
// documentation. The transcript is the shared setup conversation, so the
// same window carries into building the work plan — one conversation, not
// two. Finishing the first exchange moves on to the wizard's final step.
import { useEffect, useState } from "react";
import { fetchOrchestratorSettings, sendDirective } from "../../api";
import { useCoordinatorStatus } from "../../coordinatorPresence";
import CoordinatorChat from "../CoordinatorChat";
import CoverageChecklist from "../CoverageChecklist";
import { appendSetupChatLine } from "../../setupChat";

export default function ProjectGrilling({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [busy, setBusy] = useState(false);
  // Bumped after every exchange so the coverage checklist re-reads what
  // the coordinator recorded during the run.
  const [coverageKey, setCoverageKey] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [configured, setConfigured] = useState(false);
  // The coordinator model the grilling runs against — a chip in the
  // composer footer, next to Send, where model feedback lives.
  const [modelLabel, setModelLabel] = useState<string | null>(null);
  // The live status line while the coordinator works (engine start, model
  // load, generation) — visible feedback instead of a frozen spinner.
  const statusText = useCoordinatorStatus(busy);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null && s.model.trim() !== "") {
          setConfigured(true);
          setModelLabel(s.model.trim());
        }
      } catch {
        // Ignore
      }
    })();
  }, []);

  const onSend = async (text: string) => {
    if (busy || !configured) return;
    setBusy(true);
    setError(null);
    appendSetupChatLine({ role: "you", text });
    try {
      const answer = await sendDirective(text, "grilling");
      appendSetupChatLine({ role: "coordinator", text: answer });
      setCoverageKey((k) => k + 1);
      // The conversation has begun: the grilling step is complete and the
      // wizard moves on to building the work plan from what was described.
      onComplete();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!configured) {
    return (
      <div className="grilling-step">
        <p className="error">
          Coordinator model not configured. Use Back to return to the first step and
          choose a model.
        </p>
      </div>
    );
  }

  return (
    <div className="grilling-step">
      <p className="view-note">
        <strong>Describe your project.</strong> The conversation continues into
        planning — the same window, one thread.
      </p>

      <CoverageChecklist refreshKey={coverageKey} />

      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <CoordinatorChat
        logTestId="chat-log"
        inputTestId="chat-input"
        sendTestId="chat-send"
        placeholder="Describe the project you want to build…"
        busy={busy}
        statusText={statusText}
        chips={
          modelLabel !== null ? (
            <span className="composer-chip" data-testid="grilling-model">
              {modelLabel}
            </span>
          ) : null
        }
        onSend={(text) => void onSend(text)}
      />
    </div>
  );
}