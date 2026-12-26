// App shell: projects sidebar + the middle panel + the docked right panel.
// No project selected → the welcome chat (first run: describe a project).
// A project selected → its dashboard and the views you navigate to from
// there. The right panel is the one auxiliary surface: notifications, the
// project-setup checklist, and source diffs all dock there. The app is one
// surface; there is no "control plane" to find.
import { useCallback, useEffect, useState } from "react";
import { fetchProjects, type ProjectRow } from "./api";
import ProjectView, { type ProjectViewName } from "./ProjectView";
import SettingsOverlay from "./components/SettingsOverlay";
import {
  RightPanel,
  RightPanelContext,
  useRightPanelController,
} from "./components/RightPanel";
import {
  NotificationFeed,
  usePendingNotifications,
} from "./NotificationBell";
import { setDesktopNotificationsEnabled } from "./desktopChannel";
import Sidebar from "./Sidebar";
import WelcomeChat from "./WelcomeChat";

export default function App() {
  const [projects, setProjects] = useState<ProjectRow[]>([]);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [view, setView] = useState<ProjectViewName>("dashboard");
  const [error, setError] = useState<string | null>(null);
  // The settings overlay (engines, ADR 0029) floats above everything.
  const [showSettings, setShowSettings] = useState(false);
  // Deep-link: a notification opens the board focused on its work order;
  // navigating away clears the focus.
  const [focusWorkOrder, setFocusWorkOrder] = useState<number | null>(null);
  // The docked right panel and the pending-notification feed.
  const panel = useRightPanelController();
  const notifications = usePendingNotifications();
  const navigate = (v: ProjectViewName) => {
    setFocusWorkOrder(null);
    setView(v);
  };

  const refreshProjects = useCallback(async () => {
    try {
      const rows = await fetchProjects();
      setProjects(rows ?? []);
      return rows ?? [];
    } catch (e) {
      setError(String(e));
      return [];
    }
  }, []);

  // First load: focus the active project if one exists; otherwise the
  // welcome chat is the first-run surface.
  useEffect(() => {
    void (async () => {
      const rows = await refreshProjects();
      const active = rows.find((p) => p.is_active);
      if (active !== undefined) setSelectedId(active.id);
    })();
  }, [refreshProjects]);

  const onSelect = (id: number) => {
    setSelectedId(id);
    setFocusWorkOrder(null);
    setView("dashboard");
  };

  const onAddWorker = () => {
    setView("fleet");
  };

  // A notification linked to a work order jumps to that project's board;
  // if nothing is selected yet, the active (or first) project is focused.
  const onOpenWorkOrder = (workOrderId: number) => {
    if (selectedId === null) {
      const fallback = projects.find((p) => p.is_active) ?? projects[0];
      if (fallback !== undefined) setSelectedId(fallback.id);
    }
    setFocusWorkOrder(workOrderId);
    setView("work");
  };

  const selected = projects.find((p) => p.id === selectedId) ?? null;

  return (
    <RightPanelContext.Provider value={panel}>
      <main className="app-shell" data-testid="app-shell">
        <Sidebar
          projects={projects}
          selectedId={selectedId}
          onProjectsChanged={refreshProjects}
          onSelect={onSelect}
          onAddWorker={onAddWorker}
          notifCount={notifications.items.length}
          onToggleNotifications={() => panel.showTab("notifications")}
          onOpenSettings={() => setShowSettings(true)}
        />
        {showSettings && <SettingsOverlay onClose={() => setShowSettings(false)} />}
        <div className="main-panel">
          {error !== null && (
            <p role="alert" className="error">
              {error}
            </p>
          )}
          {selected === null ? (
            <WelcomeChat />
          ) : (
            // Keyed by project id: switching projects remounts the whole
            // workspace, so no state of the previous project can bleed
            // through — context switches are absolute and clean.
            <ProjectView
              key={selected.id}
              projectName={selected.name}
              view={view}
              onNavigate={navigate}
              focusWorkOrderId={focusWorkOrder}
            />
          )}
        </div>
        <RightPanel
          api={panel}
          notifCount={notifications.items.length}
          notifications={
            <NotificationFeed
              items={notifications.items}
              onApproval={(n, approve) => void notifications.resolveApproval(n, approve)}
              onOpenWorkOrder={onOpenWorkOrder}
              desktop={notifications.desktop}
              onDesktopChange={(enabled) => {
                setDesktopNotificationsEnabled(enabled);
                notifications.setDesktop(enabled);
              }}
            />
          }
        />
      </main>
    </RightPanelContext.Provider>
  );
}