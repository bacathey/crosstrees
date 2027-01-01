// Setup checklist: a right-panel guide for project initialization.
// Shows every setup step and its completion status, supports navigation,
// and highlights the current step.
import { useEffect, useState } from "react";
import { fetchOrchestratorSettings, fetchFleetNodes } from "../api";

export type SetupStep =
  | "coordinator-model"
  | "work-model"
  | "workers"
  | "notifications"
  | "grilling"
  | "work-plan";

interface ChecklistStep {
  id: SetupStep;
  title: string;
  description: string;
  complete: boolean;
}

export default function SetupChecklist({
  currentStep,
  completedSteps,
  onStepClick,
}: {
  currentStep: SetupStep;
  completedSteps: Set<SetupStep>;
  onStepClick?: (stepId: string) => void;
}) {
  const [steps, setSteps] = useState<ChecklistStep[]>([]);

  useEffect(() => {
    void (async () => {
      try {
        // Check coordinator model
        const orchestrator = await fetchOrchestratorSettings();
        const hasCoordinatorModel = orchestrator !== null && orchestrator.model.trim() !== "";

        // Work model has no persisted setting yet: the step is complete only
        // once the operator confirms it in the wizard (no misleading proxy).

        // Check fleet workers
        const fleetNodes = await fetchFleetNodes();
        const hasWorkers = fleetNodes.length > 0;

        setSteps([
          {
            id: "coordinator-model",
            title: "Choose coordination model",
            description: "Select the AI model that will handle planning, steering, and project management",
            complete: completedSteps.has("coordinator-model") || hasCoordinatorModel,
          },
          {
            id: "work-model",
            title: "Choose local worker model",
            description: "Choose the model for executing work tasks (can be the same as coordinator)",
            complete: completedSteps.has("work-model"),
          },
          {
            id: "workers",
            title: "Set up additional workers",
            description: "Add cloud models or remote machines to execute work",
            complete: completedSteps.has("workers") || hasWorkers,
          },
          {
            id: "notifications",
            title: "Set up notifications",
            description:
              "Optional: wire Telegram and other channels so key events reach you away from the keyboard",
            complete: completedSteps.has("notifications"),
          },
          {
            id: "grilling",
            title: "Project grilling",
            description: "Describe your project and let the coordinator shape it into a plan",
            complete: completedSteps.has("grilling"),
          },
          {
            id: "work-plan",
            title: "Build work plan",
            description: "Shape phases, features, priorities and estimates that populate the boards",
            complete: completedSteps.has("work-plan"),
          },
        ]);
      } catch (e) {
        console.error("Failed to load checklist status:", e);
        setSteps([
          {
            id: "coordinator-model",
            title: "Choose coordination model",
            description: "Select the AI model that will handle planning, steering, and project management",
            complete: false,
          },
          {
            id: "work-model",
            title: "Choose local worker model",
            description: "Choose the model for executing work tasks (can be the same as coordinator)",
            complete: false,
          },
          {
            id: "workers",
            title: "Set up additional workers",
            description: "Add cloud models or remote machines to execute work",
            complete: false,
          },
          {
            id: "notifications",
            title: "Set up notifications",
            description:
              "Optional: wire Telegram and other channels so key events reach you away from the keyboard",
            complete: false,
          },
          {
            id: "grilling",
            title: "Project grilling",
            description: "Describe your project and let the coordinator shape it into a plan",
            complete: false,
          },
          {
            id: "work-plan",
            title: "Build work plan",
            description: "Shape phases, features, priorities and estimates that populate the boards",
            complete: false,
          },
        ]);
      }
    })();
  }, [completedSteps]);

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
            className={`checklist-step ${step.complete ? "complete" : "incomplete"} ${
              currentStep === step.id ? "current" : ""
            }`}
            onClick={() => onStepClick?.(step.id)}
            data-testid={`checklist-${step.id}`}
          >
            <span className="step-icon">
              {currentStep === step.id ? "▶" : "○"}
            </span>
            <div className="step-content">
              <strong className="step-title">{step.title}</strong>
              <span className="step-description">{step.description}</span>
            </div>
            {step.complete && (
              <span className="step-check" aria-label="step complete">
                ✓
              </span>
            )}
          </li>
        ))}
      </ul>
    </aside>
  );
}