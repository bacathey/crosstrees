// The settings surface: a minimal overlay holding the engines panel (ADR
// 0029). One page, one close button — settings stay out of the way.
import EnginesPanel from "./EnginesPanel";

export default function SettingsOverlay({ onClose }: { onClose: () => void }) {
  return (
    <div className="settings-overlay" data-testid="settings-overlay">
      <div className="settings-dialog" role="dialog" aria-label="Settings">
        <div className="settings-header">
          <strong>Settings</strong>
          <button
            type="button"
            className="link-button"
            aria-label="Close settings"
            data-testid="close-settings"
            onClick={onClose}
          >
            ✕
          </button>
        </div>
        <h3>Local engines</h3>
        <EnginesPanel />
      </div>
    </div>
  );
}