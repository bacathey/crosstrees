// Project initialization wizard: a multi-step process for setting up a new
// project. Each step has its own page; the middle panel shows only the
// current step's UI, forward/back navigation lives in the footer, and the
// checklist docks in the app's right panel (where it acts as clickable
// navigation and remembers where you are).
import { useCallback, useEffect, useState, type ReactNode } from "react";
import SetupChecklist from "./SetupChecklist";
import { useRightPanel } from "./RightPanel";
import type { SetupStep } from "./SetupChecklist";
import { fetchSetupTranscript } from "../api";
import { hydrateSetupChat, resetSetupChat } from "../setupChat";
import type { StepControl } from "../stepControl";
import ModelSetup from "./steps/ModelSetup";
import WorkModelSetup from "./steps/WorkModelSetup";
import WorkerSetup from "./steps/WorkerSetup";
import NotificationSetup from "./steps/NotificationSetup";
import ProjectGrilling from "./steps/ProjectGrilling";
import WorkPlanSetup from "./steps/WorkPlanSetup";

const STEPS: { id: SetupStep; title: string }[] = [
  { id: "coordinator-model", title: "Choose coordination model" },
  { id: "work-model", title: "Choose local worker model" },
  { id: "workers", title: "Set up additional workers" },
  { id: "notifications", title: "Set up notifications" },
  { id: "grilling", title: "Project grilling" },
  { id: "work-plan", title: "Build work plan" },
];

export default function ProjectSetupWizard({
  projectName,
  onComplete,
  footerExtra,
}: {
  projectName: string;
  /** Fired when the wizard's final step (building the work plan) completes. */
  onComplete?: () => void;
  /** Optional action rendered right-justified in the footer nav row. */
  footerExtra?: ReactNode;
}) {
  const [currentStep, setCurrentStep] = useState<SetupStep>("coordinator-model");
  const [completedSteps, setCompletedSteps] = useState<Set<SetupStep>>(new Set());
  // The current step's report to the footer navigation (ready / hint /
  // advance side effects). Step pages render no Continue buttons of their
  // own — the footer Next is the only forward control, and it honors the
  // step's gate.
  const [control, setControl] = useState<StepControl | null>(null);
  const handleControl = useCallback((c: StepControl | null) => setControl(c), []);

  // The setup conversation (grilling → work plan) belongs to this project
  // setup: on mount the window is rehydrated from the server-side copy
  // (the thread survives a reload or project switch), and the client
  // store is cleared on unmount so nothing bleeds into another project.
  useEffect(() => {
    resetSetupChat();
    let alive = true;
    void fetchSetupTranscript().then((turns) => {
      if (!alive) return;
      hydrateSetupChat(
        turns.map((t) => ({
          role: t.speaker === "coordinator" ? ("coordinator" as const) : ("you" as const),
          text: t.body,
        })),
      );
    });
    return () => {
      alive = false;
      resetSetupChat();
    };
  }, []);

  // The checklist lives in the docked right panel for as long as the wizard
  // is mounted; navigating steps keeps it in sync, unmounting clears it.
  const { setSetupSection } = useRightPanel();
  useEffect(() => {
    setSetupSection(
      <SetupChecklist
        currentStep={currentStep}
        completedSteps={completedSteps}
        onStepClick={(stepId) => goToStep(stepId as SetupStep)}
      />,
    );
  }, [currentStep, completedSteps, setSetupSection]);
  useEffect(() => () => setSetupSection(null), [setSetupSection]);

  const currentStepIndex = STEPS.findIndex((s) => s.id === currentStep);
  const canGoBack = currentStepIndex > 0;
  const canGoForward = currentStepIndex < STEPS.length - 1;

  // Every navigation clears the outgoing step's control report; the incoming
  // step registers its own (if it gates at all).
  const goToStep = (step: SetupStep) => {
    setControl(null);
    setCurrentStep(step);
  };

  const goBack = () => {
    if (canGoBack) {
      goToStep(STEPS[currentStepIndex - 1].id);
    }
  };

  const goForward = () => {
    if (!canGoForward) return;
    // A step that is not ready parks Next; its hint explains why in the footer.
    if (control !== null && !control.ready) return;
    // Passing a step runs whatever it needs persisted (e.g. the work-model
    // choice), then marks it complete and advances.
    control?.onAdvance?.();
    markComplete(currentStep);
  };

  const markComplete = (step: SetupStep) => {
    setCompletedSteps((prev) => new Set([...prev, step]));
    // Completing a step advances to the next one right away; completed steps
    // remain navigable via the checklist or the Back button. Completing the
    // final step ends the wizard.
    const idx = STEPS.findIndex((s) => s.id === step);
    if (idx === STEPS.length - 1) {
      setControl(null);
      onComplete?.();
      return;
    }
    if (idx >= 0) {
      goToStep(STEPS[idx + 1].id);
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
            <ModelSetup onControl={handleControl} />
          )}
          {currentStep === "work-model" && (
            <WorkModelSetup onControl={handleControl} />
          )}
          {currentStep === "workers" && <WorkerSetup />}
          {currentStep === "notifications" && <NotificationSetup />}
          {currentStep === "grilling" && (
            <ProjectGrilling onComplete={() => markComplete("grilling")} />
          )}
          {currentStep === "work-plan" && (
            <WorkPlanSetup onComplete={() => markComplete("work-plan")} />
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
          {control !== null && !control.ready && control.hint !== undefined && (
            <span className="wizard-hint view-note" data-testid="wizard-hint">
              {control.hint}
            </span>
          )}
          <button
            type="button"
            className="wizard-nav-button wizard-nav-primary"
            data-testid="wizard-next"
            onClick={goForward}
            disabled={!canGoForward || (control !== null && !control.ready)}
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