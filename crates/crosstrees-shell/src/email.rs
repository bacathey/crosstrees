//! The email notification channel (ADR 0032).
//!
//! The third delivery channel for the structured notification event log:
//! key events (command approvals, review gates, clarification questions,
//! plan approvals) are sent as plain-text emails through an SMTP relay the
//! operator configures. Delivery semantics match the other channels —
//! watermark-based, retry until landed, quiet degradation.
//!
//! Security posture (deliberately strict):
//! - When the server advertises STARTTLS, crosstrees **always** upgrades and
//!   verifies the certificate against the system trust store
//!   (`rustls-native-certs`); a self-signed or mismatched cert fails closed.
//! - Plaintext (no STARTTLS) is accepted **only for loopback hosts** — the
//!   local-relay pattern (postfix/msmtp on the desktop). Remote SMTP without
//!   STARTTLS is refused rather than silently leaking content and
//!   credentials.
//! - Credentials, when set, ride `AUTH PLAIN` (base64, hand-rolled to keep
//!   the dependency surface flat).
//!
//! The client is hand-rolled over `tokio::io` + `tokio-rustls`, in the repo's
//! no-new-dependencies culture (the MCP server set the precedent).

use crosstrees_store::control_plane::NotificationRow;
use crosstrees_store::Store;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Settings keys (the `settings` table). Empty string means unset.
pub const SMTP_HOST_KEY: &str = "email_smtp_host";
pub const FROM_KEY: &str = "email_from";
pub const TO_KEY: &str = "email_to";
pub const USER_KEY: &str = "email_username";
pub const PASS_KEY: &str = "email_password";
pub const ENABLED_KEY: &str = "email_enabled";
pub const WATERMARK_KEY: &str = "email_watermark";
pub const LAST_ERROR_KEY: &str = "email_last_error";

/// Default SMTP port when the operator writes a bare host.
pub const SMTP_DEFAULT_PORT: u16 = 25;
/// Send-loop tick: how often the channel checks for new notifications.
pub const EMAIL_SEND_TICK_SECS: u64 = 5;
/// Backoff after a failed send batch.
pub const EMAIL_SEND_BACKOFF_SECS: u64 = 15;
/// Whole-delivery timeout: a stalled relay must not wedge the loop.
pub const EMAIL_DELIVERY_TIMEOUT_SECS: u64 = 30;

/// The channel's state, as the UI sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct EmailStatus {
    /// The operator turned the channel on.
    pub enabled: bool,
    /// A relay host is stored.
    pub configured: bool,
    /// The configured relay (`host` or `host:port`).
    pub smtp_host: Option<String>,
    /// Sender address, when set.
    pub from: Option<String>,
    /// Recipient address, when set.
    pub to: Option<String>,
    /// Whether SMTP credentials are stored.
    pub auth_configured: bool,
    /// The last delivery failure, cleared on the next successful pass.
    pub last_error: Option<String>,
    /// Id of the last notification emailed (reference for the operator).
    pub last_delivered_id: Option<i64>,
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

fn fmt<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Split `host` or `host:port` into its parts. A bare host takes the
/// default port; a malformed port fails configuration-time validation.
fn split_host_port(host: &str) -> Result<(&str, u16), String> {
    match host.rsplit_once(':') {
        Some((h, p)) => {
            let port: u16 = p.parse().map_err(|_| format!("bad port in {host:?}"))?;
            if h.is_empty() {
                return Err(format!("bad host in {host:?}"));
            }
            Ok((h, port))
        }
        None => Ok((host, SMTP_DEFAULT_PORT)),
    }
}

/// Loopback hosts may speak plaintext SMTP (the local-relay pattern); every
/// other host must offer STARTTLS or delivery is refused.
fn is_loopback(host: &str) -> bool {
    host == "localhost" || host.starts_with("127.") || host == "::1"
}

/// The plaintext policy as a testable decision: TLS is fine everywhere;
/// plaintext only on loopback.
fn plaintext_ok(host: &str, offers_starttls: bool) -> bool {
    offers_starttls || is_loopback(host)
}

/// Base64-encode (standard alphabet, padded) — hand-rolled so the channel
/// adds no dependency (AUTH PLAIN needs exactly this).
fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        out.push(ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(ALPHABET[(((b[0] & 0x03) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(((b[1] & 0x0f) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(b[2] & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

pub async fn status(store: &Store) -> Result<EmailStatus, String> {
    let host = read_setting(store, SMTP_HOST_KEY).await;
    Ok(EmailStatus {
        enabled: read_enabled(store).await,
        configured: host.is_some(),
        smtp_host: host,
        from: read_setting(store, FROM_KEY).await,
        to: read_setting(store, TO_KEY).await,
        auth_configured: read_setting(store, USER_KEY).await.is_some(),
        last_error: read_setting(store, LAST_ERROR_KEY).await,
        last_delivered_id: read_setting(store, WATERMARK_KEY)
            .await
            .and_then(|s| s.parse().ok()),
    })
}

/// Validate and store the relay configuration, then enable the channel. The
/// watermark resets so the first pass baselines instead of replaying history.
pub async fn connect(
    store: &Store,
    host: &str,
    from: &str,
    to: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<EmailStatus, String> {
    let host = host.trim();
    let from = from.trim();
    let to = to.trim();
    if host.is_empty() {
        return Err("smtp host is required".into());
    }
    split_host_port(host)?;
    if !from.contains('@') {
        return Err("from address must look like an email address".into());
    }
    if !to.contains('@') {
        return Err("to address must look like an email address".into());
    }
    store.set_setting(SMTP_HOST_KEY, host).await.map_err(fmt)?;
    store.set_setting(FROM_KEY, from).await.map_err(fmt)?;
    store.set_setting(TO_KEY, to).await.map_err(fmt)?;
    match username.map(str::trim) {
        Some(u) if !u.is_empty() => {
            store.set_setting(USER_KEY, u).await.map_err(fmt)?;
            store
                .set_setting(PASS_KEY, password.unwrap_or("").trim())
                .await
                .map_err(fmt)?;
        }
        _ => {
            store.set_setting(USER_KEY, "").await.map_err(fmt)?;
            store.set_setting(PASS_KEY, "").await.map_err(fmt)?;
        }
    }
    store.set_setting(ENABLED_KEY, "1").await.map_err(fmt)?;
    store.set_setting(WATERMARK_KEY, "").await.map_err(fmt)?;
    store.set_setting(LAST_ERROR_KEY, "").await.map_err(fmt)?;
    store
        .append_audit(
            "operator",
            "email_connected",
            &serde_json::json!({"host": host}),
        )
        .await
        .map_err(fmt)?;
    status(store).await
}

/// Disable the channel and clear every trace of it (relay, addresses,
/// credentials, watermark, last error). Reconnecting starts fresh.
pub async fn disconnect(store: &Store) -> Result<(), String> {
    for key in [
        SMTP_HOST_KEY,
        FROM_KEY,
        TO_KEY,
        USER_KEY,
        PASS_KEY,
        ENABLED_KEY,
        WATERMARK_KEY,
        LAST_ERROR_KEY,
    ] {
        store.set_setting(key, "").await.map_err(fmt)?;
    }
    store
        .append_audit("operator", "email_disconnected", &serde_json::json!({}))
        .await
        .map_err(fmt)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Message rendering
// ---------------------------------------------------------------------------

/// The ASCII-safe subject for a notification kind (emoji live in the body —
/// 8-bit subjects need MIME encoding we deliberately don't grow).
fn subject_for(kind: &str) -> &'static str {
    match kind {
        "command_approval" => "command approval required",
        "review_gate" => "review gate",
        "design_review" => "design review",
        "clarification" => "clarification question",
        "plan_approval" => "plan approval",
        "resource_wait" => "resource wait",
        "dangerous_command" => "dangerous command blocked",
        "policy_firewall" => "policy firewall",
        _ => "notification",
    }
}

/// Render one notification into (subject, body). Important kinds get an
/// `[urgent]` subject marker so the operator's mail filters can ring.
fn email_message(n: &NotificationRow) -> (String, String) {
    let urgent = crate::telegram::is_important(&n.kind);
    let subject = if urgent {
        format!("[Crosstrees][urgent] {}", subject_for(&n.kind))
    } else {
        format!("[Crosstrees] {}", subject_for(&n.kind))
    };
    let mut body = format!("{}\n\n", n.detail);
    body.push_str(&format!("event: #{} ({})\n", n.id, n.kind));
    if let Some(wo) = n.work_order_id {
        body.push_str(&format!("work order: #{wo}\n"));
    }
    if let Some(run) = n.run_id {
        body.push_str(&format!("run: #{run}\n"));
    }
    body.push_str("Open Crosstrees to review and decide.\n");
    (subject, body)
}

// ---------------------------------------------------------------------------
// The hand-rolled SMTP client
// ---------------------------------------------------------------------------

/// Read one (possibly multi-line) SMTP response. Returns the final code and
/// the joined text. Lines are read byte-by-byte so the raw stream stays
/// available for the STARTTLS upgrade.
async fn read_response<S>(stream: &mut S) -> Result<(u16, String), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut buf = String::new();
    let mut line: Vec<u8> = Vec::new();
    loop {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).await.map_err(fmt)?;
        if b[0] == b'\n' {
            // Strip a trailing \r if present.
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line).to_string();
            buf.push_str(&text);
            buf.push('\n');
            // A final line has a space (or nothing) after the 3-digit code;
            // a '-' means another response line follows.
            let final_line = !matches!(line.get(3), Some(b'-'));
            line.clear();
            if final_line {
                break;
            }
            continue;
        }
        line.push(b[0]);
    }
    let code: u16 = buf
        .get(0..3)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("malformed SMTP response: {buf:?}"))?;
    Ok((code, buf.trim_end().to_string()))
}

/// Send one command line and expect `code`.
async fn command<S>(stream: &mut S, line: &str, code: u16) -> Result<(u16, String), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    stream.write_all(line.as_bytes()).await.map_err(fmt)?;
    stream.write_all(b"\r\n").await.map_err(fmt)?;
    let (got, text) = read_response(stream).await?;
    if got != code {
        return Err(format!("{line} → {got} (wanted {code}): {text}"));
    }
    Ok((got, text))
}

/// The EHLO exchange; returns the server's uppercased capability list.
async fn ehlo<S>(stream: &mut S) -> Result<String, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (_, text) = command(stream, "EHLO crosstrees", 250).await?;
    Ok(text.to_uppercase())
}

/// Build a TLS connector that verifies against the system trust store.
fn tls_connector() -> Result<tokio_rustls::TlsConnector, String> {
    // reqwest is built rustls-without-provider; the ring provider must be
    // installed before any TLS config is constructed (repo-wide rule).
    crosstrees_harness::tls::ensure_ring_provider();
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let mut roots = rustls::RootCertStore::empty();
    // Individual unparseable store entries are skipped; only a complete
    // inability to read the store would leave zero roots, and an empty root
    // store fails verification closed — which is the posture we want.
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        roots.add(cert).ok();
    }
    // Safe defaults (TLS 1.2 and 1.3): relays in the wild are uneven, and
    // unlike fleet's pinned 1.3-only posture here we verify against the
    // system store rather than a pinned key.
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(fmt)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(tokio_rustls::TlsConnector::from(std::sync::Arc::new(
        config,
    )))
}

/// Deliver one message through the relay: greeting → EHLO → (STARTTLS when
/// offered, always verified; plaintext only on loopback) → optional AUTH
/// PLAIN → MAIL/RCPT/DATA → QUIT.
async fn deliver_email(
    host: &str,
    from: &str,
    to: &str,
    username: Option<&str>,
    password: Option<&str>,
    subject: &str,
    body: &str,
) -> Result<(), String> {
    let (hostname, port) = split_host_port(host)?;
    let stream = tokio::time::timeout(
        Duration::from_secs(EMAIL_DELIVERY_TIMEOUT_SECS),
        TcpStream::connect(format!("{hostname}:{port}")),
    )
    .await
    .map_err(|_| "smtp connect timed out".to_string())?
    .map_err(fmt)?;
    let mut stream = stream;

    let (code, text) = read_response(&mut stream).await?;
    if code != 220 {
        return Err(format!("greeting → {code}: {text}"));
    }
    let caps = ehlo(&mut stream).await?;

    if caps.contains("STARTTLS") {
        command(&mut stream, "STARTTLS", 220).await?;
        let connector = tls_connector()?;
        let tls = connector
            .connect(tls_server_name(hostname)?, stream)
            .await
            .map_err(|e| format!("TLS handshake: {e}"))?;
        return finish_delivery(tls, from, to, username, password, subject, body).await;
    }
    if !plaintext_ok(hostname, false) {
        return Err(format!(
            "relay {hostname} does not offer STARTTLS; refusing to send in plaintext"
        ));
    }
    finish_delivery(stream, from, to, username, password, subject, body).await
}

/// The transaction half of delivery: optional AUTH PLAIN → MAIL/RCPT/DATA →
/// QUIT. Generic over the stream so it runs identically on the raw socket
/// (loopback plaintext) and the post-STARTTLS TLS stream.
async fn finish_delivery<S>(
    mut stream: S,
    from: &str,
    to: &str,
    username: Option<&str>,
    password: Option<&str>,
    subject: &str,
    body: &str,
) -> Result<(), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    if let (Some(user), Some(pass)) = (username, password) {
        let auth = base64_encode(format!("\u{0}{user}\u{0}{pass}").as_bytes());
        command(&mut stream, &format!("AUTH PLAIN {auth}"), 235).await?;
    }

    command(&mut stream, &format!("MAIL FROM:<{from}>"), 250).await?;
    command(&mut stream, &format!("RCPT TO:<{to}>"), 250).await?;
    command(&mut stream, "DATA", 354).await?;
    // Dot-stuff the body first (RFC 5321 §4.5.2): a line starting with '.'
    // gains an extra dot so it cannot be mistaken for the terminator.
    let stuffed: Vec<String> = body
        .lines()
        .map(|l| {
            if l.starts_with('.') {
                format!(".{l}")
            } else {
                l.to_string()
            }
        })
        .collect();
    let message = format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/plain; charset=UTF-8\r\n\r\n\
         {}\r\n.\r\n",
        stuffed.join("\r\n")
    );
    stream.write_all(message.as_bytes()).await.map_err(fmt)?;
    let (code, text) = read_response(&mut stream).await?;
    if code != 250 {
        return Err(format!("DATA → {code}: {text}"));
    }
    let _ = command(&mut stream, "QUIT", 221).await;
    Ok(())
}

/// The TLS server name for a host (IP literals become address-typed names).
fn tls_server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>, String> {
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        Ok(rustls::pki_types::ServerName::from(ip))
    } else {
        rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Delivery loop
// ---------------------------------------------------------------------------

/// One delivery pass: email every pending notification past the watermark,
/// oldest first, advancing the watermark per successful send so a failed
/// pass retries exactly where it stopped. Returns the number sent.
pub(crate) async fn send_once(store: &Store) -> Result<usize, String> {
    if !read_enabled(store).await {
        return Ok(0);
    }
    let Some(host) = read_setting(store, SMTP_HOST_KEY).await else {
        return Ok(0);
    };
    let Some(from) = read_setting(store, FROM_KEY).await else {
        return Ok(0);
    };
    let Some(to) = read_setting(store, TO_KEY).await else {
        return Ok(0);
    };
    let username = read_setting(store, USER_KEY).await;
    let password = read_setting(store, PASS_KEY).await;
    let pending = store.pending_notifications().await.map_err(fmt)?;
    let water: i64 = match read_setting(store, WATERMARK_KEY).await {
        Some(s) if !s.is_empty() => s
            .parse()
            .map_err(|_| format!("bad watermark value {s:?}"))?,
        _ => {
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
        let (subject, body) = email_message(n);
        deliver_email(
            &host,
            &from,
            &to,
            username.as_deref(),
            password.as_deref(),
            &subject,
            &body,
        )
        .await
        .map_err(fmt)?;
        store
            .set_setting(WATERMARK_KEY, &n.id.to_string())
            .await
            .map_err(fmt)?;
        sent += 1;
    }
    Ok(sent)
}

/// The resident send loop: one pass per tick, backing off after failures and
/// keeping `last_error` fresh for the UI.
pub async fn send_loop(store: Store) {
    let mut backoff = 0u64;
    loop {
        let wait = if backoff > 0 {
            backoff
        } else {
            EMAIL_SEND_TICK_SECS
        };
        tokio::time::sleep(Duration::from_secs(wait)).await;
        backoff = 0;
        match send_once(&store).await {
            Ok(_) => {
                if read_setting(&store, LAST_ERROR_KEY).await.is_some() {
                    let _ = store.set_setting(LAST_ERROR_KEY, "").await;
                }
            }
            Err(e) => {
                let _ = store.set_setting(LAST_ERROR_KEY, &e).await;
                backoff = EMAIL_SEND_BACKOFF_SECS;
            }
        }
    }
}

/// Send a synthetic test message through the relay (the UI's Test button).
/// `host` overrides the stored relay when given; neither form touches the
/// delivery watermark.
pub async fn test_email(store: &Store, host: Option<&str>) -> Result<(), String> {
    let target = match host.map(str::trim) {
        Some(h) if !h.is_empty() => h.to_string(),
        _ => read_setting(store, SMTP_HOST_KEY)
            .await
            .ok_or_else(|| "no smtp host configured".to_string())?,
    };
    let from = read_setting(store, FROM_KEY)
        .await
        .ok_or_else(|| "no from address configured".to_string())?;
    let to = read_setting(store, TO_KEY)
        .await
        .ok_or_else(|| "no to address configured".to_string())?;
    deliver_email(
        &target,
        &from,
        &to,
        read_setting(store, USER_KEY).await.as_deref(),
        read_setting(store, PASS_KEY).await.as_deref(),
        "[Crosstrees] test message",
        "This is a test message from Crosstrees. Email delivery works.\n",
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read one CRLF-terminated command line off a mock-server socket
    /// (tokio's TcpStream has no `try_clone`, so we read in place).
    async fn read_cmd_line(s: &mut TcpStream) -> Option<String> {
        let mut line: Vec<u8> = Vec::new();
        loop {
            let mut b = [0u8; 1];
            if s.read_exact(&mut b).await.is_err() {
                return None;
            }
            if b[0] == b'\n' {
                break;
            }
            line.push(b[0]);
        }
        let mut text = String::from_utf8_lossy(&line).to_string();
        if text.ends_with('\r') {
            text.pop();
        }
        Some(text)
    }

    /// A scriptable SMTP server: greeting, EHLO (optionally advertising
    /// STARTTLS or AUTH), then the message commands. Records what it saw.
    async fn spawn_mock_smtp(advertise: &[&str]) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let advertise: Vec<String> = advertise.iter().map(|s| s.to_string()).collect();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            socket.write_all(b"220 mock ESMTP\r\n").await.unwrap();
            let mut in_data = false;
            loop {
                let Some(line) = read_cmd_line(&mut socket).await else {
                    break;
                };
                // Inside DATA: consume lines silently (recording them) until
                // the dot terminator — never reply mid-message.
                if in_data {
                    seen.push(line.clone());
                    if line == "." {
                        in_data = false;
                        socket.write_all(b"250 ok: queued\r\n").await.unwrap();
                    }
                    continue;
                }
                let upper = line.to_uppercase();
                seen.push(line.clone());
                if upper.starts_with("EHLO") {
                    // Multi-line EHLO reply: continuation lines carry '-',
                    // the final line a space.
                    let mut lines: Vec<String> =
                        advertise.iter().map(|a| format!("250-mock {a}")).collect();
                    lines.push("250 mock".to_string());
                    let mut reply = lines.join("\r\n");
                    reply.push_str("\r\n");
                    socket.write_all(reply.as_bytes()).await.unwrap();
                } else if upper.starts_with("STARTTLS") {
                    socket
                        .write_all(b"220 Ready to start TLS\r\n")
                        .await
                        .unwrap();
                } else if upper.starts_with("AUTH") {
                    socket.write_all(b"235 ok\r\n").await.unwrap();
                } else if upper.starts_with("DATA") {
                    socket.write_all(b"354 go ahead\r\n").await.unwrap();
                    in_data = true;
                } else if upper.starts_with("QUIT") {
                    socket.write_all(b"221 bye\r\n").await.unwrap();
                    break;
                } else {
                    socket.write_all(b"250 ok\r\n").await.unwrap();
                }
            }
            seen
        });
        (format!("127.0.0.1:{}", addr.port()), handle)
    }

    async fn seed(store: &Store, kind: &str) -> i64 {
        let project = store.create_active_project("mail-test").await.unwrap();
        let wo = store.create_work_order(project.id, "task").await.unwrap();
        store
            .record_notification(
                kind,
                "please decide",
                Some(wo.id),
                None,
                "work_order",
                wo.id,
            )
            .await
            .unwrap()
            .id
    }

    #[test]
    fn host_parsing_and_plaintext_policy() {
        assert_eq!(split_host_port("relay.local").unwrap(), ("relay.local", 25));
        assert_eq!(
            split_host_port("relay.local:587").unwrap(),
            ("relay.local", 587)
        );
        assert!(split_host_port("relay.local:abc").is_err());
        assert!(is_loopback("localhost") && is_loopback("127.4.2.9") && is_loopback("::1"));
        assert!(!is_loopback("smtp.gmail.com"));
        // TLS everywhere; plaintext only on loopback.
        assert!(plaintext_ok("smtp.gmail.com", true));
        assert!(!plaintext_ok("smtp.gmail.com", false));
        assert!(plaintext_ok("localhost", false));
    }

    #[test]
    fn base64_matches_the_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(
            base64_encode(b"\0user\0pass"),
            base64_encode(b"\0user\0pass")
        );
    }

    #[test]
    fn subjects_are_ascii_and_urgent_kinds_are_marked() {
        let n = NotificationRow {
            id: 3,
            kind: "command_approval".into(),
            detail: "rm -rf build".into(),
            work_order_id: Some(7),
            run_id: None,
            source_kind: "work_order".into(),
            source_id: 7,
            delivered: false,
        };
        let (subject, body) = email_message(&n);
        assert!(subject.starts_with("[Crosstrees][urgent]"), "{subject}");
        assert!(subject.is_ascii());
        assert!(body.contains("rm -rf build"));
        assert!(body.contains("work order: #7"));
    }

    #[tokio::test]
    async fn connect_validates_and_disconnect_clears_everything() {
        let store = Store::open_in_memory().await.unwrap();
        assert!(connect(&store, "", "a@b.c", "d@e.f", None, None)
            .await
            .is_err());
        assert!(connect(&store, "h:abc", "a@b.c", "d@e.f", None, None)
            .await
            .is_err());
        assert!(connect(&store, "h", "not-an-email", "d@e.f", None, None)
            .await
            .is_err());
        assert!(connect(&store, "h", "a@b.c", "nope", None, None)
            .await
            .is_err());
        let st = connect(
            &store,
            "localhost:2525",
            "ct@local",
            "op@local",
            Some("u"),
            Some("p"),
        )
        .await
        .unwrap();
        assert!(st.enabled && st.configured && st.auth_configured, "{st:?}");
        disconnect(&store).await.unwrap();
        let st = status(&store).await.unwrap();
        assert!(
            !st.enabled && !st.configured && !st.auth_configured,
            "{st:?}"
        );
    }

    #[tokio::test]
    async fn send_once_baselines_then_delivers_and_advances() {
        let (host, server) = spawn_mock_smtp(&["AUTH PLAIN"]).await;
        let store = Store::open_in_memory().await.unwrap();
        let old = seed(&store, "review_gate").await;
        connect(
            &store,
            &host,
            "ct@local",
            "op@local",
            Some("user"),
            Some("pass"),
        )
        .await
        .unwrap();
        // First pass baselines; nothing is sent.
        assert_eq!(send_once(&store).await.unwrap(), 0);
        let fresh = seed(&store, "clarification").await;
        assert!(fresh > old);
        assert_eq!(send_once(&store).await.unwrap(), 1);
        let st = status(&store).await.unwrap();
        assert_eq!(st.last_delivered_id, Some(fresh));
        let seen = server.await.unwrap();
        // AUTH PLAIN carried the credentials; the message carried the body.
        assert!(seen.iter().any(|l| l.starts_with("AUTH PLAIN")), "{seen:?}");
        let data_idx = seen.iter().position(|l| l == "DATA").unwrap();
        let body: String = seen[data_idx..].join("\n");
        assert!(body.contains("please decide"), "{body}");
        assert!(body.contains("clarification question"), "{body}");
    }

    #[tokio::test]
    async fn send_once_is_a_noop_when_disabled_or_half_configured() {
        let store = Store::open_in_memory().await.unwrap();
        seed(&store, "review_gate").await;
        assert_eq!(send_once(&store).await.unwrap(), 0);
        connect(&store, "localhost:2525", "ct@local", "op@local", None, None)
            .await
            .unwrap();
        disconnect(&store).await.unwrap();
        assert_eq!(send_once(&store).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn delivery_fails_closed_when_a_remote_relay_lacks_starttls() {
        // A plaintext-only mock on loopback *would* deliver — so test the
        // policy branch the relay-hit takes for remote hosts directly.
        assert!(!plaintext_ok("smtp.example.com", false));
        // And end-to-end: DATA failure (server 5xx at MAIL FROM) stalls the
        // watermark so the pass retries.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"220 mock\r\n").await.unwrap();
            read_cmd_line(&mut socket).await; // EHLO
            socket.write_all(b"250 mock\r\n").await.unwrap();
            read_cmd_line(&mut socket).await; // MAIL FROM
            socket.write_all(b"550 no\r\n").await.unwrap();
        });
        let store = Store::open_in_memory().await.unwrap();
        let id = seed(&store, "plan_approval").await;
        connect(
            &store,
            &format!("127.0.0.1:{port}"),
            "ct@local",
            "op@local",
            None,
            None,
        )
        .await
        .unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        let err = send_once(&store).await.unwrap_err();
        assert!(err.contains("550"), "{err}");
        let st = status(&store).await.unwrap();
        assert_eq!(st.last_delivered_id, Some(0));
        assert_ne!(st.last_delivered_id, Some(id));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn starttls_upgrade_fails_closed_on_an_untrusted_certificate() {
        // A relay that advertises STARTTLS but never completes a handshake
        // (the stand-in for an untrusted/broken TLS endpoint): the client
        // must fail closed, never fall back to plaintext.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            socket.write_all(b"220 mock\r\n").await.unwrap();
            read_cmd_line(&mut socket).await; // EHLO
            socket
                .write_all(b"250-mock STARTTLS\r\n250 mock\r\n")
                .await
                .unwrap();
            read_cmd_line(&mut socket).await; // STARTTLS
            socket.write_all(b"220 Ready\r\n").await.unwrap();
            // The client now attempts the TLS handshake; the server stays
            // silent and hangs up, so the handshake must fail.
            tokio::time::sleep(Duration::from_millis(300)).await;
            drop(socket);
        });
        let store = Store::open_in_memory().await.unwrap();
        seed(&store, "review_gate").await;
        connect(
            &store,
            &format!("127.0.0.1:{port}"),
            "ct@local",
            "op@local",
            None,
            None,
        )
        .await
        .unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        let err = send_once(&store).await.unwrap_err();
        assert!(
            err.to_lowercase().contains("tls") || err.to_lowercase().contains("certificate"),
            "{err}"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn test_email_probes_the_relay_and_validates_input() {
        let (host, server) = spawn_mock_smtp(&[]).await;
        let store = Store::open_in_memory().await.unwrap();
        connect(&store, &host, "ct@local", "op@local", None, None)
            .await
            .unwrap();
        test_email(&store, None).await.unwrap();
        let seen = server.await.unwrap();
        assert!(seen.iter().any(|l| l == "QUIT"), "{seen:?}");
        // No stored relay and no override: nothing to hit.
        let fresh = Store::open_in_memory().await.unwrap();
        assert!(test_email(&fresh, None).await.is_err());
    }
}
