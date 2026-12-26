// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import EnginesPanel from "./EnginesPanel";

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute({
    local_engines_status: async () => [
      {
        kind: "ollama",
        label: "Ollama",
        installed_version: "0.14.1",
        running: true,
        managed: false,
        port: 11434,
        base_url: "http://127.0.0.1:11434/v1",
        models: [{ id: "qwen3", display_name: null }],
      },
      {
        kind: "llama_cpp",
        label: "llama.cpp",
        installed_version: "b12100",
        running: false,
        managed: false,
        port: 8931,
        base_url: "http://127.0.0.1:8931/v1",
        models: [],
      },
      {
        kind: "lm_studio",
        label: "LM Studio",
        installed_version: null,
        running: false,
        managed: false,
        port: 1234,
        base_url: "http://127.0.0.1:1234/v1",
        models: [],
      },
    ],
    check_engine_updates: async () => [
      {
        kind: "ollama",
        label: "Ollama",
        installed: "0.14.1",
        latest: "0.14.5",
        update_available: true,
        detail: "update available: v0.14.5",
      },
      {
        kind: "llama_cpp",
        label: "llama.cpp",
        installed: "b12100",
        latest: "b12100",
        update_available: false,
        detail: "up to date (b12100)",
      },
      {
        kind: "lm_studio",
        label: "LM Studio",
        installed: null,
        latest: null,
        update_available: null,
        detail: "LM Studio updates through its own application",
      },
    ],
  });
});
afterEach(cleanup);

describe("EnginesPanel", () => {
  it("shows engine state, served models, and update posture (ADR 0029)", async () => {
    render(<EnginesPanel />);
    const panel = await screen.findByTestId("engines-panel");
    expect(panel.textContent).toContain("Ollama");

    // Ollama: running, an update available, and its models listed.
    expect(screen.getByTestId("settings-engine-status-ollama").textContent).toContain(
      "running",
    );
    const ollamaUpdate = screen.getByTestId("engine-update-ollama");
    expect(ollamaUpdate.textContent).toContain("update available");
    expect(panel.textContent).toContain("serves: qwen3");

    // llama.cpp: installed but not running, up to date.
    expect(screen.getByTestId("settings-engine-status-llama_cpp").textContent).toContain(
      "installed",
    );
    expect(panel.textContent).toContain("up to date");

    // LM Studio: updates through its own application.
    expect(panel.textContent).toContain("LM Studio updates through its own application");
  });

  it("checks once on open and again on demand", async () => {
    render(<EnginesPanel />);
    await screen.findByTestId("engines-panel");
    await waitFor(() =>
      expect(invokeMock.mock.calls.map(([cmd]) => cmd)).toContain("check_engine_updates"),
    );
    const callsBefore = invokeMock.mock.calls.filter(
      ([cmd]) => cmd === "check_engine_updates",
    ).length;
    fireEvent.click(screen.getByTestId("check-engine-updates"));
    await waitFor(() =>
      expect(
        invokeMock.mock.calls.filter(([cmd]) => cmd === "check_engine_updates").length,
      ).toBe(callsBefore + 1),
    );
  });
});