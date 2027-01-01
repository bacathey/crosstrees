// Step 2: Choose the local worker model — the model that executes work
// tasks. The choice persists in the run settings, so dispatched work runs
// on the confirmed model. (The adversarial reviewer moved to step 1: it is
// the coordinator's counterpart, chosen alongside the coordination model.)
// Local models are named by their file (filename minus extension), shown
// beside its path.
import { useEffect, useRef, useState } from "react";
import {
  fetchOrchestratorSettings,
  getLocalEngine,
  type EngineKindKey,
} from "../../api";
import { loadRunSettings, saveRunSettings } from "../../runSettings";
import { modelNameFromPath } from "../../modelName";
import type { OnControl } from "../../stepControl";
import LocalModelPicker from "../LocalModelPicker";

/** The base URL a local engine serves on (ADR 0029). */
function engineBaseUrl(port: number | null): string {
  return `http://127.0.0.1:${port ?? 8931}/v1`;
}

export default function WorkModelSetup({
  onControl,
}: {
  onControl?: OnControl;
}) {
  // The coordinator's model: name + (when local) file path.
  const [coordinator, setCoordinator] = useState<{
    provider: string;
    baseUrl: string;
    apiKey: string;
    model: string;
    modelPath: string | null;
  } | null>(null);
  // "same" runs work on the coordinator's model; "different" picks another
  // model — a local file crosstrees hosts, or (stubbed) a cloud endpoint.
  const [choice, setChoice] = useState<"same" | "different">("same");
  const [source, setSource] = useState<"file" | "cloud">("file");
  const [localPath, setLocalPath] = useState<string>("");
  // The local engine that hosts different-model work (ADR 0029).
  const [enginePort, setEnginePort] = useState<number | null>(8931);
  const [engineKind, setEngineKind] = useState<EngineKindKey>("llama_cpp");

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null) {
          setCoordinator({
            provider: s.provider,
            baseUrl: s.base_url,
            apiKey: s.api_key ?? "",
            model: s.model,
            modelPath: s.model_path,
          });
        }
      } catch {
        // Ignore: the step still works; the same-model option just has no
        // name to show until step 1 has run.
      }
      try {
        const engine = await getLocalEngine();
        setEngineKind(engine.kind);
        if (engine.port !== null) setEnginePort(engine.port);
      } catch {
        // Ignore: the crosstrees-owned default port stands.
      }
    })();
  }, []);

  // Running when the footer Next carries the operator past this step: the
  // choices persist where their consuming surfaces read them.
  const persistChoice = () => {
    // Persist the choice where the run console reads it, keeping the
    // repository path and executor selection intact.
    const prev = loadRunSettings();
    if (choice === "different" && source === "file" && localPath !== "" && coordinator !== null) {
      saveRunSettings({
        provider: coordinator.provider === "anthropic" ? "anthropic" : "openai",
        baseUrl: engineBaseUrl(enginePort),
        apiKey: "",
        model: modelNameFromPath(localPath),
        modelPath: localPath,
        repoPath: prev?.repoPath ?? "",
        executor: prev?.executor ?? "native",
        cliCommand: prev?.cliCommand ?? "",
        cliArgs: prev?.cliArgs ?? "",
      });
    } else if (coordinator !== null) {
      saveRunSettings({
        provider: coordinator.provider === "anthropic" ? "anthropic" : "openai",
        baseUrl: coordinator.baseUrl,
        apiKey: coordinator.apiKey,
        model: coordinator.model,
        modelPath: coordinator.modelPath ?? undefined,
        repoPath: prev?.repoPath ?? "",
        executor: prev?.executor ?? "native",
        cliCommand: prev?.cliCommand ?? "",
        cliArgs: prev?.cliArgs ?? "",
      });
    }
  };

  // A custom engine serves models by name on an operator-supplied URL, and
  // this step has no field for that URL — so a different local model needs a
  // first-class engine (ADR 0029).
  const localBlocked = engineKind === "custom";
  // The cloud source is a UI stub for now: selecting it parks Next.
  const cloudSelected = choice === "different" && source === "cloud";
  const localNeedsFile = choice === "different" && source === "file" && localPath === "";
  const blocked =
    localNeedsFile ||
    cloudSelected ||
    (choice === "different" && localBlocked);

  // The step reports its gate to the footer: Next stays parked (with an
  // explanation) until a complete, persistable choice exists. The persist
  // function is read through a ref so the report only changes when the gate
  // itself changes.
  const persistRef = useRef(persistChoice);
  persistRef.current = persistChoice;
  useEffect(() => {
    onControl?.({
      ready: !blocked,
      hint: localNeedsFile
        ? "Choose a model file to continue."
        : cloudSelected
          ? "Cloud work endpoints are coming soon — choose a local model file, or keep the coordinator's model."
          : undefined,
      onAdvance: () => persistRef.current(),
    });
  }, [blocked, localNeedsFile, cloudSelected, onControl]);
  useEffect(() => () => onControl?.(null), [onControl]);

  return (
    <div className="work-model-step">
      <p className="view-note">
        <strong>Local worker model.</strong> Choose the model that will execute
        work tasks. You can use the same model as the coordinator, or a
        different model.
      </p>

      <div className="work-model-options">
        <label className="radio-option radio-choice">
          <input
            type="radio"
            name="work-model"
            checked={choice === "same"}
            onChange={() => setChoice("same")}
          />
          <div className="radio-content">
            <strong>Use the coordinator's model</strong>
            <span>
              {coordinator !== null && coordinator.model !== ""
                ? coordinator.model
                : "Coordinator model"}
            </span>
            {coordinator?.modelPath != null && (
              <span className="local-model-path" title={coordinator.modelPath}>
                {coordinator.modelPath}
              </span>
            )}
          </div>
        </label>

        <div className="radio-option radio-embed-card">
          <label className="radio-choice">
            <input
              type="radio"
              name="work-model"
              data-testid="work-model-radio"
              checked={choice === "different"}
              disabled={localBlocked}
              onChange={() => setChoice("different")}
            />
            <div className="radio-content">
              <strong>Use a different model</strong>
              <span>
                {localBlocked
                  ? "Custom engines serve models by name — configure the work endpoint in the run console instead."
                  : "Pick a model file from disk — crosstrees hosts it — or choose a cloud endpoint."}
              </span>
            </div>
          </label>
          {choice === "different" && (
            <div className="radio-embed">
              <div
                className="model-source-toggle"
                role="radiogroup"
                aria-label="Work model source"
              >
                <label>
                  <input
                    type="radio"
                    name="work-model-source"
                    data-testid="work-model-source-file"
                    checked={source === "file"}
                    onChange={() => setSource("file")}
                  />
                  Local file
                </label>
                <label>
                  <input
                    type="radio"
                    name="work-model-source"
                    data-testid="work-model-source-cloud"
                    checked={source === "cloud"}
                    onChange={() => setSource("cloud")}
                  />
                  Cloud
                </label>
              </div>
              {source === "file" ? (
                <LocalModelPicker
                  path={localPath}
                  onChange={setLocalPath}
                  testBaseUrl={engineBaseUrl(enginePort)}
                />
              ) : (
                <div className="cloud-model-stub" data-testid="work-model-cloud-stub">
                  <strong>Cloud endpoints — coming soon</strong>
                  <span>
                    Running work on a cloud model (OpenAI, Anthropic, …) will be
                    selectable here. Until then, crosstrees can host a local model
                    file, or you can keep the coordinator's cloud model.
                  </span>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}