// Sidebar: the project list and, under the selected project, the active
// sprint, the fleet participants (with status icons), and the add-worker
// affordance. One worker per machine: this machine is always listed as the
// local worker; the fleet rows are the *other* machines.
import { useEffect, useState } from "react";
import {
  activateProject,
  createProject,
  fetchFleetNodes,
  fetchMilestones,
  type FleetNodeSummary,
  type MilestoneProgress,
  type ProjectRow,
} from "./api";
import NotificationBell from "./NotificationBell";

export default function Sidebar({
  projects,
  selectedId,
  onProjectsChanged,
  onSelect,
  onAddWorker,
  onOpenWorkOrder,
}: {
  projects: ProjectRow[];
  selectedId: number | null;
  /** Re-fetch the project list (after a create); returns the fresh rows. */
  onProjectsChanged: () => Promise<ProjectRow[]>;
  onSelect: (id: number) => void;
  onAddWorker: () => void;
  /** Jump to the board when a notification links to a work order. */
  onOpenWorkOrder: (workOrderId: number) => void;
}) {
  const [newName, setNewName] = useState("");
  const [showNew, setShowNew] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sprint, setSprint] = useState<MilestoneProgress | null>(null);
  const [nodes, setNodes] = useState<FleetNodeSummary[]>([]);

  // The selected project's active sprint (first not-done milestone) and its
  // fleet participants. Re-fetched on selection change.
  useEffect(() => {
    if (selectedId === null) {
      setSprint(null);
      setNodes([]);
      return;
    }
    let live = true;
    void (async () => {
      try {
        const milestones = await fetchMilestones();
        if (live) setSprint((milestones ?? []).find((m) => !m.done) ?? null);
      } catch {
        if (live) setSprint(null);
      }
      try {
        const nodeRows = await fetchFleetNodes();
        if (live) setNodes(nodeRows ?? []);
      } catch {
        if (live) setNodes([]);
      }
    })();
    return () => {
      live = false;
    };
  }, [selectedId]);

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
        <NotificationBell onOpenWorkOrder={onOpenWorkOrder} />
        <button
          data-testid="new-project-toggle"
          onClick={() => setShowNew((v) => !v)}
          aria-label="New project"
        >
          +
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
      <ul className="project-list" data-testid="project-list">
        {projects.map((p) => (
          <li key={p.id} data-testid={`project-${p.id}`}>
            <button
              className={p.id === selectedId ? "project-selected" : undefined}
              data-testid={`project-select-${p.id}`}
              onClick={() => void onPick(p.id)}
            >
              {p.name}
            </button>
            {p.id === selectedId && (
              <div className="project-detail" data-testid={`project-detail-${p.id}`}>
                <span className="sprint-row" data-testid="active-sprint">
                  {sprint !== null ? `⚡ ${sprint.title}` : "⚡ No active sprint"}
                </span>
                <span className="fleet-row" data-testid="local-worker">
                  🖥 this machine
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
    </aside>
  );
}