// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock } from "../../testHelpers";
import type { StepControl } from "../../stepControl";
import ModelSetup from "./ModelSetup";

// The native file dialog is stubbed so tests can "pick" a model file.
const openMock = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openMock(...args),
}));

const SETTINGS = {
  provider: "openai" as const,
  base_url: "http://localhost:11434/v1",
  api_key: null,
  model: "qwen3-coder",
  model_path: "/models/qwen3-coder.gguf",
};

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

// The step reports its gate to the wizard's footer navigation; tests capture
// the latest report to assert on ready/hint and to run the persist side
// effect the same way the footer Next does.
function renderWithControl() {
  const state: { control: StepControl | null } = { control: null };
  render(<ModelSetup onControl={(c) => (state.control = c)} />);
  return state;
}

describe("ModelSetup", () => {
  it("presents a configured model as a clean, descriptive card", async () => {
    defaultRoute({ get_orchestrator_settings: async () => SETTINGS });
    render(<ModelSetup />);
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
    render(<ModelSetup />);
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
    render(<ModelSetup />);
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
    render(<ModelSetup />);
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

  it("the coordinator setup is local-only", async () => {
    render(<ModelSetup />);
    // No cloud/local choice buttons: the local picker is the entry point.
    expect(screen.queryByTestId("setup-cloud-model")).toBeNull();
    expect(screen.queryByTestId("setup-local-model")).toBeNull();
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    expect(screen.getByTestId("hf-search-toggle")).toBeTruthy();
    expect(document.body.textContent).toContain("local model file");
  });

  it("choosing a file names the model by its stem and saves it as local", async () => {
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    // Saving does not navigate: it readies the step, and the footer Next
    // carries the operator past it.
    let control: StepControl | null = null;
    render(<ModelSetup onControl={(c) => (control = c)} />);
    // Before a model is saved the footer Next is parked with a hint.
    await waitFor(() =>
      expect(control).toEqual({
        ready: false,
        hint: "Save a coordination model to continue.",
      }),
    );
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("save-model-config"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_orchestrator_settings",
        expect.objectContaining({
          model: "qwen3-coder",
          modelPath: "/models/qwen3-coder.gguf",
          baseUrl: "http://127.0.0.1:8931/v1",
          apiKey: null,
        }),
      ),
    );
    await waitFor(() => expect(control?.ready).toBe(true));
  });

  it("save probes best-effort and stores the detected interface", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "anthropic",
        healthy: true,
        detail: "1 model",
        model_found: true,
        models: [],
      }),
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    render(<ModelSetup />);
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("save-model-config"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_orchestrator_settings",
        expect.objectContaining({ provider: "anthropic" }),
      ),
    );
  });

  it("a failing probe at save time leaves the OpenAI-compatible default", async () => {
    defaultRoute({
      probe_model_endpoint: async () => {
        throw new Error("connection refused");
      },
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    render(<ModelSetup />);
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("save-model-config"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_orchestrator_settings",
        expect.objectContaining({ provider: "openai" }),
      ),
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
    render(<ModelSetup />);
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

  it("the form's Test runs through the picker and reports a verdict", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: false,
        detail: "endpoint unhealthy: connection refused",
        model_found: null,
        models: [],
      }),
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    render(<ModelSetup />);
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    // The picker's Test button is the form's Test: an unhealthy endpoint is
    // reported as a ✗ verdict, not saved away silently.
    fireEvent.click(screen.getByTestId("test-local-model"));
    const verdict = await screen.findByTestId("local-model-probe");
    await waitFor(() => expect(verdict.textContent).toContain("✗"));
    expect(verdict.textContent).toContain("connection refused");
  });

  it("shows the model path truncated with a tooltip and an Open folder link", async () => {
    const longPath =
      "/home/operator/.cache/huggingface/hub/models--muse-glimmer/"
      + "snapshots/abc/Muse-Glimmer-1.5-30B-UD-Q4_K_XL.gguf";
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai" as const,
        base_url: "http://127.0.0.1:8931/v1",
        api_key: null,
        model: "Muse-Glimmer-1.5-30B-UD-Q4_K_XL",
        model_path: longPath,
      }),
    });
    render(<ModelSetup />);
    const pathNote = await screen.findByTestId("coordinator-model-path");
    // The visible text is elided; the full path stays in the tooltip.
    const shown = pathNote.querySelector("[title]") as HTMLElement;
    expect(shown.title).toBe(longPath);
    expect(shown.textContent).toContain("…");
    expect(pathNote.textContent).not.toContain(longPath);
    // The link opens the file manager at the model's folder.
    fireEvent.click(screen.getByTestId("coordinator-open-folder"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("reveal_path_in_folder", {
        path: longPath,
      }),
    );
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
    render(<ModelSetup />);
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
    render(<ModelSetup />);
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

  // The adversarial reviewer (ADR 0033) is chosen on this step, alongside
  // the coordination model: the reviewer persists in settings the
  // review-launch surfaces consume when the footer advances.

  it("persists the coordinator reviewer sentinel when the footer advances (ADR 0033)", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
    });
    const state = renderWithControl();
    await screen.findByTestId("coordinator-model-card");
    await waitFor(() => expect(state.control?.ready).toBe(true));
    // The footer Next runs the step's persist side effect on advance.
    state.control?.onAdvance?.();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_adversarial_settings",
        expect.objectContaining({ model: "coordinator" }),
      ),
    );
  });

  it("a separate reviewer model needs a file before the footer advances", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
    });
    const state = renderWithControl();
    fireEvent.click(await screen.findByTestId("reviewer-radio"));
    // The picker appears and Next stays parked until a file is chosen.
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    await waitFor(() => expect(state.control?.ready).toBe(false));
    expect(state.control?.hint).toContain("reviewer model file");
    // Choosing a file readies the step again.
    openMock.mockResolvedValue("/models/reviewer.gguf");
    fireEvent.click(screen.getByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    await waitFor(() => expect(state.control?.ready).toBe(true));
  });

  it("the reviewer card gets the same Test treatment", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
      get_local_engine: async () => ({ kind: "ollama", port: 11434 }),
    });
    openMock.mockResolvedValue("/models/reviewer.gguf");
    renderWithControl();
    fireEvent.click(await screen.findByTestId("reviewer-radio"));
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    expect(screen.getByTestId("test-local-model")).toBeTruthy();
    fireEvent.click(screen.getByTestId("test-local-model"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("probe_model_endpoint", {
        baseUrl: "http://127.0.0.1:11434/v1",
        apiKey: null,
        model: "reviewer",
      }),
    );
    await screen.findByTestId("local-model-tested");
  });

  it("preselects a saved separate reviewer (ADR 0033)", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => SETTINGS,
      reviewer_settings: async () => ({
        provider: "openai" as const,
        base_url: "http://127.0.0.1:8931/v1",
        api_key: null,
        model: "llama-3.2-1b",
        model_path: "/home/op/models/llama-3.2-1b.gguf",
        uses_coordinator: false,
      }),
    });
    renderWithControl();
    const radio = await screen.findByTestId("reviewer-radio");
    await waitFor(() =>
      expect((radio as HTMLInputElement).checked).toBe(true),
    );
    expect(screen.getByTestId("local-model-selected").textContent).toContain(
      "llama-3.2-1b.gguf",
    );
  });
});