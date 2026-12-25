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