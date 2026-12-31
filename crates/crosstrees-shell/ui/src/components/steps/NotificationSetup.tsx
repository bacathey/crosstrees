// Step 4 (optional): notifications. Telegram is the first delivery channel
// (ADR 0030): the operator creates a bot with @BotFather, pastes its token
// here, and sends /start to the bot to bind their chat. From then on key
// events (approvals, review gates, clarification questions, plan approvals)
// are pushed to the chat, and the operator can steer and unblock work by
// replying. The step stays optional — Continue works with or without a
// channel, and the checklist keeps the step reachable.
import { useCallback, useEffect, useState } from "react";
import {
  connectEmail,
  connectTelegram,
  connectWebhook,
  disconnectEmail,
  disconnectTelegram,
  disconnectWebhook,
  fetchEmailStatus,
  fetchTelegramStatus,
  fetchWebhookStatus,
  testEmail,
  testWebhook,
  type EmailStatus,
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

  // Email channel state (third delivery channel; SMTP relay, ADR 0032).
  const [emStatus, setEmStatus] = useState<EmailStatus | null>(null);
  const [emHost, setEmHost] = useState("");
  const [emFrom, setEmFrom] = useState("");
  const [emTo, setEmTo] = useState("");
  const [emUser, setEmUser] = useState("");
  const [emPass, setEmPass] = useState("");
  const [emBusy, setEmBusy] = useState(false);
  const [emError, setEmError] = useState<string | null>(null);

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

  const refreshEmail = useCallback(async () => {
    try {
      setEmStatus(await fetchEmailStatus());
      setEmError(null);
    } catch (e) {
      setEmError(String(e));
    }
  }, []);

  useEffect(() => {
    void refresh();
    void refreshWebhook();
    void refreshEmail();
  }, [refresh, refreshWebhook, refreshEmail]);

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

      <EmailSection
        status={emStatus}
        host={emHost}
        from={emFrom}
        to={emTo}
        username={emUser}
        password={emPass}
        busy={emBusy}
        error={emError}
        onHostChange={setEmHost}
        onFromChange={setEmFrom}
        onToChange={setEmTo}
        onUsernameChange={setEmUser}
        onPasswordChange={setEmPass}
        onBusy={setEmBusy}
        onError={setEmError}
        onStatus={setEmStatus}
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
// The email channel: delivers key events as plain-text mail through an SMTP
// relay the operator runs or picks (ADR 0032). STARTTLS is always verified
// against the system trust store; plaintext is accepted only on loopback
// relays. Credentials, when set, ride AUTH PLAIN. Optional — like the other
// channels, the step's Continue works with or without it.
function EmailSection({
  status,
  host,
  from,
  to,
  username,
  password,
  busy,
  error,
  onHostChange,
  onFromChange,
  onToChange,
  onUsernameChange,
  onPasswordChange,
  onBusy,
  onError,
  onStatus,
}: {
  status: EmailStatus | null;
  host: string;
  from: string;
  to: string;
  username: string;
  password: string;
  busy: boolean;
  error: string | null;
  onHostChange: (v: string) => void;
  onFromChange: (v: string) => void;
  onToChange: (v: string) => void;
  onUsernameChange: (v: string) => void;
  onPasswordChange: (v: string) => void;
  onBusy: (v: boolean) => void;
  onError: (v: string | null) => void;
  onStatus: (s: EmailStatus | null) => void;
}) {
  const handleSave = async () => {
    onBusy(true);
    onError(null);
    try {
      onStatus(
        await connectEmail(
          host.trim(),
          from.trim(),
          to.trim(),
          username.trim() || null,
          password || null,
        ),
      );
      onPasswordChange("");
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
      await disconnectEmail();
      onStatus(null);
      onHostChange("");
      onFromChange("");
      onToChange("");
      onUsernameChange("");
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
      await testEmail(null);
    } catch (e) {
      onError(String(e));
    } finally {
      onBusy(false);
    }
  };

  const configured = status !== null && status.configured;
  return (
    <div className="webhook-setup" data-testid="email-setup">
      <h4>Email (SMTP relay)</h4>
      <p className="view-note">
        Optional. Send key events to your inbox through an SMTP relay — a
        local relay (postfix/msmtp) or a remote service. Relay connections
        are upgraded to TLS and verified whenever the relay offers it.
      </p>
      {configured ? (
        <div data-testid="email-status">
          <p>
            ✅ Email active → <strong>{status?.to}</strong> via{" "}
            <strong>{status?.smtp_host}</strong>
            {status?.auth_configured ? " (credentials set)" : ""}
          </p>
          {status?.last_error ? (
            <p className="view-note telegram-error" data-testid="email-last-error">
              Last delivery failed: {status.last_error}
            </p>
          ) : null}
          <button
            type="button"
            data-testid="email-test"
            disabled={busy}
            onClick={handleTest}
          >
            Send test message
          </button>
          <button
            type="button"
            data-testid="email-disconnect"
            disabled={busy}
            onClick={handleDisconnect}
          >
            Disconnect
          </button>
        </div>
      ) : (
        <div data-testid="email-form">
          <label htmlFor="email-host">Relay host</label>
          <input
            id="email-host"
            data-testid="email-host-input"
            value={host}
            placeholder="localhost or smtp.example.com:587"
            onChange={(e) => onHostChange(e.target.value)}
          />
          <label htmlFor="email-from">From</label>
          <input
            id="email-from"
            data-testid="email-from-input"
            value={from}
            placeholder="crosstrees@localhost"
            onChange={(e) => onFromChange(e.target.value)}
          />
          <label htmlFor="email-to">To</label>
          <input
            id="email-to"
            data-testid="email-to-input"
            value={to}
            placeholder="you@example.com"
            onChange={(e) => onToChange(e.target.value)}
          />
          <label htmlFor="email-username">Username (optional)</label>
          <input
            id="email-username"
            data-testid="email-username-input"
            value={username}
            onChange={(e) => onUsernameChange(e.target.value)}
          />
          <label htmlFor="email-password">Password (optional)</label>
          <input
            id="email-password"
            type="password"
            data-testid="email-password-input"
            value={password}
            onChange={(e) => onPasswordChange(e.target.value)}
          />
          <button
            type="button"
            data-testid="email-save"
            disabled={
              busy || host.trim() === "" || from.trim() === "" || to.trim() === ""
            }
            onClick={handleSave}
          >
            {busy ? "Saving…" : "Save & enable"}
          </button>
        </div>
      )}
      {error !== null ? (
        <p className="view-note telegram-error" data-testid="email-error">
          {error}
        </p>
      ) : null}
    </div>
  );
}
