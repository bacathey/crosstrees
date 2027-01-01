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

describe("WorkModelSetup", () => {
  it("offers a different model when a first-class engine hosts it", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
    });
    render(<WorkModelSetup onComplete={() => {}} />);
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
    render(<WorkModelSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("work-model-radio"));
    // The source toggle appears; the local file picker is the default.
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    expect(screen.getByTestId("work-model-source-cloud")).toBeTruthy();
    // Choosing the cloud stub parks Continue with guidance.
    fireEvent.click(screen.getByTestId("work-model-source-cloud"));
    expect(
      (await screen.findByTestId("work-model-cloud-stub")).textContent,
    ).toContain("coming soon");
    const cont = screen.getByTestId("work-model-continue");
    await waitFor(() => expect((cont as HTMLButtonElement).disabled).toBe(true));
    expect(document.body.textContent).toContain(
      "Cloud work endpoints are coming soon",
    );
    // Back to the local file: Continue stays parked until a file is chosen.
    fireEvent.click(screen.getByTestId("work-model-source-file"));
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    await waitFor(() => expect((cont as HTMLButtonElement).disabled).toBe(true));
  });

  it("blocks a different local model on a custom engine (ADR 0029)", async () => {
    // A custom engine serves models by name on an operator-supplied URL,
    // which this step cannot collect — the option is disabled with guidance.
    defaultRoute({
      get_local_engine: async () => ({ kind: "custom", port: null }),
    });
    render(<WorkModelSetup onComplete={() => {}} />);
    const radio = await screen.findByTestId("work-model-radio");
    await waitFor(() =>
      expect((radio as HTMLInputElement).disabled).toBe(true),
    );
    expect(document.body.textContent).toContain("run console");
  });

  it("persists the coordinator reviewer sentinel on continue (ADR 0033)", async () => {
    defaultRoute({
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "qwen2.5-coder:7b",
        model_path: null,
      }),
    });
    let completed = false;
    render(<WorkModelSetup onComplete={() => (completed = true)} />);
    fireEvent.click(await screen.findByTestId("work-model-continue"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_adversarial_settings",
        expect.objectContaining({ model: "coordinator" }),
      ),
    );
    expect(completed).toBe(true);
  });

  it("a separate reviewer model needs a file before continue", async () => {
    render(<WorkModelSetup onComplete={() => {}} />);
    const radio = await screen.findByLabelText(
      /Use a different model for review/i,
    );
    fireEvent.click(radio);
    // The picker appears and continue is blocked until a file is chosen.
    expect(await screen.findByTestId("local-model-picker")).toBeTruthy();
    const cont = screen.getByTestId("work-model-continue");
    await waitFor(() => expect((cont as HTMLButtonElement).disabled).toBe(true));
    expect(document.body.textContent).toContain("reviewer model file");
  });

  it("the different-model card tests a picked file against the local engine", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
      detect_engine_for_model: async () => "llama_cpp",
    });
    openMock.mockResolvedValue("/models/qwen3-coder.gguf");
    render(<WorkModelSetup onComplete={() => {}} />);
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
    render(<WorkModelSetup onComplete={() => {}} />);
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

  it("a failed test does not block Continue (gating stays file-only)", async () => {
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
    let completed = false;
    render(<WorkModelSetup onComplete={() => (completed = true)} />);
    fireEvent.click(await screen.findByTestId("work-model-radio"));
    fireEvent.click(await screen.findByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("test-local-model"));
    const probe = await screen.findByTestId("local-model-probe");
    await waitFor(() => expect(probe.textContent).toContain("✗"));
    // The tested checkmark is absent, but the file choice stands and
    // Continue remains available.
    expect(screen.queryByTestId("local-model-tested")).toBeNull();
    const cont = screen.getByTestId("work-model-continue");
    await waitFor(() =>
      expect((cont as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(cont);
    expect(completed).toBe(true);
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
    render(<WorkModelSetup onComplete={() => {}} />);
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