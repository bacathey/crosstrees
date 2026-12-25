// Step 2: Confirm work model
import { useEffect, useState } from "react";
import { fetchOrchestratorSettings } from "../../api";

export default function WorkModelSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [coordinatorModel, setCoordinatorModel] = useState<string>("");
  const [useSameModel, setUseSameModel] = useState(true);

  useEffect(() => {
    void (async () => {
      try {
        const s = await fetchOrchestratorSettings();
        if (s !== null) {
          setCoordinatorModel(s.model);
        }
      } catch {
        // Ignore
      }
    })();
  }, []);

  const handleContinue = () => {
    // For now, work model = coordinator model
    // In the future, this could be a separate configuration
    onComplete();
  };

  return (
    <div className="work-model-step">
      <p className="view-note">
        <strong>Work execution model.</strong> Choose the model that will execute work tasks.
        You can use the same model as the coordinator, or configure a different one later.
      </p>

      <div className="work-model-options">
        <label className="radio-option">
          <input
            type="radio"
            name="work-model"
            checked={useSameModel}
            onChange={() => setUseSameModel(true)}
          />
          <div className="radio-content">
            <strong>Use the same model</strong>
            <span>{coordinatorModel || "Coordinator model"}</span>
          </div>
        </label>

        <label className="radio-option">
          <input
            type="radio"
            name="work-model"
            checked={!useSameModel}
            onChange={() => setUseSameModel(false)}
          />
          <div className="radio-content">
            <strong>Configure separately later</strong>
            <span>You can set this up in the Fleet view after project creation</span>
          </div>
        </label>
      </div>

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