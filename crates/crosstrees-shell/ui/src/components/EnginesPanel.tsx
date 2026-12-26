// The engines surface (ADR 0029): every first-class engine on this machine —
// installed version, running state, models served — plus advisory update
// checks against upstream release feeds. Crosstrees never installs updates;
// the operator takes them through the engine's own channel.
import { useCallback, useEffect, useState } from "react";
import {
  checkEngineUpdates,
  localEnginesStatus,
  type EngineStatus,
  type EngineUpdate,
} from "../api";

export default function EnginesPanel() {
  const [statuses, setStatuses] = useState<EngineStatus[]>([]);
  const [updates, setUpdates] = useState<EngineUpdate[]>([]);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setChecking(true);
    setError(null);
    try {
      const [s, u] = await Promise.all([localEnginesStatus(), checkEngineUpdates()]);
      setStatuses(s);
      setUpdates(u);
    } catch (e) {
      setError(String(e));
    } finally {
      setChecking(false);
    }
  }, []);

  // The surface checks once on open (ADR 0029: checks happen when the
  // operator opens it or explicitly refreshes), plus a Refresh button.
  useEffect(() => {
    void refresh();
  }, [refresh]);

  const updateFor = (kind: string): EngineUpdate | undefined =>
    updates.find((u) => u.kind === kind);

  return (
    <div className="engines-panel" data-testid="engines-panel">
      <p className="view-note">
        Local engines serve models on this machine. Crosstrees can start the
        ones it knows; update checks are advisory — crosstrees never installs
        updates itself.
      </p>
      {statuses.map((s) => {
        const update = updateFor(s.kind);
        const updateBadge =
          update?.update_available === true ? (
            <span className="badge update-available" data-testid={`engine-update-${s.kind}`}>
              ⬆ update available ({update.latest})
            </span>
          ) : update?.update_available === false ? (
            <span className="badge">up to date</span>
          ) : (
            <span className="badge" title={update?.detail ?? ""}>
              {update?.detail ?? "unknown"}
            </span>
          );
        return (
          <div key={s.kind} className="engine-row" data-testid={`settings-engine-${s.kind}`}>
            <span className="engine-name">
              <strong>{s.label}</strong>
            </span>
            <span
              className={s.running ? "badge engine-running" : "badge"}
              data-testid={`settings-engine-status-${s.kind}`}
            >
              {s.running ? "running" : s.installed_version !== null ? "installed" : "not installed"}
              {s.installed_version !== null ? ` · ${s.installed_version}` : ""}
            </span>
            {updateBadge}
            {s.running && s.models.length > 0 && (
              <span className="view-note" title={s.models.map((m) => m.id).join(", ")}>
                serves: {s.models.slice(0, 3).map((m) => m.id).join(", ")}
                {s.models.length > 3 ? ` +${s.models.length - 3}` : ""}
              </span>
            )}
          </div>
        );
      })}
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div className="step-actions">
        <button
          type="button"
          data-testid="check-engine-updates"
          disabled={checking}
          onClick={() => void refresh()}
        >
          {checking ? "Checking…" : "Check for updates"}
        </button>
      </div>
    </div>
  );
}