// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import { RightPanel, useRightPanelController } from "./RightPanel";

// A harness that exercises the dock through the controller API the way the
// app's consumers (wizard, diff views) do.
function Harness() {
  const api = useRightPanelController();
  return (
    <>
      <button
        data-testid="register-setup"
        onClick={() =>
          api.setSetupSection(<div data-testid="setup-node">setup</div>)
        }
      >
        register setup
      </button>
      <button
        data-testid="register-diff"
        onClick={() =>
          api.setDiffSection({
            title: "Run #1 diff",
            body: <pre data-testid="diff-node">--- a</pre>,
          })
        }
      >
        register diff
      </button>
      <button data-testid="clear-diff" onClick={() => api.setDiffSection(null)}>
        clear diff
      </button>
      <RightPanel
        api={api}
        notifCount={2}
        notifications={<div data-testid="notif-node">feed</div>}
      />
    </>
  );
}

afterEach(cleanup);

describe("RightPanel dock", () => {
  it("opens with the notifications feed by default", () => {
    render(<Harness />);
    expect(screen.getByTestId("right-panel")).toBeTruthy();
    expect(screen.getByTestId("notif-node")).toBeTruthy();
    expect(screen.getByTestId("notif-tab-count").textContent).toBe("2");
  });

  it("collapses to a rail and expands again", () => {
    render(<Harness />);
    fireEvent.click(screen.getByTestId("right-panel-toggle"));
    // Collapsed: a slim rail with the opener, the badge still visible.
    expect(screen.getByTestId("right-panel-rail")).toBeTruthy();
    expect(screen.queryByTestId("right-panel")).toBeNull();
    expect(screen.getByTestId("rail-notif-count").textContent).toBe("2");
    fireEvent.click(screen.getByTestId("right-panel-toggle"));
    expect(screen.getByTestId("right-panel")).toBeTruthy();
  });

  it("registering a setup section opens the dock on its tab", () => {
    render(<Harness />);
    fireEvent.click(screen.getByTestId("register-setup"));
    expect(screen.getByTestId("panel-tab-setup")).toBeTruthy();
    expect(screen.getByTestId("panel-tab-setup").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("setup-node")).toBeTruthy();
  });

  it("registering a diff opens the dock on the diff tab", () => {
    render(<Harness />);
    fireEvent.click(screen.getByTestId("register-diff"));
    expect(screen.getByTestId("panel-tab-diff").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("diff-node")).toBeTruthy();
    expect(screen.getByText("Run #1 diff")).toBeTruthy();
  });

  it("clearing a section falls the active tab back to notifications", () => {
    render(<Harness />);
    fireEvent.click(screen.getByTestId("register-diff"));
    expect(screen.getByTestId("diff-node")).toBeTruthy();
    fireEvent.click(screen.getByTestId("clear-diff"));
    expect(screen.queryByTestId("diff-node")).toBeNull();
    expect(screen.getByTestId("panel-tab-notifications").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("notif-node")).toBeTruthy();
    // The diff tab disappears with its content.
    expect(screen.queryByTestId("panel-tab-diff")).toBeNull();
  });
});