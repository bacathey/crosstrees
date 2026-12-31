# 31. Webhook notification channel

- **Status:** Accepted (agent discretion, 2026-12-31)
- **Date:** 2026-12-31
- **Deciders:** Brad (backlog item: "other integrations (email, webhooks, mobile companion)")

## Context

The structured notification event log (migration 0009) is delivered by the
in-app surfaces and, since ADR 0030, by Telegram. The backlog lists webhooks
as the next channel family: an operator who runs their own endpoint — a
home-automation bridge, an ops inbox, a relay — wants key events pushed
there without adopting another vendor's chat platform. The ROADMAP frames
the mechanism as: *push operator-actionable events to delivery channels so
the operator can be prompted to unblock work away from the keyboard*.

## Decision

Implement the channel as a shell-only module (`crosstrees-shell/src/webhook.rs`)
over the same notification event log, with these commitments:

1. **Outbound-only in v1.** A resident send loop POSTs each pending
   notification as JSON to the operator-supplied URL (5s tick). The endpoint
   receives events but cannot steer work back — bidirectional steering stays
   on Telegram (ADR 0030) and in the app. An inbound-ack channel is a later
   policy decision, not a gap in this one.
2. **Watermark delivery, same semantics as Telegram.** The persisted
   watermark records the newest notification id POSTed; enabling the channel
   baselines it to the current maximum so history never floods a fresh
   endpoint, and a failed pass retries exactly where it stopped (any non-2xx
   is a failure; the loop backs off 15s).
3. **Payload is event data only.** `{"app": "crosstrees", "event":
   "notification", "id", "kind", "detail", "work_order_id", "run_id",
   "source_kind", "source_id", "important"}`. The `important` flag reuses
   the Telegram channel's kind classification so a receiving endpoint can
   ring or stay silent. No credentials ride in the payload.
4. **Optional shared secret.** When set, it rides as an
   `Authorization: Bearer` header so the endpoint can reject impostors.
   Bearer auth rather than an HMAC signature: no new crypto dependency, and
   the threat being mitigated is impostor POSTs to the endpoint, which a
   shared secret fully covers over TLS.
5. **Strict URL validation at configuration time.** Only `http://`/`https://`
   with a dotted host is accepted, so a typo fails on Save, not on the first
   delivery attempt. A **test** action POSTs a synthetic `event: "test"`
   probe (optionally at an unsaved URL) without touching the watermark.
6. **Degrades quietly.** Delivery failures surface as `last_error` on the
   channel status (shown on the notifications step); the loop never crashes
   and the app is unaffected when no endpoint is configured.

## Consequences

- The notifications step gains a Webhook section: endpoint URL, optional
  secret, save/test/disconnect, and last-delivery-error display.
- `webhook_status` / `webhook_connect` / `webhook_disconnect` /
  `webhook_test` are Tauri commands over thin manager delegations.
- 8 module tests (wiremock-backed): URL validation, secret storage and
  clearing, baseline-then-deliver with watermark advance, important flags,
  non-2xx stall-and-retry, disabled no-ops, bearer header, test probe.
- Email and mobile channels remain backlog; a webhook receiver can bridge
  to either without Crosstrees growing another transport.