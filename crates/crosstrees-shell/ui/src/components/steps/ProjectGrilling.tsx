// Step 4: Project grilling — the chat interface for describing the project.
// The most "traditional chat window" moment of setup: the operator describes
// the project, the coordinator shapes it into a plan. The dashboard takes
// over as soon as the conversation produces content.
import { useEffect, useRef, useState } from "react";
import { fetchOrchestratorSettings, sendDirective } from "../../api";

interface ChatLine {
  role: "you" | "coordinator";
  text: string;
}

export default function ProjectGrilling({
  onComplete,
  onReply,
}: {
  onComplete: () => void;
  /** Fired after each coordinator reply (the project view re-checks content). */
  onReply?: () => void;
}) {
  const [lines, setLines] = useState<ChatLine[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [configured, setConfigured] = useState(false);
  const bottomRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null && s.model.trim() !== "") {
          setConfigured(true);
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
      // The conversation has begun: the grilling step is complete. The
      // project view re-checks for content and flips to the dashboard as
      // soon as the coordinator has produced a plan or work orders.
      onComplete();
      onReply?.();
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
        <strong>Describe your project.</strong> The coordinator will ask questions to shape
        your project into a plan. The dashboard and board will appear as soon as there's
        something to show.
      </p>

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