// Step 3: Set up workers
import { useEffect, useState } from "react";
import { fetchFleetNodes, type FleetNodeSummary } from "../../api";

export default function WorkerSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [nodes, setNodes] = useState<FleetNodeSummary[]>([]);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    void (async () => {
      try {
        const fleetNodes = await fetchFleetNodes();
        setNodes(fleetNodes ?? []);
      } catch {
        setNodes([]);
      } finally {
        setLoading(false);
      }
    })();
  }, []);

  const handleContinue = () => {
    onComplete();
  };

  const hasWorkers = nodes.length > 0;

  return (
    <div className="worker-setup-step">
      <p className="view-note">
        <strong>Set up workers.</strong> Add cloud models or remote machines to execute work.
        You can skip this step and add workers later from the Fleet view.
      </p>

      {loading ? (
        <p className="view-note">Loading fleet status…</p>
      ) : hasWorkers ? (
        <div className="workers-list">
          <p className="success-message">
            ✓ {nodes.length} worker{nodes.length !== 1 ? "s" : ""} configured
          </p>
          <ul className="worker-list">
            {nodes.map((node) => (
              <li key={node.node.id} className="worker-item">
                <span className="worker-status">
                  {node.connected ? "🟢" : "⚪"}
                </span>
                <span className="worker-name">{node.node.label}</span>
              </li>
            ))}
          </ul>
        </div>
      ) : (
        <div className="no-workers">
          <p className="view-note">
            No workers configured yet. You can:
          </p>
          <ul className="worker-options">
            <li>Add a cloud model (OpenAI, Anthropic) as a worker</li>
            <li>Connect a remote machine running crosstrees-node</li>
            <li>Use the local machine as the only worker</li>
          </ul>
          <p className="view-note">
            Click "Continue" to proceed, or set up workers now in the Fleet view.
          </p>
        </div>
      )}

      <div className="step-actions">
        <button
          type="button"
          className="primary-button"
          onClick={handleContinue}
        >
          Continue →
        </button>
      </div>
    </div>
  );
}