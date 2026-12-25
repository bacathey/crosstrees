// Step 1: Choose the coordination model. The coordinator's model handles
// planning, steering and project management; work can later be delegated to
// other models (step 2). Local models are named by their file (filename
// minus extension) and the file's path is kept beside the name.
import { useEffect, useState } from "react";
import {
  fetchOrchestratorSettings,
  saveOrchestratorSettings,
} from "../../api";
import ModelProviderFields, {
  type ProviderFieldsValue,
} from "../ModelProviderFields";

export default function ModelSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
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
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (cancelled || s === null) return;
        setValue({
          provider: s.provider,
          baseUrl: s.base_url,
          apiKey: s.api_key ?? "",
          model: s.model,
          modelPath: s.model_path ?? "",
        });
        // A model is already configured (settings are global): show it as
        // done — the operator confirms with Continue rather than being
        // auto-advanced past the step.
        if (s.model.trim() !== "") {
          setConfigured(true);
          setConfiguredPath(s.model_path);
        }
      } catch {
        /* first run: nothing configured yet */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const patch = (p: Partial<ProviderFieldsValue>) =>
    setValue((prev) => ({ ...prev, ...p }));

  const onSave = async () => {
    setError(null);
    try {
      // Local models are hosted by crosstrees on localhost — no URL to set.
      // The model name is the file's stem; the path travels beside it.
      const finalBaseUrl =
        setupMode === "local" ? "http://localhost:11434/v1" : value.baseUrl;
      await saveOrchestratorSettings({
        provider: value.provider,
        baseUrl: finalBaseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model.trim(),
        modelPath:
          setupMode === "local" && value.modelPath.trim() !== ""
            ? value.modelPath.trim()
            : null,
      });
      setConfigured(true);
      setConfiguredPath(
        setupMode === "local" && value.modelPath.trim() !== ""
          ? value.modelPath.trim()
          : null,
      );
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
          project management tasks requiring AI. Project task work can be delegated to
          other models to take advantage of differing model capabilities.
        </p>
        <p className="success-message">
          ✓ Coordinator model configured:{" "}
          <strong>
            {value.provider} · {value.model}
          </strong>
        </p>
        {configuredPath !== null && (
          <p className="model-path-note" title={configuredPath}>
            {configuredPath}
          </p>
        )}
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
  );
}