// A local model's *name* is its file's stem: the filename minus its
// extension (`llama-3.2-1b-instruct.Q4_K_M.gguf` →
// `llama-3.2-1b-instruct.Q4_K_M`). Only the final extension is dropped, so
// quantization suffixes stay part of the name.
export function modelNameFromPath(p: string): string {
  const trimmed = p.trim().replace(/[\\/]+$/, "");
  if (trimmed === "") return "";
  const sep = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  const base = sep >= 0 ? trimmed.slice(sep + 1) : trimmed;
  // dot > 0: a leading dot names a hidden file (`.model` keeps its name).
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(0, dot) : base;
}

// Long paths are elided in the middle for display (head…tail); the full
// path stays available wherever the elided text is shown, e.g. as a
// tooltip. Short paths pass through untouched.
export function truncatePath(p: string, max = 56): string {
  if (p.length <= max) return p;
  const keep = Math.floor((max - 1) / 2);
  return `${p.slice(0, keep)}…${p.slice(p.length - keep)}`;
}