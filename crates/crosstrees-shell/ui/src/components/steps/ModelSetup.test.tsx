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
    expect(invokeMock).toHaveBeenCalledWith(
      "probe_model_endpoint",
      expect.objectContaining({ baseUrl: "http://localhost:11434/v1" }),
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
});