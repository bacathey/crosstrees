// Typed skin over the Tauri IPC commands exposed by crosstrees-shell.
import { invoke } from "@tauri-apps/api/core";

export interface RunEvent {
  id: number;
  seq: number;
  kind: string;
  payload: string; // JSON, tagged with "kind"
}

/** Which provider dialect the endpoint speaks. */
export type ProviderKind = "openai" | "anthropic";

export interface StartRunArgs {
  goal: string;
  provider?: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
  model: string;
  repoPath: string;
  tokenBudget?: number | null;
}

export function startRun(args: StartRunArgs): Promise<number> {
  return invoke<number>("start_run", {
    goal: args.goal,
    provider: args.provider ?? "openai",
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
    model: args.model,
    repoPath: args.repoPath,
    tokenBudget: args.tokenBudget ?? null,
  });
}

/** Provider health, as reported by the backend probe. */
export type ProviderHealth =
  | { Healthy: { detail: string } }
  | { Unhealthy: { reason: string } };

export function providerHealth(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
}): Promise<ProviderHealth> {
  return invoke<ProviderHealth>("provider_health", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
  });
}

/** A model offered by a provider endpoint. */
export interface ModelInfo {
  id: string;
  display_name: string | null;
}

export function providerModels(args: {
  provider: ProviderKind;
  baseUrl: string;
  apiKey?: string | null;
}): Promise<ModelInfo[]> {
  return invoke<ModelInfo[]>("provider_models", {
    provider: args.provider,
    baseUrl: args.baseUrl,
    apiKey: args.apiKey ?? null,
  });
}

export function pauseRun(runId: number): Promise<void> {
  return invoke<void>("pause_run", { runId });
}

export function resumeRun(runId: number): Promise<void> {
  return invoke<void>("resume_run", { runId });
}

export function cancelRun(runId: number): Promise<void> {
  return invoke<void>("cancel_run", { runId });
}

export function fetchEvents(runId: number, afterSeq: number): Promise<RunEvent[]> {
  return invoke<RunEvent[]>("run_events", { runId, afterSeq });
}

export function fetchDiff(runId: number): Promise<string> {
  return invoke<string>("run_diff", { runId });
}