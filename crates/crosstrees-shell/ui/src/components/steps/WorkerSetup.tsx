// Step 3: Setup additional workers — the place to add the machines and
// endpoints that execute project work beyond this machine (always the local
// worker). Three kinds of worker show up in the roster: this machine
// (local), cloud model endpoints (the cloud worker registry), and remote
// Crosstrees nodes (paired via LAN discovery, a one-time pairing token, or
// manual identity entry). Everything here is optional — Continue proceeds
// with whatever is configured.
import { useCallback, useEffect, useState } from "react";
import { loadRunSettings } from "../../runSettings";
import { parseCapabilities } from "../../views/nodeCaps";
import {
  addCloudWorker,
  fetchCloudWorkers,
  fetchFleetDiscovered,
  fetchFleetListenerUrl,
  fetchFleetNodes,
  fetchFleetPairTokens,
  fleetPair,
  fleetUnpair,
  issueFleetPairToken,
  localWorkerState,
  setLocalWorkerEnabled,
  providerHealth,
  removeCloudWorker,
  type CloudWorkerRow,
  type DiscoveredNode,
  type FleetNodeSummary,
  type PairTokenInfo,
  type ProviderKind,
} from "../../api";

export default function WorkerSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [peers, setPeers] = useState<FleetNodeSummary[]>([]);
  const [discovered, setDiscovered] = useState<DiscoveredNode[]>([]);
  const [tokens, setTokens] = useState<PairTokenInfo[]>([]);
  const [listenerUrl, setListenerUrl] = useState("");
  const [cloudWorkers, setCloudWorkers] = useState<CloudWorkerRow[]>([]);
  const [localDisabled, setLocalDisabled] = useState(false);
  const [loading, setLoading] = useState(true);
  const [msg, setMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Cloud worker add-form state (hidden until "Add cloud model").
  const [showCloudForm, setShowCloudForm] = useState(false);
  const [cloudLabel, setCloudLabel] = useState("");
  const [cloudProvider, setCloudProvider] = useState<ProviderKind>("openai");
  const [cloudBaseUrl, setCloudBaseUrl] = useState("");
  const [cloudApiKey, setCloudApiKey] = useState("");
  const [cloudModel, setCloudModel] = useState("");
  const [health, setHealth] = useState<string | null>(null);

  // The local worker's model: whatever the work-model step confirmed (the
  // run settings the run console reads). Synchronous localStorage read.
  const workModel = loadRunSettings()?.model ?? null;

  // Remote-node manual pairing form state (hidden until "Manual pairing").
  const [showPairForm, setShowPairForm] = useState(false);
  const [pairLabel, setPairLabel] = useState("");
  const [pairNodeId, setPairNodeId] = useState("");
  const [pairEndpoint, setPairEndpoint] = useState("");

  const refresh = useCallback(async () => {
    // The fleet host may not be running; each source degrades on its own so
    // one hiccup never blanks the whole page.
    const [p, d, t, u, c, ld] = await Promise.all([
      fetchFleetNodes().catch(() => [] as FleetNodeSummary[]),
      fetchFleetDiscovered().catch(() => [] as DiscoveredNode[]),
      fetchFleetPairTokens().catch(() => [] as PairTokenInfo[]),
      fetchFleetListenerUrl().catch(() => ""),
      fetchCloudWorkers().catch(() => [] as CloudWorkerRow[]),
      localWorkerState().catch(() => false),
    ]);
    setPeers(p ?? []);
    setDiscovered(d ?? []);
    setTokens(t ?? []);
    setListenerUrl(u ?? "");
    setCloudWorkers(c ?? []);
    setLocalDisabled(ld ?? false);
  }, []);

  useEffect(() => {
    void (async () => {
      await refresh();
      setLoading(false);
    })();
  }, [refresh]);

  const onAddCloud = async () => {
    setMsg(null);
    setError(null);
    try {
      await addCloudWorker({
        label: cloudLabel.trim() === "" ? cloudModel.trim() : cloudLabel.trim(),
        provider: cloudProvider,
        baseUrl: cloudBaseUrl.trim(),
        apiKey: cloudApiKey.trim() === "" ? null : cloudApiKey.trim(),
        model: cloudModel.trim(),
      });
      setCloudLabel("");
      setCloudBaseUrl("");
      setCloudApiKey("");
      setCloudModel("");
      setHealth(null);
      setShowCloudForm(false);
      setMsg("cloud model added");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onCheckCloud = async () => {
    setMsg(null);
    setError(null);
    setHealth(null);
    try {
      const result = await providerHealth({
        provider: cloudProvider,
        baseUrl: cloudBaseUrl.trim(),
        apiKey: cloudApiKey.trim() === "" ? null : cloudApiKey.trim(),
      });
      setHealth(
        "Healthy" in result ? result.Healthy.detail : `unhealthy: ${result.Unhealthy.reason}`,
      );
    } catch (e) {
      setError(String(e));
    }
  };

  const onRemoveCloud = async (w: CloudWorkerRow) => {
    if (!window.confirm(`Remove cloud worker “${w.label}”? It can no longer execute work.`)) {
      return;
    }
    setMsg(null);
    setError(null);
    try {
      await removeCloudWorker(w.id);
      setMsg("cloud model removed");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onPairNode = async () => {
    setMsg(null);
    setError(null);
    try {
      await fleetPair({
        label: pairLabel.trim(),
        nodeId: pairNodeId.trim(),
        endpoint: pairEndpoint.trim(),
      });
      setPairLabel("");
      setPairNodeId("");
      setPairEndpoint("");
      setShowPairForm(false);
      setMsg("node paired");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  // One-click pairing of an mDNS-discovered candidate: the fingerprint in
  // the list is the one being paired. Endpoint stays empty — the node dials
  // this controller.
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

  // The local worker can be parked while remote Crosstrees nodes are set up,
  // so coordination and review keep this machine's models. Cloud workers do
  // not count — only real paired nodes.
  const onToggleLocalWorker = async (enable: boolean) => {
    if (
      !enable &&
      !window.confirm(
        "Disable the local worker? Work tasks will run on remote nodes; " +
          "this machine's models stay free for coordination and review.",
      )
    ) {
      return;
    }
    setMsg(null);
    setError(null);
    try {
      const disabled = await setLocalWorkerEnabled(enable);
      setLocalDisabled(disabled);
      setMsg(disabled ? "local worker disabled" : "local worker enabled");
    } catch (e) {
      setError(String(e));
    }
  };

  // Remove a paired node entirely — e.g. a machine that left the fleet.
  const onRemovePeer = async (n: FleetNodeSummary) => {
    if (
      !window.confirm(
        `Remove paired node “${n.node.label}”? It can no longer execute work.`,
      )
    ) {
      return;
    }
    setMsg(null);
    setError(null);
    if (n.node.node_id === null) {
      setError(`“${n.node.label}” has no wire identity to revoke`);
      return;
    }
    try {
      await fleetUnpair(n.node.node_id);
      setMsg(`removed ${n.node.label}`);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  };

  const onIssuePairToken = async () => {
    setMsg(null);
    setError(null);
    try {
      const info = await issueFleetPairToken();
      setTokens((prev) => [...prev, info]);
      setMsg(`pairing token issued (valid ${info.expires_in_secs}s)`);
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div className="worker-setup-step">
      <p className="view-note">
        <strong>Setup additional workers.</strong> Work executes on this
        machine and any workers you add here. Everything is optional —
        Continue proceeds either way.
      </p>

      {loading ? (
        <p className="view-note">Loading worker status…</p>
      ) : (
        <>
          {msg !== null && (
            <p role="status" className="success-message" data-testid="worker-setup-msg">
              ✓ {msg}
            </p>
          )}
          {error !== null && (
            <p role="alert" className="error" data-testid="worker-setup-error">
              {error}
            </p>
          )}

          <section className="worker-section" data-testid="current-workers">
            <h3>Current workers</h3>
            <ul className="worker-list" data-testid="worker-roster">
              <li className="worker-item" data-testid="worker-local">
                <span className="worker-status">
                  {localDisabled ? "⏸" : "🟢"}
                </span>{" "}
                <span className="worker-name">This machine</span>{" "}
                <span className="badge">local</span>{" "}
                <span className="view-note">
                  {workModel !== null && workModel.trim() !== ""
                    ? workModel
                    : "work model not chosen yet"}
                </span>{" "}
                {peers.length > 0 && !localDisabled && (
                  <button
                    type="button"
                    data-testid="worker-local-disable"
                    onClick={() => void onToggleLocalWorker(false)}
                  >
                    Disable
                  </button>
                )}
                {peers.length > 0 && localDisabled && (
                  <button
                    type="button"
                    data-testid="worker-local-enable"
                    onClick={() => void onToggleLocalWorker(true)}
                  >
                    Enable
                  </button>
                )}
              </li>
              {localDisabled && peers.length > 0 && (
                <li className="view-note" data-testid="worker-local-disabled-note">
                  Local worker disabled — work tasks run on remote nodes;
                  this machine's models stay free for coordination and review.
                </li>
              )}
              {cloudWorkers.map((w) => (
                <li
                  key={`cloud-${w.id}`}
                  className="worker-item"
                  data-testid={`worker-cloud-${w.id}`}
                >
                  <span className="worker-status">☁️</span>{" "}
                  <span className="worker-name">{w.label}</span>{" "}
                  <span className="badge">cloud</span>{" "}
                  <span className="view-note">
                    {w.provider} · {w.model}
                  </span>
                </li>
              ))}
              {peers.map((n) => {
                const caps = parseCapabilities(n.node.capabilities);
                const model =
                  caps !== null && caps.models.length > 0
                    ? caps.models.join(", ")
                    : "node default";
                return (
                  <li
                    key={`peer-${n.node.id}`}
                    className="worker-item"
                    data-testid={`worker-peer-${n.node.id}`}
                  >
                    <span className="worker-status">
                      {n.connected ? "🟢" : "⚪"}
                    </span>{" "}
                    <span className="worker-name">{n.node.label}</span>{" "}
                    <span className="badge">Crosstrees node</span>{" "}
                    <span className="view-note">{model}</span>{" "}
                    <button
                      type="button"
                      data-testid={`worker-peer-remove-${n.node.id}`}
                      onClick={() => void onRemovePeer(n)}
                    >
                      Remove
                    </button>
                  </li>
                );
              })}
            </ul>
            <p className="view-note">
              This machine is always the local worker — one worker per
              machine, no pairing needed.
            </p>
          </section>

          <section className="worker-section" data-testid="cloud-workers-section">
            <h3>Cloud models</h3>
            <p className="view-note">
              Register a cloud provider endpoint to execute work. The API key is
              stored locally on this machine.
            </p>
            {cloudWorkers.length === 0 ? (
              <p className="view-note">No cloud models registered.</p>
            ) : (
              <ul className="worker-list" data-testid="cloud-worker-list">
                {cloudWorkers.map((w) => (
                  <li key={w.id} className="worker-item" data-testid={`cloud-worker-${w.id}`}>
                    <span className="worker-name">
                      <strong>{w.label}</strong>{" "}
                      <span className="badge">{w.provider}</span> {w.model}
                    </span>
                    <span className="view-note" title={w.base_url}>
                      {w.base_url}
                    </span>{" "}
                    <button
                      type="button"
                      data-testid={`cloud-worker-remove-${w.id}`}
                      onClick={() => void onRemoveCloud(w)}
                    >
                      Remove
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {!showCloudForm ? (
              <button
                type="button"
                data-testid="add-cloud-model"
                onClick={() => setShowCloudForm(true)}
              >
                Add cloud model
              </button>
            ) : (
              <form
                className="model-setup-form"
                data-testid="cloud-worker-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void onAddCloud();
                }}
              >
                <label>
                  Label
                  <input
                    aria-label="Cloud worker label"
                    data-testid="cloud-label"
                    value={cloudLabel}
                    onChange={(e) => setCloudLabel(e.target.value)}
                    placeholder="e.g. production OpenAI (defaults to the model name)"
                  />
                </label>{" "}
                <label>
                  Provider
                  <select
                    aria-label="Cloud provider"
                    data-testid="cloud-provider"
                    value={cloudProvider}
                    onChange={(e) =>
                      setCloudProvider(e.target.value as ProviderKind)
                    }
                  >
                    <option value="openai">OpenAI</option>
                    <option value="anthropic">Anthropic</option>
                  </select>
                </label>{" "}
                <label>
                  Base URL
                  <input
                    aria-label="Cloud base URL"
                    data-testid="cloud-base-url"
                    value={cloudBaseUrl}
                    onChange={(e) => setCloudBaseUrl(e.target.value)}
                    placeholder="https://api.openai.com/v1"
                  />
                </label>{" "}
                <label>
                  API key
                  <input
                    aria-label="Cloud API key"
                    type="password"
                    data-testid="cloud-api-key"
                    value={cloudApiKey}
                    onChange={(e) => setCloudApiKey(e.target.value)}
                  />
                </label>{" "}
                <label>
                  Model
                  <input
                    aria-label="Cloud model"
                    data-testid="cloud-model"
                    value={cloudModel}
                    onChange={(e) => setCloudModel(e.target.value)}
                    placeholder="e.g. gpt-4o, claude-sonnet"
                  />
                </label>
                {health !== null && (
                  <p className="view-note" data-testid="cloud-health">
                    {health}
                  </p>
                )}
                <div className="setup-actions">
                  <button
                    type="button"
                    data-testid="cloud-check"
                    disabled={cloudBaseUrl.trim() === ""}
                    onClick={() => void onCheckCloud()}
                  >
                    Check connection
                  </button>{" "}
                  <button
                    type="submit"
                    data-testid="cloud-add-submit"
                    disabled={
                      cloudBaseUrl.trim() === "" || cloudModel.trim() === ""
                    }
                  >
                    Add cloud model
                  </button>{" "}
                  <button
                    type="button"
                    className="link-button"
                    onClick={() => setShowCloudForm(false)}
                  >
                    Cancel
                  </button>
                </div>
              </form>
            )}
          </section>

          <section className="worker-section" data-testid="remote-nodes-section">
            <h3>Remote Crosstrees nodes</h3>
            <p className="view-note">
              Pair another machine running crosstrees to execute work remotely.
              One worker per machine — a machine can never join its own fleet.
            </p>

            <div data-testid="remote-paired">
              {peers.length === 0 ? (
                <p className="view-note">No remote nodes paired yet.</p>
              ) : (
                <ul className="worker-list" data-testid="peer-list">
                  {peers.map((n) => (
                    <li key={n.node.id} className="worker-item">
                      <span className="worker-status">
                        {n.connected ? "🟢" : "⚪"}
                      </span>{" "}
                      <span className="worker-name">{n.node.label}</span>{" "}
                      {n.short_code !== null && (
                        <span>code {n.short_code}</span>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </div>

            {discovered.length > 0 && (
              <div data-testid="remote-discovered">
                <h4>Discovered on the LAN</h4>
                <ul data-testid="discovered-list">
                  {discovered.map((d) => {
                    const paired = peers.some(
                      (n) => n.node.node_id === d.node_id,
                    );
                    return (
                      <li key={d.node_id}>
                        <strong>{d.label}</strong>{" "}
                        <span data-testid={`discovered-code-${d.node_id}`}>
                          code {d.short_code}
                        </span>{" "}
                        {paired ? (
                          <span className="badge">paired</span>
                        ) : (
                          <button
                            type="button"
                            data-testid={`pair-discovered-${d.node_id}`}
                            onClick={() => void onPairDiscovered(d)}
                          >
                            Pair
                          </button>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </div>
            )}

            <div>
              <button
                type="button"
                data-testid="issue-pair-token"
                onClick={() => void onIssuePairToken()}
              >
                Issue pairing token
              </button>{" "}
              <span className="view-note">
                For machines off the LAN — paste the token into crosstrees-node
                on that machine; it dials in and pairs automatically.
              </span>
              {tokens.length > 0 && (
                <ul data-testid="pair-token-list">
                  {tokens.map((t) => (
                    <li key={t.token}>
                      <code data-testid={`pair-token-value-${t.token}`}>
                        {t.token}
                      </code>{" "}
                      <span>({t.expires_in_secs}s left)</span>{" "}
                      <code>
                        crosstrees-node --controller{" "}
                        {t.controller_url || listenerUrl || "ws://HOST:PORT"}{" "}
                        --name PEER --base-url URL --pair-token {t.token}
                      </code>
                    </li>
                  ))}
                </ul>
              )}
            </div>

            {!showPairForm ? (
              <button
                type="button"
                className="link-button"
                data-testid="show-manual-pair"
                onClick={() => setShowPairForm(true)}
              >
                Manual pairing
              </button>
            ) : (
              <form
                className="pair-form"
                data-testid="manual-pair-form"
                onSubmit={(e) => {
                  e.preventDefault();
                  void onPairNode();
                }}
              >
                <label>
                  Label
                  <input
                    aria-label="Node label"
                    data-testid="pair-label"
                    value={pairLabel}
                    onChange={(e) => setPairLabel(e.target.value)}
                    placeholder="e.g. workshop-laptop"
                  />
                </label>{" "}
                <label>
                  Node ID
                  <input
                    aria-label="Node id"
                    data-testid="pair-node-id"
                    value={pairNodeId}
                    onChange={(e) => setPairNodeId(e.target.value)}
                    placeholder="64-hex identity from the node"
                  />
                </label>{" "}
                <label>
                  Endpoint
                  <input
                    aria-label="Node endpoint"
                    data-testid="pair-endpoint"
                    value={pairEndpoint}
                    onChange={(e) => setPairEndpoint(e.target.value)}
                    placeholder="ws://host:port"
                  />
                </label>{" "}
                <button
                  type="submit"
                  data-testid="pair-submit"
                  disabled={
                    pairLabel.trim() === "" ||
                    pairNodeId.trim() === "" ||
                    pairEndpoint.trim() === ""
                  }
                >
                  Pair node
                </button>
              </form>
            )}
          </section>

        </>
      )}

      <div className="step-actions">
        <button
          type="button"
          className="primary-button"
          data-testid="worker-setup-continue"
          onClick={onComplete}
        >
          Continue →
        </button>
      </div>
    </div>
  );
}