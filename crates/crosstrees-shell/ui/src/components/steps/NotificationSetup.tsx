// Step 4 (optional): notifications. Wire Crosstrees to the channels you
// actually watch — Telegram first, other integrations to follow — so key
// events (milestone completions, blockers, approval requests) reach the
// operator away from the keyboard, with bi-directional communication so the
// operator can steer and unblock work from the channel. Delivery channels
// consume the structured notification event log (migration 0009); the
// channel integrations themselves land in a later build-out, so this step
// is an optional placeholder that can be continued past or revisited later.
export default function NotificationSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  return (
    <div className="notification-setup" data-testid="notification-setup">
      <p className="view-note">
        Optional. Connect the channels you watch so Crosstrees can reach you
        while you are away — and you can reach it back.
      </p>
      <ul className="integration-list" data-testid="integration-list">
        <li>
          <strong>Telegram</strong> — planned. Push milestone completions,
          blockers and approval requests to you; reply from the chat to steer
          or unblock work.
        </li>
        <li>
          <strong>Other integrations</strong> — planned (email, webhooks, a
          mobile companion).
        </li>
      </ul>
      <p className="view-note">
        These channels are not wired up yet — this step activates in a later
        build-out. Continue for now; the step stays reachable from the
        checklist whenever you want to set it up.
      </p>
      <button
        type="button"
        data-testid="notification-continue"
        onClick={onComplete}
      >
        Continue
      </button>
    </div>
  );
}