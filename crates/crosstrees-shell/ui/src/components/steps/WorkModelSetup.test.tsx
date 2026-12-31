// @vitest-environment jsdom
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../../testHelpers";
import WorkModelSetup from "./WorkModelSetup";

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

describe("WorkModelSetup", () => {
  it("offers a different local model when a first-class engine hosts it", async () => {
    defaultRoute({
      get_local_engine: async () => ({ kind: "llama_cpp", port: 8931 }),
    });
    render(<WorkModelSetup onComplete={() => {}} />);
    const radio = await screen.findByLabelText(/Use a different local model/i);
    await waitFor(() =>
      expect((radio as HTMLInputElement).disabled).toBe(false),
    );
    expect(document.body.textContent).toContain(
      "Pick a model file from disk",
    );
  });

  it("blocks a different local model on a custom engine (ADR 0029)", async () => {
    // A custom engine serves models by name on an operator-supplied URL,
    // which this step cannot collect — the option is disabled with guidance.
    defaultRoute({
      get_local_engine: async () => ({ kind: "custom", port: null }),
    });
    render(<WorkModelSetup onComplete={() => {}} />);
    const radio = await screen.findByLabelText(/Use a different local model/i);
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