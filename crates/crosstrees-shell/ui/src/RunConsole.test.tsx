// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

import RunConsole, { foldEvents } from "./RunConsole";
import { RightPanelHost } from "./components/RightPanel";
import type { RunEvent } from "./api";

function ev(seq: number, kind: string, payload: Record<string, unknown>): RunEvent {
  return { id: seq, seq, kind, payload: JSON.stringify({ kind, ...payload }) };
}

describe("foldEvents", () => {
  it("folds deltas, tool calls, and outcome", () => {
    const { assistantText, reasoningText, lines, outcome } = foldEvents([
      ev(1, "reasoning_delta", { text: "think " }),
      ev(2, "reasoning_delta", { text: "hard" }),
      ev(3, "content_delta", { text: "hello " }),
      ev(4, "content_delta", { text: "world" }),
      ev(5, "tool_call_requested", {
        call_id: "c1",
        name: "read_file",
        arguments: { path: "a.txt" },
      }),
      ev(6, "tool_result", { call_id: "c1", name: "read_file", ok: true, output: "data" }),
      ev(7, "run_finished", {
        outcome: { kind: "final_answer", content: "done" },
      }),
    ]);
    expect(assistantText).toBe("hello world");
    expect(reasoningText).toBe("think hard");
    expect(outcome).toBe("finished");
    expect(lines.some((l) => l.text.includes("→ read_file"))).toBe(true);
    expect(lines.some((l) => l.text.includes("← read_file: data"))).toBe(true);
  });

  it("maps non-final outcomes", () => {
    expect(
      foldEvents([ev(1, "run_finished", { outcome: { kind: "cancelled" } })]).outcome,
    ).toBe("cancelled");
    expect(
      foldEvents([
        ev(1, "run_finished", { outcome: { kind: "budget_exceeded", used: 10 } }),
      ]).outcome,
    ).toBe("failed");
  });
});

function fillForm(goal: string) {
  fireEvent.change(screen.getByLabelText("Goal"), { target: { value: goal } });
  fireEvent.change(screen.getByLabelText("Repository"), {
    target: { value: "/tmp/repo" },
  });
}

describe("RunConsole", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    // Saved run settings persist across tests; each starts from defaults.
    localStorage.clear();
  });

  afterEach(() => {
    cleanup();
  });

  it("starts a run and polls events to completion", async () => {
    invokeMock.mockImplementation(async (cmd: string, args: Record<string, unknown>) => {
      switch (cmd) {
        case "start_run":
          expect(args.goal).toBe("fix the bug");
          return 7;
        case "run_events":
          return [
            ev(1, "run_started", { goal: "fix the bug", model: "m" }),
            ev(2, "content_delta", { text: "on it" }),
            ev(3, "run_finished", {
              outcome: { kind: "final_answer", content: "on it" },
            }),
          ];
        default:
          return null;
      }
    });

    render(<RunConsole />);
    fillForm("fix the bug");
    fireEvent.click(screen.getByRole("button", { name: /start run/i }));

    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "start_run")).toBe(true),
    );
    const startCall = invokeMock.mock.calls.find(([c]) => c === "start_run");
    expect(startCall).toBeDefined();
    const startArgs = startCall?.[1] as { repoPath: string };
    expect(startArgs.repoPath).toBe("/tmp/repo");
    await waitFor(() =>
      expect(screen.getByTestId("status").textContent).toBe("finished"),
    );
    expect(screen.getByText("on it")).toBeTruthy();
  });

  it("pause and kill call the right commands", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "start_run") return 3;
      if (cmd === "run_events") return [];
      return null;
    });

    render(<RunConsole />);
    fillForm("loop");
    fireEvent.click(screen.getByRole("button", { name: /start run/i }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Pause" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "Pause" }));
    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "pause_run")).toBe(true),
    );

    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "resume_run")).toBe(true),
    );

    fireEvent.click(screen.getByRole("button", { name: "Kill" }));
    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "cancel_run")).toBe(true),
    );
  });

  it("disables Start until goal and repository are filled", async () => {
    render(<RunConsole />);
    const start = screen.getByRole("button", { name: /start run/i });
    expect((start as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Goal"), { target: { value: "t" } });
    expect((start as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Repository"), {
      target: { value: "/tmp/repo" },
    });
    expect((start as HTMLButtonElement).disabled).toBe(false);
  });

  it("selecting Anthropic switches endpoint and requires an API key", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "start_run") return 9;
      if (cmd === "run_events") return [];
      return null;
    });

    render(<RunConsole />);
    const start = screen.getByRole("button", { name: /start run/i });
    fillForm("claude run");

    // Anthropic without an API key cannot start.
    fireEvent.change(screen.getByLabelText("Provider"), {
      target: { value: "anthropic" },
    });
    expect((screen.getByLabelText("Provider endpoint") as HTMLInputElement).value).toBe(
      "https://api.anthropic.com",
    );
    // Model default swaps too: "default" is not a valid Anthropic model.
    expect((screen.getByLabelText("Model") as HTMLInputElement).value).toBe(
      "claude-sonnet-4-5",
    );
    expect((start as HTMLButtonElement).disabled).toBe(true);

    // With a key, the run starts with provider=anthropic.
    fireEvent.change(screen.getByLabelText("API key"), {
      target: { value: "sk-ant-test" },
    });
    expect((start as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(start);

    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "start_run")).toBe(true),
    );
    const startCall = invokeMock.mock.calls.find(([c]) => c === "start_run");
    const startArgs = startCall?.[1] as {
      provider: string;
      baseUrl: string;
      apiKey: string | null;
    };
    expect(startArgs.provider).toBe("anthropic");
    expect(startArgs.baseUrl).toBe("https://api.anthropic.com");
    expect(startArgs.apiKey).toBe("sk-ant-test");
  });

  it("lists models and picks one", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "provider_models") {
        return [
          { id: "claude-a", display_name: "Claude A" },
          { id: "claude-b", display_name: null },
        ];
      }
      return null;
    });

    render(<RunConsole />);
    fireEvent.click(screen.getByRole("button", { name: /list models/i }));

    await waitFor(() =>
      expect(screen.getByTestId("models-msg").textContent).toContain("2 models"),
    );
    const picker = screen.getByLabelText("Available models") as HTMLSelectElement;
    fireEvent.change(picker, { target: { value: "claude-b" } });
    expect((screen.getByLabelText("Model") as HTMLInputElement).value).toBe(
      "claude-b",
    );
  });

  it("probes provider health on demand", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "provider_health") {
        return { Healthy: { detail: "1 models" } };
      }
      return null;
    });

    render(<RunConsole />);
    fireEvent.click(screen.getByRole("button", { name: /test connection/i }));

    await waitFor(() =>
      expect(screen.getByTestId("health").textContent).toContain("connected"),
    );
    const call = invokeMock.mock.calls.find(([c]) => c === "provider_health");
    const args = call?.[1] as { provider: string; baseUrl: string };
    expect(args.provider).toBe("openai");
    expect(args.baseUrl).toBe("http://127.0.0.1:8931/v1");
  });

  it("defaults to the OpenAI-compatible provider", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "start_run") return 1;
      if (cmd === "run_events") return [];
      return null;
    });

    render(<RunConsole />);
    fillForm("openai run");
    fireEvent.click(screen.getByRole("button", { name: /start run/i }));

    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "start_run")).toBe(true),
    );
    const startCall = invokeMock.mock.calls.find(([c]) => c === "start_run");
    const startArgs = startCall?.[1] as { provider: string };
    expect(startArgs.provider).toBe("openai");
  });

  it("cli executor swaps the provider form for the CLI command and tees args", async () => {
    invokeMock.mockImplementation(async (cmd: string, args: Record<string, unknown>) => {
      if (cmd === "start_run") {
        expect(args.cliCommand).toBe("codex");
        expect(args.cliArgs).toBe("exec");
        return 11;
      }
      if (cmd === "run_events") {
        return [
          ev(1, "run_started", { goal: "do it", model: "cli:codex" }),
          ev(2, "content_delta", { text: "cli output" }),
        ];
      }
      return null;
    });

    render(<RunConsole />);
    // The CLI executor hides the provider endpoint form.
    expect(screen.getByLabelText("Provider")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Executor"), { target: { value: "cli" } });
    expect(screen.queryByLabelText("Provider")).toBeNull();

    fillForm("do it");
    fireEvent.change(screen.getByLabelText(/CLI command/), {
      target: { value: "codex" },
    });
    fireEvent.change(screen.getByLabelText(/CLI arguments/), {
      target: { value: "exec" },
    });
    fireEvent.click(screen.getByRole("button", { name: /start run/i }));

    await waitFor(() =>
      expect(invokeMock.mock.calls.some(([c]) => c === "start_run")).toBe(true),
    );
    // Honest fidelity labeling: a cli: model labels the run.
    await waitFor(() =>
      expect(screen.getByTestId("cli-banner").textContent).toContain("no token accounting"),
    );
  });

  it("cli runs started elsewhere are labeled when spectated", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "run_events") {
        return [ev(1, "run_started", { goal: "g", model: "cli:claude" })];
      }
      return null;
    });

    render(<RunConsole />);
    fireEvent.change(screen.getByTestId("spectate-run-id"), { target: { value: "4" } });
    fireEvent.click(screen.getByTestId("spectate-go"));

    await waitFor(() => expect(screen.getByTestId("cli-banner")).toBeTruthy());
  });

  it("shows the diff when requested", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "start_run") return 5;
      if (cmd === "run_events") return [];
      if (cmd === "run_diff") return "--- a/x\n+++ b/x";
      return null;
    });

    render(
      <RightPanelHost>
        <RunConsole />
      </RightPanelHost>,
    );
    fillForm("t");
    fireEvent.click(screen.getByRole("button", { name: /start run/i }));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Show diff" })).toBeTruthy(),
    );
    fireEvent.click(screen.getByRole("button", { name: "Show diff" }));
    await waitFor(() =>
      expect(screen.getByText(/--- a\/x\s*\+\+\+ b\/x/)).toBeTruthy(),
    );
  });

  it("spectates an existing run by id without starting a new one", async () => {
    invokeMock.mockImplementation(async (cmd: string, args: Record<string, unknown>) => {
      switch (cmd) {
        case "run_events":
          // First poll drains history; later polls return nothing more.
          return (args.afterSeq as number) === 0
            ? [
                ev(1, "run_started", { goal: "peer goal", model: "peer-model" }),
                ev(2, "content_delta", { text: "peer done" }),
                ev(3, "run_finished", {
                  outcome: { kind: "final_answer", content: "peer done" },
                }),
              ]
            : [];
        default:
          return null;
      }
    });

    render(<RunConsole />);
    fireEvent.change(screen.getByTestId("spectate-run-id"), {
      target: { value: "42" },
    });
    fireEvent.click(screen.getByTestId("spectate-go"));

    await waitFor(() =>
      expect(
        invokeMock.mock.calls.some(
          ([c, a]) => c === "run_events" && (a as { runId: number }).runId === 42,
        ),
      ).toBe(true),
    );
    // No new run was started.
    expect(
      invokeMock.mock.calls.some(([c]) => c === "start_run"),
    ).toBe(false);
    // The terminal event folds to the finished status and text.
    await waitFor(() =>
      expect(screen.getByTestId("status").textContent).toBe("finished"),
    );
    expect(screen.getByText("peer done")).toBeTruthy();
  });

  it("ignores non-numeric spectate input", async () => {
    invokeMock.mockImplementation(async () => null);
    render(<RunConsole />);
    fireEvent.change(screen.getByTestId("spectate-run-id"), {
      target: { value: "abc" },
    });
    fireEvent.click(screen.getByTestId("spectate-go"));
    expect(screen.queryByTestId("status")).toBeNull();
    expect(
      invokeMock.mock.calls.some(([c]) => c === "run_events"),
    ).toBe(false);
  });
});