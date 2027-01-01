// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../../testHelpers";
import ModelSetup from "./ModelSetup";

const SETTINGS = {
  provider: "openai" as const,
  base_url: "http://localhost:11434/v1",
  api_key: null,
  model: "qwen3-coder",
  model_path: "/models/qwen3-coder.gguf",
};

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

describe("ModelSetup", () => {
  it("presents a configured model as a clean, descriptive card", async () => {
    defaultRoute({ get_orchestrator_settings: async () => SETTINGS });
    render(<ModelSetup onComplete={() => {}} />);
    const card = await screen.findByTestId("coordinator-model-card");
    expect(card.textContent).toContain("qwen3-coder");
    expect(screen.getByTestId("coordinator-model-kind").textContent).toBe("local");
    expect(card.textContent).toContain("hosted by crosstrees");
    // The file path is shown beside the name.
    expect(document.body.textContent).toContain("/models/qwen3-coder.gguf");
  });

  it("the configured local model carries an engine chip when one serves it", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
      detect_engine_for_model: async () => "ollama",
    });
    render(<ModelSetup onComplete={() => {}} />);
    await screen.findByTestId("coordinator-model-card");
    await waitFor(() =>
      expect(screen.getByTestId("coordinator-model-kind").textContent).toBe(
        "Ollama",
      ),
    );
    expect(invokeMock).toHaveBeenCalledWith("detect_engine_for_model", {
      model: "qwen3-coder",
    });
  });

  it("Change model re-opens the form prefilled with the current settings", async () => {
    defaultRoute({ get_orchestrator_settings: async () => SETTINGS });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("change-model"));
    // The card gives way to the form, prefilled from the saved settings
    // (local mode, with the model file shown).
    await waitFor(() =>
      expect(screen.getByTestId("save-model-config")).toBeTruthy(),
    );
    expect(screen.getByTestId("local-model-name").textContent).toBe(
      "qwen3-coder",
    );
    expect(screen.getByTestId("local-model-selected").textContent).toContain(
      "/models/qwen3-coder.gguf",
    );
    // Back returns to the card.
    fireEvent.click(screen.getByText("Back"));
    expect(await screen.findByTestId("coordinator-model-card")).toBeTruthy();
  });

  it("the card's Test button probes the endpoint and reports the detected interface", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: true,
        detail: "1 model",
        model_found: true,
        models: [{ id: "qwen3-coder", display_name: null }],
      }),
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("test-coordinator-model"));
    const verdict = await screen.findByTestId("coordinator-probe");
    expect(verdict.textContent).toContain("OpenAI-compatible interface detected");
    expect(verdict.textContent).toContain("model available");
    // Local models resolve their base URL from the engine choice (ADR
    // 0029): the default is crosstrees-hosted llama.cpp on the owned port.
    expect(invokeMock).toHaveBeenCalledWith(
      "probe_model_endpoint",
      expect.objectContaining({ baseUrl: "http://127.0.0.1:8931/v1" }),
    );
  });

  it("the probe auto-adjusts the provider when the endpoint speaks Anthropic", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "anthropic",
        healthy: true,
        detail: "1 model",
        model_found: true,
        models: [{ id: "claude-sonnet", display_name: null }],
      }),
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("setup-cloud-model"));
    fireEvent.change(screen.getByLabelText(/base url/i), {
      target: { value: "https://api.anthropic.com/v1" },
    });
    fireEvent.change(screen.getByLabelText(/^Model$/i), {
      target: { value: "claude-sonnet" },
    });
    fireEvent.click(screen.getByTestId("test-model-endpoint"));
    const verdict = await screen.findByTestId("model-probe");
    expect(verdict.textContent).toContain("Anthropic interface detected");
    await waitFor(() =>
      expect(
        (screen.getByLabelText(/^Cloud provider$/i) as HTMLSelectElement).value,
      ).toBe("anthropic"),
    );
  });

  it("local mode offers the engine selector and records the choice (ADR 0029)", async () => {
    defaultRoute({
      local_engines_status: async () => [
        {
          kind: "ollama",
          label: "Ollama",
          installed_version: "0.14.5",
          running: true,
          managed: false,
          port: 11434,
          base_url: "http://127.0.0.1:11434/v1",
          models: [{ id: "qwen3", display_name: null }],
        },
        {
          kind: "llama_cpp",
          label: "llama.cpp",
          installed_version: null,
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
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("setup-local-model"));
    const selector = await screen.findByTestId("engine-selector");
    expect(selector.textContent).toContain("Ollama");
    expect(selector.textContent).toContain("0.14.5");
    expect(screen.getByTestId("engine-status-ollama").textContent).toContain("running");
    expect(screen.getByTestId("engine-status-llama_cpp").textContent).toContain(
      "not installed",
    );
    // An engine crosstrees did not start shows no Stop button.
    expect(screen.queryByTestId("engine-stop-ollama")).toBeNull();
    // Selecting Ollama records the engine choice.
    fireEvent.click(screen.getByLabelText("Engine Ollama"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_local_engine",
        expect.objectContaining({ kind: "ollama", port: 11434 }),
      ),
    );
  });

  it("an unhealthy endpoint is reported, not saved away silently", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: false,
        detail: "endpoint unhealthy: connection refused",
        model_found: null,
        models: [],
      }),
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("setup-cloud-model"));
    fireEvent.change(screen.getByLabelText(/base url/i), {
      target: { value: "http://127.0.0.1:9/v1" },
    });
    fireEvent.change(screen.getByLabelText(/^Model$/i), {
      target: { value: "m" },
    });
    fireEvent.click(screen.getByTestId("test-model-endpoint"));
    const verdict = await screen.findByTestId("model-probe");
    expect(verdict.textContent).toContain("✗");
    expect(verdict.textContent).toContain("connection refused");
  });

  it("Save refuses a custom engine with no endpoint URL (ADR 0029)", async () => {
    // A model is already configured but its base URL is empty (a custom
    // engine has no default): re-opening the form and saving must not
    // persist an unusable endpoint.
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai" as const,
        base_url: "",
        api_key: null,
        model: "qwen3-coder",
        model_path: "/models/qwen3-coder.gguf",
      }),
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("change-model"));
    fireEvent.click(await screen.findByLabelText("Engine Custom endpoint"));
    // The endpoint URL field appears and starts empty.
    const urlField = await screen.findByTestId("custom-endpoint-url");
    expect((urlField as HTMLInputElement).value).toBe("");
    fireEvent.click(screen.getByTestId("save-model-config"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("custom engine");
    expect(invokeMock).not.toHaveBeenCalledWith(
      "set_orchestrator_settings",
      expect.anything(),
    );
  });

  it("Save accepts a custom engine once its endpoint URL is present", async () => {
    // The saved settings already carry a custom endpoint URL, so re-saving
    // through the form persists that endpoint's own URL (ADR 0029).
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai" as const,
        base_url: "http://127.0.0.1:8000/v1",
        api_key: null,
        model: "qwen3-coder",
        model_path: "/models/qwen3-coder.gguf",
      }),
    });
    render(<ModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("change-model"));
    fireEvent.click(await screen.findByLabelText("Engine Custom endpoint"));
    // The endpoint URL field is prefilled from the saved settings.
    const urlField = await screen.findByTestId("custom-endpoint-url");
    expect((urlField as HTMLInputElement).value).toBe(
      "http://127.0.0.1:8000/v1",
    );
    fireEvent.click(screen.getByTestId("save-model-config"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_orchestrator_settings",
        expect.objectContaining({ baseUrl: "http://127.0.0.1:8000/v1" }),
      ),
    );
  });
});