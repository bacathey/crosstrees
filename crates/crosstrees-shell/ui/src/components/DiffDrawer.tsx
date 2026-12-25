// Dynamic right-hand column for source diffs (UAT 2026-12-25): opened on
// demand from the run console or the Changes view, it shows the diff beside
// the middle panel and is minimized with its close button — the same
// treatment as the notification panel. It never overlaps or gets clipped by
// the main panel's content.
import type { ReactNode } from "react";

export default function DiffDrawer({
  open,
  title,
  onClose,
  children,
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  if (!open) return null;
  return (
    <aside className="diff-drawer" data-testid="diff-drawer">
      <div className="diff-drawer-header">
        <strong>{title}</strong>
        <button
          type="button"
          aria-label="Minimize diff"
          data-testid="diff-drawer-close"
          onClick={onClose}
        >
          ×
        </button>
      </div>
      <div className="diff-drawer-body">{children}</div>
    </aside>
  );
}