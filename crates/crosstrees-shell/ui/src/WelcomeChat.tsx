// Welcome chat: the middle panel when no project is selected — and the
// first-run surface — and, when given a project name, the setup surface of
// a freshly-created project (the grilling chat; the dashboard takes over
// once the conversation produces content). A simple conversation with the
// coordinator's model: describe what you want to build. The model indicator
// shows the configured coordinator model; the settings form is right here
// so a first-run user is never stuck.
import { useEffect, useRef, useState } from "react";
import {
  fetchOrchestratorSettings,
  saveOrchestratorSettings,
  sendDirective,
  type ProviderKind,
} from "./api";

interface ChatLine {
  role: "you" | "coordinator";
  text: string;
}

export default function WelcomeChat({
  projectName,
  onReply,
}: {
  /** Set when this chat initializes a freshly-created project. */
  projectName?: string;
  /** Fired after each coordinator reply (the init view re-checks content). */
  onReply?: () => void;
} = {}) {
  const [lines, setLines] = useState<ChatLine[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The coordinator's model (the indicator + the chat's brain).
  const [provider, setProvider] = useState<ProviderKind>("openai");
  const [baseUrl, setBaseUrl] = useState("http://localhost:11434/v1");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  const [configured, setConfigured] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [savedMsg, setSavedMsg] = useState<string | null>(null);
  const bottomRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null) {
          setProvider(s.provider);
          if (s.base_url) setBaseUrl(s.base_url);
          setApiKey(s.api_key ?? "");
          setModel(s.model);
          setConfigured(s.model.trim() !== "");
        }
      } catch {
        /* first run: nothing configured yet */
      }
    })();
  }, []);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);

  const onSave = async () => {
    setSavedMsg(null);
    setError(null);
    try {
      await saveOrchestratorSettings({
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey.trim(),
        model: model.trim(),
      });
      setConfigured(model.trim() !== "");
      setSavedMsg("saved");
      setShowSettings(false);
    } catch (e) {
      setError(String(e));
    }
  };

  const onSend = async () => {
    const text = input.trim();
    if (text === "" || busy) return;
    setBusy(true);
    setError(null);
    setLines((prev) => [...prev, { role: "you", text }]);
    setInput("");
    try {
      const answer = await sendDirective(text);
      setLines((prev) => [...prev, { role: "coordinator", text: answer }]);
      onReply?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="view welcome-chat" data-testid="welcome-chat">
      {projectName !== undefined ? (
        <h2 data-testid="init-heading">Setting up “{projectName}”</h2>
      ) : (
        <h2>What are we building?</h2>
      )}
      <p className="view-note">
        {projectName !== undefined
          ? "Describe what you want to build. The coordinator will ask what it needs to shape the project into a plan — the dashboard and board appear as soon as there's something to show."
          : "Describe a new project and the coordinator will help you shape it — or select a project on the left to pick up where it left off."}
      </p>
      {configured && (
        <p className="view-note" style={{ fontSize: '0.8rem', marginTop: '0.3rem', marginBottom: '0.5rem' }}>
          <strong>Coordinator model:</strong> {provider} · {model}. This model handles coordination, planning, and steering. Work execution can be delegated to other models (local or fleet) once the project is set up.
        </p>
      )}
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div className="chat-log" data-testid="chat-log">
        {lines.map((line, i) => (
          <p key={i} className={`chat-line chat-${line.role}`} data-testid={`chat-${line.role}`}>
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
          placeholder={
            configured
              ? "Describe the project you want to build…"
              : "Configure a model first (gear below), then describe your project…"
          }
          rows={3}
        />
        <div className="chat-footer">
          <span className="model-indicator" data-testid="model-indicator">
            {configured ? `${provider} · ${model}` : "no model configured"}
          </span>
          <button
            type="button"
            data-testid="chat-settings-toggle"
            onClick={() => setShowSettings((v) => !v)}
            aria-label="Model settings"
          >
            ⚙
          </button>
          <button type="submit" data-testid="chat-send" disabled={busy || input.trim() === ""}>
            {busy ? "Thinking…" : "Send"}
          </button>
        </div>
      </form>
      {showSettings && (
        <form
          className="orchestrator-settings"
          onSubmit={(e) => {
            e.preventDefault();
            void onSave();
          }}
        >
          <p className="view-note" style={{ margin: '0 0 0.6rem', fontSize: '0.85rem' }}>
            <strong>Coordinator model</strong> — used for planning, steering, and project management. Work execution models can be configured separately per worker.
          </p>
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
          <button type="submit" data-testid="chat-settings-save">
            Save
          </button>
          {savedMsg !== null && <span role="status">{savedMsg}</span>}
        </form>
      )}
    </section>
  );
}