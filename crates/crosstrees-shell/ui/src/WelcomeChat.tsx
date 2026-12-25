// Welcome chat: the middle panel when no project is selected — and the
// first-run surface — and, when given a project name, the setup surface of
// a freshly-created project (the grilling chat; the dashboard takes over
// once the conversation produces content). A simple conversation with the
// coordinator's model: describe what you want to build.
import { useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import SetupChecklist from "./components/SetupChecklist";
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
  const [showModelSetup, setShowModelSetup] = useState(false);
  const [setupMode, setSetupMode] = useState<"local" | "cloud">("local");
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
          const hasModel = s.model.trim() !== "";
          setConfigured(hasModel);
          // Auto-open model setup if not configured yet.
          if (!hasModel) {
            setShowModelSetup(true);
          }
        }
      } catch {
        /* first run: nothing configured yet */
        setShowModelSetup(true);
      }
    })();
  }, []);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);

  const onSave = async () => {
    setError(null);
    try {
      // For local models, use a default localhost URL (crosstrees will host it)
      const finalBaseUrl = setupMode === "local" 
        ? "http://localhost:11434/v1" 
        : baseUrl;
      
      await saveOrchestratorSettings({
        provider,
        baseUrl: finalBaseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey.trim(),
        model: model.trim(),
      });
      setConfigured(model.trim() !== "");
      setShowModelSetup(false);
    } catch (e) {
      setError(String(e));
    }
  };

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
      onReply?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <section className="view welcome-chat" data-testid="welcome-chat">
      {projectName !== undefined ? (
        <h2 data-testid="init-heading">Setting up “{projectName}”</h2>
      ) : (
        <h2>What are we building?</h2>
      )}
      
      {/* Model configuration state */}
      {!configured ? (
        <div className="model-setup-prompt">
          <p className="view-note">
            <strong>First, configure the coordinator model.</strong> This model handles planning,
            steering, and project management. You can use a local model file or a cloud provider.
          </p>
          {!showModelSetup ? (
            <div className="model-setup-choices">
              <button
                type="button"
                className="model-choice-button"
                data-testid="setup-local-model"
                onClick={() => {
                  setSetupMode("local");
                  setShowModelSetup(true);
                }}
              >
                <strong>Use a local model</strong>
                <span>Pick a model file from disk (crosstrees will host it)</span>
              </button>
              <button
                type="button"
                className="model-choice-button"
                data-testid="setup-cloud-model"
                onClick={() => {
                  setSetupMode("cloud");
                  setShowModelSetup(true);
                }}
              >
                <strong>Use a cloud provider</strong>
                <span>OpenAI, Anthropic, or custom endpoint</span>
              </button>
            </div>
          ) : (
            <form
              className="model-setup-form"
              onSubmit={(e) => {
                e.preventDefault();
                void onSave();
              }}
            >
              <h3>{setupMode === "local" ? "Local Model" : "Cloud Provider"}</h3>

              {setupMode === "local" ? (
                <>
                  <p className="view-note" style={{ fontSize: '0.85rem', margin: '0 0 0.8rem' }}>
                    Select a model file from your disk. Crosstrees will host it locally.
                  </p>
                  <div className="file-picker-row">
                    <label style={{ flex: 1 }}>
                      Model file
                      <input
                        aria-label="Local model file path"
                        data-testid="local-model-path"
                        value={model}
                        onChange={(e) => setModel(e.target.value)}
                        placeholder="Click Browse to select a model file…"
                        readOnly
                      />
                    </label>
                    <button
                      type="button"
                      className="browse-button"
                      data-testid="browse-model-file"
                      onClick={async () => {
                        try {
                          const selected = await open({
                            multiple: false,
                            directory: false,
                            // Note: Hidden files (starting with .) are controlled by the OS file manager.
                            // On Linux/GTK, users can press Ctrl+H to toggle hidden file visibility.
                            filters: [
                              {
                                name: "Model files",
                                extensions: ["gguf", "ggml", "bin", "safetensors", "model"],
                              },
                              {
                                name: "All files",
                                extensions: ["*"],
                              },
                            ],
                          });
                          if (selected && typeof selected === "string") {
                            setModel(selected);
                          }
                        } catch (e) {
                          console.error("File dialog error:", e);
                        }
                      }}
                    >
                      Browse…
                    </button>
                  </div>
                </>
              ) : (
                <>
                  <label>
                    Provider
                    <select
                      aria-label="Cloud provider"
                      value={provider}
                      onChange={(e) => setProvider(e.target.value as ProviderKind)}
                    >
                      <option value="openai">OpenAI</option>
                      <option value="anthropic">Anthropic</option>
                    </select>
                  </label>
                  <label>
                    Base URL
                    <input
                      aria-label="Cloud provider base URL"
                      value={baseUrl}
                      onChange={(e) => setBaseUrl(e.target.value)}
                    />
                  </label>
                  <label>
                    API key
                    <input
                      aria-label="Cloud provider API key"
                      type="password"
                      value={apiKey}
                      onChange={(e) => setApiKey(e.target.value)}
                    />
                  </label>
                  <label>
                    Model
                    <input
                      aria-label="Cloud provider model"
                      value={model}
                      onChange={(e) => setModel(e.target.value)}
                      placeholder="e.g. gpt-4, claude-3-opus"
                    />
                  </label>
                </>
              )}

              <div className="setup-actions">
                <button
                  type="button"
                  className="back-button"
                  onClick={() => setShowModelSetup(false)}
                >
                  Back
                </button>
                <button type="submit" data-testid="save-model-config" disabled={model.trim() === ""}>
                  Save & Continue
                </button>
                {error && <span role="alert" className="error">{error}</span>}
              </div>
            </form>
          )}
        </div>
      ) : (
        <>
          {/* Configured: show the chat interface */}
          <p className="view-note">
            {projectName !== undefined
              ? "Describe what you want to build. The coordinator will ask what it needs to shape the project into a plan."
              : "Describe a new project and the coordinator will help you shape it."}
          </p>
          <p className="view-note" style={{ fontSize: '0.8rem', marginTop: '0.3rem' }}>
            <strong>Coordinator:</strong> {provider} · {model}
          </p>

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
              placeholder="Describe the project you want to build…"
              rows={3}
            />
            <div className="chat-footer">
              <button
                type="button"
                className="link-button"
                onClick={() => setShowModelSetup(true)}
              >
                Change model
              </button>
              <button type="submit" data-testid="chat-send" disabled={busy || input.trim() === ""}>
                {busy ? "Thinking…" : "Send"}
              </button>
            </div>
          </form>
        </>
      )}
      </section>
      {projectName !== undefined && (
        <SetupChecklist />
      )}
    </>
  );
}