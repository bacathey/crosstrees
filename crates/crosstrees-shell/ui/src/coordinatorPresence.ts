// What is the coordinator doing right now? During a busy chat turn the
// backend may be starting an engine, waiting for a model to load, or
// generating — these helpers turn that state into an honest status line for
// the chat surfaces (grilling, work-plan build-out, welcome chat).

import { useEffect, useState } from "react";
import { fetchOrchestratorSettings, localEnginesStatus } from "./api";

/** The port from a base URL like `http://127.0.0.1:11434/v1`, when there is one. */
export function portFromBaseUrl(baseUrl: string): number | null {
  // The port is the number after the last colon in the authority — this
  // keeps bracketed IPv6 hosts (`http://[::1]:1234/…`) intact.
  const match = /^https?:\/\/[^/?#]*:(\d+)(?=$|[/?#])/.exec(baseUrl.trim());
  if (match === null) return null;
  const port = Number(match[1]);
  return Number.isInteger(port) && port > 0 && port < 65536 ? port : null;
}

/**
 * One snapshot of what the coordinator is doing. Deliberately reflective:
 * it reports the engine states the backend's auto-load path is acting on,
 * so the operator sees the load happen instead of a frozen "Thinking…".
 * An incomplete picture falls back to a generic line.
 */
export async function describeCoordinatorBusy(): Promise<string> {
  try {
    const settings = await fetchOrchestratorSettings();
    if (settings === null || settings.model.trim() === "") {
      return "Waiting for the coordinator…";
    }
    const port = portFromBaseUrl(settings.base_url);
    // Cloud endpoints and unparseable URLs have no local engine to report on.
    if (port === null) return "Thinking…";
    const engines = await localEnginesStatus();
    const engine = engines.find((e) => e.port === port);
    if (engine === undefined) return "Thinking…";
    if (!engine.running) {
      return `Starting ${engine.label} to serve ${settings.model}…`;
    }
    if (!engine.models.some((m) => m.id === settings.model)) {
      return `Waiting for ${settings.model} to load on ${engine.label}…`;
    }
    return "Thinking…";
  } catch {
    return "Thinking…";
  }
}

/**
 * Polls `describeCoordinatorBusy` while `busy` is true and returns the status
 * line to display (`null` when not busy). A slow first load escalates the
 * message after a while so it never reads as a stall.
 */
export function useCoordinatorStatus(busy: boolean): string | null {
  const [status, setStatus] = useState<string | null>(null);
  useEffect(() => {
    if (!busy) {
      setStatus(null);
      return;
    }
    let cancelled = false;
    const started = Date.now();
    const tick = async () => {
      const text = await describeCoordinatorBusy();
      if (cancelled) return;
      const elapsed = (Date.now() - started) / 1000;
      setStatus(
        elapsed > 20
          ? `${text} The first response can take a minute while the model loads into memory.`
          : text,
      );
    };
    void tick();
    const id = setInterval(() => void tick(), 1500);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, [busy]);
  return status;
}