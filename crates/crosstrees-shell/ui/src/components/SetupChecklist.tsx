// Setup checklist: a right-panel guide for project initialization.
// Shows the four key steps and their completion status.
import { useEffect, useState } from "react";
import { fetchOrchestratorSettings, fetchFleetNodes } from "../api";

interface ChecklistStep {
  id: string;
  title: string;
  description: string;
  complete: boolean;
}

export default function SetupChecklist({
  onStepClick,
}: {
  onStepClick?: (stepId: string) => void;
}) {
  const [steps, setSteps] = useState<ChecklistStep[]>([]);

  useEffect(() => {
    void (async () => {
      try {
        // Check coordinator model
        const orchestrator = await fetchOrchestratorSettings();
        const hasCoordinatorModel = orchestrator !== null && orchestrator.model.trim() !== "";

        // Check work model (for now, we'll check if it's different from coordinator)
        // In a real implementation, this might check a separate "work model" setting
        const hasWorkModel = hasCoordinatorModel; // Simplified for now

        // Check fleet workers
        const fleetNodes = await fetchFleetNodes();
        const hasWorkers = fleetNodes.length > 0;

        setSteps([
          {
            id: "coordinator-model",
            title: "Choose coordination model",
            description: "Select the AI model that will handle planning, steering, and project management",
            complete: hasCoordinatorModel,
          },
          {
            id: "work-model",
            title: "Confirm work model",
            description: "Choose the model for executing work tasks (can be the same as coordinator)",
            complete: hasWorkModel,
          },
          {
            id: "workers",
            title: "Set up workers",
            description: "Add cloud models or remote machines to execute work",
            complete: hasWorkers,
          },
          {
            id: "grilling",
            title: "Project grilling",
            description: "Describe your project and let the coordinator shape it into a plan",
            complete: false, // This would need to check if a plan exists
          },
        ]);
      } catch (e) {
        console.error("Failed to load checklist status:", e);
        // Set default incomplete state
        setSteps([
          {
            id: "coordinator-model",
            title: "Choose coordination model",
            description: "Select the AI model that will handle planning, steering, and project management",
            complete: false,
          },
          {
            id: "work-model",
            title: "Confirm work model",
            description: "Choose the model for executing work tasks (can be the same as coordinator)",
            complete: false,
          },
          {
            id: "workers",
            title: "Set up workers",
            description: "Add cloud models or remote machines to execute work",
            complete: false,
          },
          {
            id: "grilling",
            title: "Project grilling",
            description: "Describe your project and let the coordinator shape it into a plan",
            complete: false,
          },
        ]);
      }
    })();
  }, []);

  const completedCount = steps.filter((s) => s.complete).length;
  const totalCount = steps.length;

  return (
    <aside className="setup-checklist" data-testid="setup-checklist">
      <div className="checklist-header">
        <h3>Project Setup</h3>
        <span className="checklist-progress">
          {completedCount} of {totalCount} complete
        </span>
      </div>
      <ul className="checklist-steps">
        {steps.map((step) => (
          <li
            key={step.id}
            className={`checklist-step ${step.complete ? "complete" : "incomplete"}`}
            onClick={() => onStepClick?.(step.id)}
            data-testid={`checklist-${step.id}`}
          >
            <span className="step-icon">
              {step.complete ? "✓" : "○"}
            </span>
            <div className="step-content">
              <strong className="step-title">{step.title}</strong>
              <span className="step-description">{step.description}</span>
            </div>
          </li>
        ))}
      </ul>
    </aside>
  );
}