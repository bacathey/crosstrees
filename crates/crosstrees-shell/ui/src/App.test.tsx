// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

// testHelpers must be imported before the app under test: it registers the
// @tauri-apps/api/core invoke mock that every command flows through.
import { defaultRoute, invokeMock } from "./testHelpers";
import type { ProjectRow } from "./api";
import App from "./App";

beforeEach(() => {
  invokeMock.mockReset();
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

  it("creates a project from the sidebar and opens it", async () => {
    const projects: ProjectRow[] = [];
    defaultRoute({
      projects_list: async () => projects,
      project_create: async (args: any) => {
        const created = { id: 1, name: args.name, is_active: true };
        projects.push(created);
        return created;
      },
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
    // The new project appears in the sidebar and its dashboard opens.
    expect(await screen.findByTestId("project-select-1")).toBeTruthy();
    expect(await screen.findByRole("heading", { name: "Dashboard" })).toBeTruthy();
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