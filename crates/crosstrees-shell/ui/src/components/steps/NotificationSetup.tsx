// Step 4 (optional): notifications. Telegram is the first delivery channel
// (ADR 0030): the operator creates a bot with @BotFather, pastes its token
// here, and sends /start to the bot to bind their chat. From then on key
// events (approvals, review gates, clarification questions, plan approvals)
// are pushed to the chat, and the operator can steer and unblock work by
// replying. The step stays optional — Continue works with or without a
// channel, and the checklist keeps the step reachable.
import { useCallback, useEffect, useState } from "react";
import {
  connectTelegram,
  disconnectTelegram,
  fetchTelegramStatus,
  type TelegramStatus,
} from "../../api";

export default function NotificationSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  const [status, setStatus] = useState<TelegramStatus | null>(null);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await fetchTelegramStatus());
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // While configured but not yet bound, poll: the operator is expected to
  // send /start to the bot in Telegram at their own pace.
  useEffect(() => {
    if (status === null || !status.configured || status.bound) return;
    const t = window.setInterval(() => void refresh(), 3000);
    return () => window.clearInterval(t);
  }, [status, refresh]);

  const handleConnect = async () => {
    setBusy(true);
    setError(null);
    try {
      setStatus(await connectTelegram(token.trim()));
      setToken("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const handleDisconnect = async () => {
    setBusy(true);
    setError(null);
    try {
      await disconnectTelegram();
      setStatus({
        enabled: false,
        configured: false,
        bound: false,
        bot_username: null,
        chat_id: null,
        error: null,
      });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="notification-setup" data-testid="notification-setup">
      <p className="view-note">
        Optional. Connect Telegram so Crosstrees can reach you while you are
        away — approvals, review gates and questions arrive in your chat, and
        you can reply to steer or unblock work.
      </p>

      {status !== null && status.bound ? (
        <div className="telegram-status telegram-bound" data-testid="telegram-status">
          <p>
            ✅ Telegram connected
            {status.bot_username !== null ? (
              <>
                {" "}
                as <strong>@{status.bot_username}</strong>
              </>
            ) : null}
            . Key events will be pushed to your chat.
          </p>
          <button
            type="button"
            data-testid="telegram-disconnect"
            disabled={busy}
            onClick={handleDisconnect}
          >
            Disconnect
          </button>
        </div>
      ) : status !== null && status.configured ? (
        <div className="telegram-status telegram-awaiting" data-testid="telegram-status">
          <p>
            {status.bot_username !== null ? (
              <>
                Send <strong>/start</strong> to{" "}
                <strong>@{status.bot_username}</strong> in Telegram to bind
                your chat.
              </>
            ) : (
              <>Send /start to your bot in Telegram to bind your chat.</>
            )}
          </p>
          <button
            type="button"
            data-testid="telegram-disconnect"
            disabled={busy}
            onClick={handleDisconnect}
          >
            Cancel
          </button>
        </div>
      ) : (
        <div className="telegram-setup" data-testid="telegram-setup">
          <ol className="view-note">
            <li>
              Create a bot with <strong>@BotFather</strong> on Telegram and
              copy its API token.
            </li>
            <li>Paste the token below and press Connect.</li>
            <li>
              Send <strong>/start</strong> to your bot to finish binding.
            </li>
          </ol>
          <label htmlFor="telegram-token">Bot token</label>
          <input
            id="telegram-token"
            type="password"
            data-testid="telegram-token-input"
            value={token}
            placeholder="123456789:ABC…"
            onChange={(e) => setToken(e.target.value)}
          />
          <button
            type="button"
            data-testid="telegram-connect"
            disabled={busy || token.trim() === ""}
            onClick={handleConnect}
          >
            {busy ? "Connecting…" : "Connect"}
          </button>
        </div>
      )}

      {error !== null ? (
        <p className="view-note telegram-error" data-testid="telegram-error">
          {error}
        </p>
      ) : null}
      {status !== null && status.error !== null ? (
        <p className="view-note telegram-error" data-testid="telegram-error">
          {status.error}
        </p>
      ) : null}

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