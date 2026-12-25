// Project view: the workspace for one project. Navigation between its
// aspects — dashboard, work, plan, statistics, coordinator, fleet — with the
// coordinator as the steering surface and everything else as observability.
//
// A project with nothing in it yet (no plan, no work orders) gets the
// setup wizard instead: model choices, workers and the grilling chat, one
// step at a time, no dashboard clutter. The moment the coordinator's
// conversation produces content, the standard dashboard and menu take over.
// App keys this component by project id, so switching projects remounts
// everything — context switches are absolute.
import { useCallback, useEffect, useState } from "react";
import { fetchBoard, fetchPlans } from "./api";
import ProjectSetupWizard from "./components/ProjectSetupWizard";
import DashboardView from "./views/DashboardView";
import WorkView from "./views/WorkView";
import ChangesView from "./views/ChangesView";
import PlanView from "./views/PlanView";
import StatsView from "./views/StatsView";
import CoordinatorView from "./views/CoordinatorView";
import FleetView from "./views/FleetView";

export type ProjectViewName =
  | "dashboard"
  | "work"
  | "changes"
  | "plan"
  | "stats"
  | "coordinator"
  | "fleet";

const NAV: { id: ProjectViewName; label: string }[] = [
  { id: "dashboard", label: "Dashboard" },
  { id: "work", label: "Work" },
  { id: "changes", label: "Changes" },
  { id: "plan", label: "Plan" },
  { id: "stats", label: "Statistics" },
  { id: "coordinator", label: "Coordinator" },
  { id: "fleet", label: "Fleet" },
];

export default function ProjectView({
  projectName,
  view,
  onNavigate,
  focusWorkOrderId,
}: {
  projectName: string;
  view: ProjectViewName;
  onNavigate: (view: ProjectViewName) => void;
  /** Deep-link target for the work board (e.g. from a notification). */
  focusWorkOrderId?: number | null;
}) {
  // Initialization state: null while the first check runs, then whether the
  // project has any content yet (a plan or a work order). A fetch failure
  // never locks the operator out — it degrades to the standard view.
  const [checking, setChecking] = useState(true);
  const [empty, setEmpty] = useState(false);
  // "Skip setup" reveals the standard surface for this session anyway.
  const [skipped, setSkipped] = useState(false);

  const check = useCallback(async () => {
    try {
      const [board, plans] = await Promise.all([fetchBoard(), fetchPlans()]);
      setEmpty((board ?? []).length === 0 && (plans ?? []).length === 0);
    } catch {
      setEmpty(false);
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    void check();
  }, [check]);

  // While the project is empty, watch for the grilling to produce content —
  // the coordinator may create a plan or work orders mid-conversation.
  useEffect(() => {
    if (checking || !empty || skipped) return;
    const timer = setInterval(() => void check(), 5000);
    return () => clearInterval(timer);
  }, [checking, empty, skipped, check]);

  if (checking) {
    return (
      <section className="project-view" data-project={projectName}>
        <p className="view-note" data-testid="project-loading">
          Loading project…
        </p>
      </section>
    );
  }

  if (empty && !skipped) {
    return (
      <section className="project-view" data-project={projectName}>
        <ProjectSetupWizard
          projectName={projectName}
          onReply={() => void check()}
          onComplete={() => void check()}
          footerExtra={
            <button
              className="link-button"
              data-testid="skip-init"
              onClick={() => setSkipped(true)}
            >
              skip setup — open the dashboard
            </button>
          }
        />
      </section>
    );
  }

  return (
    <section className="project-view">
      <nav className="view-nav" role="tablist" aria-label="Project views">
        {NAV.map((item) => (
          <button
            key={item.id}
            role="tab"
            aria-selected={view === item.id}
            data-testid={`nav-${item.id}`}
            onClick={() => onNavigate(item.id)}
          >
            {item.label}
          </button>
        ))}
      </nav>
      <div className="project-body" data-project={projectName}>
        {view === "dashboard" && <DashboardView onNavigate={(v) => onNavigate(v as ProjectViewName)} />}
        {view === "work" && <WorkView focusWorkOrderId={focusWorkOrderId} />}
        {view === "changes" && <ChangesView />}
        {view === "plan" && <PlanView />}
        {view === "stats" && <StatsView />}
        {view === "coordinator" && <CoordinatorView />}
        {view === "fleet" && <FleetView />}
      </div>
    </section>
  );
}