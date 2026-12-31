# 30. Telegram notification channel

- **Status:** Accepted (operator directive, 2026-12-30)
- **Date:** 2026-12-30
- **Deciders:** Brad

## Context

Every operator-actionable event is already emitted as a structured
notification event (migration 0009), and the in-app surfaces (bell, docked
right panel, OS notifications via `tauri-plugin-notification`) deliver it —
but only while the operator is at the keyboard. The operator directive:

> Telegram will be the first notification channel implemented. The setup
> involves the user creating a bot and wiring up Crosstrees to receive
> messages from that bot. Crosstrees will be able to send notifications and
> prompt the operator through Telegram. … Hermes Agent has a Telegram
> implementation that we are basing this off of.

The Hermes Agent reference (researched 2026-12) establishes the shape:
operator creates a bot via @BotFather, the app holds a bot token plus an
allow-list of user ids, transport is long polling (outbound-only — no public
endpoint needed, right for a desktop app behind NAT), approvals and questions
arrive as push messages with inline ✅/❌ buttons, progress chatter is silent,
and a plain reply is captured as the answer to the pending question.

## Decision

Implement the channel as a shell-only module (`crosstrees-shell/src/telegram.rs`)
over the existing notification event log, with these commitments:

1. **Transport: long polling.** A resident recv loop calls `getUpdates`
   (timeout 25s) and a resident send loop drains `pending_notifications()`
   every 5s. No webhook mode: a desktop app has no public endpoint, and
   polling keeps the security surface to outbound HTTPS only.
2. **One bound operator.** The first `/start` after the channel is enabled
   binds that chat and user id (the token paste also picks up an already-sent
   `/start`, so the common case is one paste). Once bound, updates from any
   other Telegram account are dropped before processing — a stray `/start`
   can neither rebind the channel nor leak notifications. The trust window is
   bot-creation-to-first-bind, bounded by the operator's knowledge of the bot
   username (the same model Hermes uses with its allow-list env).
3. **Important mode.** Command approvals, review gates, design reviews,
   clarification questions and plan approvals ring the device; every other
   kind arrives with `disable_notification` so progress chatter never nags.
4. **Decisions route through the shared decision functions.** Button presses
   and commands (`/approve`, `/deny`, `/answer`, `/steer`) call the same
   store-level free functions the Tauri commands use
   (`decide_command_approval`, `answer_clarification_question`,
   `decide_review_gate`, `approve_plan_decision`, `orchestrator_directive`),
   so a decision from a chat bubble is validated, state-machine-checked and
   audited identically to one taken in the app. Decided messages are edited
   in place (buttons vanish; a stale press toasts an error).
5. **Delivery is watermark-based.** A persisted watermark records the newest
   notification id sent; enabling the channel baselines it to the current
   maximum so history never floods a fresh chat, and a failed pass retries
   exactly where it stopped. Sends are spaced ~1.1s (Telegram's per-chat
   guidance).
6. **Plain-text capture.** With exactly one open clarification question, a
   plain message answers it (Hermes capture-next-message); with none or
   several, the message is treated as a steering directive to the
   orchestrator (noted in `/help`, since steering runs a full coordinator
   turn and blocks that poll cycle).

## Consequences

- The channel is optional and disposable: `disconnect` clears every trace
  (token, binding, offset, watermark); re-enabling starts fresh.
- No new crates: reqwest (with the mandatory ring provider init) and the
  existing store/settings table carry the whole channel; state lives in six
  `telegram_*` settings keys.
- Steering latency is inherent (one orchestrator turn per directive) and
  accepted for a single-operator channel; a multi-operator or non-blocking
  variant would need a task queue, which this deliberately does not add.
- Other channels (email, webhooks, mobile companion) would follow the same
  pattern: consume the notification log, render, and route decisions through
  the shared decision functions.