// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock } from "../../testHelpers";
import WorkerSetup from "./WorkerSetup";

function cloudWorker(id = 1) {
  return {
    id,
    label: "gpt-4o cloud",
    provider: "openai" as const,
    base_url: "https://api.openai.com/v1",
    api_key: "sk-test",
    model: "gpt-4o",
    created_at: "2026-12-25 00:00:00",
  };
}

function peerNode(id = 5, nodeId = "c".repeat(64)) {
  return {
    node: {
      id,
      kind: "peer",
      label: "workshop",
      endpoint: "ws://10.0.0.9:8710",
      status: "online",
      node_id: nodeId,
      capabilities: JSON.stringify({
        models: ["qwen3"],
        capabilities: [],
        strengths: [],
        locality: "lan",
      }),
      last_heartbeat_at: null,
      created_at: "2026-12-25 00:00:00",
    },
    connected: true,
    active_runs: 0,
    short_code: "789-012",
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

describe("WorkerSetup", () => {
  it("always shows this machine as the local worker and lets the operator continue", async () => {
    render(<WorkerSetup onComplete={() => {}} />);
    const roster = await screen.findByTestId("worker-roster");
    expect(roster.textContent).toContain("This machine");
    expect(screen.getByText(/No remote nodes paired yet/)).toBeTruthy();
    // The roster is the single listing: cloud and peer rows live there too,
    // not in duplicated per-section lists.
    fireEvent.click(screen.getByTestId("worker-setup-continue"));
  });

  it("lists every worker kind in the roster with its model and type", async () => {
    localStorage.setItem(
      "crosstrees.run-settings",
      JSON.stringify({
        provider: "openai",
        baseUrl: "http://localhost:11434/v1",
        apiKey: "",
        model: "qwen3-coder",
        repoPath: "/repo",
      }),
    );
    defaultRoute({
      cloud_workers: async () => [cloudWorker()],
      fleet_nodes: async () => [
        {
          node: {
            id: 3,
            kind: "peer",
            label: "workshop",
            endpoint: "ws://10.0.0.9:8710",
            status: "online",
            node_id: "c".repeat(64),
            capabilities: JSON.stringify({
              models: ["qwen3"],
              capabilities: [],
              strengths: [],
              locality: "lan",
            }),
            last_heartbeat_at: null,
            created_at: "2026-12-25 00:00:00",
          },
          connected: true,
          active_runs: 0,
          short_code: "789-012",
        },
      ],
    });
    render(<WorkerSetup onComplete={() => {}} />);
    await screen.findByTestId("worker-roster");
    const local = screen.getByTestId("worker-local");
    expect(local.textContent).toContain("This machine");
    expect(local.textContent).toContain("local");
    expect(local.textContent).toContain("qwen3-coder");
    const cloudRow = screen.getByTestId("worker-cloud-1");
    expect(cloudRow.textContent).toContain("gpt-4o cloud");
    expect(cloudRow.textContent).toContain("cloud");
    expect(cloudRow.textContent).toContain("gpt-4o");
    expect(screen.getByTestId("worker-cloud-remove-1")).toBeTruthy();
    const peerRow = screen.getByTestId("worker-peer-3");
    expect(peerRow.textContent).toContain("workshop");
    expect(peerRow.textContent).toContain("Crosstrees node");
    expect(peerRow.textContent).toContain("qwen3");
  });

  it("registers a cloud model with label, endpoint, key and model", async () => {
    let workers: ReturnType<typeof cloudWorker>[] = [];
    defaultRoute({
      cloud_workers: async () => workers,
      cloud_worker_add: async (args: any) => {
        workers = [
          {
            ...cloudWorker(),
            label: args.label,
            provider: args.provider,
            base_url: args.base_url ?? args.baseUrl,
            api_key: args.api_key ?? args.apiKey,
            model: args.model,
          },
        ];
        return 1;
      },
    });
    render(<WorkerSetup onComplete={() => {}} />);

    fireEvent.click(await screen.findByTestId("add-cloud-model"));
    fireEvent.change(screen.getByTestId("cloud-base-url"), {
      target: { value: "https://api.openai.com/v1" },
    });
    fireEvent.change(screen.getByTestId("cloud-model"), {
      target: { value: "gpt-4o" },
    });
    fireEvent.change(screen.getByTestId("cloud-api-key"), {
      target: { value: "sk-test" },
    });
    fireEvent.click(screen.getByTestId("cloud-add-submit"));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "cloud_worker_add",
        expect.objectContaining({
          label: "gpt-4o", // label defaults to the model name
          provider: "openai",
          baseUrl: "https://api.openai.com/v1",
          apiKey: "sk-test",
          model: "gpt-4o",
        }),
      ),
    );
    // The refreshed roster shows the registration.
    expect(await screen.findByTestId("worker-cloud-1")).toBeTruthy();
    expect(screen.getByTestId("worker-setup-msg").textContent).toContain(
      "cloud model added",
    );
  });

  it("health-checks the endpoint before the operator commits", async () => {
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("add-cloud-model"));
    fireEvent.change(screen.getByTestId("cloud-base-url"), {
      target: { value: "https://api.example.test/v1" },
    });
    fireEvent.click(screen.getByTestId("cloud-check"));
    const healthNote = await screen.findByTestId("cloud-health");
    expect(healthNote.textContent).toContain("endpoint reachable");
    expect(invokeMock).toHaveBeenCalledWith(
      "provider_health",
      expect.objectContaining({ baseUrl: "https://api.example.test/v1" }),
    );
  });

  it("pairs a LAN-discovered node on one click", async () => {
    defaultRoute({
      fleet_discovered: async () => [
        {
          instance: "workshop",
          label: "workshop-laptop",
          node_id: "a".repeat(64),
          short_code: "123-456",
          addresses: ["10.0.0.5"],
          port: 8710,
        },
      ],
    });
    render(<WorkerSetup onComplete={() => {}} />);
    const pairBtn = await screen.findByTestId(
      `pair-discovered-${"a".repeat(64)}`,
    );
    const code = await screen.findByTestId(`discovered-code-${"a".repeat(64)}`);
    expect(code.textContent).toContain("123-456");
    fireEvent.click(pairBtn);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "workshop-laptop",
        nodeId: "a".repeat(64),
        endpoint: "",
      }),
    );
  });

  it("issues a WAN pairing token with the command to paste on the peer", async () => {
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("issue-pair-token"));
    expect(await screen.findByTestId("pair-token-value-abcd1234ef567890")).toBeTruthy();
    expect(screen.getByText(/--pair-token abcd1234ef567890/)).toBeTruthy();
  });

  it("manual pairing stays disabled until label, node id and endpoint are filled", async () => {
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("show-manual-pair"));
    const submit = screen.getByTestId("pair-submit");
    expect((submit as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("pair-label"), { target: { value: "box" } });
    fireEvent.change(screen.getByTestId("pair-node-id"), {
      target: { value: "b".repeat(64) },
    });
    fireEvent.change(screen.getByTestId("pair-endpoint"), {
      target: { value: "ws://10.0.0.9:8710" },
    });
    expect((screen.getByTestId("pair-submit") as HTMLButtonElement).disabled).toBe(
      false,
    );
    fireEvent.click(screen.getByTestId("pair-submit"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_pair", {
        label: "box",
        nodeId: "b".repeat(64),
        endpoint: "ws://10.0.0.9:8710",
      }),
    );
  });

  it("keeps the local worker always-on while only cloud workers exist", async () => {
    defaultRoute({ cloud_workers: async () => [cloudWorker()] });
    render(<WorkerSetup onComplete={() => {}} />);
    await screen.findByTestId("worker-roster");
    expect(screen.getByTestId("worker-local")).toBeTruthy();
    expect(screen.queryByTestId("worker-local-disable")).toBeNull();
    expect(screen.queryByTestId("worker-local-enable")).toBeNull();
  });

  it("disables and re-enables the local worker once a remote node is paired", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
    let disabled = false;
    defaultRoute({
      fleet_nodes: async () => [peerNode()],
      local_worker_state: async () => disabled,
      set_local_worker_enabled: async (args: any) => {
        disabled = !args.enabled;
        return disabled;
      },
    });
    render(<WorkerSetup onComplete={() => {}} />);
    const disableBtn = await screen.findByTestId("worker-local-disable");
    fireEvent.click(disableBtn);
    expect(invokeMock).toHaveBeenCalledWith("set_local_worker_enabled", {
      enabled: false,
    });
    const enableBtn = await screen.findByTestId("worker-local-enable");
    expect(screen.getByTestId("worker-local-disabled-note").textContent).toContain(
      "Local worker disabled",
    );
    expect(screen.getByTestId("worker-local-disabled-note").textContent).toContain(
      "coordination and review",
    );
    fireEvent.click(enableBtn);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("set_local_worker_enabled", {
        enabled: true,
      }),
    );
    await waitFor(() =>
      expect(screen.getByTestId("worker-local-disable")).toBeTruthy(),
    );
    confirm.mockRestore();
  });

  it("asks before disabling the local worker", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    defaultRoute({ fleet_nodes: async () => [peerNode()] });
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("worker-local-disable"));
    expect(confirm).toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalledWith(
      "set_local_worker_enabled",
      expect.anything(),
    );
    confirm.mockRestore();
  });

  it("removes a paired node only after operator confirmation", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    defaultRoute({ fleet_nodes: async () => [peerNode()] });
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("worker-peer-remove-5"));
    expect(confirm).toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalledWith(
      "fleet_unpair",
      expect.anything(),
    );
    confirm.mockReturnValue(true);
    fireEvent.click(screen.getByTestId("worker-peer-remove-5"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("fleet_unpair", {
        nodeId: "c".repeat(64),
      }),
    );
    confirm.mockRestore();
  });

  it("removes a cloud worker only after operator confirmation", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    defaultRoute({ cloud_workers: async () => [cloudWorker()] });
    render(<WorkerSetup onComplete={() => {}} />);
    fireEvent.click(await screen.findByTestId("worker-cloud-remove-1"));
    expect(confirm).toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalledWith(
      "cloud_worker_remove",
      expect.anything(),
    );
    confirm.mockReturnValue(true);
    fireEvent.click(screen.getByTestId("worker-cloud-remove-1"));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("cloud_worker_remove", { id: 1 }),
    );
    confirm.mockRestore();
  });
});