// The coordinator chat surface shared by the setup's chat steps (grilling,
// work-plan build-out). Organized like a modern assistant chat: your
// messages are right-aligned bubbles, the coordinator's replies are plain
// left-aligned text under a quiet speaker caption, and all model feedback
// lives in one place — the composer footer carries the model chip(s) and
// the live status line (engine start, model load, generation) instead of
// scattered notes above the log. The transcript is deliberately subdued
// (boxless, muted tones) so the composer reads as the active element. The
// transcript itself is the shared setup
// conversation (setupChat), so consecutive chat steps show one window.
import { type ReactNode, useEffect, useRef, useState } from "react";
import { useSetupChat } from "../setupChat";

export default function CoordinatorChat({
  logTestId,
  inputTestId,
  sendTestId,
  placeholder,
  busy,
  statusText,
  chips,
  onSend,
}: {
  logTestId: string;
  inputTestId: string;
  sendTestId: string;
  placeholder: string;
  busy: boolean;
  /** Live "what is the model doing" line; shown in the composer while busy. */
  statusText: string | null;
  /** Model chips (name the models this step runs against), composer footer. */
  chips?: ReactNode;
  onSend: (text: string) => void;
}) {
  const lines = useSetupChat();
  const [input, setInput] = useState("");
  const bottomRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);

  const submit = (e: React.FormEvent) => {
    e.preventDefault();
    const text = input.trim();
    if (text === "" || busy) return;
    setInput("");
    onSend(text);
  };

  return (
    <>
      <div className="chat-log" data-testid={logTestId}>
        {lines.map((line, i) =>
          line.role === "you" ? (
            <div key={i} className="chat-msg chat-you">
              {line.text}
            </div>
          ) : (
            <div key={i} className="chat-msg chat-coordinator">
              <span className="chat-speaker">Coordinator</span>
              <p>{line.text}</p>
            </div>
          ),
        )}
        <div ref={bottomRef} />
      </div>

      <form className="chat-form chat-composer" onSubmit={submit}>
        <textarea
          aria-label="Message"
          data-testid={inputTestId}
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder={placeholder}
          rows={3}
        />
        <div className="chat-footer">
          {busy && statusText !== null ? (
            <p className="chat-line chat-status" role="status" data-testid="chat-status">
              {statusText}
            </p>
          ) : null}
          {chips}
          <button
            type="submit"
            data-testid={sendTestId}
            disabled={busy || input.trim() === ""}
          >
            {busy ? "Thinking…" : "Send"}
          </button>
        </div>
      </form>
    </>
  );
}