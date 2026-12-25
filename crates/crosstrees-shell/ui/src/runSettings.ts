// Run settings shared between the run console and the control plane: the
// last-used connection settings, so a dispatched work order can be executed
// from the board without retyping the endpoint every time.
import type { ProviderKind } from "./api";

/** Who executes a run: the Crosstrees-native loop or an external CLI agent. */
export type Executor = "native" | "cli";

export interface RunSettings {
  provider: ProviderKind;
  baseUrl: string;
  apiKey: string;
  model: string;
  /** Path to a local model file when the model is a file on disk. */
  modelPath?: string;
  repoPath: string;
  /** Executor for dispatched runs; absent or "native" runs the native loop. */
  executor?: Executor;
  /** CLI command (e.g. `claude`, `codex`) when executor is "cli". */
  cliCommand?: string;
  /** Whitespace-separated CLI arguments before the goal. */
  cliArgs?: string;
}

const KEY = "crosstrees.run-settings";

export function loadRunSettings(): RunSettings | null {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw) as Partial<RunSettings>;
    if (typeof parsed.repoPath !== "string" || typeof parsed.model !== "string") {
      return null;
    }
    return {
      provider: parsed.provider === "anthropic" ? "anthropic" : "openai",
      baseUrl: typeof parsed.baseUrl === "string" ? parsed.baseUrl : "",
      apiKey: typeof parsed.apiKey === "string" ? parsed.apiKey : "",
      model: parsed.model,
      modelPath: typeof parsed.modelPath === "string" ? parsed.modelPath : undefined,
      repoPath: parsed.repoPath,
      executor: parsed.executor === "cli" ? "cli" : "native",
      cliCommand: typeof parsed.cliCommand === "string" ? parsed.cliCommand : "",
      cliArgs: typeof parsed.cliArgs === "string" ? parsed.cliArgs : "",
    };
  } catch {
    return null;
  }
}

export function saveRunSettings(s: RunSettings): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(s));
  } catch {
    /* storage unavailable (private mode etc.): settings just don't persist */
  }
}