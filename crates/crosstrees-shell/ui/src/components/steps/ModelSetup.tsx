// Step 1: Choose the coordination model. The coordinator's model handles
// planning, steering and project management; work can later be delegated to
// other models (step 2). The coordinator model is a **local** one: a model
// file on disk that crosstrees hosts on a local engine (ADR 0029) — the
// same picker the work-model step uses (OS file dialog, Hugging Face
// discovery, Test button). The configured card groups everything about the
// model — name, engine chip, path, probe verdict — with the Test connection
// and Change model actions beside it.
import { useEffect, useState } from "react";
import {
  detectEngineForModel,
  fetchOrchestratorSettings,
  getLocalEngine,
  probeModelEndpoint,
  revealPathInFolder,
  saveOrchestratorSettings,
  setLocalEngine,
  type EngineKindKey,
} from "../../api";
import { modelNameFromPath, truncatePath } from "../../modelName";
import { ENGINE_LABELS, probeSummary } from "../../probe";
import type { OnControl } from "../../stepControl";
import EngineSelector from "../EngineSelector";
import LocalModelPicker from "../LocalModelPicker";
import { type ProviderFieldsValue } from "../ModelProviderFields";

/** The base URL a local engine serves on. */
function engineBaseUrl(kind: EngineKindKey, port: number | null): string {
  if (kind === "custom") return "";
  return `http://127.0.0.1:${port ?? 8931}/v1`;
}

export default function ModelSetup({
  onControl,
}: {
  onControl?: OnControl;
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
  const [error, setError] = useState<string | null>(null);
  // The local engine choice (ADR 0029): which engine hosts local models,
  // and the port it serves on.
  const [engineKind, setEngineKind] = useState<EngineKindKey | null>(null);
  const [enginePort, setEnginePort] = useState<number | null>(null);
  // The configured card's probe verdict, and the engine serving the model
  // (rendered as a chip).
  const [cardProbe, setCardProbe] = useState<string | null>(null);
  const [engineKey, setEngineKey] = useState<string | null>(null);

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
          // A local model earns an engine chip once we know which running
          // engine serves it (advisory; the "local" fallback stands).
          if ((s.model_path ?? "").trim() !== "") {
            detectEngineForModel({ model: s.model })
              .then((key) => {
                if (!cancelled) setEngineKey(key);
              })
              .catch(() => {
                /* the chip falls back to "local" */
              });
          }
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

  // The footer Next carries the operator past this step once a coordination
  // model is configured; until then it is parked with an explanation.
  useEffect(() => {
    onControl?.(
      configured
        ? { ready: true }
        : {
            ready: false,
            hint: "Save a coordination model to continue.",
          },
    );
  }, [configured, onControl]);
  useEffect(() => () => onControl?.(null), [onControl]);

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
    // unusable endpoint.
    if (engineKind === "custom" && value.baseUrl.trim() === "") {
      setError(
        "Enter the custom engine's endpoint URL, or pick a first-class engine.",
      );
      return;
    }
    if (value.modelPath.trim() === "") {
      setError("Choose a model file first.");
      return;
    }
    try {
      // Best-effort interface detection: first-class engines are
      // OpenAI-compatible; a custom endpoint might speak Anthropic. A
      // failing probe leaves the OpenAI-compatible default — the picker's
      // Test button is where verdicts are reported.
      let provider: "openai" | "anthropic" = "openai";
      try {
        const probe = await probeModelEndpoint({
          baseUrl: localUrl(),
          apiKey: null,
          model: value.model.trim(),
        });
        if (probe.healthy) {
          provider = probe.interface === "anthropic" ? "anthropic" : "openai";
        }
      } catch {
        /* the OpenAI-compatible default stands */
      }
      // Local models are served by the chosen engine (ADR 0029); the model
      // name is the file's stem and the path travels beside it.
      await saveOrchestratorSettings({
        provider,
        baseUrl: localUrl(),
        apiKey: null,
        model: value.model.trim(),
        modelPath: value.modelPath.trim(),
      });
      setConfigured(true);
      setShowModelSetup(false);
    } catch (e) {
      setError(String(e));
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
      const foundEngine = probe.healthy
        ? await detectEngineForModel({ model: value.model }).catch(() => null)
        : null;
      if (foundEngine !== null) setEngineKey(foundEngine);
      setCardProbe(probeSummary(probe, value.model, foundEngine));
    } catch (e) {
      setError(String(e));
    }
  };

  // "Change model" re-opens the local-model form, prefilled with the
  // current settings.
  const onChangeModel = () => {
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
        <div className="model-card-group" data-testid="coordinator-model-group">
          <div className="worker-item" data-testid="coordinator-model-card">
            <span className="worker-status">🟢</span>{" "}
            <span className="worker-name">
              <strong>{value.model}</strong>
            </span>{" "}
            <span className="badge" data-testid="coordinator-model-kind">
              {isLocal
                ? engineKey !== null && ENGINE_LABELS[engineKey] !== undefined
                  ? ENGINE_LABELS[engineKey]
                  : "local"
                : value.provider}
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
            <p className="model-path-note" data-testid="coordinator-model-path">
              <span title={value.modelPath}>
                {truncatePath(value.modelPath)}
              </span>{" "}
              <button
                type="button"
                className="link-button"
                data-testid="coordinator-open-folder"
                onClick={() => {
                  revealPathInFolder(value.modelPath).catch((e) =>
                    setError(String(e)),
                  );
                }}
              >
                Open folder
              </button>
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
          <div className="model-card-actions">
            <button
              type="button"
              data-testid="test-coordinator-model"
              onClick={() => void onTestConfigured()}
            >
              Test connection
            </button>{" "}
            <button type="button" data-testid="change-model" onClick={onChangeModel}>
              Change model
            </button>
          </div>
        </div>
      </div>
    );
  }

  // The local-model form: the engine that serves the model, and the model
  // file itself — the same picker the work-model step uses.
  const testUrl = localUrl();
  return (
    <div className="model-setup-step">
      <p className="view-note">
        <strong>First, configure the coordinator model.</strong> This model handles
        planning, steering and project management. It is a local model file: pick one
        from disk and crosstrees hosts it on a local engine.
      </p>

      <form
        className="model-setup-form"
        onSubmit={(e) => {
          e.preventDefault();
          void onSave();
        }}
      >
        <h3>Local model</h3>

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

        <LocalModelPicker
          path={value.modelPath}
          onChange={(p) => patch({ modelPath: p, model: modelNameFromPath(p) })}
          testBaseUrl={testUrl === "" ? null : testUrl}
        />

        {error !== null && (
          <p role="alert" className="error">
            {error}
          </p>
        )}

        <div className="setup-actions">
          {configured && (
            <button
              type="button"
              className="back-button"
              onClick={() => setShowModelSetup(false)}
            >
              Back
            </button>
          )}{" "}
          <button
            type="submit"
            data-testid="save-model-config"
            disabled={value.modelPath.trim() === ""}
          >
            Save model
          </button>
        </div>
      </form>
    </div>
  );
}