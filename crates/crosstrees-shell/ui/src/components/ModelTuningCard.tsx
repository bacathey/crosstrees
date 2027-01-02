// Intelligent runtime tuning (ADR 0035): the per-model boot configuration.
// The card loads the model's stored profile (if any) and, in parallel, the
// recommendation engine's advice for this rig; the effective config is the
// profile when present (it wins at load time), else the recommendation.
// The operator can override any knob — the save is a manual profile that
// outranks future auto recommendations until changed again.
import { useEffect, useState } from "react";
import {
  gpuLayerLabel,
  gpuLayerToDialect,
  modelRuntimeProfile,
  recommendRuntimeConfig,
  saveModelRuntimeProfile,
  type ModelRuntimeProfile,
  type RuntimeAdvice,
} from "../api";

/** The effective runtime numbers, in the store's dialect. */
interface EffectiveConfig {
  ctxSize: number;
  gpuLayers: string;
  threads: number;
  flashAttn: boolean;
  memoryLock: boolean;
  mmap: boolean;
  source: "auto" | "manual";
  rationale: string[];
}

function effectiveFromProfile(p: ModelRuntimeProfile): EffectiveConfig {
  return {
    ctxSize: p.ctx_size,
    gpuLayers: p.gpu_layers,
    threads: p.threads,
    flashAttn: p.flash_attn,
    memoryLock: p.memory_lock,
    mmap: p.mmap,
    source: p.source,
    rationale: p.rationale,
  };
}

function effectiveFromAdvice(a: RuntimeAdvice): EffectiveConfig {
  return {
    ctxSize: a.tuning.ctx_size,
    gpuLayers: gpuLayerToDialect(a.tuning.gpu_layers),
    threads: a.tuning.threads,
    flashAttn: a.tuning.flash_attn,
    memoryLock: a.tuning.memory_lock,
    mmap: a.tuning.mmap,
    source: "auto",
    rationale: a.tuning.rationale,
  };
}

/** One-liner summary of a config, e.g. "ctx 16384 · all layers · 16 threads". */
export function configSummary(e: EffectiveConfig): string {
  return `ctx ${e.ctxSize} · ${gpuLayerLabel(e.gpuLayers)} layers · ${e.threads} threads`;
}

export default function ModelTuningCard({
  modelPath,
  engineKind = "llama_cpp",
}: {
  /** The model file being tuned. */
  modelPath: string;
  /** Engine the profile records (the boot path's engine). */
  engineKind?: string;
}) {
  const [profile, setProfile] = useState<ModelRuntimeProfile | null>(null);
  const [advice, setAdvice] = useState<RuntimeAdvice | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [editing, setEditing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [showRationale, setShowRationale] = useState(false);

  // The form fields (strings while editing; parsed on Save).
  const [formCtx, setFormCtx] = useState("");
  const [formGpu, setFormGpu] = useState("");
  const [formThreads, setFormThreads] = useState("");
  const [formFlash, setFormFlash] = useState(false);
  const [formMlock, setFormMlock] = useState(false);
  const [formMmap, setFormMmap] = useState(false);

  // Profile wins; the recommendation is a fallback. A model crosstrees
  // cannot fingerprint (non-GGUF) simply yields no advice — the card then
  // only appears once a manual profile exists.
  useEffect(() => {
    let cancelled = false;
    setLoaded(false);
    setEditing(false);
    setError(null);
    void (async () => {
      const [p, a] = await Promise.all([
        modelRuntimeProfile(modelPath).catch(() => null),
        recommendRuntimeConfig(modelPath).catch(() => null),
      ]);
      if (cancelled) return;
      setProfile(p);
      setAdvice(a);
      setLoaded(true);
    })();
    return () => {
      cancelled = true;
    };
  }, [modelPath]);

  const effective: EffectiveConfig | null =
    profile !== null
      ? effectiveFromProfile(profile)
      : advice !== null
        ? effectiveFromAdvice(advice)
        : null;

  const startEdit = () => {
    if (effective === null) return;
    setFormCtx(String(effective.ctxSize));
    setFormGpu(effective.gpuLayers);
    setFormThreads(String(effective.threads));
    setFormFlash(effective.flashAttn);
    setFormMlock(effective.memoryLock);
    setFormMmap(effective.mmap);
    setError(null);
    setEditing(true);
  };

  const onSave = async () => {
    const ctx = Number.parseInt(formCtx, 10);
    const threads = Number.parseInt(formThreads, 10);
    const gpu = formGpu.trim();
    const gpuOk =
      gpu === "all" ||
      gpu === "none" ||
      (/^\d+$/.test(gpu) && Number.parseInt(gpu, 10) > 0);
    if (!Number.isFinite(ctx) || ctx < 256 || !gpuOk || !Number.isFinite(threads) || threads < 1) {
      setError("Check the values: ctx ≥ 256, threads ≥ 1, layers as all / none / a number.");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const saved = await saveModelRuntimeProfile({
        modelPath,
        engineKind,
        ctxSize: ctx,
        gpuLayers: gpu,
        threads,
        flashAttn: formFlash,
        memoryLock: formMlock,
        mmap: formMmap,
      });
      setProfile(saved);
      setEditing(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  if (!loaded || (effective === null && !editing)) {
    // Nothing to say yet: unknown profile and no fingerprint advice.
    return null;
  }

  return (
    <div className="model-tuning-card" data-testid="model-tuning-card">
      {!editing && effective !== null && (
        <>
          <div className="tuning-summary">
            <span className="view-note">Runtime</span>
            <code className="tuning-summary-config" data-testid="tuning-summary">
              {configSummary(effective)}
            </code>
            <span className="badge" data-testid="tuning-source">
              {effective.source === "manual" ? "tuned by operator" : "auto-tuned"}
            </span>
            <span className="engine-actions">
              {effective.rationale.length > 0 && (
                <button
                  type="button"
                  className="link-button"
                  data-testid="tuning-rationale-toggle"
                  onClick={() => setShowRationale((v) => !v)}
                >
                  {showRationale ? "Hide why" : "Why?"}
                </button>
              )}
              <button
                type="button"
                className="link-button"
                data-testid="tuning-edit"
                onClick={startEdit}
              >
                Tune
              </button>
            </span>
          </div>
          {showRationale && (
            <ul className="tuning-rationale" data-testid="tuning-rationale">
              {effective.rationale.map((r, i) => (
                <li key={i}>{r}</li>
              ))}
            </ul>
          )}
        </>
      )}
      {editing && (
        <div className="tuning-form" data-testid="tuning-form">
          <label className="tuning-field">
            <span>Context size</span>
            <input
              type="number"
              min={256}
              step={256}
              data-testid="tuning-ctx"
              value={formCtx}
              onChange={(e) => setFormCtx(e.target.value)}
            />
          </label>
          <label className="tuning-field">
            <span>GPU layers (all / none / N)</span>
            <input
              type="text"
              data-testid="tuning-gpu"
              value={formGpu}
              onChange={(e) => setFormGpu(e.target.value)}
            />
          </label>
          <label className="tuning-field">
            <span>CPU threads</span>
            <input
              type="number"
              min={1}
              data-testid="tuning-threads"
              value={formThreads}
              onChange={(e) => setFormThreads(e.target.value)}
            />
          </label>
          <div className="tuning-checks">
            <label>
              <input
                type="checkbox"
                data-testid="tuning-flash"
                checked={formFlash}
                onChange={(e) => setFormFlash(e.target.checked)}
              />{" "}
              flash attention
            </label>
            <label>
              <input
                type="checkbox"
                data-testid="tuning-mlock"
                checked={formMlock}
                onChange={(e) => setFormMlock(e.target.checked)}
              />{" "}
              lock memory
            </label>
            <label>
              <input
                type="checkbox"
                data-testid="tuning-mmap"
                checked={formMmap}
                onChange={(e) => setFormMmap(e.target.checked)}
              />{" "}
              mmap weights
            </label>
          </div>
          {error !== null && (
            <p role="alert" className="error" data-testid="tuning-error">
              {error}
            </p>
          )}
          <div className="step-actions">
            <button
              type="button"
              data-testid="tuning-save"
              disabled={saving}
              onClick={() => void onSave()}
            >
              {saving ? "Saving…" : "Save"}
            </button>
            <button
              type="button"
              className="link-button"
              data-testid="tuning-cancel"
              onClick={() => {
                setError(null);
                setEditing(false);
              }}
            >
              Cancel
            </button>
          </div>
        </div>
      )}
      {!editing && error !== null && (
        <p role="alert" className="error" data-testid="tuning-error">
          {error}
        </p>
      )}
    </div>
  );
}