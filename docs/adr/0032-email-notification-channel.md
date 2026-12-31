# 32. Email notification channel

- **Status:** Accepted (agent discretion, 2026-12-31)
- **Date:** 2026-12-31
- **Deciders:** Brad (backlog item: "other integrations (email, webhooks, mobile companion)" — webhooks landed via ADR 0031, email next)

## Context

The notification event log is delivered in-app, via Telegram (ADR 0030) and
webhooks (ADR 0031). Email is the remaining cleanly-buildable backlog
channel: many operators live in mail, a local relay (postfix/msmtp on the
desktop) or a remote SMTP service is one config field away, and mail reaches
phones without another vendor relationship. The mechanism must keep the
repo's posture: notifications are operator-actionable events (approvals,
review gates, clarification questions, plan approvals), delivery retries
until they land, and a misconfigured channel never disrupts the app.

## Decision

Implement the channel as a shell-only module (`crosstrees-shell/src/email.rs`)
over the same notification event log, with these commitments:

1. **Hand-rolled SMTP over `tokio::io` + `tokio-rustls`.** No SMTP crate:
   the protocol subset needed (greeting, EHLO, STARTTLS, AUTH PLAIN,
   MAIL/RCPT/DATA with dot-stuffing, QUIT) is small, and the repo culture
   prefers hand-rolling over new dependencies (MCP server, firewall, and the
   SMTP client itself are precedents). Base64 for AUTH PLAIN is likewise
   hand-rolled.
2. **STARTTLS always verified, plaintext only on loopback.** When the relay
   advertises STARTTLS the client upgrades and verifies the certificate
   against the system trust store (`rustls-native-certs`, safe-default TLS
   1.2/1.3); self-signed or mismatched certs fail closed — there is no
   plaintext fallback. Plaintext (no STARTTLS) is accepted **only** for
   loopback hosts, covering the local-relay pattern; a remote relay that
   does not offer STARTTLS is refused at send time rather than silently
   leaking content and credentials.
3. **Watermark delivery, same semantics as Telegram/webhook.** Enabling the
   channel baselines the watermark to the current maximum (no history flood);
   each successful send advances it; a failed pass retries exactly where it
   stopped. The resident loop ticks every 5s, backs off 15s after failures,
   and keeps `last_error` fresh for the UI. Whole deliveries are capped by a
   30s timeout so a stalled relay cannot wedge the loop.
4. **Credentials are optional and ride AUTH PLAIN.** Username/password are
   stored in the `settings` table (the established channel-secrets precedent
   from Telegram/webhook; keychain migration remains out of scope). ASCII-
   safe `[Crosstrees][urgent]` subjects reuse Telegram's `is_important`
   classification so the operator's mail filters can ring; the body carries
   the event detail and identifiers.
5. **Strict validation at configuration time.** Host syntax (including
   `host:port`), from/to must contain `@` — typos fail on Save, not on the
   first delivery attempt. A **test** action sends a synthetic message
   (optionally at an unsaved relay) without touching the watermark.
6. **Degrades quietly.** Failures surface as `last_error` on the channel
   status (shown on the notifications step); the loop never crashes and the
   app is unaffected when no relay is configured.

## Consequences

- The notifications step gains an Email (SMTP relay) section: relay
  host, from, to, optional credentials, save/test/disconnect, and
  last-delivery-error display.
- `email_status` / `email_connect` / `email_disconnect` / `email_test` are
  Tauri commands over thin manager delegations; the send loop spawns in
  shell setup alongside the webhook loop.
- 9 module tests against scriptable mock SMTP servers: host parsing and the
  plaintext policy, base64 vectors, ASCII subjects, config validation and
  disconnect-clears-all, baseline-then-deliver with watermark advance and
  AUTH PLAIN, disabled/half-configured no-ops, 5xx stall-and-retry, and
  STARTTLS fail-closed on an untrusted endpoint.
- `rustls-native-certs` 0.8 promoted to a direct dependency — it was already
  in the lock graph via reqwest, so zero new compilation units (recorded in
  DEPENDENCIES.md).
- Outbound-only in v1: steering stays on Telegram and in the app, matching
  the webhook channel. Mobile companion remains backlog.