// The engines surface (ADR 0029): every first-class engine on this machine —
// installed version, running state, models served — plus advisory update
// checks against upstream release feeds, this rig's hardware snapshot, and
// the recent model-load activity feed (ADR 0035). Crosstrees never installs
// updates; the operator takes them through the engine's own channel.
import { useCallback, useEffect, useState } from "react";
import {
  checkEngineUpdates,
  hardwareSnapshot,
  localEnginesStatus,
  recentModelLoads,
  type EngineStatus,
  type EngineUpdate,
  type HardwareSnapshot,
  type ModelLoadRecord,
} from "../api";

/** Human-readable byte count (GiB for RAM/VRAM). */
function gib(bytes: number): string {
  if (bytes === 0) return "0 B";
  const g = bytes / (1024 ** 3);
  return `${g >= 10 ? Math.round(g) : g.toFixed(1)} GiB`;
}

function modelName(path: string): string {
  const stem = path.split("/").pop() ?? path;
  const dot = stem.lastIndexOf(".");
  return dot > 0 ? stem.slice(0, dot) : stem;
}

export default function EnginesPanel() {
  const [statuses, setStatuses] = useState<EngineStatus[]>([]);
  const [updates, setUpdates] = useState<EngineUpdate[]>([]);
  const [hardware, setHardware] = useState<HardwareSnapshot | null>(null);
  const [loads, setLoads] = useState<ModelLoadRecord[]>([]);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setChecking(true);
    setError(null);
    try {
      const [s, u, hw, rl] = await Promise.all([
        localEnginesStatus(),
        checkEngineUpdates(),
        hardwareSnapshot().catch(() => null),
        recentModelLoads(10).catch(() => []),
      ]);
      setStatuses(s);
      setUpdates(u);
      setHardware(hw);
      setLoads(rl);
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

      {hardware !== null && (
        <div className="hardware-card" data-testid="hardware-card">
          <span className="view-note">This machine</span>
          <span className="hardware-line" data-testid="hardware-cpu">
            {hardware.cpu_model !== "" ? hardware.cpu_model : "CPU"} ·{" "}
            {hardware.cpu_cores} cores · {gib(hardware.ram_bytes)} RAM
          </span>
          <span className="hardware-line" data-testid="hardware-gpu">
            {hardware.gpu !== null
              ? `${hardware.gpu.name} · ${gib(hardware.gpu.vram_bytes)} VRAM`
              : "No GPU with reported VRAM"}
          </span>
        </div>
      )}

      {loads.length > 0 && (
        <div className="load-history" data-testid="load-history">
          <span className="view-note">Recent model loads</span>
          <ul>
            {loads.map((l) => (
              <li key={l.id} className="load-history-row" data-testid={`load-row-${l.id}`}>
                <span className="load-model" title={l.model_path}>
                  {modelName(l.model_path)}
                </span>
                <span
                  className={l.outcome === "ok" ? "badge engine-running" : "badge update-available"}
                  title={l.message}
                >
                  {l.outcome}
                </span>
                <span className="view-note">{(l.duration_ms / 1000).toFixed(1)}s</span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}