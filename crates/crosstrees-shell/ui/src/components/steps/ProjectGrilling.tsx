// Step 5: Project grilling — the chat interface for describing the project.
// The most "traditional chat window" moment of setup: the operator describes
// the project, the coordinator shapes the answers into application
// documentation. Finishing the conversation moves on to building the work
// plan, the wizard's final step.
import { useEffect, useRef, useState } from "react";
import { fetchOrchestratorSettings, sendDirective } from "../../api";
import { useCoordinatorStatus } from "../../coordinatorPresence";

interface ChatLine {
  role: "you" | "coordinator";
  text: string;
}

export default function ProjectGrilling({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [lines, setLines] = useState<ChatLine[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [configured, setConfigured] = useState(false);
  // The coordinator model the grilling runs against, for the page header.
  const [modelLabel, setModelLabel] = useState<string | null>(null);
  // The live status line while the coordinator works (engine start, model
  // load, generation) — visible feedback instead of a frozen spinner.
  const statusText = useCoordinatorStatus(busy);
  const bottomRef = useRef<HTMLDivElement>(null);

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
        <strong>Describe your project.</strong> The coordinator will ask questions and
        shape your answers into the project's application docs. When the conversation
        feels right, continue to building the work plan.
      </p>
      {modelLabel !== null && (
        <p className="view-note model-note" data-testid="grilling-model">
          Coordinator model: <strong>{modelLabel}</strong>
        </p>
      )}

      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}

      <div className="chat-log" data-testid="chat-log">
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
          data-testid="chat-input"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder="Describe the project you want to build…"
          rows={3}
        />
        <div className="chat-footer">
          <button type="submit" data-testid="chat-send" disabled={busy || input.trim() === ""}>
            {busy ? "Thinking…" : "Send"}
          </button>
        </div>
      </form>
    </div>
  );
}