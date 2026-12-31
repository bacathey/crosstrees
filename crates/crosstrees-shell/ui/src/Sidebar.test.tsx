// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "./testHelpers";
import Sidebar from "./Sidebar";
import type { DiscoveredNode } from "./api";

function controller(nodeId: string, label: string): DiscoveredNode {
  return {
    instance: `${label}.local:8710`,
    label,
    node_id: nodeId,
    short_code: "123-456",
    addresses: ["10.0.0.5"],
    port: 8710,
  };
}

function renderSidebar(controllers: DiscoveredNode[]) {
  defaultRoute({
    peer_discovered_controllers: async () => controllers,
  });
  render(
    <Sidebar
      projects={[]}
      selectedId={null}
      onProjectsChanged={async () => []}
      onSelect={() => {}}
      onAddWorker={() => {}}
      notifCount={0}
      onToggleNotifications={() => {}}
      onOpenSettings={() => {}}
    />,
  );
}

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
});
afterEach(cleanup);

describe("Sidebar connect-to-project modal", () => {
  it("lists controllers discovered on the LAN and fills the form on Use", async () => {
    renderSidebar([controller("abc123", "studio-box")]);
    fireEvent.click(screen.getByTestId("connect-to-project"));
    await waitFor(() => expect(screen.getByTestId("lan-controllers")).toBeTruthy());
    expect(screen.getByTestId("lan-controller-abc123").textContent).toContain(
      "studio-box",
    );
    fireEvent.click(screen.getByTestId("lan-controller-use-abc123"));
    const urlInput = screen.getByTestId("connect-url") as HTMLInputElement;
    const nodeIdInput = screen.getByTestId("connect-node-id") as HTMLInputElement;
    expect(urlInput.value).toBe("ws://10.0.0.5:8710");
    expect(nodeIdInput.value).toBe("abc123");
  });

  it("hides the candidate list when discovery finds nothing", async () => {
    renderSidebar([]);
    fireEvent.click(screen.getByTestId("connect-to-project"));
    // Give the (empty) fetch a tick to settle; the section must stay hidden.
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    await waitFor(() =>
      expect(screen.queryByTestId("lan-controllers")).toBeNull(),
    );
  });

  it("deduplicates records that share a node id", async () => {
    // The spawned crosstrees-node child advertises the same identity as
    // this app, so mDNS may surface two records for one controller.
    renderSidebar([controller("abc123", "studio-box"), controller("abc123", "studio-box")]);
    fireEvent.click(screen.getByTestId("connect-to-project"));
    await waitFor(() => expect(screen.getByTestId("lan-controllers")).toBeTruthy());
    expect(screen.getAllByTestId("lan-controller-abc123")).toHaveLength(1);
  });

  it("degrades quietly when the discovery query fails", async () => {
    defaultRoute({
      peer_discovered_controllers: async () => {
        throw new Error("discovery unavailable");
      },
    });
    render(
      <Sidebar
        projects={[]}
        selectedId={null}
        onProjectsChanged={async () => []}
        onSelect={() => {}}
        onAddWorker={() => {}}
        notifCount={0}
        onToggleNotifications={() => {}}
        onOpenSettings={() => {}}
      />,
    );
    fireEvent.click(screen.getByTestId("connect-to-project"));
    await waitFor(() => expect(invokeMock).toHaveBeenCalled());
    await waitFor(() =>
      expect(screen.queryByTestId("lan-controllers")).toBeNull(),
    );
  });
});