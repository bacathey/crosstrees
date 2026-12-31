// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock, order } from "../testHelpers";
import WorkView from "./WorkView";

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("WorkView", () => {
  it("renders the kanban board grouped by lifecycle", async () => {
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    expect(inFlight?.textContent).toContain("build the lexer");
    const ready = board.querySelector('[data-column="Ready"]');
    expect(ready?.textContent).toContain("write the grammar tests");
    const closed = board.querySelector('[data-column="Closed"]');
    expect(closed?.textContent).toContain("scaffold the parser");
    // The standing effort estimate rides on the card (ADR 0012).
    expect(inFlight?.textContent).toContain("~6h est · medium");
  });

  it("hides code-review buttons on spikes (ADR 0008)", async () => {
    defaultRoute({
      board: async () => [
        { ...order(8, "spike the wire format", "review"), kind: "spike" },
      ],
    });
    render(<WorkView />);
    const spikeCard = (await screen.findByTestId("details-8")).closest("article");
    expect(spikeCard?.textContent).not.toContain("Review");
    expect(spikeCard?.textContent).toContain("Close");
  });

  it("shows a work order's evidence on demand (close gate window)", async () => {
    defaultRoute({
      evidence: async (args: any) => {
        if (args.workOrderId === 4) {
          return [
            {
              id: 31,
              work_order_id: 4,
              kind: "test_review",
              label: "test review (qwen)",
              payload: "Coverage is adequate.\nREVIEW: LGTM",
            },
          ];
        }
        return [];
      },
    });
    render(<WorkView />);
    await screen.findByTestId("details-4");
    fireEvent.click(within(screen.getByTestId("details-4")).getByText("details"));
    const shown = await screen.findByTestId("details-4");
    await waitFor(() => expect(shown.textContent).toContain("test_review"));
    expect(shown.textContent).toContain("Coverage is adequate.");

    // An order without evidence honestly says so — never silent.
    fireEvent.click(within(screen.getByTestId("details-1")).getByText("details"));
    const none = await screen.findByTestId("details-1");
    await waitFor(() =>
      expect(none.textContent).toContain("No evidence attached."),
    );
  });

  it("lets the operator attach evidence directly (audited)", async () => {
    const calls: any[] = [];
    defaultRoute({
      evidence: async () => [],
      attach_evidence_note: async (args: any) => {
        calls.push(args);
      },
    });
    render(<WorkView />);
    await screen.findByTestId("details-2");
    fireEvent.click(within(screen.getByTestId("details-2")).getByText("details"));
    const card = screen.getByTestId("details-2");
    const kindInput = await within(card).findByLabelText("Evidence kind");
    const payloadInput = within(card).getByLabelText("Evidence payload");
    const attachBtn = within(card).getByText("Attach") as HTMLButtonElement;
    // The Attach button stays disabled until kind and payload are filled.
    expect(attachBtn.disabled).toBe(true);
    fireEvent.change(kindInput, { target: { value: "test_output" } });
    fireEvent.change(payloadInput, { target: { value: "12 passed" } });
    fireEvent.click(attachBtn);
    await waitFor(() =>
      expect(calls).toEqual([
        { workOrderId: 2, kind: "test_output", label: "", payload: "12 passed" },
      ]),
    );
  });

  it("lets the operator set a standing estimate (ADR 0012)", async () => {
    const calls: any[] = [];
    defaultRoute({
      estimate_work_order: async (args: any) => {
        calls.push(args);
      },
    });
    render(<WorkView />);
    await screen.findByTestId("details-3");
    fireEvent.click(within(screen.getByTestId("details-3")).getByText("details"));
    const card = screen.getByTestId("details-3");
    const hoursInput = await within(card).findByLabelText("Estimate hours");
    const estimateBtn = within(card).getByText("Estimate") as HTMLButtonElement;
    // Empty hours: the Estimate button stays disabled.
    expect(estimateBtn.disabled).toBe(true);
    fireEvent.change(hoursInput, { target: { value: "6" } });
    fireEvent.change(within(card).getByLabelText("Estimate confidence"), {
      target: { value: "high" },
    });
    fireEvent.click(estimateBtn);
    await waitFor(() =>
      expect(calls).toEqual([{ workOrderId: 3, hours: 6, confidence: "high" }]),
    );
  });

  it("closes a work order that is in review", async () => {
    defaultRoute({
      close_work_order: async () => {
        throw new Error("closeout gate: attach evidence before closing");
      },
    });
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(within(review as HTMLElement).getByRole("button", { name: "Close" }));
    // The closeout gate error surfaces instead of closing.
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("closeout gate");
  });

  it("starts a run for a dispatched work order using saved run settings", async () => {
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(within(inFlight as HTMLElement).getByRole("button", { name: "Run" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "run_work_order",
        expect.objectContaining({
          workOrderId: 6,
          model: "qwen2.5-coder:7b",
          repoPath: "/home/op/src/game",
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("runs a dispatched work order on the CLI executor from saved settings", async () => {
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
        executor: "cli",
        cliCommand: "claude",
        cliArgs: "--model sonnet",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(within(inFlight as HTMLElement).getByRole("button", { name: "Run" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "run_work_order",
        expect.objectContaining({
          workOrderId: 6,
          cliCommand: "claude",
          cliArgs: "--model sonnet",
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("refuses the CLI executor when no command is configured", async () => {
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "",
        apiKey: "",
        model: "m",
        repoPath: "/home/op/src/game",
        executor: "cli",
        cliCommand: "",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(within(inFlight as HTMLElement).getByRole("button", { name: "Run" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("CLI executor selected but no command");
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "run_work_order"),
    ).toBe(false);
  });

  it("refuses to run a work order without run settings", async () => {
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const inFlight = board.querySelector('[data-column="In flight"]');
    fireEvent.click(within(inFlight as HTMLElement).getByRole("button", { name: "Run" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No run settings");
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "run_work_order"),
    ).toBe(false);
  });

  it("launches a design review for a major module (ADR 0027)", async () => {
    defaultRoute({
      board: async () => [
        {
          ...order(7, "scheduler core", "approved"),
          resource_requirements: '{"major_module": true}',
        },
      ],
      // The reviewer comes from the adversarial-reviewer choice (ADR 0033).
      reviewer_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
        model_path: null,
        uses_coordinator: true,
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    expect(screen.getByTestId("major-7")).toBeTruthy();
    const ready = board.querySelector('[data-column="Ready"]');
    fireEvent.click(
      within(ready as HTMLElement).getByRole("button", { name: "Design review" }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_design_review",
        expect.objectContaining({
          workOrderId: 7,
          model: "claude-sonnet-4-5",
          repoPath: "/home/op/src/game",
          allowSameModel: false,
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("launches an adversarial review with the chosen reviewer's settings", async () => {
    defaultRoute({
      reviewer_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
        model_path: null,
        uses_coordinator: true,
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(within(review as HTMLElement).getByRole("button", { name: "Review" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_review_run",
        expect.objectContaining({
          workOrderId: 4,
          focus: "code",
          provider: "anthropic",
          model: "claude-sonnet-4-5",
          repoPath: "/home/op/src/game",
          allowSameModel: false,
        }),
      ),
    );
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("launches a test review with focus tests (ADR 0017)", async () => {
    defaultRoute({
      reviewer_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
        model_path: null,
        uses_coordinator: true,
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(
      within(review as HTMLElement).getByRole("button", { name: "Test review" }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_review_run",
        expect.objectContaining({
          workOrderId: 4,
          focus: "tests",
          allowSameModel: false,
        }),
      ),
    );
  });

  it("launches a security review with focus security (ADR 0033)", async () => {
    defaultRoute({
      reviewer_settings: async () => ({
        provider: "anthropic",
        base_url: "",
        api_key: null,
        model: "claude-sonnet-4-5",
        model_path: null,
        uses_coordinator: true,
      }),
    });
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen2.5-coder:7b",
        repoPath: "/home/op/src/game",
      }),
    );
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(
      within(review as HTMLElement).getByRole("button", {
        name: "Security review",
      }),
    );
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "launch_review_run",
        expect.objectContaining({
          workOrderId: 4,
          focus: "security",
          allowSameModel: false,
        }),
      ),
    );
  });

  it("refuses to review without a configured reviewer model", async () => {
    render(<WorkView />);
    const board = await screen.findByTestId("board");
    const review = board.querySelector('[data-column="Review"]');
    fireEvent.click(within(review as HTMLElement).getByRole("button", { name: "Review" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("No reviewer model");
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "launch_review_run"),
    ).toBe(false);
  });

  it("toggles the embedded run console", async () => {
    render(<WorkView />);
    await screen.findByTestId("board");
    expect(screen.queryByTestId("console-embed")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Run console" }));
    expect(await screen.findByTestId("console-embed")).toBeTruthy();
  });
});