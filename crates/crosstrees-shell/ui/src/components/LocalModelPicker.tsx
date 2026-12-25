// Local model file selection. The model's *name* is the file's stem
// (filename minus extension); the picker shows that name prominently with
// the full path beside it, rather than a bare path in a text box.
import { open } from "@tauri-apps/plugin-dialog";
import { modelNameFromPath } from "../modelName";

export default function LocalModelPicker({
  path,
  onChange,
}: {
  /** Path of the selected model file ("" when nothing is selected). */
  path: string;
  onChange: (path: string) => void;
}) {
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
    return (
      <div className="local-model-picker" data-testid="local-model-picker">
        <button
          type="button"
          className="browse-button"
          data-testid="browse-model-file"
          onClick={() => void browse()}
        >
          Browse…
        </button>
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