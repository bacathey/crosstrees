//! The Telegram notification channel (ADR 0030).
//!
//! Telegram is the first delivery channel for the structured notification
//! event log: key events (command approvals, review gates, clarification
//! questions, plan approvals) are pushed to the bound operator's chat, and
//! the operator can steer and unblock work by replying. Transport is long
//! polling (`getUpdates`) — outbound-only, so a desktop app behind NAT needs
//! no public endpoint (the Hermes Agent precedent).
//!
//! Security model: exactly one operator is bound (the first `/start` after
//! the channel is enabled); once bound, updates from any other Telegram
//! account are dropped before they are processed, so a stray `/start` can
//! neither rebind the channel nor leak notifications.
//!
//! Decisions taken from the chat route through the same store-level free
//! functions the Tauri commands use (`manager::decide_command_approval`,
//! `manager::answer_clarification_question`, `manager::decide_review_gate`,
//! `manager::approve_plan_decision`, `manager::orchestrator_directive`), so a
//! decision from a chat bubble is validated and audited identically to one
//! taken in the app.

use crosstrees_store::control_plane::{BlockerRow, NotificationRow};
use crosstrees_store::Store;
use serde_json::{json, Value};
use std::time::Duration;

/// Settings keys (the `settings` table). Empty string means unset.
pub const TOKEN_KEY: &str = "telegram_bot_token";
pub const CHAT_KEY: &str = "telegram_chat_id";
pub const USER_KEY: &str = "telegram_user_id";
pub const ENABLED_KEY: &str = "telegram_enabled";
pub const OFFSET_KEY: &str = "telegram_offset";
pub const WATERMARK_KEY: &str = "telegram_watermark";

/// The real Telegram API base; tests point the loops at a wiremock URI.
pub const TG_API: &str = "https://api.telegram.org";

/// Send-loop tick: how often the channel checks for new notifications.
pub const TG_SEND_TICK_SECS: u64 = 5;
/// Telegram allows roughly one message per second per chat.
pub const TG_SEND_SPACING_MS: u64 = 1100;
/// Long-poll hold time for `getUpdates` (Telegram caps at 50; 25 keeps the
/// loop responsive to disconnects while staying cheap).
pub const TG_POLL_TIMEOUT_SECS: u64 = 25;
/// Backoff after a failed poll cycle.
pub const TG_RECV_BACKOFF_SECS: u64 = 5;
/// Backoff after a failed send batch.
pub const TG_SEND_BACKOFF_SECS: u64 = 15;
/// Telegram's hard message-length cap is 4096; clip below it.
const TG_MAX_MESSAGE: usize = 3900;

/// The channel's state, as the UI sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct TelegramStatus {
    /// The operator turned the channel on.
    pub enabled: bool,
    /// A bot token is stored.
    pub configured: bool,
    /// An operator chat is bound (notifications flow, replies are trusted).
    pub bound: bool,
    /// The bot's `@username`, when the token checks out against `getMe`.
    pub bot_username: Option<String>,
    /// The bound chat id (shown for reference; `None` until bound).
    pub chat_id: Option<String>,
    /// The last `getMe` failure, when the stored token no longer validates.
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Settings readers (empty string == unset)
// ---------------------------------------------------------------------------

async fn read_setting(store: &Store, key: &str) -> Option<String> {
    match store.get_setting(key).await {
        Ok(Some(v)) if !v.is_empty() => Some(v),
        _ => None,
    }
}

async fn read_enabled(store: &Store) -> bool {
    read_setting(store, ENABLED_KEY).await.as_deref() == Some("1")
}

async fn read_offset(store: &Store) -> Option<i64> {
    read_setting(store, OFFSET_KEY)
        .await
        .and_then(|s| s.parse().ok())
}

fn fmt<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// The Telegram Bot API client
// ---------------------------------------------------------------------------

struct TgClient {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl TgClient {
    fn new(token: &str, base: &str) -> Self {
        // reqwest is built rustls-without-provider; the ring provider must be
        // installed before any client is constructed (repo-wide rule).
        crosstrees_harness::tls::ensure_ring_provider();
        Self {
            http: reqwest::Client::new(),
            base: base.trim_end_matches('/').to_string(),
            token: token.to_string(),
        }
    }

    fn url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.base, self.token, method)
    }

    /// One Bot API call. Every method is a POST with a JSON body.
    async fn call(&self, method: &str, body: &Value) -> Result<Value, String> {
        let resp = self
            .http
            .post(self.url(method))
            .json(body)
            .send()
            .await
            .map_err(|e| format!("{method}: {e}"))?;
        let v: Value = resp
            .json()
            .await
            .map_err(|e| format!("{method}: bad response: {e}"))?;
        if v.get("ok").and_then(Value::as_bool) != Some(true) {
            let desc = v
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            return Err(format!("{method}: {desc}"));
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn get_me(&self) -> Result<Value, String> {
        self.call("getMe", &json!({})).await
    }

    async fn get_updates(&self, offset: i64, timeout_secs: u64) -> Result<Vec<Value>, String> {
        let v = self
            .call(
                "getUpdates",
                &json!({"offset": offset, "timeout": timeout_secs}),
            )
            .await?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    async fn send_message(
        &self,
        chat_id: &str,
        text: &str,
        keyboard: Option<&InlineKeyboard>,
        silent: bool,
    ) -> Result<Value, String> {
        let mut body = json!({
            "chat_id": chat_id,
            "text": text,
            "parse_mode": "HTML",
            "disable_notification": silent,
        });
        if let Some(kb) = keyboard {
            body["reply_markup"] =
                serde_json::to_value(kb).map_err(|e| format!("sendMessage: keyboard: {e}"))?;
        }
        self.call("sendMessage", &body).await
    }

    async fn answer_callback(&self, callback_id: &str, text: &str) -> Result<Value, String> {
        self.call(
            "answerCallbackQuery",
            &json!({"callback_query_id": callback_id, "text": text}),
        )
        .await
    }

    /// Replace a message in place (also drops its inline keyboard, so a
    /// decided button row cannot be pressed twice).
    async fn edit_message(
        &self,
        chat_id: &str,
        message_id: i64,
        text: &str,
    ) -> Result<Value, String> {
        self.call(
            "editMessageText",
            &json!({
                "chat_id": chat_id,
                "message_id": message_id,
                "text": text,
                "parse_mode": "HTML",
            }),
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// Inline keyboards
// ---------------------------------------------------------------------------

#[derive(serde::Serialize)]
struct InlineButton {
    text: String,
    callback_data: String,
}

#[derive(serde::Serialize)]
struct InlineKeyboard {
    inline_keyboard: Vec<Vec<InlineButton>>,
}

fn button(text: &str, callback_data: &str) -> InlineButton {
    InlineButton {
        text: text.to_string(),
        callback_data: callback_data.to_string(),
    }
}

/// The action buttons for a notification, when it is decidable by tap.
/// Callback data is capped at 64 bytes by Telegram; these are far below.
fn notification_keyboard(n: &NotificationRow) -> Option<InlineKeyboard> {
    match n.kind.as_str() {
        "command_approval" => Some(InlineKeyboard {
            inline_keyboard: vec![vec![
                button("✅ Approve", &format!("ct:appr:{}:1", n.source_id)),
                button("❌ Deny", &format!("ct:appr:{}:0", n.source_id)),
            ]],
        }),
        "review_gate" | "design_review" => Some(InlineKeyboard {
            inline_keyboard: vec![vec![
                button("✅ Approve", &format!("ct:gate:{}:1", n.source_id)),
                button(
                    "🔁 Changes requested",
                    &format!("ct:gate:{}:0", n.source_id),
                ),
            ]],
        }),
        "plan_approval" => Some(InlineKeyboard {
            inline_keyboard: vec![vec![button(
                "✅ Approve plan",
                &format!("ct:plan:{}", n.source_id),
            )]],
        }),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Kinds that ring the operator's device; everything else arrives silently
/// (the Hermes "important mode": approvals, questions and gates ring;
/// progress chatter does not).
pub(crate) fn is_important(kind: &str) -> bool {
    matches!(
        kind,
        "command_approval" | "review_gate" | "design_review" | "clarification" | "plan_approval"
    )
}

fn notification_header(kind: &str) -> (&'static str, String) {
    match kind {
        "command_approval" => ("⚠️", "Command approval required".to_string()),
        "review_gate" => ("🔍", "Review gate".to_string()),
        "design_review" => ("🏗️", "Design review".to_string()),
        "clarification" => ("❓", "Clarification question".to_string()),
        "plan_approval" => ("📋", "Plan approval".to_string()),
        "resource_wait" => ("⏳", "Resource wait".to_string()),
        "dangerous_command" => ("☠️", "Dangerous command blocked".to_string()),
        "policy_firewall" => ("🛡️", "Policy firewall".to_string()),
        other => ("🔔", other.to_string()),
    }
}

fn notification_text(n: &NotificationRow) -> String {
    let (icon, label) = notification_header(&n.kind);
    let mut text = format!("{icon} <b>{}</b>\n{}", esc(&label), esc(&n.detail));
    match n.kind.as_str() {
        "command_approval" => text.push_str(&format!(
            "\n\napproval #{} — reply /approve {} or /deny {}",
            n.source_id, n.source_id, n.source_id
        )),
        "clarification" => {
            text.push_str("\n\nReply in this chat with your answer (or /answer <text>).")
        }
        "review_gate" | "design_review" | "plan_approval" => {
            text.push_str("\n\nTap a button to decide.")
        }
        _ => {}
    }
    clip(&text, TG_MAX_MESSAGE)
}

// ---------------------------------------------------------------------------
// Status / connect / disconnect (the UI surface)
// ---------------------------------------------------------------------------

/// The channel's current state. `getMe` is checked live so a revoked token
/// surfaces as `error` instead of silently failing sends.
pub async fn status(store: &Store) -> Result<TelegramStatus, String> {
    status_with(store, TG_API).await
}

pub(crate) async fn status_with(store: &Store, base: &str) -> Result<TelegramStatus, String> {
    let token = read_setting(store, TOKEN_KEY).await;
    let chat = read_setting(store, CHAT_KEY).await;
    let user = read_setting(store, USER_KEY).await;
    let mut st = TelegramStatus {
        enabled: read_enabled(store).await,
        configured: token.is_some(),
        bound: chat.is_some() && user.is_some(),
        bot_username: None,
        chat_id: chat,
        error: None,
    };
    if let Some(t) = token {
        let client = TgClient::new(&t, base);
        match client.get_me().await {
            Ok(me) => {
                st.bot_username = me.get("username").and_then(Value::as_str).map(String::from)
            }
            Err(e) => st.error = Some(e),
        }
    }
    Ok(st)
}

/// Validate a bot token, persist it, enable the channel, and — when the
/// operator has already sent `/start` to the bot — bind their chat from the
/// pending update so binding is one paste in the common case.
pub async fn connect(store: &Store, token: &str) -> Result<TelegramStatus, String> {
    connect_with(store, token, TG_API).await
}

pub(crate) async fn connect_with(
    store: &Store,
    token: &str,
    base: &str,
) -> Result<TelegramStatus, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("bot token is empty".into());
    }
    let client = TgClient::new(token, base);
    let me = client
        .get_me()
        .await
        .map_err(|e| format!("token rejected — {e}"))?;
    let username = me.get("username").and_then(Value::as_str).map(String::from);

    store.set_setting(TOKEN_KEY, token).await.map_err(fmt)?;
    store.set_setting(ENABLED_KEY, "1").await.map_err(fmt)?;
    // Baseline the watermark: events that piled up before the channel existed
    // must not flood the first messages (same precedent as the OS
    // notifications baseline).
    if store
        .get_setting(WATERMARK_KEY)
        .await
        .map_err(fmt)?
        .is_none()
    {
        let max = store
            .pending_notifications()
            .await
            .map_err(fmt)?
            .iter()
            .map(|n| n.id)
            .max()
            .unwrap_or(0);
        store
            .set_setting(WATERMARK_KEY, &max.to_string())
            .await
            .map_err(fmt)?;
    }

    // If the operator already messaged the bot, bind from the pending update.
    // The whole batch is acknowledged (offset advanced) so the recv loop does
    // not reprocess it; the newest message wins the binding.
    let updates = client.get_updates(0, 0).await.unwrap_or_default();
    let mut bound = false;
    let mut max_update = 0i64;
    for u in updates.iter() {
        let uid = u.get("update_id").and_then(Value::as_i64).unwrap_or(0);
        max_update = max_update.max(uid);
        if bound {
            continue;
        }
        if let Some(m) = u.get("message") {
            let (Some(chat), Some(user)) = (
                m.pointer("/chat/id").and_then(Value::as_i64),
                m.pointer("/from/id").and_then(Value::as_i64),
            ) else {
                continue;
            };
            let _ = store.set_setting(CHAT_KEY, &chat.to_string()).await;
            let _ = store.set_setting(USER_KEY, &user.to_string()).await;
            let _ = client
                .send_message(
                    &chat.to_string(),
                    "✅ <b>Crosstrees connected.</b> Key project events will arrive here, and \
                     you can steer or unblock work by replying. Send /help for commands.",
                    None,
                    false,
                )
                .await;
            bound = true;
        }
    }
    if max_update > 0 {
        let _ = store
            .set_setting(OFFSET_KEY, &(max_update + 1).to_string())
            .await;
    }

    let _ = store
        .append_audit(
            "operator",
            "telegram_connected",
            &json!({"bot_username": username, "bound": bound}),
        )
        .await;
    status_with(store, base).await
}

/// Disable the channel and clear every trace of it (token, binding, offset,
/// watermark). Reconnecting starts fresh.
pub async fn disconnect(store: &Store) -> Result<(), String> {
    for key in [
        TOKEN_KEY,
        CHAT_KEY,
        USER_KEY,
        ENABLED_KEY,
        OFFSET_KEY,
        WATERMARK_KEY,
    ] {
        store.set_setting(key, "").await.map_err(fmt)?;
    }
    store
        .append_audit("operator", "telegram_disconnected", &json!({}))
        .await
        .map_err(fmt)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Send side: notification log → chat
// ---------------------------------------------------------------------------

/// One delivery pass: send every pending notification past the watermark,
/// oldest first, advancing the watermark per successful send so a failed pass
/// retries exactly where it stopped. Returns the number sent.
pub(crate) async fn send_once_with(store: &Store, base: &str) -> Result<usize, String> {
    if !read_enabled(store).await {
        return Ok(0);
    }
    let Some(token) = read_setting(store, TOKEN_KEY).await else {
        return Ok(0);
    };
    let Some(chat) = read_setting(store, CHAT_KEY).await else {
        return Ok(0);
    };
    let client = TgClient::new(&token, base);
    let pending = store.pending_notifications().await.map_err(fmt)?;
    let water: i64 = match read_setting(store, WATERMARK_KEY).await {
        Some(s) => s
            .parse()
            .map_err(|_| format!("bad watermark value {s:?}"))?,
        None => {
            // No watermark yet: baseline to the newest pending id rather than
            // replaying history.
            let max = pending.iter().map(|n| n.id).max().unwrap_or(0);
            store
                .set_setting(WATERMARK_KEY, &max.to_string())
                .await
                .map_err(fmt)?;
            return Ok(0);
        }
    };
    let mut sent = 0;
    for n in pending.iter().filter(|n| n.id > water) {
        client
            .send_message(
                &chat,
                &notification_text(n),
                notification_keyboard(n).as_ref(),
                !is_important(&n.kind),
            )
            .await
            .map_err(fmt)?;
        store
            .set_setting(WATERMARK_KEY, &n.id.to_string())
            .await
            .map_err(fmt)?;
        sent += 1;
        // Roughly one message per second per chat (Telegram's rate guidance).
        tokio::time::sleep(Duration::from_millis(TG_SEND_SPACING_MS)).await;
    }
    Ok(sent)
}

/// The resident send loop: one pass per tick, backing off after failures.
pub async fn send_loop(store: Store) {
    send_loop_with(store, TG_API).await;
}

pub(crate) async fn send_loop_with(store: Store, base: &str) {
    let mut backoff = 0u64;
    loop {
        let wait = if backoff > 0 {
            backoff
        } else {
            TG_SEND_TICK_SECS
        };
        tokio::time::sleep(Duration::from_secs(wait)).await;
        backoff = 0;
        match send_once_with(&store, base).await {
            Ok(_) => {}
            Err(_) => backoff = TG_SEND_BACKOFF_SECS,
        }
    }
}

// ---------------------------------------------------------------------------
// Receive side: chat → decisions
// ---------------------------------------------------------------------------

/// One poll cycle: fetch updates past the offset, drop anything from an
/// account other than the bound operator, dispatch messages and callback
/// queries, persist the offset. Returns the number of updates dispatched.
pub(crate) async fn recv_once_with(
    store: &Store,
    base: &str,
    timeout_secs: u64,
) -> Result<usize, String> {
    if !read_enabled(store).await {
        return Ok(0);
    }
    let Some(token) = read_setting(store, TOKEN_KEY).await else {
        return Ok(0);
    };
    let client = TgClient::new(&token, base);
    let offset = read_offset(store).await.unwrap_or(0);
    let updates = client.get_updates(offset, timeout_secs).await?;
    let allowed = read_setting(store, USER_KEY)
        .await
        .and_then(|s| s.parse::<i64>().ok());
    let mut new_offset = offset;
    let mut processed = 0;
    for u in &updates {
        let uid = u.get("update_id").and_then(Value::as_i64).unwrap_or(0);
        // The offset always advances — even past updates we refuse — so a
        // stranger's message cannot pin the loop.
        if uid >= new_offset {
            new_offset = uid + 1;
        }
        // Security: once an operator is bound, ignore everyone else.
        if let Some(a) = allowed {
            let from = u
                .pointer("/message/from/id")
                .or_else(|| u.pointer("/callback_query/from/id"))
                .and_then(Value::as_i64);
            if from != Some(a) {
                continue;
            }
        }
        if let Some(m) = u.get("message") {
            handle_message(store, &client, m).await;
            processed += 1;
        }
        if let Some(cq) = u.get("callback_query") {
            handle_callback(store, &client, cq).await;
            processed += 1;
        }
    }
    if new_offset != offset {
        store
            .set_setting(OFFSET_KEY, &new_offset.to_string())
            .await
            .map_err(fmt)?;
    }
    Ok(processed)
}

/// The resident receive loop: long-poll `getUpdates`, backing off after
/// failures. Idle while the channel is off, so disconnect takes effect at once.
pub async fn recv_loop(store: Store) {
    recv_loop_with(store, TG_API).await;
}

pub(crate) async fn recv_loop_with(store: Store, base: &str) {
    let mut backoff = 0u64;
    loop {
        let configured =
            read_enabled(&store).await && read_setting(&store, TOKEN_KEY).await.is_some();
        if !configured {
            backoff = 0;
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }
        match recv_once_with(&store, base, TG_POLL_TIMEOUT_SECS).await {
            Ok(_) => backoff = 0,
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(
                    (TG_RECV_BACKOFF_SECS * (backoff + 1)).min(60),
                ))
                .await;
                backoff += 1;
            }
        }
    }
}

/// Open clarification blockers (the questions a plain reply could answer).
async fn open_clarifications(store: &Store) -> Vec<BlockerRow> {
    store
        .list_open_blockers()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|b| b.kind == "clarification" && !b.resolved)
        .collect()
}

async fn send_note(client: &TgClient, chat_id: &str, text: &str) {
    let _ = client
        .send_message(chat_id, &clip(text, TG_MAX_MESSAGE), None, false)
        .await;
}

async fn steer(store: &Store, client: &TgClient, chat_id: &str, text: &str) {
    if text.trim().is_empty() {
        let _ = send_note(client, chat_id, "Steer with: /steer <directive>").await;
        return;
    }
    // The full orchestrator loop runs here; steering blocks this poll cycle
    // (acceptable for a single operator — noted in /help).
    match crate::manager::orchestrator_directive(
        store,
        text,
        crosstrees_agents_native::SetupPhase::Steer,
    )
    .await
    {
        Ok(answer) => {
            let _ = client
                .send_message(
                    chat_id,
                    &format!("🤖 <b>Coordinator</b>\n{}", esc(&clip(&answer, 3500))),
                    None,
                    false,
                )
                .await;
        }
        Err(e) => {
            let _ = send_note(client, chat_id, &format!("⚠️ {e}")).await;
        }
    }
}

async fn handle_start(store: &Store, client: &TgClient, chat_id: &str, msg: &Value) {
    let bound_user: Option<i64> = read_setting(store, USER_KEY)
        .await
        .and_then(|s| s.parse().ok());
    let from = msg.pointer("/from/id").and_then(Value::as_i64);
    match bound_user {
        Some(u) => {
            // Bound already: confirm to the operator, say nothing to anyone else.
            if Some(u) == from {
                let _ = client
                    .send_message(
                        chat_id,
                        "This bot is already bound to you. Send /help for commands.",
                        None,
                        true,
                    )
                    .await;
            }
        }
        None => {
            if let Some(u) = from {
                let _ = store.set_setting(USER_KEY, &u.to_string()).await;
            }
            let _ = store.set_setting(CHAT_KEY, chat_id).await;
            let _ = store
                .append_audit(
                    "operator",
                    "telegram_bound",
                    &json!({"chat_id": chat_id, "user_id": from}),
                )
                .await;
            let _ = client
                .send_message(
                    chat_id,
                    "✅ <b>Crosstrees connected.</b> Key project events will arrive here, and \
                     you can steer or unblock work by replying. Send /help for commands.",
                    None,
                    false,
                )
                .await;
        }
    }
}

fn help_text() -> String {
    "🤖 <b>Crosstrees commands</b>\n\
     /status — project status at a glance\n\
     /answer &lt;text&gt; — answer the open clarification question\n\
     /answer &lt;id&gt; &lt;text&gt; — answer a specific question\n\
     /steer &lt;text&gt; — send a directive to the coordinator\n\
     /approve &lt;id&gt; · /deny &lt;id&gt; — decide a command approval\n\n\
     A plain message answers the single open question, or steers the \
     coordinator. Note: steering runs a full coordinator turn, so replies \
     can take a while."
        .to_string()
}

async fn status_text(store: &Store) -> String {
    let pending = store.pending_notifications().await.unwrap_or_default();
    let open = store.list_open_blockers().await.unwrap_or_default();
    let mut out = format!(
        "📊 <b>Crosstrees status</b>\nPending notifications: {}\nOpen blockers: {}",
        pending.len(),
        open.len()
    );
    for b in open.iter().take(3) {
        out.push_str(&format!(
            "\n• {} {}",
            esc(&b.kind),
            esc(&clip(&b.detail, 120))
        ));
    }
    if open.len() > 3 {
        out.push_str(&format!("\n… and {} more", open.len() - 3));
    }
    out
}

async fn handle_answer(store: &Store, client: &TgClient, chat_id: &str, rest: &str) {
    let rest = rest.trim();
    if rest.is_empty() {
        let _ = send_note(
            client,
            chat_id,
            "Answer with: /answer <text> (or /answer <id> <text> for a specific question).",
        )
        .await;
        return;
    }
    // `/answer <id> <text>` when the first token is a number; otherwise the
    // bare form routes to the single open clarification.
    let (blocker_id, answer) = match rest.split_once(char::is_whitespace) {
        Some((first, remainder))
            if !remainder.trim().is_empty() && first.parse::<i64>().is_ok() =>
        {
            (first.parse::<i64>().unwrap(), remainder.trim())
        }
        _ => match open_clarifications(store).await.as_slice() {
            [only] => (only.id, rest),
            [] => {
                let _ =
                    send_note(client, chat_id, "No open clarification question right now.").await;
                return;
            }
            many => {
                let ids: Vec<String> = many.iter().map(|b| b.id.to_string()).collect();
                let _ = send_note(
                    client,
                    chat_id,
                    &format!(
                        "Several questions are open ({}). Use /answer <id> <text>.",
                        ids.join(", ")
                    ),
                )
                .await;
                return;
            }
        },
    };
    match crate::manager::answer_clarification_question(store, blocker_id, answer).await {
        Ok(()) => {
            let _ = send_note(client, chat_id, "✅ Answer recorded — thank you.").await;
        }
        Err(e) => {
            let _ = send_note(client, chat_id, &format!("⚠️ {e}")).await;
        }
    }
}

async fn handle_approve(
    store: &Store,
    client: &TgClient,
    chat_id: &str,
    rest: &str,
    approve: bool,
) {
    let Ok(id) = rest.trim().parse::<i64>() else {
        let word = if approve { "approve" } else { "deny" };
        let _ = send_note(client, chat_id, &format!("Usage: /{word} <approval id>")).await;
        return;
    };
    match crate::manager::decide_command_approval(store, id, approve).await {
        Ok(()) => {
            let word = if approve { "approved" } else { "denied" };
            let _ = send_note(client, chat_id, &format!("✅ Command {word}.")).await;
        }
        Err(e) => {
            let _ = send_note(client, chat_id, &format!("⚠️ {e}")).await;
        }
    }
}

async fn handle_message(store: &Store, client: &TgClient, msg: &Value) {
    let Some(chat) = msg.pointer("/chat/id").and_then(Value::as_i64) else {
        return;
    };
    let chat_s = chat.to_string();
    let text = msg
        .pointer("/text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if text.is_empty() {
        return;
    }
    let (cmd, rest) = match text.strip_prefix('/') {
        Some(stripped) => {
            let mut it = stripped.splitn(2, char::is_whitespace);
            (
                it.next().unwrap_or("").to_lowercase(),
                it.next().unwrap_or("").trim().to_string(),
            )
        }
        None => (String::new(), String::new()),
    };
    match cmd.as_str() {
        "start" => handle_start(store, client, &chat_s, msg).await,
        "help" => {
            let _ = client.send_message(&chat_s, &help_text(), None, true).await;
        }
        "status" => {
            let _ = client
                .send_message(&chat_s, &status_text(store).await, None, true)
                .await;
        }
        "answer" => handle_answer(store, client, &chat_s, &rest).await,
        "approve" => handle_approve(store, client, &chat_s, &rest, true).await,
        "deny" => handle_approve(store, client, &chat_s, &rest, false).await,
        "steer" => steer(store, client, &chat_s, &rest).await,
        "" => plain_text(store, client, &chat_s, text).await,
        other => {
            let _ = client
                .send_message(
                    &chat_s,
                    &format!("Unknown command /{other}. Send /help for the command list."),
                    None,
                    true,
                )
                .await;
        }
    }
}

/// A plain (non-command) message: answer the single open clarification if
/// there is exactly one (the Hermes capture-next-message behavior), otherwise
/// treat it as a steering directive.
async fn plain_text(store: &Store, client: &TgClient, chat_id: &str, text: &str) {
    let open = open_clarifications(store).await;
    match open.as_slice() {
        [only] => match crate::manager::answer_clarification_question(store, only.id, text).await {
            Ok(()) => {
                let _ = send_note(client, chat_id, "✅ Answer recorded — thank you.").await;
            }
            Err(e) => {
                let _ = send_note(client, chat_id, &format!("⚠️ {e}")).await;
            }
        },
        _ => {
            if open.len() > 1 {
                let ids: Vec<String> = open.iter().map(|b| b.id.to_string()).collect();
                let _ = client
                    .send_message(
                        chat_id,
                        &format!(
                            "Several questions are open ({}). Use /answer <id> <text> to pick \
                             one — treating your message as a steering directive…",
                            ids.join(", ")
                        ),
                        None,
                        true,
                    )
                    .await;
            }
            steer(store, client, chat_id, text).await;
        }
    }
}

/// Map callback data to a shared decision function (the same ones the Tauri
/// commands use), returning the toast/record line on success.
async fn route_callback(store: &Store, data: &str) -> Result<String, String> {
    let parts: Vec<&str> = data.split(':').collect();
    match parts.as_slice() {
        ["ct", "appr", id, flag] => match (id.parse::<i64>(), flag.parse::<i64>()) {
            (Ok(n), Ok(f)) => {
                crate::manager::decide_command_approval(store, n, f == 1).await?;
                Ok(if f == 1 {
                    "✅ Command approved.".to_string()
                } else {
                    "❌ Command denied.".to_string()
                })
            }
            _ => Err("bad approval id".to_string()),
        },
        ["ct", "gate", id, flag] => match (id.parse::<i64>(), flag.parse::<i64>()) {
            (Ok(n), Ok(f)) => {
                crate::manager::decide_review_gate(store, n, f == 1, Some("decided via Telegram"))
                    .await?;
                Ok(if f == 1 {
                    "✅ Review gate approved.".to_string()
                } else {
                    "🔁 Changes requested.".to_string()
                })
            }
            _ => Err("bad gate id".to_string()),
        },
        ["ct", "plan", id] => match id.parse::<i64>() {
            Ok(n) => {
                crate::manager::approve_plan_decision(store, n).await?;
                Ok("✅ Plan approved.".to_string())
            }
            Err(_) => Err("bad plan id".to_string()),
        },
        _ => Err("unknown action".to_string()),
    }
}

/// Handle an inline-button press: route to the shared decision functions,
/// toast the outcome, and edit the message in place so the decision is
/// recorded and the buttons disappear.
async fn handle_callback(store: &Store, client: &TgClient, cq: &Value) {
    let Some(data) = cq.pointer("/data").and_then(Value::as_str) else {
        return;
    };
    let cb_id = cq.pointer("/id").and_then(Value::as_str).unwrap_or("");
    let chat = cq
        .pointer("/message/chat/id")
        .and_then(Value::as_i64)
        .map(|v| v.to_string());
    let message_id = cq
        .pointer("/message/message_id")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let original = cq
        .pointer("/message/text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let result = route_callback(store, data).await;
    match result {
        Ok(line) => {
            let _ = client.answer_callback(cb_id, &line).await;
            if let Some(chat_s) = chat {
                let _ = client
                    .edit_message(&chat_s, message_id, &format!("{original}\n\n{line}"))
                    .await;
            }
        }
        // A stale button (already decided in the app, say) toasts the error;
        // the message is left alone.
        Err(e) => {
            let _ = client.answer_callback(cb_id, &format!("⚠️ {e}")).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn ok(result: Value) -> Value {
        json!({"ok": true, "result": result})
    }

    #[tokio::test]
    async fn connect_validates_token_and_binds_pending_start() {
        let server = MockServer::start().await;
        let token = "123:abc";
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getMe")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(ok(json!({"id": 1, "username": "ctest_bot"}))),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getUpdates")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!([
                {"update_id": 7, "message": {"message_id": 1, "from": {"id": 42},
                 "chat": {"id": -100}, "text": "/start"}}
            ]))))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 2}))))
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        let st = connect_with(&store, token, &server.uri()).await.unwrap();
        assert!(st.configured && st.bound && st.enabled, "{st:?}");
        assert_eq!(st.bot_username.as_deref(), Some("ctest_bot"));
        assert_eq!(st.chat_id.as_deref(), Some("-100"));
        assert_eq!(
            store.get_setting(USER_KEY).await.unwrap().as_deref(),
            Some("42")
        );
    }

    #[tokio::test]
    async fn connect_rejects_bad_token() {
        let server = MockServer::start().await;
        let token = "bad";
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getMe")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"ok": false, "description": "Unauthorized"})),
            )
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        let err = connect_with(&store, token, &server.uri())
            .await
            .unwrap_err();
        assert!(err.contains("token rejected"), "{err}");
        assert!(store.get_setting(TOKEN_KEY).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn send_once_pushes_with_keyboard_and_advances_watermark() {
        let server = MockServer::start().await;
        let token = "123:abc";
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 2}))))
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("tg-test").await.unwrap();
        let wo = store.create_work_order(project.id, "task").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();
        let approval_id = store
            .record_command_approval(run.id, project.id, &["rm".into(), "-rf".into()], "/tmp")
            .await
            .unwrap();
        let n = store
            .record_notification(
                "command_approval",
                "rm -rf build",
                Some(wo.id),
                Some(run.id),
                "command_approval",
                approval_id,
            )
            .await
            .unwrap();
        store.set_setting(TOKEN_KEY, token).await.unwrap();
        store.set_setting(CHAT_KEY, "-100").await.unwrap();
        store.set_setting(ENABLED_KEY, "1").await.unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();

        let sent = send_once_with(&store, &server.uri()).await.unwrap();
        assert_eq!(sent, 1);
        let want = n.id.to_string();
        assert_eq!(
            store.get_setting(WATERMARK_KEY).await.unwrap().as_deref(),
            Some(want.as_str())
        );
        // A second pass has nothing new.
        assert_eq!(send_once_with(&store, &server.uri()).await.unwrap(), 0);

        let reqs = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
        let markup = body["reply_markup"].to_string();
        assert!(
            markup.contains(&format!("ct:appr:{approval_id}:1")),
            "{markup}"
        );
        assert!(
            markup.contains(&format!("ct:appr:{approval_id}:0")),
            "{markup}"
        );
        assert_eq!(body["disable_notification"], json!(false));
    }

    #[tokio::test]
    async fn send_once_is_silent_for_unimportant_kinds() {
        let server = MockServer::start().await;
        let token = "123:abc";
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 2}))))
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        store
            .record_notification(
                "resource_wait",
                "waiting on a GPU slot",
                None,
                None,
                "checkpoint",
                9,
            )
            .await
            .unwrap();
        store.set_setting(TOKEN_KEY, token).await.unwrap();
        store.set_setting(CHAT_KEY, "-100").await.unwrap();
        store.set_setting(ENABLED_KEY, "1").await.unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();

        assert_eq!(send_once_with(&store, &server.uri()).await.unwrap(), 1);
        let reqs = server.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&reqs[0].body).unwrap();
        assert_eq!(body["disable_notification"], json!(true));
        assert!(body.get("reply_markup").is_none());
    }

    async fn seed_channel(store: &Store) -> i64 {
        let token = "123:abc";
        let project = store.create_active_project("tg").await.unwrap();
        let wo = store.create_work_order(project.id, "task").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();
        let approval_id = store
            .record_command_approval(run.id, project.id, &["echo".into(), "hi".into()], "/tmp")
            .await
            .unwrap();
        store
            .record_notification(
                "command_approval",
                "echo hi",
                Some(wo.id),
                Some(run.id),
                "command_approval",
                approval_id,
            )
            .await
            .unwrap();
        store.set_setting(TOKEN_KEY, token).await.unwrap();
        store.set_setting(CHAT_KEY, "-100").await.unwrap();
        store.set_setting(USER_KEY, "42").await.unwrap();
        store.set_setting(ENABLED_KEY, "1").await.unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        approval_id
    }

    #[tokio::test]
    async fn recv_once_callback_approves_via_shared_decision_path() {
        let server = MockServer::start().await;
        let token = "123:abc";
        let store = Store::open_in_memory().await.unwrap();
        let approval_id = seed_channel(&store).await;

        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getUpdates")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!([
                {"update_id": 3, "callback_query": {
                    "id": "cb1",
                    "from": {"id": 42},
                    "data": format!("ct:appr:{approval_id}:1"),
                    "message": {"message_id": 9, "chat": {"id": -100},
                     "text": "⚠️ Command approval required"}
                }}
            ]))))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/answerCallbackQuery")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!(true))))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/editMessageText")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 9}))))
            .mount(&server)
            .await;

        let processed = recv_once_with(&store, &server.uri(), 0).await.unwrap();
        assert_eq!(processed, 1);
        assert_eq!(
            store
                .command_approval_status(approval_id)
                .await
                .unwrap()
                .as_deref(),
            Some("approved")
        );
        // The notification is acknowledged by the shared decision path.
        assert!(store.pending_notifications().await.unwrap().is_empty());
        // Offset advanced past the update.
        assert_eq!(
            store.get_setting(OFFSET_KEY).await.unwrap().as_deref(),
            Some("4")
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|a| a.kind == "command_approved"));
    }

    #[tokio::test]
    async fn recv_once_ignores_unauthorized_account() {
        let server = MockServer::start().await;
        let token = "123:abc";
        let store = Store::open_in_memory().await.unwrap();
        let approval_id = seed_channel(&store).await;

        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getUpdates")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!([
                {"update_id": 3, "callback_query": {
                    "id": "cb1",
                    "from": {"id": 999},
                    "data": format!("ct:appr:{approval_id}:1"),
                    "message": {"message_id": 9, "chat": {"id": -100}, "text": "x"}
                }}
            ]))))
            .mount(&server)
            .await;

        let processed = recv_once_with(&store, &server.uri(), 0).await.unwrap();
        assert_eq!(processed, 0);
        assert_eq!(
            store
                .command_approval_status(approval_id)
                .await
                .unwrap()
                .as_deref(),
            Some("pending")
        );
        // The offset still advances past the refused update.
        assert_eq!(
            store.get_setting(OFFSET_KEY).await.unwrap().as_deref(),
            Some("4")
        );
    }

    #[tokio::test]
    async fn recv_once_start_binds_when_unbound() {
        let server = MockServer::start().await;
        let token = "123:abc";
        let store = Store::open_in_memory().await.unwrap();
        store.set_setting(TOKEN_KEY, token).await.unwrap();
        store.set_setting(ENABLED_KEY, "1").await.unwrap();

        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getUpdates")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!([
                {"update_id": 1, "message": {"message_id": 1, "from": {"id": 77},
                 "chat": {"id": 555}, "text": "/start"}}
            ]))))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 2}))))
            .mount(&server)
            .await;

        let processed = recv_once_with(&store, &server.uri(), 0).await.unwrap();
        assert_eq!(processed, 1);
        assert_eq!(
            store.get_setting(CHAT_KEY).await.unwrap().as_deref(),
            Some("555")
        );
        assert_eq!(
            store.get_setting(USER_KEY).await.unwrap().as_deref(),
            Some("77")
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|a| a.kind == "telegram_bound"));
    }

    #[tokio::test]
    async fn plain_text_answers_sole_open_clarification() {
        let server = MockServer::start().await;
        let token = "123:abc";
        let store = Store::open_in_memory().await.unwrap();
        seed_channel(&store).await;
        let b = store
            .raise_blocker(
                "clarification",
                None,
                None,
                "Should the lexer track line numbers?",
            )
            .await
            .unwrap();

        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/getUpdates")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!([
                {"update_id": 5, "message": {"message_id": 3, "from": {"id": 42},
                 "chat": {"id": -100}, "text": "yes, track them"}}
            ]))))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path(format!("/bot{token}/sendMessage")))
            .respond_with(ResponseTemplate::new(200).set_body_json(ok(json!({"message_id": 4}))))
            .mount(&server)
            .await;

        let processed = recv_once_with(&store, &server.uri(), 0).await.unwrap();
        assert_eq!(processed, 1);
        assert!(store.blocker(b.id).await.unwrap().unwrap().resolved);
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|a| a.kind == "clarification_answered"));
    }
}
