// Local model file selection. The model's *name* is the file's stem
// (filename minus extension); the picker shows that name prominently with
// the full path beside it, rather than a bare path in a text box. A
// "Search Hugging Face" flow helps operators *discover* open-weight models:
// search the Hub, list a repo's hostable files, copy the repo id.
// Downloading into crosstrees is a follow-up — until then, the operator
// obtains the file with their runtime of choice and picks it with Browse.
// When a `testBaseUrl` is supplied the selected state also offers a Test
// button that probes the local engine (auto-detecting the harness
// interface, mirroring the coordination-model page): a positive probe marks
// the model tested and shows it as selected-with-verified-model.
import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  detectEngineForModel,
  hfModelFiles,
  hfModelMetadata,
  hfSearchModels,
  probeModelEndpoint,
  type HfModel,
  type HfModelMetadata,
} from "../api";
import { modelNameFromPath } from "../modelName";
import { ENGINE_LABELS, probeSummary } from "../probe";
import ModelTuningCard from "./ModelTuningCard";

/** Human-readable file size (GGUF quants span orders of magnitude). */
function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = -1;
  do {
    value /= 1024;
    unit += 1;
  } while (value >= 1024 && unit < units.length - 1);
  return `${value >= 10 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

function compactCount(n: number): string {
  if (n < 1000) return String(n);
  if (n < 1_000_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}k`;
  if (n < 1_000_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  return `${(n / 1_000_000_000).toFixed(1)}B`;
}

/** The repo's enrichment line: tag · params · license (best effort). */
function metadataLine(m: HfModelMetadata): string | null {
  const parts: string[] = [];
  if (m.pipeline_tag !== null) parts.push(m.pipeline_tag);
  if (m.param_count !== null) parts.push(`${compactCount(m.param_count)} params`);
  if (m.license !== null) parts.push(m.license);
  return parts.length > 0 ? parts.join(" · ") : null;
}

/** The Hugging Face discovery panel: search → repo file list. */
function HfSearch({ onClose }: { onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<HfModel[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [files, setFiles] = useState<{ path: string; size: number }[] | null>(null);
  const [meta, setMeta] = useState<HfModelMetadata | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const onSearch = async () => {
    const q = query.trim();
    if (q === "") return;
    setError(null);
    setSelected(null);
    setFiles(null);
    try {
      setResults(await hfSearchModels(q));
    } catch (e) {
      setError(String(e));
    }
  };

  const onPickRepo = async (repoId: string) => {
    setError(null);
    setSelected(repoId);
    setFiles(null);
    setMeta(null);
    setCopied(false);
    // File list and metadata are independent; the metadata is enrichment,
    // so its failure never fails the panel.
    try {
      const [f, m] = await Promise.all([
        hfModelFiles(repoId),
        hfModelMetadata(repoId).catch(() => null),
      ]);
      setFiles(f);
      setMeta(m);
    } catch (e) {
      setError(String(e));
    }
  };

  const onCopyRepoId = async () => {
    if (selected === null) return;
    try {
      await navigator.clipboard.writeText(selected);
      setCopied(true);
    } catch {
      /* clipboard denied; the id is selectable text anyway */
    }
  };

  return (
    <div className="hf-search" data-testid="hf-search">
      <div className="hf-search-bar">
        <input
          aria-label="Hugging Face search"
          data-testid="hf-search-input"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void onSearch();
          }}
          placeholder="e.g. llama 3.2 1b instruct"
        />
        <button
          type="button"
          data-testid="hf-search-go"
          onClick={() => void onSearch()}
        >
          Search
        </button>
        <button type="button" className="link-button" onClick={onClose}>
          Back
        </button>
      </div>
      {error !== null && (
        <p className="error" data-testid="hf-search-error">
          {error}
        </p>
      )}
      {results !== null && (
        <ul className="hf-results" data-testid="hf-results">
          {results.map((m) => (
            <li key={m.id} className={m.id === selected ? "hf-result selected" : "hf-result"}>
              <button
                type="button"
                className="hf-result-main"
                data-testid={`hf-result-${m.id}`}
                onClick={() => void onPickRepo(m.id)}
              >
                <span className="hf-result-id">{m.id}</span>
                <span className="hf-result-meta">
                  {compactCount(m.downloads)} downloads · ♥ {compactCount(m.likes)}
                </span>
                {m.description !== null && (
                  <span className="hf-result-desc">{m.description}</span>
                )}
              </button>
            </li>
          ))}
        </ul>
      )}
      {selected !== null && (
        <div className="hf-repo" data-testid="hf-repo-files">
          <div className="hf-repo-head">
            <span className="hf-repo-id">{selected}</span>
            <button
              type="button"
              className="link-button"
              data-testid="hf-copy-repo-id"
              onClick={() => void onCopyRepoId()}
            >
              {copied ? "Copied" : "Copy repo id"}
            </button>
          </div>
          {meta !== null && metadataLine(meta) !== null && (
            <span className="view-note" data-testid="hf-repo-meta">
              {metadataLine(meta)}
            </span>
          )}
          {files === null && <p className="view-note">Loading files…</p>}
          {files !== null && files.length === 0 && (
            <p className="view-note">
              No GGUF/GGML files in this repository — it may need conversion.
            </p>
          )}
          {files !== null && files.length > 0 && (
            <ul className="hf-files">
              {files.map((f) => (
                <li key={f.path}>
                  <span className="hf-file-name">{f.path.split("/").pop()}</span>
                  <span className="hf-file-size">{humanSize(f.size)}</span>
                </li>
              ))}
            </ul>
          )}
          <p className="view-note" data-testid="hf-download-note">
            Downloading from Hugging Face into crosstrees is coming soon. Until
            then, fetch the file with your runtime of choice, then use Browse…
            to point crosstrees at it.
          </p>
        </div>
      )}
    </div>
  );
}

export default function LocalModelPicker({
  path,
  onChange,
  testBaseUrl = null,
}: {
  /** Path of the selected model file ("" when nothing is selected). */
  path: string;
  onChange: (path: string) => void;
  /**
   * Base URL of the local engine that would host the picked file. When
   * provided, the selected state offers a Test button that probes the
   * endpoint and marks the model tested on a positive verdict.
   */
  testBaseUrl?: string | null;
}) {
  const [searching, setSearching] = useState(false);
  // Test-button state: a probe verdict line, the engine that serves the
  // model (rendered as a chip), plus whether the model earned the tested
  // checkmark. Changing the file resets all of it.
  const [testing, setTesting] = useState(false);
  const [tested, setTested] = useState(false);
  const [probeMsg, setProbeMsg] = useState<string | null>(null);
  const [engineKey, setEngineKey] = useState<string | null>(null);

  useEffect(() => {
    setTested(false);
    setProbeMsg(null);
    setEngineKey(null);
  }, [path]);

  const browse = async () => {
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        // Hidden files (dotfiles) are toggled with Ctrl+H in the GTK file
        // chooser; there is no programmatic parameter.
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
        onChange(selected);
      }
    } catch (e) {
      console.error("File dialog error:", e);
    }
  };

  // Probe the local engine for the picked model. The probe auto-determines
  // the harness interface; a healthy verdict that also finds the model marks
  // the picker tested. The verdict line follows the shared probeSummary
  // format: a leading "✗" means failure (rendered with the error style).
  const runTest = async () => {
    if (testBaseUrl === null) return;
    setTesting(true);
    setProbeMsg(null);
    try {
      const model = modelNameFromPath(path);
      const probe = await probeModelEndpoint({
        baseUrl: testBaseUrl,
        apiKey: null,
        model,
      });
      const foundEngine = probe.healthy
        ? await detectEngineForModel({ model }).catch(() => null)
        : null;
      setProbeMsg(probeSummary(probe, model, foundEngine));
      setTested(probe.healthy && probe.model_found !== false);
      setEngineKey(foundEngine);
    } catch (e) {
      setProbeMsg(`✗ ${String(e)}`);
      setTested(false);
    } finally {
      setTesting(false);
    }
  };

  if (path === "") {
    if (searching) {
      return <HfSearch onClose={() => setSearching(false)} />;
    }
    return (
      <div className="local-model-picker" data-testid="local-model-picker">
        <div className="picker-actions">
          <button
            type="button"
            className="browse-button"
            data-testid="browse-model-file"
            onClick={() => void browse()}
          >
            Browse…
          </button>
          <button
            type="button"
            className="link-button"
            data-testid="hf-search-toggle"
            onClick={() => setSearching(true)}
          >
            Search Hugging Face…
          </button>
        </div>
        <span className="view-note">
          Pick a model file from disk — crosstrees hosts it locally.
        </span>
      </div>
    );
  }

  return (
    <div
      className={
        testBaseUrl !== null
          ? `local-model-picker selected testable${tested ? " tested" : ""}`
          : "local-model-picker selected"
      }
      data-testid="local-model-selected"
    >
      <div className="local-model-info">
        <span className="local-model-name" data-testid="local-model-name">
          {tested && (
            <span className="tested-check" data-testid="local-model-tested">
              ✓{" "}
            </span>
          )}
          {modelNameFromPath(path)}
          {tested && (
            <>
              {" "}
              <span className="badge" data-testid="local-model-badge">
                {engineKey !== null && ENGINE_LABELS[engineKey] !== undefined
                  ? ENGINE_LABELS[engineKey]
                  : "local"}
              </span>{" "}
              <span className="view-note">hosted by crosstrees</span>
            </>
          )}
        </span>
        <span className="local-model-path" title={path}>
          {path}
        </span>
      </div>
      <div className="picker-actions">
        {testBaseUrl !== null && (
          <button
            type="button"
            data-testid="test-local-model"
            disabled={testing}
            onClick={() => void runTest()}
          >
            {testing ? "Testing…" : tested ? "Test again" : "Test"}
          </button>
        )}
        <button
          type="button"
          className="link-button"
          data-testid="browse-model-file"
          onClick={() => void browse()}
        >
          Change file…
        </button>
      </div>
      {probeMsg !== null && (
        <p
          className={probeMsg.startsWith("✗") ? "error" : "success-message"}
          data-testid="local-model-probe"
        >
          {probeMsg}
        </p>
      )}
      <ModelTuningCard modelPath={path} />
    </div>
  );
}