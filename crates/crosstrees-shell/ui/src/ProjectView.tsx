// Project view: the workspace for one project. Navigation between its
// aspects — dashboard, work, plan, statistics, coordinator, fleet — with the
// coordinator as the steering surface and everything else as observability.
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