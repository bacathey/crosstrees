// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import FleetView from "./FleetView";

// The destructive-op gates (ADR 0026) ask window.confirm first; tests
// accept by default and individual cases flip the answer.
let confirmMock: MockInstance<(message?: string) => boolean>;

beforeEach(() => {
  invokeMock.mockReset();
  localStorage.clear();
  defaultRoute();
  confirmMock = vi.spyOn(window, "confirm").mockReturnValue(true);
});
afterEach(() => {
  confirmMock.mockRestore();
  cleanup();
});

describe("FleetView", () => {
  it("shows the fleet view with listener url and paired nodes", async () => {
    defaultRoute({
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop-laptop",
            endpoint: "ws://192.168.1.50:8711",
            status: "online",
            node_id: "ab".repeat(32),
            capabilities: JSON.stringify({
              models: ["qwen2.5-coder:7b"],
              capabilities: ["refactor"],
              locality: "same LAN",
            }),
            last_heartbeat_at: "2026-12-23 10:00:00",
            created_at: "2026-12-22 09:00:00",
          },
          connected: true,
          active_runs: 2,
          short_code: "1234-5678",
        },
        {
          node: {
            id: 4,
            kind: "peer",
            label: "studio-desktop",
            endpoint: null,
            status: "paired",
            node_id: "cd".repeat(32),
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
          short_code: null,
        },
      ],
    });
    render(<FleetView />);
    const fleet = await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-listener-url").textContent).toBe(
      "ws://127.0.0.1:8710",
    );
    // The verification code shows on paired rows that have an identity.
    expect(screen.getByTestId("fleet-code-3").textContent).toContain("1234-5678");
    expect(screen.queryByTestId("fleet-code-4")).toBeNull();
    expect(fleet.textContent).toContain("workshop-laptop");
    expect(screen.getByTestId("fleet-status-3").textContent).toBe("online");
    expect(screen.getByTestId("fleet-active-3").textContent).toContain(
      "active runs: 2",
    );
    expect(screen.getByTestId("fleet-status-4").textContent).toBe("paired");
    // Advertised capabilities + locality render on the node row.
    const caps = screen.getByTestId("fleet-caps-3").textContent;
    expect(caps).toContain("qwen2.5-coder:7b");
    expect(caps).toContain("refactor");
    expect(caps).toContain("same LAN");
    // An unadvertised node shows no capabilities span at all.
    expect(screen.queryByTestId("fleet-caps-4")).toBeNull();
  });

  it("pairs a node from the fleet form", async () => {
    const nodes: { id: number; label: string; node_id: string | null }[] = [];
    let counter = 0;
    defaultRoute({
      fleet_nodes: async () =>
        nodes.map((n) => ({
          node: {
            id: n.id,
            kind: "peer",
            label: n.label,
            endpoint: null,
            status: "paired",
            node_id: n.node_id,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        })),
      fleet_pair: async (args: any) => {
        counter += 1;
        nodes.push({ id: counter, label: args.label, node_id: args.nodeId });
        return counter;
      },
    });
    render(<FleetView />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("pair-label"), {
      target: { value: "workshop-laptop" },
    });
    fireEvent.change(screen.getByTestId("pair-node-id"), {
      target: { value: "ef".repeat(32) },
    });
    fireEvent.change(screen.getByTestId("pair-endpoint"), {
      target: { value: "ws://192.168.1.50:8711" },
    });
    fireEvent.click(screen.getByTestId("pair-submit"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "workshop-laptop",
        nodeId: "ef".repeat(32),
        endpoint: "ws://192.168.1.50:8711",
      }),
    );
    // The refreshed list shows the newly paired node.
    expect(await screen.findByText("workshop-laptop")).toBeTruthy();
    expect(screen.getByTestId("fleet-msg").textContent).toBe("paired");
  });

  it("pairs a discovered LAN candidate with one click", async () => {
    const id = "ab".repeat(32);
    defaultRoute({
      fleet_discovered: async () => [
        {
          instance: "workshop",
          label: "workshop-laptop",
          node_id: id,
          short_code: "a1b2-c3d4",
          addresses: ["192.168.1.50"],
          port: 0,
        },
      ],
    });
    render(<FleetView />);
    await screen.findByTestId("fleet");
    // The candidate shows its label, fingerprint hint, and address.
    expect(screen.getByTestId(`fleet-discovered-${id}`).textContent).toContain(
      "workshop-laptop",
    );
    // The pairing code is visible for out-of-band confirmation.
    expect(
      screen.getByTestId(`fleet-discovered-code-${id}`).textContent,
    ).toContain("a1b2-c3d4");
    expect(screen.getByTestId(`fleet-discovered-addr-${id}`).textContent).toContain(
      "192.168.1.50",
    );
    fireEvent.click(screen.getByTestId(`fleet-discover-pair-${id}`));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "workshop-laptop",
        nodeId: id,
        endpoint: "",
      }),
    );
    expect(await screen.findByText("paired workshop-laptop")).toBeTruthy();
  });

  it("marks discovered candidates that are already paired", async () => {
    const id = "cd".repeat(32);
    defaultRoute({
      fleet_discovered: async () => [
        {
          instance: "studio",
          label: "studio-desktop",
          node_id: id,
          short_code: "e5f6-a7b8",
          addresses: [],
          port: 0,
        },
      ],
      fleet_nodes: async () => [
        {
          node: {
            id: 1,
            kind: "peer",
            label: "studio-desktop",
            endpoint: null,
            status: "paired",
            node_id: id,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        },
      ],
    });
    render(<FleetView />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId(`fleet-discovered-${id}`).textContent).toContain(
      "paired",
    );
    expect(screen.queryByTestId(`fleet-discover-pair-${id}`)).toBeNull();
  });

  it("issues a WAN pairing token with a copyable node command", async () => {
    render(<FleetView />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-tokens").textContent).toContain(
      "No active tokens",
    );
    fireEvent.click(screen.getByTestId("issue-pair-token"));
    const token = await screen.findByTestId("pair-token-value-abcd1234ef567890");
    expect(token.textContent).toBe("abcd1234ef567890");
    // The command hint carries the listener URL and the token.
    const cmd = screen.getByTestId("pair-token-cmd-abcd1234ef567890");
    expect(cmd.textContent).toContain("--pair-token abcd1234ef567890");
    expect(cmd.textContent).toContain("--controller ws://127.0.0.1:8710");
    const msg = await screen.findByTestId("fleet-msg");
    await waitFor(() =>
      expect(msg.textContent).toBe("token issued (valid 900s)"),
    );
    expect(invokeMock).toHaveBeenCalledWith("fleet_issue_pair_token");
  });

  it("lists already-active pairing tokens on load", async () => {
    defaultRoute({
      fleet_pair_tokens: async () => [
        {
          token: "deadbeef",
          expires_in_secs: 42,
          controller_url: "ws://127.0.0.1:8710",
          controller_node_id: null,
        },
      ],
    });
    render(<FleetView />);
    const token = await screen.findByTestId("pair-token-value-deadbeef");
    expect(token.textContent).toBe("deadbeef");
    expect(screen.getByTestId("pair-token-deadbeef").textContent).toContain(
      "42s left",
    );
  });

  it("a wss token's command hint carries the controller pin", async () => {
    defaultRoute({
      fleet_pair_tokens: async () => [
        {
          token: "wssstoken",
          expires_in_secs: 900,
          controller_url: "wss://10.0.0.2:8710",
          controller_node_id: "abc123",
        },
      ],
    });
    render(<FleetView />);
    const cmd = await screen.findByTestId("pair-token-cmd-wssstoken");
    expect(cmd.textContent).toContain("--controller wss://10.0.0.2:8710");
    expect(cmd.textContent).toContain("--controller-node-id abc123");
  });

  it("says so when no nodes are discovered on the LAN", async () => {
    render(<FleetView />);
    await screen.findByTestId("fleet");
    expect(screen.getByTestId("fleet-discovered").textContent).toContain(
      "No nodes discovered",
    );
  });

  it("routes dispatched orders to the fleet", async () => {
    defaultRoute({
      dispatch_fleet: async (args: any) => {
        expect(args.limit).toBe(2);
        return [
          { work_order_id: 6, run_id: 90, node_id: "ab", node_label: "workshop" },
          { work_order_id: 3, run_id: 91, node_id: "ab", node_label: "workshop" },
        ];
      },
    });
    render(<FleetView />);
    const input = await screen.findByTestId("fleet-dispatch-count");
    fireEvent.change(input, { target: { value: "2" } });
    fireEvent.click(screen.getByTestId("fleet-dispatch-go"));
    const msg = await screen.findByTestId("fleet-msg");
    await waitFor(() =>
      expect(msg.textContent).toBe("routed 2 order(s) to the fleet"),
    );
    expect(invokeMock).toHaveBeenCalledWith("dispatch_fleet", { limit: 2 });
  });

  it("saves the peer repo path and model", async () => {
    render(<FleetView />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("fleet-repo"), {
      target: { value: "/home/builder/game" },
    });
    fireEvent.change(screen.getByTestId("fleet-model"), {
      target: { value: "qwen2.5-coder:7b" },
    });
    fireEvent.change(screen.getByTestId("fleet-sensitive-rules"), {
      target: { value: "secrets.yaml\nprod.env" },
    });
    fireEvent.click(screen.getByTestId("fleet-settings-save"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_fleet_settings", {
        repo: "/home/builder/game",
        model: "qwen2.5-coder:7b",
        sensitiveRules: "secrets.yaml\nprod.env",
      }),
    );
  });

  it("loads and round-trips the firewall sensitive-path rules", async () => {
    defaultRoute({
      get_fleet_settings: async () => ({
        repo: "/home/builder/game",
        model: "",
        sensitive_rules: "secrets.yaml\nprod.env",
      }),
    });
    render(<FleetView />);
    const rules = await screen.findByTestId("fleet-sensitive-rules");
    await waitFor(() =>
      expect((rules as HTMLTextAreaElement).value).toBe("secrets.yaml\nprod.env"),
    );
    fireEvent.click(screen.getByTestId("fleet-settings-save"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_fleet_settings", {
        repo: "/home/builder/game",
        model: "",
        sensitiveRules: "secrets.yaml\nprod.env",
      }),
    );
    // Rules unchanged from what was loaded: no confirmation needed.
    expect(confirmMock).not.toHaveBeenCalled();
  });

  it("unpairs a node from the fleet list", async () => {
    const nodeId = "ab".repeat(32);
    defaultRoute({
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop-laptop",
            endpoint: null,
            status: "paired",
            node_id: nodeId,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        },
      ],
    });
    render(<FleetView />);
    const nodeRow = await screen.findByTestId("fleet-node-3");
    fireEvent.click(within(nodeRow).getByRole("button", { name: "Unpair" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_unpair", { nodeId }),
    );
    expect(screen.getByTestId("fleet-msg").textContent).toBe("unpaired");
    // ADR 0026: the confirmation names the node being dropped.
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(confirmMock.mock.calls[0][0]).toContain("workshop-laptop");
  });

  it("a declined unpair confirmation leaves the node paired", async () => {
    confirmMock.mockReturnValue(false);
    const nodeId = "ab".repeat(32);
    defaultRoute({
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop-laptop",
            endpoint: null,
            status: "paired",
            node_id: nodeId,
            capabilities: "{}",
            last_heartbeat_at: null,
            created_at: "2026-12-22 09:00:00",
          },
          connected: false,
          active_runs: 0,
        },
      ],
    });
    render(<FleetView />);
    await screen.findByTestId("fleet-unpair-3");
    fireEvent.click(screen.getByTestId("fleet-unpair-3"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "fleet_unpair"),
    ).toBe(false);
    // The node is still listed.
    expect(screen.getByTestId("fleet-node-3")).toBeTruthy();
  });

  it("a declined firewall-rule change is not saved", async () => {
    confirmMock.mockReturnValue(false);
    render(<FleetView />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("fleet-sensitive-rules"), {
      target: { value: "secrets.yaml" },
    });
    fireEvent.click(screen.getByTestId("fleet-settings-save"));
    await waitFor(() =>
      expect(confirmMock.mock.calls[0][0]).toContain("firewall rules"),
    );
    expect(
      invokeMock.mock.calls.some(([cmd]) => cmd === "set_fleet_settings"),
    ).toBe(false);
  });

  it("an approved firewall-rule change is saved", async () => {
    render(<FleetView />);
    await screen.findByTestId("fleet");
    fireEvent.change(screen.getByTestId("fleet-sensitive-rules"), {
      target: { value: "secrets.yaml" },
    });
    fireEvent.click(screen.getByTestId("fleet-settings-save"));
    await waitFor(() => expect(confirmMock).toHaveBeenCalled());
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_fleet_settings", {
        repo: "",
        model: "",
        sensitiveRules: "secrets.yaml",
      }),
    );
  });
});