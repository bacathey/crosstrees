// Project initialization wizard: a multi-step process for setting up a new
// project. Each step has its own page; the middle panel shows only the
// current step's UI, forward/back navigation lives in the footer, and the
// checklist docks in the app's right panel (where it acts as clickable
// navigation and remembers where you are).
import { useEffect, useState, type ReactNode } from "react";
import SetupChecklist from "./SetupChecklist";
import { useRightPanel } from "./RightPanel";
import type { SetupStep } from "./SetupChecklist";
import ModelSetup from "./steps/ModelSetup";
import WorkModelSetup from "./steps/WorkModelSetup";
import WorkerSetup from "./steps/WorkerSetup";
import NotificationSetup from "./steps/NotificationSetup";
import ProjectGrilling from "./steps/ProjectGrilling";

const STEPS: { id: SetupStep; title: string }[] = [
  { id: "coordinator-model", title: "Choose coordination model" },
  { id: "work-model", title: "Confirm work model" },
  { id: "workers", title: "Setup additional workers" },
  { id: "notifications", title: "Set up notifications" },
  { id: "grilling", title: "Project grilling" },
];

export default function ProjectSetupWizard({
  projectName,
  onReply,
  onComplete,
  footerExtra,
}: {
  projectName: string;
  /** Fired after each coordinator reply during grilling (content re-check). */
  onReply?: () => void;
  /** Fired when the wizard's final step (grilling) completes. */
  onComplete?: () => void;
  /** Optional action rendered right-justified in the footer nav row. */
  footerExtra?: ReactNode;
}) {
  const [currentStep, setCurrentStep] = useState<SetupStep>("coordinator-model");
  const [completedSteps, setCompletedSteps] = useState<Set<SetupStep>>(new Set());

  // The checklist lives in the docked right panel for as long as the wizard
  // is mounted; navigating steps keeps it in sync, unmounting clears it.
  const { setSetupSection } = useRightPanel();
  useEffect(() => {
    setSetupSection(
      <SetupChecklist
        currentStep={currentStep}
        completedSteps={completedSteps}
        onStepClick={(stepId) => setCurrentStep(stepId as SetupStep)}
      />,
    );
  }, [currentStep, completedSteps, setSetupSection]);
  useEffect(() => () => setSetupSection(null), [setSetupSection]);

  const currentStepIndex = STEPS.findIndex((s) => s.id === currentStep);
  const canGoBack = currentStepIndex > 0;
  const canGoForward = currentStepIndex < STEPS.length - 1;

  const goBack = () => {
    if (canGoBack) {
      setCurrentStep(STEPS[currentStepIndex - 1].id);
    }
  };

  const goForward = () => {
    if (canGoForward) {
      setCurrentStep(STEPS[currentStepIndex + 1].id);
    }
  };

  const markComplete = (step: SetupStep) => {
    setCompletedSteps((prev) => new Set([...prev, step]));
    if (step === "grilling") {
      onComplete?.();
      return;
    }
    // Completing a step advances to the next one right away; completed steps
    // remain navigable via the checklist or the Back button.
    const idx = STEPS.findIndex((s) => s.id === step);
    if (idx >= 0 && idx < STEPS.length - 1) {
      setCurrentStep(STEPS[idx + 1].id);
    }
  };

  return (
    <div className="project-setup-wizard" data-testid="project-setup-wizard">
      <div className="wizard-content" data-wizard-content>
        <header className="wizard-header">
          <h2 data-testid="init-heading">
            Setting up “{projectName}”
          </h2>
          <p className="view-note">
            Step {currentStepIndex + 1} of {STEPS.length}: {STEPS[currentStepIndex].title}
          </p>
        </header>

        <div className="wizard-step-content">
          {currentStep === "coordinator-model" && (
            <ModelSetup onComplete={() => markComplete("coordinator-model")} />
          )}
          {currentStep === "work-model" && (
            <WorkModelSetup onComplete={() => markComplete("work-model")} />
          )}
          {currentStep === "workers" && (
            <WorkerSetup onComplete={() => markComplete("workers")} />
          )}
          {currentStep === "notifications" && (
            <NotificationSetup onComplete={() => markComplete("notifications")} />
          )}
          {currentStep === "grilling" && (
            <ProjectGrilling onComplete={() => markComplete("grilling")} onReply={onReply} />
          )}
        </div>

        <footer className="wizard-navigation">
          <button
            type="button"
            className="wizard-nav-button"
            data-testid="wizard-back"
            onClick={goBack}
            disabled={!canGoBack}
          >
            ← Back
          </button>
          <button
            type="button"
            className="wizard-nav-button wizard-nav-primary"
            data-testid="wizard-next"
            onClick={goForward}
            disabled={!canGoForward}
          >
            Next →
          </button>
          {footerExtra !== undefined && (
            <div className="wizard-footer-extra">{footerExtra}</div>
          )}
        </footer>
      </div>
    </div>
  );
}