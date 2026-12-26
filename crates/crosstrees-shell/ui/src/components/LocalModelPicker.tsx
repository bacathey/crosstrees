// Local model file selection. The model's *name* is the file's stem
// (filename minus extension); the picker shows that name prominently with
// the full path beside it, rather than a bare path in a text box. A
// "Search Hugging Face" flow helps operators *discover* open-weight models:
// search the Hub, list a repo's hostable GGUF files, copy the repo id.
// Downloading into crosstrees is a follow-up — until then, the operator
// obtains the file with their runtime of choice and picks it with Browse.
import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { hfModelFiles, hfSearchModels, type HfModel } from "../api";
import { modelNameFromPath } from "../modelName";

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
  return `${(n / 1_000_000).toFixed(1)}M`;
}

/** The Hugging Face discovery panel: search → repo file list. */
function HfSearch({ onClose }: { onClose: () => void }) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<HfModel[] | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [files, setFiles] = useState<{ path: string; size: number }[] | null>(null);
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
    setCopied(false);
    try {
      setFiles(await hfModelFiles(repoId));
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
}: {
  /** Path of the selected model file ("" when nothing is selected). */
  path: string;
  onChange: (path: string) => void;
}) {
  const [searching, setSearching] = useState(false);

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
    <div className="local-model-picker selected" data-testid="local-model-selected">
      <div className="local-model-info">
        <span className="local-model-name" data-testid="local-model-name">
          {modelNameFromPath(path)}
        </span>
        <span className="local-model-path" title={path}>
          {path}
        </span>
      </div>
      <button
        type="button"
        className="link-button"
        data-testid="browse-model-file"
        onClick={() => void browse()}
      >
        Change file…
      </button>
    </div>
  );
}