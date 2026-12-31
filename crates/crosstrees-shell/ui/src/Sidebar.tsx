// Sidebar: the project list and, under the selected project, the active
// sprint, the fleet participants (with status icons), and the add-worker
// affordance. One worker per machine: this machine is always listed as the
// local worker; the fleet rows are the *other* machines.
import { useEffect, useState } from "react";
import {
  activateProject,
  createProject,
  fetchDiscoveredControllers,
  fetchFleetNodes,
  fetchMilestones,
  fetchPeerStatus,
  joinProject,
  leaveProject,
  pauseProjectWork,
  resumeProjectWork,
  unloadModels,
  type FleetNodeSummary,
  type MilestoneProgress,
  type DiscoveredNode,
  type PeerStatus,
  type ProjectRow,
} from "./api";
import { NotificationBell } from "./NotificationBell";

export default function Sidebar({
  projects,
  selectedId,
  onProjectsChanged,
  onSelect,
  onAddWorker,
  notifCount,
  onToggleNotifications,
  onOpenSettings,
}: {
  projects: ProjectRow[];
  selectedId: number | null;
  /** Re-fetch the project list (after a create); returns the fresh rows. */
  onProjectsChanged: () => Promise<ProjectRow[]>;
  onSelect: (id: number) => void;
  onAddWorker: () => void;
  /** Pending-notification count for the bell badge. */
  notifCount: number;
  /** Open the docked right panel on its notifications tab. */
  onToggleNotifications: () => void;
  /** Open the settings overlay (engines, ADR 0029). */
  onOpenSettings: () => void;
}) {
  const [newName, setNewName] = useState("");
  const [showNew, setShowNew] = useState(false);
  const [showConnect, setShowConnect] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [milestones, setMilestones] = useState<MilestoneProgress[]>([]);
  const [nodes, setNodes] = useState<FleetNodeSummary[]>([]);
  const [peerStatus, setPeerStatus] = useState<PeerStatus | null>(null);
  const [ellipsisOpen, setEllipsisOpen] = useState<number | null>(null);

  // Connect modal state.
  const [connectUrl, setConnectUrl] = useState("");
  const [connectName, setConnectName] = useState("");
  const [connectToken, setConnectToken] = useState("");
  const [connectNodeId, setConnectNodeId] = useState("");
  // Controllers found on the LAN via mDNS — one-click candidates that fill
  // the form (a hint, not a credential: the pair token is still required).
  const [lanControllers, setLanControllers] = useState<DiscoveredNode[]>([]);

  // Fetch LAN controller candidates whenever the connect modal opens.
  useEffect(() => {
    if (!showConnect) return;
    let live = true;
    void (async () => {
      try {
        const found = await fetchDiscoveredControllers();
        if (!live) return;
        // The spawned crosstrees-node child can advertise the same identity
        // as this app, so mDNS may surface duplicates — dedupe by node id.
        const seen = new Set<string>();
        setLanControllers(
          (found ?? []).filter((n) => {
            if (seen.has(n.node_id)) return false;
            seen.add(n.node_id);
            return true;
          }),
        );
      } catch {
        if (live) setLanControllers([]);
      }
    })();
    return () => {
      live = false;
    };
  }, [showConnect]);

  // The selected project's milestones, its fleet participants, and the peer
  // join status. Cleared synchronously on selection change so nothing of the
  // previous project bleeds through while the fresh rows load.
  useEffect(() => {
    setMilestones([]);
    setNodes([]);
    setPeerStatus(null);
    if (selectedId === null) return;
    let live = true;
    void (async () => {
      try {
        const rows = await fetchMilestones();
        if (live) setMilestones(rows ?? []);
      } catch {
        if (live) setMilestones([]);
      }
      try {
        const nodeRows = await fetchFleetNodes();
        if (live) setNodes(nodeRows ?? []);
      } catch {
        if (live) setNodes([]);
      }
      try {
        const status = await fetchPeerStatus();
        if (live) setPeerStatus(status);
      } catch {
        if (live) setPeerStatus(null);
      }
    })();
    return () => {
      live = false;
    };
  }, [selectedId]);

  // Poll the peer status every 5 seconds to keep the icon fresh.
  useEffect(() => {
    if (selectedId === null) return;
    const interval = setInterval(async () => {
      try {
        const status = await fetchPeerStatus();
        setPeerStatus(status);
      } catch {
        // Ignore polling errors; the status will refresh on the next tick.
      }
    }, 5000);
    return () => clearInterval(interval);
  }, [selectedId]);

  // The active sprint is the first not-done milestone; a project with no
  // milestones at all is still being initialized (the grilling hasn't
  // produced a plan yet).
  const sprint = milestones.find((m) => !m.done) ?? null;

  const onCreate = async () => {
    const name = newName.trim();
    if (name === "") return;
    setError(null);
    try {
      const project = await createProject(name);
      setNewName("");
      setShowNew(false);
      await onProjectsChanged();
      onSelect(project.id);
    } catch (e) {
      setError(String(e));
    }
  };

  const onConnect = async () => {
    setError(null);
    try {
      await joinProject({
        controllerUrl: connectUrl.trim(),
        nodeName: connectName.trim() || "local-node",
        pairToken: connectToken.trim() || null,
        controllerNodeId: connectNodeId.trim() || null,
      });
      setShowConnect(false);
      setConnectUrl("");
      setConnectName("");
      setConnectToken("");
      setConnectNodeId("");
      // Refresh the peer status.
      const status = await fetchPeerStatus();
      setPeerStatus(status);
    } catch (e) {
      setError(String(e));
    }
  };

  const onDisconnect = async () => {
    setError(null);
    try {
      await leaveProject();
      setPeerStatus({
        joined: false,
        connected: false,
        controller_url: "",
        node_name: "",
      });
    } catch (e) {
      setError(String(e));
    }
  };

  const onPauseWork = async () => {
    setError(null);
    try {
      await pauseProjectWork();
    } catch (e) {
      setError(String(e));
    }
  };

  const onResumeWork = async () => {
    setError(null);
    try {
      await resumeProjectWork();
    } catch (e) {
      setError(String(e));
    }
  };

  const onUnloadModels = async () => {
    setError(null);
    try {
      await unloadModels();
    } catch (e) {
      setError(String(e));
    }
  };

  const onPick = async (id: number) => {
    setError(null);
    try {
      await activateProject(id);
      onSelect(id);
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <aside className="sidebar" data-testid="sidebar">
      <div className="sidebar-header">
        <strong>Projects</strong>
        <NotificationBell
          count={notifCount}
          onToggle={onToggleNotifications}
        />
        <button
          data-testid="new-project-toggle"
          onClick={() => setShowNew((v) => !v)}
          aria-label="New project"
        >
          +
        </button>
        <button
          data-testid="open-settings"
          onClick={onOpenSettings}
          aria-label="Settings"
          title="Settings"
        >
          ⚙
        </button>
      </div>
      {error !== null && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {showNew && (
        <form
          className="new-project-form"
          onSubmit={(e) => {
            e.preventDefault();
            void onCreate();
          }}
        >
          <input
            aria-label="New project name"
            data-testid="new-project-name"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            placeholder="project name"
          />
          <button type="submit" data-testid="new-project-create" disabled={newName.trim() === ""}>
            Create
          </button>
        </form>
      )}
      <div className="sidebar-actions" data-testid="sidebar-actions">
        <button
          data-testid="start-new-project"
          onClick={() => setShowNew(true)}
          className="sidebar-action-button"
        >
          Start a new project
        </button>
        <button
          data-testid="connect-to-project"
          onClick={() => setShowConnect(true)}
          className="sidebar-action-button"
        >
          Connect to a project
        </button>
      </div>
      <ul className="project-list" data-testid="project-list">
        {projects.map((p) => (
          <li key={p.id} data-testid={`project-${p.id}`}>
            <div className="project-row-container">
              <button
                className={p.id === selectedId ? "project-selected" : undefined}
                data-testid={`project-select-${p.id}`}
                onClick={() => void onPick(p.id)}
              >
                {p.name}
              </button>
              {p.id === selectedId && (
                <button
                  className="project-ellipsis"
                  data-testid={`project-ellipsis-${p.id}`}
                  onClick={() => setEllipsisOpen(ellipsisOpen === p.id ? null : p.id)}
                  aria-label="Project actions"
                >
                  ⋯
                </button>
              )}
            </div>
            {ellipsisOpen === p.id && p.id === selectedId && (
              <div className="ellipsis-menu" data-testid={`ellipsis-menu-${p.id}`}>
                <button
                  data-testid="pause-work"
                  onClick={() => {
                    void onPauseWork();
                    setEllipsisOpen(null);
                  }}
                >
                  Pause work
                </button>
                <button
                  data-testid="resume-work"
                  onClick={() => {
                    void onResumeWork();
                    setEllipsisOpen(null);
                  }}
                >
                  Resume work
                </button>
                <button
                  data-testid="disconnect-project"
                  onClick={() => {
                    void onDisconnect();
                    setEllipsisOpen(null);
                  }}
                >
                  Disconnect from project
                </button>
                <button
                  data-testid="unload-models"
                  onClick={() => {
                    void onUnloadModels();
                    setEllipsisOpen(null);
                  }}
                >
                  Unload models
                </button>
              </div>
            )}
            {p.id === selectedId && (
              <div className="project-detail" data-testid={`project-detail-${p.id}`}>
                <span className="sprint-row" data-testid="active-sprint">
                  {sprint !== null
                    ? `⚡ ${sprint.title}`
                    : milestones.length === 0
                      ? "⚡ Project initialization"
                      : "⚡ No active sprint"}
                </span>
                <span
                  className="fleet-row"
                  data-testid="local-worker"
                  title={peerStatus?.joined ? "Joined to remote project" : "Local host"}
                >
                  {peerStatus?.joined
                    ? peerStatus.connected
                      ? "🟡 this machine (joined)"
                      : "🔴 this machine (disconnected)"
                    : "🟢 this machine"}
                </span>
                {nodes.map((n) => (
                  <span
                    className="fleet-row"
                    key={n.node.id}
                    data-testid={`sidebar-fleet-${n.node.id}`}
                    title={n.connected ? "online" : n.node.status}
                  >
                    {n.connected ? "🟢" : "⚪"} {n.node.label}
                  </span>
                ))}
                <button
                  data-testid="add-worker"
                  onClick={onAddWorker}
                  aria-label="Add remote worker"
                >
                  + add worker
                </button>
              </div>
            )}
          </li>
        ))}
      </ul>
      {showConnect && (
        <div className="modal-overlay" data-testid="connect-modal-overlay">
          <div className="modal" data-testid="connect-modal">
            <h3>Connect to a remote project</h3>
            {lanControllers.length > 0 && (
              <div className="lan-candidates" data-testid="lan-controllers">
                <p>Found on the local network:</p>
                <ul>
                  {lanControllers.map((n) => {
                    const addr = n.addresses[0] ?? "127.0.0.1";
                    return (
                      <li key={n.node_id} data-testid={`lan-controller-${n.node_id}`}>
                        <span>{n.label || n.instance}</span>
                        <button
                          type="button"
                          data-testid={`lan-controller-use-${n.node_id}`}
                          onClick={() => {
                            setConnectUrl(`ws://${addr}:${n.port}`);
                            setConnectNodeId(n.node_id);
                          }}
                        >
                          Use
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </div>
            )}
            <form
              onSubmit={(e) => {
                e.preventDefault();
                void onConnect();
              }}
            >
              <label>
                Controller URL (ws:// or wss://)
                <input
                  data-testid="connect-url"
                  value={connectUrl}
                  onChange={(e) => setConnectUrl(e.target.value)}
                  placeholder="ws://10.0.0.2:8710"
                  required
                />
              </label>
              <label>
                Node name
                <input
                  data-testid="connect-name"
                  value={connectName}
                  onChange={(e) => setConnectName(e.target.value)}
                  placeholder="local-node"
                />
              </label>
              <label>
                Pair token (optional)
                <input
                  data-testid="connect-token"
                  value={connectToken}
                  onChange={(e) => setConnectToken(e.target.value)}
                  placeholder="abcd1234ef567890"
                />
              </label>
              <label>
                Controller node id (required for wss://)
                <input
                  data-testid="connect-node-id"
                  value={connectNodeId}
                  onChange={(e) => setConnectNodeId(e.target.value)}
                  placeholder="hex node id"
                />
              </label>
              <div className="modal-actions">
                <button type="submit" data-testid="connect-submit">
                  Connect
                </button>
                <button
                  type="button"
                  data-testid="connect-cancel"
                  onClick={() => setShowConnect(false)}
                >
                  Cancel
                </button>
              </div>
            </form>
          </div>
        </div>
      )}
    </aside>
  );
}