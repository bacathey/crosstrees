// Step 1: Choose the coordination model. The coordinator's model handles
// planning, steering and project management; work can later be delegated to
// other models (step 2). Local models are served by a local engine (ADR
// 0029): the operator picks the engine (Ollama / llama.cpp / LM Studio /
// custom endpoint), crosstrees can start the ones it knows, and the model
// is named by its file (filename minus extension). A Test button probes the
// endpoint, auto-detects the harness interface, and reports which engine
// serves the model.
import { useEffect, useState } from "react";
import {
  detectEngineForModel,
  fetchOrchestratorSettings,
  getLocalEngine,
  probeModelEndpoint,
  saveOrchestratorSettings,
  setLocalEngine,
  type EngineKindKey,
  type EndpointProbe,
} from "../../api";
import EngineSelector from "../EngineSelector";
import ModelProviderFields, {
  type ProviderFieldsValue,
} from "../ModelProviderFields";

/** Human name for an engine key (probe verdicts). */
const ENGINE_LABELS: Record<string, string> = {
  ollama: "Ollama",
  llama_cpp: "llama.cpp",
  lm_studio: "LM Studio",
  custom: "the custom endpoint",
};

/** The base URL a local engine serves on. */
function engineBaseUrl(kind: EngineKindKey, port: number | null): string {
  if (kind === "custom") return "";
  return `http://127.0.0.1:${port ?? 8931}/v1`;
}

/** One-line verdict of a probe, phrased for the operator. */
function probeSummary(probe: EndpointProbe, requestedModel: string, engineKey: string | null): string {
  if (!probe.healthy) return `✗ ${probe.detail}`;
  const iface =
    probe.interface === "anthropic"
      ? "✓ Anthropic interface detected"
      : "✓ OpenAI-compatible interface detected";
  const servedBy =
    engineKey !== null && ENGINE_LABELS[engineKey] !== undefined
      ? ` · served by ${ENGINE_LABELS[engineKey]}`
      : "";
  const model = requestedModel.trim();
  if (model === "") return iface + servedBy;
  if (probe.model_found === true) return `${iface} · model available${servedBy}`;
  if (probe.model_found === false) {
    const offered = probe.models
      .map((m) => m.id)
      .slice(0, 5)
      .join(", ");
    return `${iface} · model “${model}” not offered${offered !== "" ? ` (endpoint lists: ${offered})` : ""}${servedBy}`;
  }
  return iface + servedBy;
}

export default function ModelSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [value, setValue] = useState<ProviderFieldsValue>({
    provider: "openai",
    baseUrl: "",
    apiKey: "",
    model: "",
    modelPath: "",
  });
  const [configured, setConfigured] = useState(false);
  const [showModelSetup, setShowModelSetup] = useState(false);
  const [setupMode, setSetupMode] = useState<"local" | "cloud">("local");
  const [error, setError] = useState<string | null>(null);
  // The local engine choice (ADR 0029): which engine hosts local models,
  // and the port it serves on.
  const [engineKind, setEngineKind] = useState<EngineKindKey | null>(null);
  const [enginePort, setEnginePort] = useState<number | null>(null);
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
      try {
        const choice = await getLocalEngine();
        if (!cancelled) {
          setEngineKind(choice.kind);
          setEnginePort(choice.port);
        }
      } catch {
        /* defaults stand */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const patch = (p: Partial<ProviderFieldsValue>) =>
    setValue((prev) => ({ ...prev, ...p }));

  const isLocal = value.modelPath.trim() !== "";

  /** The base URL the current local configuration resolves to. */
  const localUrl = (): string => {
    if (engineKind === "custom") return value.baseUrl.trim();
    return engineBaseUrl(engineKind ?? "llama_cpp", enginePort);
  };

  const onEngineSelect = (kind: EngineKindKey, port: number | null) => {
    setEngineKind(kind);
    setEnginePort(port);
    void setLocalEngine({ kind, port }).catch(() => {
      /* selection is re-recorded on save */
    });
  };

  const onSave = async () => {
    setError(null);
    // A custom engine has no default URL: saving without one would store an
    // unusable endpoint. The Test button already refuses; Save must too.
    if (
      setupMode === "local" &&
      engineKind === "custom" &&
      value.baseUrl.trim() === ""
    ) {
      setError(
        "Enter the custom engine's endpoint URL, or pick a first-class engine.",
      );
      return;
    }
    try {
      // Local models are served by the chosen engine (ADR 0029); the model
      // name is the file's stem and the path travels beside it.
      const finalBaseUrl = isLocal ? localUrl() : value.baseUrl;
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
  // provider selection, the selection is adjusted to match. A successful
  // probe also reports which engine serves the model.
  const onTest = async (): Promise<string | null> => {
    setError(null);
    try {
      const baseUrl = isLocal ? localUrl() : value.baseUrl.trim();
      const model = value.model.trim();
      const probe = await probeModelEndpoint({
        baseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model,
      });
      const detected: "openai" | "anthropic" =
        probe.interface === "anthropic" ? "anthropic" : "openai";
      patch({ provider: detected });
      const engineKey =
        probe.healthy && model !== ""
          ? await detectEngineForModel({ model }).catch(() => null)
          : null;
      return probeSummary(probe, model, engineKey);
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
      const baseUrl = isLocal ? localUrl() : value.baseUrl;
      const probe = await probeModelEndpoint({
        baseUrl,
        apiKey: value.apiKey.trim() === "" ? null : value.apiKey.trim(),
        model: value.model,
      });
      const engineKey = probe.healthy
        ? await detectEngineForModel({ model: value.model }).catch(() => null)
        : null;
      setCardProbe(probeSummary(probe, value.model, engineKey));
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

          {setupMode === "local" && (
            <>
              <p className="view-note" style={{ fontSize: "0.85rem", margin: "0 0 0.5rem" }}>
                The engine that serves local models:
              </p>
              <EngineSelector
                selected={engineKind}
                modelPath={value.modelPath}
                onSelect={onEngineSelect}
              />
              {engineKind === "custom" && (
                <label>
                  Endpoint URL
                  <input
                    aria-label="Local endpoint URL"
                    data-testid="custom-endpoint-url"
                    value={value.baseUrl}
                    onChange={(e) => patch({ baseUrl: e.target.value })}
                    placeholder="http://127.0.0.1:8000/v1"
                  />
                </label>
              )}
            </>
          )}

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
                (setupMode === "cloud" &&
                  (value.baseUrl.trim() === "" || value.model.trim() === "")) ||
                (setupMode === "local" &&
                  engineKind === "custom" &&
                  (value.baseUrl.trim() === "" || value.model.trim() === ""))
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