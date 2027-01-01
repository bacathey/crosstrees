// Step 4 (optional): notifications. The operator picks one of the delivery
// channels — Telegram (ADR 0030, bidirectional), webhook (ADR 0031,
// outbound-only) or email (ADR 0032, SMTP relay) — and only that channel's
// details are shown, keeping the step to a chooser plus one panel. Key
// events (approvals, review gates, clarification questions, plan approvals)
// are pushed to whatever is connected. The step stays optional — Continue
// works with or without a channel, and the checklist keeps it reachable.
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

type Channel = "telegram" | "webhook" | "email";

export default function NotificationSetup({
  onComplete,
}: {
  onComplete: () => void;
}) {
  // No channel is preselected: the step opens on the chooser, and a channel's
  // details appear only once it is picked.
  const [channel, setChannel] = useState<Channel | null>(null);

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

  // The chooser line under each channel card: what that channel is doing
  // right now, so the operator never has to open a panel to see it.
  const telegramState =
    status === null
      ? "not set up"
      : status.bound
        ? "connected"
        : status.configured
          ? "awaiting /start"
          : "not set up";
  const webhookState = whStatus !== null && whStatus.configured ? "active" : "not set up";
  const emailState = emStatus !== null && emStatus.configured ? "active" : "not set up";

  return (
    <div className="notification-setup" data-testid="notification-setup">
      <p className="view-note">
        Optional. Pick a channel — approvals, review gates and questions are
        pushed there while you are away.
      </p>

      <div className="channel-picker" data-testid="channel-picker">
        {(
          [
            ["telegram", "✈️", "Telegram", telegramState],
            ["webhook", "🔗", "Webhook", webhookState],
            ["email", "✉️", "Email", emailState],
          ] as [Channel, string, string, string][]
        ).map(([id, icon, label, state]) => (
          <button
            key={id}
            type="button"
            className={`channel-card${channel === id ? " active" : ""}`}
            data-testid={`channel-${id}`}
            aria-pressed={channel === id}
            onClick={() => setChannel(id)}
          >
            <span className="channel-card-icon">{icon}</span>
            <span className="channel-card-label">{label}</span>
            <span className="view-note channel-card-state" data-testid={`channel-state-${id}`}>
              {state}
            </span>
          </button>
        ))}
      </div>

      {channel === "telegram" && (
        <section className="channel-panel" data-testid="telegram-panel">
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
            <div className="telegram-setup channel-form" data-testid="telegram-setup">
              <p className="view-note">
                Create a bot with <strong>@BotFather</strong>, paste its token
                below, then send <strong>/start</strong> to your bot to bind
                your chat.
              </p>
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
        </section>
      )}

      {channel === "webhook" && (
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
      )}

      {channel === "email" && (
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
      )}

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
    <section className="channel-panel" data-testid="webhook-setup">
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
        <div className="channel-form" data-testid="webhook-form">
          <p className="view-note">
            POST key events to an endpoint you run — deliveries retry until
            they land; an optional shared secret rides as a bearer token.
          </p>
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
    </section>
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
    <section className="channel-panel" data-testid="email-setup">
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
        <div className="channel-form" data-testid="email-form">
          <p className="view-note">
            Deliver key events through an SMTP relay — local or remote; TLS is
            verified whenever the relay offers it.
          </p>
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
    </section>
  );
}