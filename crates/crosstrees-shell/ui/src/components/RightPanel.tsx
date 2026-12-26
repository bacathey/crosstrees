// The docked right panel: one full-height, collapsible surface for every
// auxiliary content type (notifications, project setup, source diffs).
// LM Studio-style: a slim rail when collapsed, a tabbed panel when open —
// it never floats over the middle panel and always runs to the bottom of
// the window. Consumers register their content through the context API;
// the dock shows a tab per registered section and falls back to
// Notifications when the active section disappears.
import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";

/** The dock's content tabs. */
export type PanelTab = "notifications" | "setup" | "diff";

/** A titled source diff on display in the dock. */
export interface DiffSection {
  title: string;
  body: ReactNode;
}

/** The panel API the dock and its consumers share. */
export interface RightPanelApi {
  open: boolean;
  tab: PanelTab;
  setupSection: ReactNode | null;
  diffSection: DiffSection | null;
  /** Open the dock on a tab. */
  showTab(tab: PanelTab): void;
  /** Collapse/expand the dock. */
  toggleOpen(): void;
  /** The setup wizard registers (or clears) the checklist section. */
  setSetupSection(node: ReactNode | null): void;
  /** Diff consumers register (or clear) the diff section. */
  setDiffSection(section: DiffSection | null): void;
}

export const RightPanelContext = createContext<RightPanelApi | null>(null);

/** A stable no-op API for renders without a provider (standalone tests). */
const NOOP_API: RightPanelApi = {
  open: false,
  tab: "notifications",
  setupSection: null,
  diffSection: null,
  showTab: () => {},
  toggleOpen: () => {},
  setSetupSection: () => {},
  setDiffSection: () => {},
};

/** Read the panel API; a no-op when no provider is mounted. */
export function useRightPanel(): RightPanelApi {
  return useContext(RightPanelContext) ?? NOOP_API;
}

/**
 * Own the dock's state (App mounts this once). Section registration
 * auto-opens the dock on first registration of a section, so newly
 * available content is never missed; clearing a section falls the active
 * tab back to Notifications.
 */
export function useRightPanelController(): RightPanelApi {
  const [open, setOpen] = useState(true);
  const [tab, setTab] = useState<PanelTab>("notifications");
  const [setupSection, setSetupSectionState] = useState<ReactNode | null>(null);
  const [diffSection, setDiffSectionState] = useState<DiffSection | null>(null);
  // Whether a section is currently registered (edges drive auto-open).
  const setupRegistered = useRef(false);
  const diffRegistered = useRef(false);

  const setSetupSection = useCallback((node: ReactNode | null) => {
    setSetupSectionState(node);
    if (node !== null) {
      if (!setupRegistered.current) {
        setupRegistered.current = true;
        setOpen(true);
        setTab("setup");
      }
    } else {
      setupRegistered.current = false;
      setTab((t) => (t === "setup" ? "notifications" : t));
    }
  }, []);

  const setDiffSection = useCallback((section: DiffSection | null) => {
    setDiffSectionState(section);
    if (section !== null) {
      if (!diffRegistered.current) {
        diffRegistered.current = true;
        setOpen(true);
        setTab("diff");
      }
    } else {
      diffRegistered.current = false;
      setTab((t) => (t === "diff" ? "notifications" : t));
    }
  }, []);

  const showTab = useCallback((t: PanelTab) => {
    setOpen(true);
    setTab(t);
  }, []);

  const toggleOpen = useCallback(() => setOpen((v) => !v), []);

  return useMemo(
    () => ({
      open,
      tab,
      setupSection,
      diffSection,
      showTab,
      toggleOpen,
      setSetupSection,
      setDiffSection,
    }),
    [open, tab, setupSection, diffSection, showTab, toggleOpen, setSetupSection, setDiffSection],
  );
}

/**
 * The dock itself: a full-height rail when collapsed, a tabbed panel when
 * open. `notifications` is the always-available feed content (App supplies
 * it); setup and diff tabs appear while their sections are registered.
 */
export function RightPanel({
  api,
  notifCount = 0,
  notifications,
}: {
  api: RightPanelApi;
  notifCount?: number;
  notifications: ReactNode;
}) {
  const { open, tab, setupSection, diffSection, showTab, toggleOpen } = api;

  // The active tab must have content; fall back to Notifications.
  const active: PanelTab =
    tab === "setup" && setupSection === null
      ? "notifications"
      : tab === "diff" && diffSection === null
        ? "notifications"
        : tab;

  if (!open) {
    return (
      <div className="right-panel-rail" data-testid="right-panel-rail">
        <button
          type="button"
          data-testid="right-panel-toggle"
          aria-label="Open details panel"
          title="Open details panel"
          onClick={toggleOpen}
        >
          ‹
        </button>
        {notifCount > 0 && (
          <span className="rail-badge" data-testid="rail-notif-count">
            {notifCount}
          </span>
        )}
      </div>
    );
  }

  return (
    <aside className="right-panel" data-testid="right-panel">
      <div className="right-panel-header">
        <div className="panel-tabs" role="tablist" aria-label="Details panel">
          <button
            type="button"
            role="tab"
            aria-selected={active === "notifications"}
            className={active === "notifications" ? "panel-tab active" : "panel-tab"}
            data-testid="panel-tab-notifications"
            onClick={() => showTab("notifications")}
          >
            🔔
            {notifCount > 0 && (
              <span className="notif-count" data-testid="notif-tab-count">
                {notifCount}
              </span>
            )}
          </button>
          {setupSection !== null && (
            <button
              type="button"
              role="tab"
              aria-selected={active === "setup"}
              className={active === "setup" ? "panel-tab active" : "panel-tab"}
              data-testid="panel-tab-setup"
              onClick={() => showTab("setup")}
            >
              Setup
            </button>
          )}
          {diffSection !== null && (
            <button
              type="button"
              role="tab"
              aria-selected={active === "diff"}
              className={active === "diff" ? "panel-tab active" : "panel-tab"}
              data-testid="panel-tab-diff"
              onClick={() => showTab("diff")}
            >
              Diff
            </button>
          )}
        </div>
        <button
          type="button"
          data-testid="right-panel-toggle"
          aria-label="Minimize details panel"
          title="Minimize details panel"
          onClick={toggleOpen}
        >
          ›
        </button>
      </div>
      <div className="right-panel-body" data-testid="right-panel-body">
        {active === "notifications" && (
          <div data-testid="notif-panel">{notifications}</div>
        )}
        {active === "setup" && <div className="panel-setup">{setupSection}</div>}
        {active === "diff" && diffSection !== null && (
          <div className="panel-diff">
            <strong className="panel-diff-title">{diffSection.title}</strong>
            <div className="panel-diff-body">{diffSection.body}</div>
          </div>
        )}
      </div>
    </aside>
  );
}

/**
 * A provider + dock for tests that render a panel-consuming view on its
 * own (registered sections render in the dock exactly as in the app).
 */
export function RightPanelHost({ children }: { children: ReactNode }) {
  const api = useRightPanelController();
  return (
    <RightPanelContext.Provider value={api}>
      {children}
      <RightPanel api={api} notifications={null} />
    </RightPanelContext.Provider>
  );
}