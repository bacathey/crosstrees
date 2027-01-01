// Shared probe verdict helpers. The backend `probe_model_endpoint`
// auto-determines the harness interface; these functions turn a probe into
// the one-line verdict shown to the operator (a leading "✗" marks failure,
// which the surfaces render with the error style). Shared by the
// coordination-model step and the local model picker's Test button.
import type { EndpointProbe } from "./api";

/** Human name for an engine key (probe verdicts). */
export const ENGINE_LABELS: Record<string, string> = {
  ollama: "Ollama",
  llama_cpp: "llama.cpp",
  lm_studio: "LM Studio",
  custom: "the custom endpoint",
};

/** One-line verdict of a probe, phrased for the operator. */
export function probeSummary(
  probe: EndpointProbe,
  requestedModel: string,
  engineKey: string | null,
): string {
  if (!probe.healthy) return `✗ ${probe.detail}`;
  const iface =
    probe.interface === "anthropic"
      ? "✓ Anthropic interface detected"
      : "✓ OpenAI-compatible interface detected";
  const servedBy =
    engineKey !== null && ENGINE_LABELS[engineKey] !== undefined
      ? ` · served by ${ENGINE_LABELS[engineKey]}`
      : "";
  const model = requestedModel.trim();
  if (model === "") return iface + servedBy;
  if (probe.model_found === true) return `${iface} · model available${servedBy}`;
  if (probe.model_found === false) {
    const offered = probe.models
      .map((m) => m.id)
      .slice(0, 5)
      .join(", ");
    return `${iface} · model “${model}” not offered${offered !== "" ? ` (endpoint lists: ${offered})` : ""}${servedBy}`;
  }
  return iface + servedBy;
}