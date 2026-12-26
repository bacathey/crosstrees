// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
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
});