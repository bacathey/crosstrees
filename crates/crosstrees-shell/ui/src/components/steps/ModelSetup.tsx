// Step 1: Choose the coordination model. The coordinator's model handles
// planning, steering and project management; work can later be delegated to
// other models (step 2). Local models are named by their file (filename
// minus extension) and the file's path is kept beside the name. The
// configured model presents as a clean card; a Test button probes the
// endpoint and auto-detects the harness interface (OpenAI-compatible or
// Anthropic), adjusting the provider selection when they disagree.
import { useEffect, useState } from "react";
import {
  fetchOrchestratorSettings,
  probeModelEndpoint,
  saveOrchestratorSettings,
  type EndpointProbe,
} from "../../api";
import ModelProviderFields, {
  type ProviderFieldsValue,
} from "../ModelProviderFields";

const LOCAL_HOST_URL = "http://localhost:11434/v1";

/** One-line verdict of a probe, phrased for the operator. */
function probeSummary(probe: EndpointProbe, requestedModel: string): string {
  if (!probe.healthy) return `✗ ${probe.detail}`;
  const iface =
    probe.interface === "anthropic"
      ? "✓ Anthropic interface detected"
      : "✓ OpenAI-compatible interface detected";
  const model = requestedModel.trim();
  if (model === "") return iface;
  if (probe.model_found === true) return `${iface} · model available`;
  if (probe.model_found === false) {
    const offered = probe.models
      .map((m) => m.id)
      .slice(0, 5)
      .join(", ");
    return `${iface} · model “${model}” not offered${offered !== "" ? ` (endpoint lists: ${offered})` : ""}`;
  }
  return iface;
}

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
  const [showModelSetup, setShowModelSetup] = useState(false);
  const [setupMode, setSetupMode] = useState<"local" | "cloud">("local");
  const [error, setError] = useState<string | null>(null);
  // Probe verdicts: `summary` for display, plus the detected interface so
  // the provider selection can be auto-adjusted.
  const [cardProbe, setCardProbe] = useState<string | null>(null);
  const [formProbe, setFormProbe] = useState<string | null>(null);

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

  const isLocal = value.modelPath.trim() !== "";

  const onSave = async () => {
    setError(null);
    try {
      // Local models are hosted by crosstrees on localhost — no URL to set.
      // The model name is the file's stem; the path travels beside it.
      const finalBaseUrl = isLocal ? LOCAL_HOST_URL : value.baseUrl;
      await saveOrchestratorSettings({
        provider: value.provider,
        baseUrl: finalBaseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model.trim(),
        modelPath: isLocal ? value.modelPath.trim() : null,
      });
      setConfigured(true);
      setShowModelSetup(false);
      onComplete();
    } catch (e) {
      setError(String(e));
    }
  };

  // Test the endpoint behind the current form values. The probe
  // auto-determines the harness interface; when it disagrees with the
  // provider selection, the selection is adjusted to match.
  const onTest = async (): Promise<string | null> => {
    setError(null);
    try {
      const baseUrl = isLocal ? LOCAL_HOST_URL : value.baseUrl.trim();
      const probe = await probeModelEndpoint({
        baseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model.trim(),
      });
      const detected: "openai" | "anthropic" =
        probe.interface === "anthropic" ? "anthropic" : "openai";
      patch({ provider: detected });
      return probeSummary(probe, value.model);
    } catch (e) {
      setError(String(e));
      return null;
    }
  };

  // The configured card's Test button probes the saved settings.
  const onTestConfigured = async () => {
    setError(null);
    setCardProbe(null);
    try {
      const baseUrl = isLocal ? LOCAL_HOST_URL : value.baseUrl;
      const probe = await probeModelEndpoint({
        baseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model,
      });
      setCardProbe(probeSummary(probe, value.model));
    } catch (e) {
      setError(String(e));
    }
  };

  // "Change model" re-opens the form, prefilled with the current settings
  // and in the mode (local file vs cloud) that matches them.
  const onChangeModel = () => {
    setSetupMode(isLocal ? "local" : "cloud");
    setFormProbe(null);
    setShowModelSetup(true);
  };

  if (configured && !showModelSetup) {
    return (
      <div className="step-complete">
        <p className="view-note">
          <strong>Coordination model.</strong> This model handles planning, steering and
          project management tasks requiring AI. Project task work can be delegated to
          other models to take advantage of differing model capabilities.
        </p>
        <div className="worker-item" data-testid="coordinator-model-card">
          <span className="worker-status">🟢</span>{" "}
          <span className="worker-name">
            <strong>{value.model}</strong>
          </span>{" "}
          <span className="badge" data-testid="coordinator-model-kind">
            {isLocal ? "local" : value.provider}
          </span>{" "}
          <span className="view-note">
            {isLocal
              ? "hosted by crosstrees"
              : value.provider === "anthropic"
                ? "Anthropic Messages API"
                : "OpenAI-compatible endpoint"}
          </span>
        </div>
        {isLocal && (
          <p className="model-path-note" title={value.modelPath}>
            {value.modelPath}
          </p>
        )}
        {!isLocal && (
          <p className="model-path-note" title={value.baseUrl}>
            {value.baseUrl}
          </p>
        )}
        {cardProbe !== null && (
          <p
            className={cardProbe.startsWith("✗") ? "error" : "success-message"}
            data-testid="coordinator-probe"
          >
            {cardProbe}
          </p>
        )}
        {error !== null && (
          <p role="alert" className="error">
            {error}
          </p>
        )}
        <div className="step-actions">
          <button type="button" className="primary-button" onClick={onComplete}>
            Continue →
          </button>{" "}
          <button
            type="button"
            data-testid="test-coordinator-model"
            onClick={() => void onTestConfigured()}
          >
            Test connection
          </button>{" "}
          <button
            type="button"
            className="link-button"
            data-testid="change-model"
            onClick={onChangeModel}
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

      {!showModelSetup && !configured ? (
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
          <h3>
            {isLocal || setupMode === "local" ? "Local Model" : "Cloud Provider"}
          </h3>

          <ModelProviderFields
            mode={setupMode}
            value={value}
            onChange={patch}
          />

          {formProbe !== null && (
            <p
              className={formProbe.startsWith("✗") ? "error" : "success-message"}
              data-testid="model-probe"
            >
              {formProbe}
            </p>
          )}
          {error !== null && (
            <p role="alert" className="error">
              {error}
            </p>
          )}

          <div className="setup-actions">
            <button
              type="button"
              className="back-button"
              onClick={() => setShowModelSetup(false)}
            >
              Back
            </button>{" "}
            <button
              type="button"
              data-testid="test-model-endpoint"
              disabled={
                setupMode === "cloud" &&
                (value.baseUrl.trim() === "" || value.model.trim() === "")
              }
              onClick={() => {
                void onTest().then(setFormProbe);
              }}
            >
              Test connection
            </button>{" "}
            <button
              type="submit"
              data-testid="save-model-config"
              disabled={value.model.trim() === ""}
            >
              Save & Continue
            </button>
          </div>
        </form>
      )}
    </div>
  );
}