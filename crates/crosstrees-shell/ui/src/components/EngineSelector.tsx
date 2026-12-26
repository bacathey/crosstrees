// The engine picker for local models (ADR 0029): one row per first-class
// engine — Ollama, llama.cpp, LM Studio — with install/run status, a Start
// button for engines crosstrees can host, and a custom-endpoint escape
// hatch. Selection reports the engine's port so the caller can build the
// OpenAI-compatible base URL.
import { useCallback, useEffect, useState } from "react";
import {
  localEnginesStatus,
  startLocalEngine,
  stopLocalEngine,
  type EngineKindKey,
  type EngineStatus,
} from "../api";

/** The row shown under the three engines: any OpenAI-compatible endpoint. */
const CUSTOM: EngineKindKey = "custom";

export default function EngineSelector({
  selected,
  modelPath,
  onSelect,
}: {
  /** The currently selected engine key. */
  selected: EngineKindKey | null;
  /** The picked GGUF file (llama.cpp hosts it); passed to Start. */
  modelPath: string;
  /** Reports the selection and its port (null for custom endpoints). */
  onSelect: (kind: EngineKindKey, port: number | null) => void;
}) {
  const [statuses, setStatuses] = useState<EngineStatus[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<EngineKindKey | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatuses(await localEnginesStatus());
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const pick = (kind: EngineKindKey) => {
    const status = statuses.find((s) => s.kind === kind);
    onSelect(kind, status?.port ?? null);
  };

  const onStart = async (kind: EngineKindKey) => {
    setBusy(kind);
    setError(null);
    try {
      await startLocalEngine({ kind, modelPath: modelPath === "" ? null : modelPath });
      await refresh();
      pick(kind);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const onStop = async (kind: EngineKindKey) => {
    setBusy(kind);
    setError(null);
    try {
      await stopLocalEngine({ kind });
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="engine-selector" data-testid="engine-selector">
      {statuses.map((s) => (
        <div key={s.kind} className="engine-row" data-testid={`engine-row-${s.kind}`}>
          <label className="radio-choice">
            <input
              type="radio"
              name="local-engine"
              aria-label={`Engine ${s.label}`}
              checked={selected === s.kind}
              onChange={() => pick(s.kind)}
            />
            <span className="engine-name">{s.label}</span>
          </label>
          <span
            className={s.running ? "badge engine-running" : "badge"}
            data-testid={`engine-status-${s.kind}`}
          >
            {s.running ? "running" : s.installed_version !== null ? "installed" : "not installed"}
            {s.installed_version !== null ? ` · ${s.installed_version}` : ""}
          </span>
          {s.running && s.managed && (
            <span className="badge" title="started by crosstrees">
              hosted
            </span>
          )}
          <span className="engine-actions">
            {!s.running && (
              <button
                type="button"
                data-testid={`engine-start-${s.kind}`}
                disabled={busy !== null}
                onClick={() => void onStart(s.kind)}
              >
                Start
              </button>
            )}
            {s.running && s.managed && (
              <button
                type="button"
                data-testid={`engine-stop-${s.kind}`}
                disabled={busy !== null}
                onClick={() => void onStop(s.kind)}
              >
                Stop
              </button>
            )}
          </span>
        </div>
      ))}
      <div className="engine-row" data-testid="engine-row-custom">
        <label className="radio-choice">
          <input
            type="radio"
            name="local-engine"
            aria-label="Engine Custom endpoint"
            checked={selected === CUSTOM}
            onChange={() => pick(CUSTOM)}
          />
          <span className="engine-name">Custom endpoint</span>
        </label>
        <span className="badge">any OpenAI-compatible URL</span>
      </div>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
    </div>
  );
}