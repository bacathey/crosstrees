// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// testHelpers must be imported before the app under test: it registers the
// @tauri-apps/api/core invoke mock that every command flows through.
import { defaultRoute, invokeMock } from "./testHelpers";
import type { ProjectRow } from "./api";
import App from "./App";

// The native file dialog is stubbed so the setup wizard can "pick" a model
// file (the coordination model is a local model file).
const openMock = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => openMock(...args),
}));

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  localStorage.clear();
  defaultRoute();
});
afterEach(cleanup);

describe("App", () => {
  it("shows the welcome chat when there are no projects", async () => {
    defaultRoute({ projects_list: async () => [] });
    render(<App />);
    expect(await screen.findByTestId("welcome-chat")).toBeTruthy();
    expect(screen.getByTestId("app-shell")).toBeTruthy();
  });

  it("focuses the active project on load", async () => {
    defaultRoute({
      projects_list: async () => [
        { id: 1, name: "Alpha", is_active: false },
        { id: 2, name: "Beta", is_active: true },
      ],
    });
    render(<App />);
    // The active project's dashboard opens without a click.
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
    expect(screen.queryByTestId("welcome-chat")).toBeNull();
    // The sidebar shows the project's stage (no milestones → initializing).
    expect(screen.getByTestId("active-sprint").textContent).toContain(
      "Project initialization",
    );
  });

  it("activates and opens a project when selected", async () => {
    defaultRoute({
      projects_list: async () => [
        { id: 1, name: "Alpha", is_active: false },
        { id: 2, name: "Beta", is_active: false },
      ],
    });
    render(<App />);
    // No active project: the welcome chat is the first-run surface.
    await screen.findByTestId("welcome-chat");
    fireEvent.click(screen.getByTestId("project-select-2"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("project_activate", { id: 2 }),
    );
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
  });

  it("creates a project from the sidebar and opens its setup chat", async () => {
    const projects: ProjectRow[] = [];
    defaultRoute({
      projects_list: async () => projects,
      project_create: async (args: any) => {
        const created = { id: 1, name: args.name, is_active: true };
        projects.push(created);
        return created;
      },
      // A fresh project has nothing in it: no board, no plans.
      board: async () => [],
      plans: async () => [],
    });
    render(<App />);
    await screen.findByTestId("welcome-chat");
    fireEvent.click(screen.getByTestId("new-project-toggle"));
    fireEvent.change(screen.getByTestId("new-project-name"), {
      target: { value: "Game Engine" },
    });
    fireEvent.click(screen.getByTestId("new-project-create"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("project_create", {
        name: "Game Engine",
      }),
    );
    // The new project appears in the sidebar; the main panel is the simple
    // setup chat — no dashboard clutter at this stage.
    expect(await screen.findByTestId("project-select-1")).toBeTruthy();
    expect(
      await screen.findByRole("heading", { name: /Setting up “Game Engine”/ }),
    ).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Dashboard" })).toBeNull();
    // The sidebar conveys the project's stage honestly.
    expect(screen.getByTestId("active-sprint").textContent).toContain(
      "Project initialization",
    );
  });

  it("the setup wizard runs grilling into the work-plan build-out, then opens the dashboard", async () => {
    // Grilling shapes the project; the wizard then moves to the final
    // work-plan step, where the coordinator's build-out populates phases
    // and orders. Completing that step opens the standard dashboard.
    let hasContent = false;
    // The grilling directive resolves only when the test releases it, so
    // the busy status line can be observed.
    let releaseChat: (value: string) => void = () => {};
    // The args of the grilling directive: the phase rides along so the
    // coordinator answers as the grilling persona, server-side.
    let chatArgs: { directive: string; phase: string | null } | null = null;
    defaultRoute({
      projects_list: async () => [{ id: 1, name: "Alpha", is_active: true }],
      board: async () => [],
      plans: async () =>
        hasContent
          ? [{ id: 5, project_id: 1, title: "Parser pipeline", status: "draft" }]
          : [],
      milestones: async () =>
        hasContent
          ? [
              {
                id: 9,
                plan_id: 5,
                title: "Phase 1: foundations",
                body: "",
                total_orders: 3,
                done_orders: 0,
                done: false,
              },
            ]
          : [],
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      orchestrator_chat: (...a: unknown[]) => {
        const args = a[0] as typeof chatArgs;
        chatArgs = args;
        return new Promise<string>((resolve) => {
          hasContent = true;
          releaseChat = resolve;
        });
      },
      // A separately chosen adversarial reviewer: the planning step shows
      // which model reviews the plan.
      reviewer_settings: async () => ({
        provider: "openai",
        base_url: "http://127.0.0.1:8931/v1",
        api_key: null,
        model: "review-model",
        model_path: "/models/review-model.gguf",
        uses_coordinator: false,
      }),
    });
    render(<App />);
    expect(
      await screen.findByRole("heading", { name: /Setting up “Alpha”/ }),
    ).toBeTruthy();
    // The coordinator model is already configured: step through the rest
    // (coordinator confirm, work model, workers, notifications) with the
    // footer Next until the grilling chat appears.
    await clickWizardNext();
    await clickWizardNext();
    await clickWizardNext();
    await clickWizardNext();
    // The grilling page names the model it runs against.
    expect(
      (await screen.findByTestId("grilling-model")).textContent,
    ).toContain("test-model");
    fireEvent.change(screen.getByTestId("chat-input"), {
      target: { value: "a game engine with ECS" },
    });
    fireEvent.click(screen.getByTestId("chat-send"));
    // While the directive is pending, the operator sees what the coordinator
    // is doing (the engine picture reports nothing actionable here).
    expect(
      (await screen.findByTestId("chat-status")).textContent,
    ).toContain("Thinking");
    // The directive is tagged with its phase: the grilling persona answers.
    expect(chatArgs).toEqual({ directive: "a game engine with ECS", phase: "grilling" });
    // The grilling reply lands: the wizard advances to the work-plan step.
    releaseChat("here is the plan skeleton");
    expect(await screen.findByTestId("workplan-step")).toBeTruthy();
    expect(await screen.findByText(/Step 6 of 6/)).toBeTruthy();
    // One window, not two: the grilling exchange carries into the plan step —
    // the same transcript, continued.
    const planLog = screen.getByTestId("workplan-chat-log");
    expect(planLog.textContent).toContain("a game engine with ECS");
    expect(planLog.textContent).toContain("here is the plan skeleton");
    // The planning page names the planning model and the review model.
    expect(
      (screen.getByTestId("workplan-model")).textContent,
    ).toContain("test-model");
    expect(
      (screen.getByTestId("workplan-review-model")).textContent,
    ).toContain("review-model");
    // The build-out produced a plan with a phase: completion unlocks.
    fireEvent.click(await screen.findByTestId("workplan-complete"));
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
  });

  it("the grilling window rehydrates the project's server-side conversation", async () => {
    // The transcript is durable: reopening the wizard restores the thread
    // from the store, so a reload or project switch never loses it.
    defaultRoute({
      projects_list: async () => [{ id: 1, name: "Alpha", is_active: true }],
      board: async () => [],
      plans: async () => [],
      milestones: async () => [],
      get_orchestrator_settings: async () => ({
        provider: "openai",
        base_url: "http://localhost:11434/v1",
        api_key: null,
        model: "test-model",
      }),
      setup_transcript: async () => [
        {
          id: 1,
          project_id: 1,
          phase: "grilling",
          speaker: "operator",
          body: "we are building a game engine with ECS",
          created_at: "2027-01-01 00:00:00",
        },
        {
          id: 2,
          project_id: 1,
          phase: "grilling",
          speaker: "coordinator",
          body: "who runs the engine — you or a team?",
          created_at: "2027-01-01 00:00:01",
        },
      ],
    });
    render(<App />);
    expect(
      await screen.findByRole("heading", { name: /Setting up “Alpha”/ }),
    ).toBeTruthy();
    // Step through to the grilling chat (the model is already configured).
    await clickWizardNext();
    await clickWizardNext();
    await clickWizardNext();
    await clickWizardNext();
    const log = await screen.findByTestId("chat-log");
    expect(log.textContent).toContain("we are building a game engine with ECS");
    expect(log.textContent).toContain("who runs the engine — you or a team?");
  });

  // The footer Next honors the current step's gate: a step parks it until
  // its readiness report lands (async model loads included). Clicking it
  // before that can no-op under load, so every advance waits for the
  // button to be enabled — exactly the state the gate controls.
  async function clickWizardNext() {
    const btn = await screen.findByTestId("wizard-next");
    await waitFor(() =>
      expect((btn as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(btn);
  }

  it("the setup wizard walks through its steps with forward and back navigation", async () => {
    const projects: ProjectRow[] = [];
    // Stateful orchestrator settings: what the wizard saves is what the
    // steps read back (revisiting step 1 shows the configured model).
    let savedSettings: any = null;
    defaultRoute({
      projects_list: async () => projects,
      project_create: async (args: any) => {
        const created = { id: 1, name: args.name, is_active: true };
        projects.push(created);
        return created;
      },
      // A fresh project has nothing in it, and no model is configured yet.
      board: async () => [],
      plans: async () => [],
      get_orchestrator_settings: async () => savedSettings,
      set_orchestrator_settings: async (args: any) => {
        savedSettings = {
          provider: args.provider,
          base_url: args.baseUrl,
          api_key: args.apiKey,
          model: args.model,
          model_path: args.modelPath ?? null,
        };
        return null;
      },
    });
    render(<App />);
    await screen.findByTestId("welcome-chat");
    fireEvent.click(screen.getByTestId("new-project-toggle"));
    fireEvent.change(screen.getByTestId("new-project-name"), {
      target: { value: "Game Engine" },
    });
    fireEvent.click(screen.getByTestId("new-project-create"));
    // Step 1: coordinator model. Back is disabled at the first step.
    expect(
      await screen.findByRole("heading", { name: /Setting up “Game Engine”/ }),
    ).toBeTruthy();
    expect(screen.getByTestId("wizard-back")).toBeTruthy();
    expect((screen.getByTestId("wizard-back") as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText(/Step 1 of 6/)).toBeTruthy();
    // Next is parked until a coordination model is saved, with the reason
    // explained beside the button.
    expect(await screen.findByTestId("wizard-hint")).toBeTruthy();
    // Pick a local model file and save it, then advance with the footer
    // Next. The model is named by the file's stem.
    openMock.mockResolvedValue("/models/gpt-4o.gguf");
    fireEvent.click(screen.getByTestId("browse-model-file"));
    await screen.findByTestId("local-model-selected");
    fireEvent.click(screen.getByTestId("save-model-config"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "set_orchestrator_settings",
        expect.objectContaining({ model: "gpt-4o" }),
      ),
    );
    await clickWizardNext();
    expect(await screen.findByText(/Step 2 of 6/)).toBeTruthy();
    // Confirm the work model (same as the coordinator's): the choice is
    // persisted where the run console reads it when the footer advances.
    // Wait for the step's async coordinator-model load to land first, or
    // the persist stores nothing.
    expect((await screen.findAllByText("gpt-4o")).length).toBeGreaterThanOrEqual(1);
    await clickWizardNext();
    const runSettings = JSON.parse(
      localStorage.getItem("crosstrees.run-settings") ?? "null",
    );
    expect(runSettings?.model).toBe("gpt-4o");
    expect(await screen.findByText(/Step 3 of 6/)).toBeTruthy();
    await clickWizardNext();
    // The optional notifications step: channel integrations are optional,
    // Next proceeds with whatever is configured.
    expect(await screen.findByText(/Step 4 of 6/)).toBeTruthy();
    expect(screen.getByTestId("notification-setup")).toBeTruthy();
    await clickWizardNext();
    expect(await screen.findByText(/Step 5 of 6/)).toBeTruthy();
    // The penultimate step is the grilling chat.
    expect(await screen.findByTestId("chat-input")).toBeTruthy();
    // Back returns to the previous step (backward navigation).
    fireEvent.click(screen.getByTestId("wizard-back"));
    expect(await screen.findByText(/Step 4 of 6/)).toBeTruthy();
    // The checklist is navigation: clicking a step jumps to it.
    fireEvent.click(screen.getByTestId("checklist-coordinator-model"));
    expect(await screen.findByText(/Step 1 of 6/)).toBeTruthy();
    // The completed step shows its configured model (scoped to the card —
    // the model's file path also contains the name).
    expect(
      (await screen.findByTestId("coordinator-model-card")).textContent,
    ).toContain("gpt-4o");
  });

  it("skip setup reveals the standard dashboard", async () => {
    defaultRoute({
      projects_list: async () => [{ id: 1, name: "Alpha", is_active: true }],
      board: async () => [],
      plans: async () => [],
    });
    render(<App />);
    await screen.findByRole("heading", { name: /Setting up “Alpha”/ });
    // The skip link is right-justified in the wizard footer nav row, across
    // from the Back/Next buttons.
    const nav = screen.getByTestId("wizard-back").closest(".wizard-navigation");
    expect(nav).toBeTruthy();
    expect(nav?.contains(screen.getByTestId("skip-init"))).toBe(true);
    fireEvent.click(screen.getByTestId("skip-init"));
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
  });

  it("switching projects resets the workspace to the new project's dashboard", async () => {
    defaultRoute({
      projects_list: async () => [
        { id: 1, name: "Alpha", is_active: false },
        { id: 2, name: "Beta", is_active: false },
      ],
    });
    render(<App />);
    await screen.findByTestId("welcome-chat");
    fireEvent.click(screen.getByTestId("project-select-1"));
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
    // Navigate deep into Alpha's workspace…
    fireEvent.click(screen.getByTestId("nav-fleet"));
    expect(await screen.findByRole("heading", { name: "Fleet" })).toBeTruthy();
    // …then switch: Beta's workspace opens clean, on its dashboard, with no
    // trace of Alpha's navigation or state.
    fireEvent.click(screen.getByTestId("project-select-2"));
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Fleet" })).toBeNull();
  });

  it("jumps to the board from a pending notification", async () => {
    defaultRoute({
      projects_list: async () => [{ id: 1, name: "Alpha", is_active: true }],
      pending_notifications: async () => [
        {
          id: 5,
          kind: "review_gate",
          detail: "Review gate: land the parser change?",
          work_order_id: 4,
          run_id: 9,
          source_kind: "review_gate",
          source_id: 4,
          delivered: false,
        },
      ],
    });
    render(<App />);
    // The bell carries the pending count from first paint.
    const count = await screen.findByTestId("notif-count");
    expect(count.textContent).toBe("1");
    fireEvent.click(screen.getByTestId("notif-bell"));
    fireEvent.click(await screen.findByTestId("notif-open-5"));
    // The board opens in the middle panel, focused on the linked card.
    expect(await screen.findByTestId("board")).toBeTruthy();
    const card = await screen.findByTestId("card-4");
    expect(card.className).toContain("card-focused");
  });

  it("opens the fleet view from the add-worker affordance", async () => {
    defaultRoute({
      projects_list: async () => [{ id: 1, name: "Alpha", is_active: true }],
    });
    render(<App />);
    // The active project is auto-selected; its detail carries add-worker.
    const addWorker = await screen.findByTestId("add-worker");
    fireEvent.click(addWorker);
    expect(await screen.findByRole("heading", { name: "Fleet" })).toBeTruthy();
  });
});