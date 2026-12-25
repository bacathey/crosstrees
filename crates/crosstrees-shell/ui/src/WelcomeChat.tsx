// Welcome chat: the middle panel when no project is selected — and the
// first-run surface. A simple conversation with the coordinator's model:
// describe what you want to build. Project setup itself (model choices,
// workers, grilling) lives in the ProjectSetupWizard, opened from a
// freshly-created project.
import { useEffect, useRef, useState } from "react";
import {
  fetchOrchestratorSettings,
  saveOrchestratorSettings,
  sendDirective,
} from "./api";
import ModelProviderFields, {
  type ProviderFieldsValue,
} from "./components/ModelProviderFields";

interface ChatLine {
  role: "you" | "coordinator";
  text: string;
}

export default function WelcomeChat() {
  const [lines, setLines] = useState<ChatLine[]>([]);
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The coordinator's model (the indicator + the chat's brain).
  const [value, setValue] = useState<ProviderFieldsValue>({
    provider: "openai",
    baseUrl: "http://localhost:11434/v1",
    apiKey: "",
    model: "",
    modelPath: "",
  });
  const [configured, setConfigured] = useState(false);
  const [configuredPath, setConfiguredPath] = useState<string | null>(null);
  const [showModelSetup, setShowModelSetup] = useState(false);
  const [setupMode, setSetupMode] = useState<"local" | "cloud">("local");
  const bottomRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null) {
          setValue({
            provider: s.provider,
            baseUrl: s.base_url,
            apiKey: s.api_key ?? "",
            model: s.model,
            modelPath: s.model_path ?? "",
          });
          setConfigured(s.model.trim() !== "");
          setConfiguredPath(s.model_path);
        }
      } catch {
        /* first run: nothing configured yet */
      }
    })();
  }, []);

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ block: "nearest" });
  }, [lines]);

  const patch = (p: Partial<ProviderFieldsValue>) =>
    setValue((prev) => ({ ...prev, ...p }));

  const onSave = async () => {
    setError(null);
    try {
      // Local models are hosted by crosstrees on localhost — no URL to set.
      // The model name is the file's stem; the path travels beside it.
      const finalBaseUrl =
        setupMode === "local" ? "http://localhost:11434/v1" : value.baseUrl;
      const modelPath =
        setupMode === "local" && value.modelPath.trim() !== ""
          ? value.modelPath.trim()
          : null;
      await saveOrchestratorSettings({
        provider: value.provider,
        baseUrl: finalBaseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model.trim(),
        modelPath,
      });
      setConfigured(value.model.trim() !== "");
      setConfiguredPath(modelPath);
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
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="view welcome-chat" data-testid="welcome-chat">
      <h2>What are we building?</h2>

      {/* Model configuration state */}
      {!configured || showModelSetup ? (
        <div className="model-setup-prompt">
          {!configured && (
            <p className="view-note">
              <strong>First, configure the coordinator model.</strong> This model handles planning,
              steering, and project management. You can use a local model file or a cloud provider.
            </p>
          )}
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

              <ModelProviderFields
                mode={setupMode}
                value={value}
                onChange={patch}
              />

              <div className="setup-actions">
                <button
                  type="button"
                  className="back-button"
                  onClick={() => setShowModelSetup(false)}
                >
                  Back
                </button>
                <button type="submit" data-testid="save-model-config" disabled={value.model.trim() === ""}>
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
            Describe a new project and the coordinator will help you shape it.
          </p>
          <p className="view-note" style={{ fontSize: '0.8rem', marginTop: '0.3rem' }}>
            <strong>Coordinator:</strong> {value.provider} · {value.model}
          </p>
          {configuredPath !== null && (
            <p className="model-path-note" title={configuredPath}>
              {configuredPath}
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
  );
}