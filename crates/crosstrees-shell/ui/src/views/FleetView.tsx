// Fleet view (project scope): the remote machines that execute this
// project's work. One worker per machine — this machine *is* the local
// worker; the fleet lists only the other boxes, and pairing this machine's
// own identity is refused backend-side.
import { useCallback, useEffect, useState } from "react";
import {
  dispatchToFleet,
  fetchFleetDiscovered,
  fetchFleetListenerUrl,
  fetchFleetNodes,
  fetchFleetPairTokens,
  fetchFleetSettings,
  issueFleetPairToken,
  fleetPair,
  fleetUnpair,
  saveFleetSettings,
  type DiscoveredNode,
  type FleetNodeSummary,
  type PairTokenInfo,
} from "../api";
import { parseCapabilities } from "./nodeCaps";

export default function FleetView() {
  const [nodes, setNodes] = useState<FleetNodeSummary[]>([]);
  const [discovered, setDiscovered] = useState<DiscoveredNode[]>([]);
  const [listenerUrl, setListenerUrl] = useState("");
  const [pairTokens, setPairTokens] = useState<PairTokenInfo[]>([]);
  const [label, setLabel] = useState("");
  const [nodeId, setNodeId] = useState("");
  const [endpoint, setEndpoint] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Peer-run defaults (repo path on the peer + preferred model) and the
  // fleet dispatch pass (route dispatched orders to peers).
  const [repo, setRepo] = useState("");
  const [model, setModel] = useState("");
  // Policy firewall: operator-supplied extra sensitive-path patterns (one
  // per line). Extends the built-in defaults; never subtracts.
  const [sensitiveRules, setSensitiveRules] = useState("");
  // The rules as last loaded/saved: a save whose rules differ from this is
  // a firewall-rule change and asks for confirmation (ADR 0026).
  const [loadedRules, setLoadedRules] = useState("");
  const [dispatchCount, setDispatchCount] = useState("");

  // The fleet view is a thin skin over FleetHost: nodes, live state, and
  // pairing (registry == allowlist, ADR 0016). Loaded on its own cadence so
  // a fleet hiccup never breaks anything else.
  const refresh = useCallback(async () => {
    try {
      const [nodeRows, url, settings, candidates, tokens] = await Promise.all([
        fetchFleetNodes(),
        fetchFleetListenerUrl(),
        fetchFleetSettings(),
        fetchFleetDiscovered(),
        fetchFleetPairTokens(),
      ]);
      setNodes(nodeRows ?? []);
      setDiscovered(candidates ?? []);
      setListenerUrl(url ?? "");
      setRepo(settings?.repo ?? "");
      setModel(settings?.model ?? "");
      setSensitiveRules(settings?.sensitive_rules ?? "");
      setLoadedRules(settings?.sensitive_rules ?? "");
      setPairTokens(tokens ?? []);
    } catch {
      /* the fleet host may not be running; the section says so */
      setNodes([]);
      setDiscovered([]);
      setPairTokens([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const onPairNode = async () => {
    setMsg(null);
    setError(null);
    try {
      await fleetPair({
        label: label.trim(),
        nodeId: nodeId.trim(),
        endpoint: endpoint.trim(),
      });
      setLabel("");
      setNodeId("");
      setEndpoint("");
      setMsg("paired");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onSaveSettings = async () => {
    setMsg(null);
    setError(null);
    // ADR 0026: firewall-rule changes are gated behind an explicit
    // confirmation; repo/model-only edits save without one.
    if (
      sensitiveRules.trim() !== loadedRules.trim() &&
      !window.confirm(
        "Change the fleet firewall rules? The new sensitive-path rules apply to every fleet run.",
      )
    ) {
      return;
    }
    try {
      await saveFleetSettings({
        repo: repo.trim(),
        model: model.trim(),
        sensitiveRules: sensitiveRules.trim(),
      });
      setLoadedRules(sensitiveRules.trim());
      setMsg("saved");
    } catch (e) {
      setError(String(e));
    }
  };

  // The fleet dispatch pass: route dispatched orders to the connected peers
  // under lease.
  const onFleetDispatch = async () => {
    setMsg(null);
    setError(null);
    try {
      const count = dispatchCount.trim() === "" ? null : Number(dispatchCount);
      const records = await dispatchToFleet(count);
      setDispatchCount("");
      setMsg(
        records.length === 0
          ? "no orders routed"
          : `routed ${records.length} order(s) to the fleet`,
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // One-click pairing of an mDNS-discovered candidate: the fingerprint in
  // the list is the one being paired, so the manual form's fields are
  // redundant. Endpoint stays empty — the node dials this controller.
  const onPairDiscovered = async (d: DiscoveredNode) => {
    setMsg(null);
    setError(null);
    try {
      await fleetPair({ label: d.label, nodeId: d.node_id, endpoint: "" });
      setMsg(`paired ${d.label}`);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // Issue a one-time WAN pairing token: the operator pastes it onto a peer,
  // whose node dials in and is auto-paired on the spot.
  const onIssuePairToken = async () => {
    setMsg(null);
    try {
      const info = await issueFleetPairToken();
      setPairTokens((prev) => [...prev, info]);
      setMsg(`token issued (valid ${info.expires_in_secs}s)`);
    } catch (e) {
      setMsg(String(e));
    }
  };

  // ADR 0026: unpairing is an explicit operator decision — it drops the
  // node from the allowlist, so it asks first.
  const onUnpairNode = async (id: string, label: string) => {
    if (
      !window.confirm(
        `Unpair ${label}? The node loses access to this fleet and can no longer receive dispatched work.`,
      )
    ) {
      return;
    }
    setMsg(null);
    setError(null);
    try {
      await fleetUnpair(id);
      setMsg("unpaired");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <section className="view fleet-view">
      <h2>Fleet</h2>
      <p className="view-note">
        One worker per machine: this machine is the local worker. The fleet
        lists the <em>other</em> machines that execute work for this project;
        a machine can never join its own fleet.
      </p>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      <div data-testid="fleet">
        {listenerUrl !== "" && (
          <p>
            Listener: <code data-testid="fleet-listener-url">{listenerUrl}</code>
          </p>
        )}
        <div data-testid="fleet-tokens">
          <h3>Pairing tokens (one-time, 15 min)</h3>
          <button
            data-testid="issue-pair-token"
            onClick={() => void onIssuePairToken()}
          >
            Issue token
          </button>
          {pairTokens.length === 0 ? (
            <p>No active tokens.</p>
          ) : (
            <ul data-testid="pair-token-list">
              {pairTokens.map((t) => (
                <li key={t.token} data-testid={`pair-token-${t.token}`}>
                  <code data-testid={`pair-token-value-${t.token}`}>
                    {t.token}
                  </code>{" "}
                  <span>({t.expires_in_secs}s left)</span>{" "}
                  <code data-testid={`pair-token-cmd-${t.token}`}>
                    crosstrees-node --controller{" "}
                    {t.controller_url || listenerUrl || "ws://HOST:PORT"} --name PEER --base-url
                    URL --pair-token {t.token}
                    {t.controller_node_id
                      ? ` --controller-node-id ${t.controller_node_id}`
                      : ""}
                  </code>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div data-testid="fleet-discovered">
          <h3>Discovered on the LAN</h3>
          {discovered.length === 0 ? (
            <p>No nodes discovered (mDNS off, or none advertising).</p>
          ) : (
            <ul data-testid="fleet-discovered-list">
              {discovered.map((d) => {
                const paired = nodes.some((n) => n.node.node_id === d.node_id);
                return (
                  <li key={d.node_id} data-testid={`fleet-discovered-${d.node_id}`}>
                    <strong>{d.label}</strong>{" "}
                    <code title={d.node_id}>{d.node_id.slice(0, 12)}…</code>{" "}
                    <span data-testid={`fleet-discovered-code-${d.node_id}`}>
                      code {d.short_code}
                    </span>{" "}
                    {d.addresses.length > 0 && (
                      <span data-testid={`fleet-discovered-addr-${d.node_id}`}>
                        ({d.addresses.join(", ")})
                      </span>
                    )}{" "}
                    {paired ? (
                      <span className="badge">paired</span>
                    ) : (
                      <button
                        data-testid={`fleet-discover-pair-${d.node_id}`}
                        onClick={() => void onPairDiscovered(d)}
                      >
                        Pair
                      </button>
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
        <h3>Paired workers</h3>
        {nodes.length === 0 ? (
          <p>No paired nodes.</p>
        ) : (
          <ul className="fleet-list" data-testid="fleet-list">
            {nodes.map((n) => {
              const caps = parseCapabilities(n.node.capabilities);
              const capParts: string[] = [];
              if (caps !== null) {
                if (caps.models.length > 0) capParts.push(caps.models.join(", "));
                if (caps.capabilities.length > 0) capParts.push(caps.capabilities.join(", "));
                if (caps.locality) capParts.push(caps.locality);
              }
              return (
                <li key={n.node.id} data-testid={`fleet-node-${n.node.id}`}>
                  <strong>{n.node.label}</strong>{" "}
                  <span
                    className="badge"
                    data-testid={`fleet-status-${n.node.id}`}
                  >
                    {n.connected ? "online" : n.node.status}
                  </span>{" "}
                  {n.node.node_id !== null && (
                    <code title={n.node.node_id}>
                      {n.node.node_id.slice(0, 12)}…
                    </code>
                  )}{" "}
                  {n.short_code !== null && (
                    <span data-testid={`fleet-code-${n.node.id}`}>
                      code {n.short_code}
                    </span>
                  )}{" "}
                  <span data-testid={`fleet-active-${n.node.id}`}>
                    active runs: {n.active_runs}
                  </span>{" "}
                  {capParts.length > 0 && (
                    <span data-testid={`fleet-caps-${n.node.id}`}>
                      ({capParts.join(" · ")})
                    </span>
                  )}{" "}
                  {n.node.node_id !== null && (
                    <button
                      data-testid={`fleet-unpair-${n.node.id}`}
                      onClick={() =>
                        void onUnpairNode(
                          n.node.node_id as string,
                          n.node.label,
                        )
                      }
                    >
                      Unpair
                    </button>
                  )}
                </li>
              );
            })}
          </ul>
        )}
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onPairNode();
          }}
          className="pair-form"
        >
          <label>
            Label
            <input
              aria-label="Node label"
              data-testid="pair-label"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="e.g. workshop-laptop"
            />
          </label>{" "}
          <label>
            Node ID
            <input
              aria-label="Node id"
              data-testid="pair-node-id"
              value={nodeId}
              onChange={(e) => setNodeId(e.target.value)}
              placeholder="64-hex identity from the node"
            />
          </label>{" "}
          <label>
            Endpoint
            <input
              aria-label="Node endpoint"
              data-testid="pair-endpoint"
              value={endpoint}
              onChange={(e) => setEndpoint(e.target.value)}
              placeholder="ws://host:port"
            />
          </label>{" "}
          <button
            type="submit"
            data-testid="pair-submit"
            disabled={
              label.trim() === "" || nodeId.trim() === "" || endpoint.trim() === ""
            }
          >
            Pair node
          </button>{" "}
          {msg !== null && (
            <span role="status" data-testid="fleet-msg">
              {msg}
            </span>
          )}
        </form>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onSaveSettings();
          }}
          className="fleet-settings"
        >
          <label>
            Peer repo path
            <input
              aria-label="Fleet repo path"
              data-testid="fleet-repo"
              value={repo}
              onChange={(e) => setRepo(e.target.value)}
              placeholder="/path/to/repo on the peer machine"
            />
          </label>{" "}
          <label>
            Peer model
            <input
              aria-label="Fleet model"
              data-testid="fleet-model"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              placeholder="empty = node default"
            />
          </label>{" "}
          <label>
            Sensitive path rules
            <textarea
              aria-label="Sensitive path rules"
              data-testid="fleet-sensitive-rules"
              value={sensitiveRules}
              onChange={(e) => setSensitiveRules(e.target.value)}
              rows={3}
              cols={30}
              placeholder={"one pattern per line; extends the firewall defaults (e.g. secrets.yaml)"}
            />
          </label>{" "}
          <button type="submit" data-testid="fleet-settings-save">
            Save fleet settings
          </button>
        </form>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void onFleetDispatch();
          }}
          className="fleet-dispatch"
        >
          <label>
            Orders to route
            <input
              aria-label="Fleet dispatch count"
              data-testid="fleet-dispatch-count"
              value={dispatchCount}
              onChange={(e) => setDispatchCount(e.target.value)}
              placeholder="empty = all"
            />
          </label>{" "}
          <button type="submit" data-testid="fleet-dispatch-go">
            Dispatch to fleet
          </button>
        </form>
        <button onClick={() => void refresh()}>Refresh fleet</button>
      </div>
    </section>
  );
}