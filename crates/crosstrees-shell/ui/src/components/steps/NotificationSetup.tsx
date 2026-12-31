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
  connectWebhook,
  disconnectTelegram,
  disconnectWebhook,
  fetchTelegramStatus,
  fetchWebhookStatus,
  testWebhook,
  type TelegramStatus,
  type WebhookStatus,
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

  // Webhook channel state (second delivery channel; outbound-only in v1).
  const [whStatus, setWhStatus] = useState<WebhookStatus | null>(null);
  const [whUrl, setWhUrl] = useState("");
  const [whSecret, setWhSecret] = useState("");
  const [whBusy, setWhBusy] = useState(false);
  const [whError, setWhError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await fetchTelegramStatus());
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const refreshWebhook = useCallback(async () => {
    try {
      setWhStatus(await fetchWebhookStatus());
      setWhError(null);
    } catch (e) {
      setWhError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    void refreshWebhook();
  }, [refresh, refreshWebhook]);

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

      <WebhookSection
        status={whStatus}
        url={whUrl}
        secret={whSecret}
        busy={whBusy}
        error={whError}
        onUrlChange={setWhUrl}
        onSecretChange={setWhSecret}
        onBusy={setWhBusy}
        onError={setWhError}
        onStatus={setWhStatus}
      />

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

// The webhook channel: POSTs key events to an operator-supplied endpoint
// (home-automation bridges, ops inboxes, relays). Outbound-only in v1 —
// steering stays on Telegram and in the app. Optional shared secret rides
// as a bearer header.
function WebhookSection({
  status,
  url,
  secret,
  busy,
  error,
  onUrlChange,
  onSecretChange,
  onBusy,
  onError,
  onStatus,
}: {
  status: WebhookStatus | null;
  url: string;
  secret: string;
  busy: boolean;
  error: string | null;
  onUrlChange: (v: string) => void;
  onSecretChange: (v: string) => void;
  onBusy: (v: boolean) => void;
  onError: (v: string | null) => void;
  onStatus: (s: WebhookStatus | null) => void;
}) {
  const handleSave = async () => {
    onBusy(true);
    onError(null);
    try {
      onStatus(await connectWebhook(url.trim(), secret.trim() || null));
      onSecretChange("");
    } catch (e) {
      onError(String(e));
    } finally {
      onBusy(false);
    }
  };

  const handleDisconnect = async () => {
    onBusy(true);
    onError(null);
    try {
      await disconnectWebhook();
      onStatus(null);
      onUrlChange("");
    } catch (e) {
      onError(String(e));
    } finally {
      onBusy(false);
    }
  };

  const handleTest = async () => {
    onBusy(true);
    onError(null);
    try {
      await testWebhook(null);
    } catch (e) {
      onError(String(e));
    } finally {
      onBusy(false);
    }
  };

  const configured = status !== null && status.configured;
  return (
    <div className="webhook-setup" data-testid="webhook-setup">
      <h4>Webhook</h4>
      <p className="view-note">
        Optional. POST key events to your own endpoint — a bridge, an ops
        inbox, a relay you run. Deliveries are retried until they land; a
        shared secret (sent as a bearer token) lets your endpoint reject
        impostors.
      </p>
      {configured ? (
        <div data-testid="webhook-status">
          <p>
            ✅ Webhook active → <strong>{status?.url}</strong>
            {status?.secret_configured ? " (secret set)" : ""}
          </p>
          {status?.last_error ? (
            <p className="view-note telegram-error" data-testid="webhook-last-error">
              Last delivery failed: {status.last_error}
            </p>
          ) : null}
          <button
            type="button"
            data-testid="webhook-test"
            disabled={busy}
            onClick={handleTest}
          >
            Send test event
          </button>
          <button
            type="button"
            data-testid="webhook-disconnect"
            disabled={busy}
            onClick={handleDisconnect}
          >
            Disconnect
          </button>
        </div>
      ) : (
        <div data-testid="webhook-form">
          <label htmlFor="webhook-url">Endpoint URL</label>
          <input
            id="webhook-url"
            data-testid="webhook-url-input"
            value={url}
            placeholder="https://example.com/crosstrees"
            onChange={(e) => onUrlChange(e.target.value)}
          />
          <label htmlFor="webhook-secret">Shared secret (optional)</label>
          <input
            id="webhook-secret"
            type="password"
            data-testid="webhook-secret-input"
            value={secret}
            onChange={(e) => onSecretChange(e.target.value)}
          />
          <button
            type="button"
            data-testid="webhook-save"
            disabled={busy || url.trim() === ""}
            onClick={handleSave}
          >
            {busy ? "Saving…" : "Save & enable"}
          </button>
        </div>
      )}
      {error !== null ? (
        <p className="view-note telegram-error" data-testid="webhook-error">
          {error}
        </p>
      ) : null}
    </div>
  );
}