// Run console: start a run, watch the transcript live, pause/resume/kill,
// and see the diff. Phase 1's spectate view (ROADMAP Phase 1).
import { useCallback, useEffect, useRef, useState } from "react";
import {
  cancelRun,
  fetchDiff,
  fetchEvents,
  pauseRun,
  providerHealth,
  providerModels,
  resumeRun,
  startRun,
  type ModelInfo,
  type ProviderKind,
  type RunEvent,
} from "./api";
import { loadRunSettings, saveRunSettings, type Executor } from "./runSettings";
import { useRightPanel } from "./components/RightPanel";

// The local engine's default endpoint (ADR 0029): crosstrees-hosted llama.cpp.
const LOCAL_ENGINE_URL = "http://127.0.0.1:8931/v1";
const ANTHROPIC_URL = "https://api.anthropic.com";
const OLLAMA_DEFAULT_MODEL = "default";
const ANTHROPIC_DEFAULT_MODEL = "claude-sonnet-4-5";

type RunStatus =
  | "idle"
  | "running"
  | "paused"
  | "finished"
  | "failed"
  | "cancelled";

const TERMINAL: RunStatus[] = ["finished", "failed", "cancelled"];
const POLL_MS = 600;

interface TranscriptLine {
  seq: number;
  kind: string;
  text: string;
}

/** Fold the event stream into display lines + accumulated text. */
export function foldEvents(events: RunEvent[]): {
  lines: TranscriptLine[];
  assistantText: string;
  reasoningText: string;
  outcome: string | null;
} {
  const lines: TranscriptLine[] = [];
  let assistantText = "";
  let reasoningText = "";
  let outcome: string | null = null;
  for (const ev of events) {
    let payload: Record<string, unknown> = {};
    try {
      payload = JSON.parse(ev.payload);
    } catch {
      /* keep raw */
    }
    switch (ev.kind) {
      case "content_delta":
        assistantText += String(payload.text ?? "");
        break;
      case "reasoning_delta":
        reasoningText += String(payload.text ?? "");
        break;
      case "tool_call_requested":
        lines.push({
          seq: ev.seq,
          kind: "tool",
          text: `→ ${String(payload.name ?? "?")} ${JSON.stringify(payload.arguments ?? {})}`,
        });
        break;
      case "tool_result":
        lines.push({
          seq: ev.seq,
          kind: payload.ok ? "ok" : "error",
          text: `← ${String(payload.name ?? "?")}: ${String(payload.output ?? "")}`,
        });
        break;
      case "turn_usage": {
        const usage = payload.usage as
          | { completion_tokens?: number; prompt_tokens?: number }
          | undefined;
        lines.push({
          seq: ev.seq,
          kind: "meta",
          text: `tokens: turn ${String(usage?.completion_tokens ?? 0)} (total ${String(payload.total_tokens ?? 0)})`,
        });
        break;
      }
      case "run_finished": {
        const o = payload.outcome as Record<string, unknown> | undefined;
        const kind = String(o?.kind ?? "unknown");
        outcome =
          kind === "final_answer"
            ? "finished"
            : kind === "cancelled"
              ? "cancelled"
              : kind === "budget_exceeded"
                ? "failed"
                : kind === "max_iterations"
                  ? "failed"
                  : "failed";
        lines.push({ seq: ev.seq, kind: "meta", text: `run ${outcome}` });
        break;
      }
      default:
        break;
    }
  }
  return { lines, assistantText, reasoningText, outcome };
}

/** Detect a CLI-agent run from persisted events (works for spectated runs). */
export function isCliRun(events: RunEvent[]): boolean {
  return events.some((ev) => {
    if (ev.kind !== "run_started") return false;
    try {
      const payload = JSON.parse(ev.payload) as { model?: string };
      return String(payload.model ?? "").startsWith("cli:");
    } catch {
      return false;
    }
  });
}

export default function RunConsole() {
  const [goal, setGoal] = useState("");
  const [executor, setExecutor] = useState<Executor>(
    () => loadRunSettings()?.executor ?? "native",
  );
  const [cliCommand, setCliCommand] = useState(
    () => loadRunSettings()?.cliCommand ?? "",
  );
  const [cliArgs, setCliArgs] = useState(() => loadRunSettings()?.cliArgs ?? "");
  // Prefill from the last-used run settings so a dispatched work order
  // started from the board runs on the same endpoint without retyping.
  const [provider, setProvider] = useState<ProviderKind>(
    () => loadRunSettings()?.provider ?? "openai",
  );
  const [baseUrl, setBaseUrl] = useState(() => loadRunSettings()?.baseUrl || LOCAL_ENGINE_URL);
  const [model, setModel] = useState(() => loadRunSettings()?.model || "default");
  const [apiKey, setApiKey] = useState(() => loadRunSettings()?.apiKey ?? "");
  const [repoPath, setRepoPath] = useState(() => loadRunSettings()?.repoPath ?? "");
  const [runId, setRunId] = useState<number | null>(null);
  const [spectateId, setSpectateId] = useState("");
  const [status, setStatus] = useState<RunStatus>("idle");
  const [events, setEvents] = useState<RunEvent[]>([]);
  const [diff, setDiff] = useState<string | null>(null);
  // The diff shows in the docked right panel, not the middle panel: wide
  // diffs never squeeze the transcript.
  const [diffOpen, setDiffOpen] = useState(false);
  const { setDiffSection } = useRightPanel();
  const [error, setError] = useState<string | null>(null);
  const [healthMsg, setHealthMsg] = useState<string | null>(null);
  const [probing, setProbing] = useState(false);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [modelsMsg, setModelsMsg] = useState<string | null>(null);
  const [listing, setListing] = useState(false);
  const lastSeqRef = useRef(0);
  const timerRef = useRef<ReturnType<typeof setInterval> | null>(null);

  // The diff is registered with the dock while it is open, and cleared on
  // close or when leaving the console.
  useEffect(() => {
    if (!diffOpen) {
      setDiffSection(null);
      return;
    }
    setDiffSection({
      title: runId !== null ? `Run #${runId} diff` : "Diff",
      body: (
        <pre className="diff" data-testid="run-diff">
          {diff || "(no changes)"}
        </pre>
      ),
    });
  }, [diffOpen, diff, runId, setDiffSection]);

  useEffect(() => () => setDiffSection(null), [setDiffSection]);

  const stopPolling = useCallback(() => {
    if (timerRef.current) {
      clearInterval(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  const poll = useCallback(
    async (id: number) => {
      try {
        const fresh = await fetchEvents(id, lastSeqRef.current);
        if (fresh.length > 0) {
          lastSeqRef.current = fresh[fresh.length - 1].seq;
          setEvents((prev) => [...prev, ...fresh]);
          const finished = fresh.find((e) => e.kind === "run_finished");
          if (finished) {
            stopPolling();
            const { outcome } = foldEvents([finished]);
            setStatus((outcome as RunStatus) ?? "finished");
          }
        }
      } catch (e) {
        setError(String(e));
        stopPolling();
      }
    },
    [stopPolling],
  );

  useEffect(() => {
    if (runId === null || TERMINAL.includes(status)) return;
    void poll(runId);
    timerRef.current = setInterval(() => void poll(runId), POLL_MS);
    return stopPolling;
  }, [runId, status, poll, stopPolling]);

  const onProviderChange = (next: ProviderKind) => {
    setProvider(next);
    // Point the endpoint at the provider's home unless the operator
    // already typed somewhere else.
    setBaseUrl((prev) => {
      if (next === "anthropic" && prev === LOCAL_ENGINE_URL) return ANTHROPIC_URL;
      if (next === "openai" && prev === ANTHROPIC_URL) return LOCAL_ENGINE_URL;
      return prev;
    });
    // Model ids are provider-specific: "default" means something different
    // (or nothing) on each side, so swap the placeholder defaults too.
    setModels([]);
    setModelsMsg(null);
    setModel((prev) => {
      if (next === "anthropic" && prev === OLLAMA_DEFAULT_MODEL) {
        return ANTHROPIC_DEFAULT_MODEL;
      }
      if (next === "openai" && prev === ANTHROPIC_DEFAULT_MODEL) {
        return OLLAMA_DEFAULT_MODEL;
      }
      return prev;
    });
  };

  const onListModels = async () => {
    setListing(true);
    setModelsMsg(null);
    setError(null);
    try {
      const list = await providerModels({
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey,
      });
      setModels(list);
      setModelsMsg(
        list.length === 0
          ? "endpoint offered no models"
          : `${list.length} model${list.length === 1 ? "" : "s"} available — pick one below`,
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setListing(false);
    }
  };

  const onStart = async () => {
    setError(null);
    setDiff(null);
    setEvents([]);
    setDiffOpen(false);
    lastSeqRef.current = 0;
    try {
      const id = await startRun({
        goal,
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey,
        model,
        repoPath,
        tokenBudget: null,
        cliCommand: executor === "cli" ? cliCommand.trim() : null,
        cliArgs: executor === "cli" ? cliArgs.trim() : null,
      });
      saveRunSettings({
        provider,
        baseUrl,
        apiKey,
        model,
        repoPath,
        executor,
        cliCommand: executor === "cli" ? cliCommand.trim() : "",
        cliArgs: executor === "cli" ? cliArgs.trim() : "",
      });
      setRunId(id);
      setStatus("running");
    } catch (e) {
      setError(String(e));
    }
  };

  // Spectate any persisted run by id — including runs owned by a fleet
  // peer (events are stored centrally) or a run started earlier in this
  // session. The polling effect below streams live ones to completion.
  const onSpectate = () => {
    const id = Number(spectateId.trim());
    if (!Number.isInteger(id) || id <= 0) return;
    setRunId(id);
    setEvents([]);
    lastSeqRef.current = 0;
    setDiff(null);
    setError(null);
    setStatus("running");
  };

  const onProbe = async () => {
    setProbing(true);
    setHealthMsg(null);
    setError(null);
    try {
      const h = await providerHealth({
        provider,
        baseUrl,
        apiKey: apiKey.trim() === "" ? null : apiKey,
      });
      if ("Healthy" in h) {
        setHealthMsg(`connected — ${h.Healthy.detail}`);
      } else {
        setHealthMsg(`unreachable — ${h.Unhealthy.reason}`);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setProbing(false);
    }
  };

  const onPause = async () => {
    if (runId === null) return;
    await pauseRun(runId);
    setStatus("paused");
  };

  const onResume = async () => {
    if (runId === null) return;
    await resumeRun(runId);
    setStatus("running");
  };

  const onKill = async () => {
    if (runId === null) return;
    await cancelRun(runId);
  };

  const onDiff = async () => {
    if (runId === null) return;
    try {
      setDiff(await fetchDiff(runId));
      setDiffOpen(true);
    } catch (e) {
      setError(String(e));
    }
  };

  const { lines, assistantText, reasoningText } = foldEvents(events);
  const active = runId !== null && !TERMINAL.includes(status);
  const cliRun = executor === "cli" || isCliRun(events);
  const canStart =
    goal.trim() !== "" &&
    repoPath.trim() !== "" &&
    (executor === "cli" ? cliCommand.trim() !== "" : true) &&
    (executor === "cli" || (provider === "anthropic" ? apiKey.trim() !== "" : true)) &&
    !active;

  return (
    <section className="console">
      <h2>Run console</h2>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void onStart();
        }}
      >
        <label htmlFor="goal">Goal</label>
        <textarea
          id="goal"
          value={goal}
          onChange={(e) => setGoal(e.target.value)}
          placeholder="What should the agent do?"
        />
        <label htmlFor="executor">Executor</label>
        <select
          id="executor"
          value={executor}
          onChange={(e) => setExecutor(e.target.value as Executor)}
        >
          <option value="native">Native agent loop</option>
          <option value="cli">CLI agent (Claude Code, Codex, …)</option>
        </select>
        {executor === "cli" ? (
          <>
            <label htmlFor="cli-command">CLI command</label>
            <input
              id="cli-command"
              value={cliCommand}
              onChange={(e) => setCliCommand(e.target.value)}
              placeholder="e.g. claude or codex"
            />
            <label htmlFor="cli-args">CLI arguments (before the goal)</label>
            <input
              id="cli-args"
              value={cliArgs}
              onChange={(e) => setCliArgs(e.target.value)}
              placeholder="e.g. -p or exec"
            />
            <p className="hint">
              The goal is appended as the final argument. The transcript is a tee of the
              CLI’s output — no token accounting.
            </p>
          </>
        ) : (
          <>
        <label htmlFor="provider">Provider</label>
        <select
          id="provider"
          value={provider}
          onChange={(e) => onProviderChange(e.target.value as ProviderKind)}
        >
          <option value="openai">OpenAI-compatible (OpenAI, Ollama, LM Studio…)</option>
          <option value="anthropic">Anthropic (Claude)</option>
        </select>
        <label htmlFor="base-url">Provider endpoint</label>
        <div className="row">
          <input
            id="base-url"
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
          />
          <button
            type="button"
            onClick={() => void onProbe()}
            disabled={probing || baseUrl.trim() === ""}
          >
            {probing ? "Testing…" : "Test connection"}
          </button>
        </div>
        {healthMsg !== null && <p data-testid="health">{healthMsg}</p>}
        <label htmlFor="model">Model</label>
        <div className="row">
          <input
            id="model"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            placeholder={
              provider === "anthropic"
                ? "e.g. claude-sonnet-4-5"
                : "e.g. llama3.2, gpt-4o-mini"
            }
          />
          <button
            type="button"
            onClick={() => void onListModels()}
            disabled={listing || baseUrl.trim() === ""}
          >
            {listing ? "Listing…" : "List models"}
          </button>
        </div>
        {modelsMsg !== null && <p data-testid="models-msg">{modelsMsg}</p>}
        {models.length > 0 && (
          <select
            aria-label="Available models"
            value=""
            onChange={(e) => e.target.value && setModel(e.target.value)}
          >
            <option value="">Pick a model…</option>
            {models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.display_name ? `${m.display_name} (${m.id})` : m.id}
              </option>
            ))}
          </select>
        )}
        <label htmlFor="api-key">API key</label>
        <input
          id="api-key"
          type="password"
          value={apiKey}
          onChange={(e) => setApiKey(e.target.value)}
          placeholder={
            provider === "anthropic"
              ? "required for Anthropic (sk-ant-…)"
              : "leave empty for local engines"
          }
        />
          </>
        )}
        <label htmlFor="repo">Repository</label>
        <input
          id="repo"
          value={repoPath}
          onChange={(e) => setRepoPath(e.target.value)}
          placeholder="/path/to/git/repo"
        />
        <button type="submit" disabled={!canStart}>
          Start run
        </button>
      </form>

      <div className="row">
        <input
          data-testid="spectate-run-id"
          value={spectateId}
          onChange={(e) => setSpectateId(e.target.value)}
          placeholder="Run # to spectate"
          inputMode="numeric"
          aria-label="Spectate run id"
        />
        <button
          data-testid="spectate-go"
          type="button"
          onClick={onSpectate}
          disabled={spectateId.trim() === ""}
        >
          Spectate run
        </button>
      </div>

      {runId !== null && (
        <div className="controls">
          <span className="status" data-testid="status">
            {status}
          </span>
          {status === "running" && (
            <button onClick={() => void onPause()}>Pause</button>
          )}
          {status === "paused" && (
            <button onClick={() => void onResume()}>Resume</button>
          )}
          {active && <button onClick={() => void onKill()}>Kill</button>}
          <button
            onClick={() => (diffOpen ? setDiffOpen(false) : void onDiff())}
          >
            {diffOpen ? "Hide diff" : "Show diff"}
          </button>
        </div>
      )}

      {error && <p className="error">{error}</p>}

      {cliRun && (
        <p className="hint" data-testid="cli-banner">
          CLI agent run — transcript is a tee of the CLI’s output; no token accounting.
          Pause is not supported; Kill works.
        </p>
      )}

      {reasoningText && (
        <details>
          <summary>Reasoning</summary>
          <pre className="reasoning">{reasoningText}</pre>
        </details>
      )}

      {assistantText && <pre className="assistant">{assistantText}</pre>}

      <ul className="transcript">
        {lines.map((line) => (
          <li key={line.seq} className={`line ${line.kind}`}>
            {line.text}
          </li>
        ))}
      </ul>
    </section>
  );
}