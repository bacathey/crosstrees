// Step 1: Choose the coordination model. The coordinator's model handles
// planning, steering and project management; work can later be delegated to
// other models (step 2).
import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  fetchOrchestratorSettings,
  saveOrchestratorSettings,
  type ProviderKind,
} from "../../api";

export default function ModelSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [provider, setProvider] = useState<ProviderKind>("openai");
  const [baseUrl, setBaseUrl] = useState("http://localhost:11434/v1");
  const [apiKey, setApiKey] = useState("");
  const [model, setModel] = useState("");
  const [configured, setConfigured] = useState(false);
  const [showModelSetup, setShowModelSetup] = useState(false);
  const [setupMode, setSetupMode] = useState<"local" | "cloud">("local");
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (cancelled || s === null) return;
        setProvider(s.provider);
        if (s.base_url) setBaseUrl(s.base_url);
        setApiKey(s.api_key ?? "");
        setModel(s.model);
        // A model is already configured (settings are global): show it as
        // done — the operator confirms with Continue rather than being
        // auto-advanced past the step.
        if (s.model.trim() !== "") {
          setConfigured(true);
        }
      } catch {
        /* first run: nothing configured yet */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const onSave = async () => {
    setError(null);
    try {
      // Local models are hosted by crosstrees on localhost — no URL to set.
      const finalBaseUrl =
        setupMode === "local" ? "http://localhost:11434/v1" : baseUrl;

      await saveOrchestratorSettings({
        provider,
        baseUrl: finalBaseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey.trim(),
        model: model.trim(),
      });
      setConfigured(true);
      setShowModelSetup(false);
      onComplete();
    } catch (e) {
      setError(String(e));
    }
  };

  if (configured) {
    return (
      <div className="step-complete">
        <p className="view-note">
          <strong>Coordination model.</strong> This model handles planning, steering and
          project management. Work can be delegated to other models if desired.
        </p>
        <p className="success-message">
          ✓ Coordinator model configured: <strong>{provider} · {model}</strong>
        </p>
        <div className="step-actions">
          <button type="button" className="primary-button" onClick={onComplete}>
            Continue →
          </button>{" "}
          <button
            type="button"
            className="link-button"
            onClick={() => setShowModelSetup(true)}
          >
            Change model
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="model-setup-step">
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
                        // Hidden files (dotfiles) are toggled with Ctrl+H in the
                        // GTK file chooser; there is no programmatic parameter.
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
                  data-testid="cloud-model-name"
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
  );
}