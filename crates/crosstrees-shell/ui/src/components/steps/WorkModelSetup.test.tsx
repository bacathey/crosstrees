// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock } from "../../testHelpers";
import type { StepControl } from "../../stepControl";
import WorkModelSetup from "./WorkModelSetup";

// The native file dialog is stubbed so tests can "pick" a model file.
const openMock = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openMock(...args),
}));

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
  render(<WorkModelSetup onControl={(c) => (state.control = c)} />);
  return state;
}

describe("WorkModelSetup", () => {
  it("offers a different model when a first-class engine hosts it", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
    });
    render(<WorkModelSetup />);
    const radio = await screen.findByTestId("work-model-radio");
    await waitFor(() =>
      expect((radio as HTMLInputElement).disabled).toBe(false),
    );
    expect(document.body.textContent).toContain("Use a different model");
    expect(document.body.textContent).toContain(
      "Pick a model file from disk",
    );
  });

  it("the different-model card offers a local file and a stubbed cloud source", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
    });
    const state = renderWithControl();
    fireEvent.click(await screen.findByTestId("work-model-radio"));
    // The source toggle appears; the local file picker is the default.
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    expect(screen.getByTestId("work-model-source-cloud")).toBeTruthy();
    // Choosing the cloud stub parks the footer Next with guidance.
    fireEvent.click(screen.getByTestId("work-model-source-cloud"));
    expect(
      (await screen.findByTestId("work-model-cloud-stub")).textContent,
    ).toContain("coming soon");
    await waitFor(() =>
      expect(state.control?.ready).toBe(false),
    );
    expect(state.control?.hint).toContain(
      "Cloud work endpoints are coming soon",
    );
    // Back to the local file: Next stays parked until a file is chosen.
    fireEvent.click(screen.getByTestId("work-model-source-file"));
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    await waitFor(() => expect(state.control?.ready).toBe(false));
    expect(state.control?.hint).toContain("Choose a model file to continue.");
  });

  it("blocks a different local model on a custom engine (ADR 0029)", async () => {
    // A custom engine serves models by name on an operator-supplied URL,
    // which this step cannot collect — the option is disabled with guidance.
    defaultRoute({
      get_local_engine: async () => ({ kind: "custom", port: null }),
    });
    render(<WorkModelSetup />);
    const radio = await screen.findByTestId("work-model-radio");
    await waitFor(() =>
      expect((radio as HTMLInputElement).disabled).toBe(true),
    );
    expect(document.body.textContent).toContain("run console");
  });

  it("persists the coordinator reviewer sentinel when the footer advances (ADR 0033)", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "qwen2.5-coder:7b",
        model_path: null,
      }),
    });
    const state = renderWithControl();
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
    const state = renderWithControl();
    const radio = await screen.findByLabelText(
      /Use a different model for review/i,
    );
    fireEvent.click(radio);
    // The picker appears and Next stays parked until a file is chosen.
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    await waitFor(() => expect(state.control?.ready).toBe(false));
    expect(state.control?.hint).toContain("reviewer model file");
  });

  it("the different-model card tests a picked file against the local engine", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
      detect_engine_for_model: async () => "llama_cpp",
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    render(<WorkModelSetup />);
    fireEvent.click(await screen.findByTestId("work-model-radio"));
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("test-local-model"));
    // The probe targets the engine's base URL with the file-stem name.
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("probe_model_endpoint", {
        baseUrl: "http://127.0.0.1:8931/v1",
        apiKey: null,
        model: "qwen3-coder",
      }),
    );
    const tested = await screen.findByTestId("local-model-tested");
    expect(tested.textContent).toContain("✓");
    expect(screen.getByTestId("local-model-probe").textContent).toContain(
      "llama.cpp",
    );
  });

  it("the reviewer card gets the same Test treatment", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "ollama", port: 11434 }),
    });
    openMock.mockResolvedValue("/models/reviewer.gguf");
    render(<WorkModelSetup />);
    const radio = await screen.findByLabelText(
      /Use a different model for review/i,
    );
    fireEvent.click(radio);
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

  it("a failed test does not block advancing (gating stays file-only)", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: false,
        detail: "connection refused",
        model_found: null,
        models: [],
      }),
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    const state = renderWithControl();
    fireEvent.click(await screen.findByTestId("work-model-radio"));
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("test-local-model"));
    const probe = await screen.findByTestId("local-model-probe");
    await waitFor(() => expect(probe.textContent).toContain("✗"));
    // The tested checkmark is absent, but the file choice stands and the
    // footer stays ready to advance.
    expect(screen.queryByTestId("local-model-tested")).toBeNull();
    await waitFor(() => expect(state.control?.ready).toBe(true));
    state.control?.onAdvance?.();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_adversarial_settings",
        expect.anything(),
      ),
    );
  });

  it("preselects a saved separate reviewer (ADR 0033)", async () => {
    defaultRoute({
      reviewer_settings: async () => ({
        provider: "openai",
        base_url: "http://127.0.0.1:8931/v1",
        api_key: null,
        model: "llama-3.2-1b",
        model_path: "/home/op/models/llama-3.2-1b.gguf",
        uses_coordinator: false,
      }),
    });
    render(<WorkModelSetup />);
    const radio = await screen.findByLabelText(
      /Use a different model for review/i,
    );
    await waitFor(() =>
      expect((radio as HTMLInputElement).checked).toBe(true),
    );
    expect(screen.getByTestId("local-model-selected").textContent).toContain(
      "llama-3.2-1b.gguf",
    );
  });
});