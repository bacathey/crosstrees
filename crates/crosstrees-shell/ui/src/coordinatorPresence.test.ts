// @vitest-environment jsdom
// testHelpers must be imported before the module under test: it registers
// the @tauri-apps/api/core invoke mock that every command flows through.
import { defaultRoute, invokeMock } from "./testHelpers";
import { describeCoordinatorBusy, portFromBaseUrl } from "./coordinatorPresence";
import { beforeEach, describe, expect, it } from "vitest";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});

describe("portFromBaseUrl", () => {
  it("extracts the port from loopback and remote base URLs", () => {
    expect(portFromBaseUrl("http://localhost:11434/v1")).toBe(11434);
    expect(portFromBaseUrl("http://127.0.0.1:8931/v1")).toBe(8931);
    expect(portFromBaseUrl("http://[::1]:1234/v1/chat")).toBe(1234);
    expect(portFromBaseUrl("https://api.openai.com:8443/v1")).toBe(8443);
  });

  it("returns null when there is no explicit port or the URL is junk", () => {
    expect(portFromBaseUrl("https://api.openai.com/v1")).toBeNull();
    expect(portFromBaseUrl("http://localhost/v1")).toBeNull();
    expect(portFromBaseUrl("")).toBeNull();
    expect(portFromBaseUrl("not a url")).toBeNull();
  });
});

describe("describeCoordinatorBusy", () => {
  const engine = (over: Record<string, unknown> = {}) => ({
    kind: "ollama",
    label: "Ollama",
    installed_version: "0.14.5",
    running: true,
    managed: true,
    port: 11434,
    base_url: "http://127.0.0.1:11434/v1",
    models: [{ id: "test-model", display_name: null }],
    ...over,
  });

  it("reports a dead engine as starting", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      local_engines_status: async () => [engine({ running: false })],
    });
    expect(await describeCoordinatorBusy()).toBe(
      "Starting Ollama to serve test-model…",
    );
  });

  it("reports a running engine without the model as loading", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      local_engines_status: async () => [engine({ models: [] })],
    });
    expect(await describeCoordinatorBusy()).toBe(
      "Waiting for test-model to load on Ollama…",
    );
  });

  it("reports generation once the engine serves the model", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      local_engines_status: async () => [engine()],
    });
    expect(await describeCoordinatorBusy()).toBe("Thinking…");
  });

  it("falls back for cloud endpoints and unconfigured models", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "https://api.openai.com/v1",
        api_key: null,
        model: "gpt-x",
      }),
    });
    expect(await describeCoordinatorBusy()).toBe("Thinking…");

    defaultRoute({
      get_orchestrator_settings: async () => null,
    });
    expect(await describeCoordinatorBusy()).toBe("Waiting for the coordinator…");
  });

  it("never throws when a status command fails", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      local_engines_status: async () => {
        throw new Error("backend gone");
      },
    });
    expect(await describeCoordinatorBusy()).toBe("Thinking…");
  });
});