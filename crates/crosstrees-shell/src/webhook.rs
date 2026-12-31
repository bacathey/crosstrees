//! The webhook notification channel.
//!
//! The second delivery channel for the structured notification event log
//! (after Telegram, ADR 0030): key events (command approvals, review gates,
//! clarification questions, plan approvals) are POSTed as JSON to an
//! operator-supplied URL, so any endpoint — a home-automation bridge, an
//! ops inbox, a relay the operator runs — can receive and route them.
//!
//! v1 is outbound-only: the endpoint receives events but cannot steer work
//! back (bidirectional steering stays on Telegram and in the app). An
//! optional shared secret rides as a bearer header so the endpoint can
//! reject impostors. Delivery is watermark-based, exactly like Telegram:
//! the watermark advances per successful POST, so a failed pass retries
//! exactly where it stopped and history is never replayed.
//!
//! Trust model: the URL and secret are operator-supplied settings; the
//! payload carries no credentials (only event data and ids).

use crosstrees_store::control_plane::NotificationRow;
use crosstrees_store::Store;
use serde_json::{json, Value};
use std::time::Duration;

/// Settings keys (the `settings` table). Empty string means unset.
pub const URL_KEY: &str = "webhook_url";
pub const SECRET_KEY: &str = "webhook_secret";
pub const ENABLED_KEY: &str = "webhook_enabled";
pub const WATERMARK_KEY: &str = "webhook_watermark";
pub const LAST_ERROR_KEY: &str = "webhook_last_error";

/// Send-loop tick: how often the channel checks for new notifications.
pub const WH_SEND_TICK_SECS: u64 = 5;
/// Backoff after a failed send batch.
pub const WH_SEND_BACKOFF_SECS: u64 = 15;
/// Per-POST timeout: an unresponsive endpoint must not stall the loop.
pub const WH_POST_TIMEOUT_SECS: u64 = 10;

/// The channel's state, as the UI sees it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WebhookStatus {
    /// The operator turned the channel on.
    pub enabled: bool,
    /// A URL is stored.
    pub configured: bool,
    /// The endpoint URL (shown for reference).
    pub url: Option<String>,
    /// Whether a shared secret is stored (bearer auth on each POST).
    pub secret_configured: bool,
    /// The last delivery failure, cleared on the next successful pass.
    pub last_error: Option<String>,
    /// Id of the last notification POSTed (reference for the operator).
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

/// Accept only http(s) endpoints with a host. Deliberately strict: a typo
/// must fail at configuration time, not on the first delivery attempt.
fn valid_url(url: &str) -> bool {
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    !rest.is_empty() && rest.contains('.')
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

pub async fn status(store: &Store) -> Result<WebhookStatus, String> {
    let url = read_setting(store, URL_KEY).await;
    Ok(WebhookStatus {
        enabled: read_enabled(store).await,
        configured: url.is_some(),
        url,
        secret_configured: read_setting(store, SECRET_KEY).await.is_some(),
        last_error: read_setting(store, LAST_ERROR_KEY).await,
        last_delivered_id: read_setting(store, WATERMARK_KEY)
            .await
            .and_then(|s| s.parse().ok()),
    })
}

/// Store the endpoint (and optional secret) and enable the channel. The
/// watermark resets so the first pass baselines to the newest pending
/// notification instead of replaying history.
pub async fn connect(
    store: &Store,
    url: &str,
    secret: Option<&str>,
) -> Result<WebhookStatus, String> {
    let url = url.trim();
    if !valid_url(url) {
        return Err("webhook url must be an http:// or https:// address".into());
    }
    store.set_setting(URL_KEY, url).await.map_err(fmt)?;
    match secret.map(str::trim) {
        Some(s) if !s.is_empty() => store.set_setting(SECRET_KEY, s).await.map_err(fmt)?,
        _ => store.set_setting(SECRET_KEY, "").await.map_err(fmt)?,
    }
    store.set_setting(ENABLED_KEY, "1").await.map_err(fmt)?;
    store.set_setting(WATERMARK_KEY, "").await.map_err(fmt)?;
    store.set_setting(LAST_ERROR_KEY, "").await.map_err(fmt)?;
    store
        .append_audit("operator", "webhook_connected", &json!({"url": url}))
        .await
        .map_err(fmt)?;
    status(store).await
}

/// Disable the channel and clear every trace of it (url, secret, watermark,
/// last error). Reconnecting starts fresh.
pub async fn disconnect(store: &Store) -> Result<(), String> {
    for key in [
        URL_KEY,
        SECRET_KEY,
        ENABLED_KEY,
        WATERMARK_KEY,
        LAST_ERROR_KEY,
    ] {
        store.set_setting(key, "").await.map_err(fmt)?;
    }
    store
        .append_audit("operator", "webhook_disconnected", &json!({}))
        .await
        .map_err(fmt)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Delivery: notification log → endpoint
// ---------------------------------------------------------------------------

/// The JSON payload for one notification event. The `important` flag lets a
/// receiving endpoint decide whether to ring or stay silent (same kinds as
/// the Telegram channel's important mode).
pub fn notification_payload(n: &NotificationRow) -> Value {
    json!({
        "app": "crosstrees",
        "event": "notification",
        "id": n.id,
        "kind": n.kind,
        "detail": n.detail,
        "work_order_id": n.work_order_id,
        "run_id": n.run_id,
        "source_kind": n.source_kind,
        "source_id": n.source_id,
        "important": crate::telegram::is_important(&n.kind),
    })
}

fn build_client() -> reqwest::Client {
    // reqwest is built rustls-without-provider; the ring provider must be
    // installed before any client is constructed (repo-wide rule).
    crosstrees_harness::tls::ensure_ring_provider();
    reqwest::Client::builder()
        .timeout(Duration::from_secs(WH_POST_TIMEOUT_SECS))
        .build()
        .expect("reqwest client")
}

/// One POST to the endpoint. Success is any 2xx; the optional secret rides
/// as a bearer token so the endpoint can reject impostors.
async fn post_event(
    client: &reqwest::Client,
    url: &str,
    secret: Option<&str>,
    body: &Value,
) -> Result<(), String> {
    let mut req = client.post(url).json(body);
    if let Some(s) = secret {
        req = req.bearer_auth(s);
    }
    let resp = req.send().await.map_err(fmt)?;
    let status = resp.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("endpoint returned {status}"))
    }
}

/// One delivery pass: POST every pending notification past the watermark,
/// oldest first, advancing the watermark per successful POST so a failed
/// pass retries exactly where it stopped. Returns the number delivered.
pub(crate) async fn send_once(store: &Store) -> Result<usize, String> {
    if !read_enabled(store).await {
        return Ok(0);
    }
    let Some(url) = read_setting(store, URL_KEY).await else {
        return Ok(0);
    };
    let secret = read_setting(store, SECRET_KEY).await;
    let client = build_client();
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
        post_event(&client, &url, secret.as_deref(), &notification_payload(n))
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
            WH_SEND_TICK_SECS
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
                backoff = WH_SEND_BACKOFF_SECS;
            }
        }
    }
}

/// Fire a synthetic test event at the endpoint (used by the UI's Test
/// button). When `url` is given it overrides the stored endpoint; neither
/// form touches the delivery watermark.
pub async fn test_webhook(store: &Store, url: Option<&str>) -> Result<(), String> {
    let target = match url.map(str::trim) {
        Some(u) if !u.is_empty() => {
            if !valid_url(u) {
                return Err("webhook url must be an http:// or https:// address".into());
            }
            u.to_string()
        }
        _ => read_setting(store, URL_KEY)
            .await
            .ok_or_else(|| "no webhook url configured".to_string())?,
    };
    let secret = read_setting(store, SECRET_KEY).await;
    let body = json!({
        "app": "crosstrees",
        "event": "test",
        "detail": "Crosstrees webhook test event",
    });
    post_event(&build_client(), &target, secret.as_deref(), &body).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn seed_notification(store: &Store, kind: &str) -> i64 {
        let project = store.create_active_project("wh-test").await.unwrap();
        let wo = store.create_work_order(project.id, "task").await.unwrap();
        store
            .record_notification(
                kind,
                "needs a decision",
                Some(wo.id),
                None,
                "work_order",
                wo.id,
            )
            .await
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn connect_validates_the_url_scheme() {
        let store = Store::open_in_memory().await.unwrap();
        let err = connect(&store, "ftp://example.com", None)
            .await
            .unwrap_err();
        assert!(err.contains("http"), "{err}");
        assert!(store.get_setting(URL_KEY).await.unwrap().is_none());
        // No host at all.
        assert!(connect(&store, "https://", None).await.is_err());
        // A bare name without a dot is not an endpoint.
        assert!(connect(&store, "http://localhostx", None).await.is_err());
        let st = connect(&store, "http://10.0.0.9:8080/hook", None)
            .await
            .unwrap();
        assert!(st.enabled && st.configured, "{st:?}");
        assert_eq!(st.url.as_deref(), Some("http://10.0.0.9:8080/hook"));
        assert!(!st.secret_configured);
    }

    #[tokio::test]
    async fn connect_stores_the_secret_and_disconnect_clears_everything() {
        let store = Store::open_in_memory().await.unwrap();
        let st = connect(&store, "https://example.com/hook", Some("s3cret"))
            .await
            .unwrap();
        assert!(st.secret_configured);
        disconnect(&store).await.unwrap();
        let st = status(&store).await.unwrap();
        assert!(
            !st.enabled && !st.configured && !st.secret_configured,
            "{st:?}"
        );
        // Disconnect blanks the watermark (empty string == unset in this store).
        let wm = store.get_setting(WATERMARK_KEY).await.unwrap();
        assert!(wm.as_ref().is_none_or(|v| v.is_empty()), "{wm:?}");
    }

    #[tokio::test]
    async fn send_once_baselines_first_then_posts_and_advances() {
        let server = MockServer::start().await;
        let url = server.uri();
        Mock::given(method("POST"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        let old = seed_notification(&store, "review_gate").await;
        connect(&store, &url, None).await.unwrap();
        // First pass baselines to the newest pending id — nothing replayed.
        assert_eq!(send_once(&store).await.unwrap(), 0);
        let fresh = seed_notification(&store, "clarification").await;
        assert!(fresh > old);
        assert_eq!(send_once(&store).await.unwrap(), 1);
        // Watermark advanced past the delivered event.
        let st = status(&store).await.unwrap();
        assert_eq!(st.last_delivered_id, Some(fresh));
        let body = server.received_requests().await.unwrap();
        let payload: Value = serde_json::from_slice(&body[0].body).unwrap();
        assert_eq!(payload["event"], "notification");
        assert_eq!(payload["kind"], "clarification");
        assert_eq!(payload["important"], true);
        assert_eq!(payload["app"], "crosstrees");
    }

    #[tokio::test]
    async fn send_once_is_silent_for_unimportant_kinds_but_flags_them() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let store = Store::open_in_memory().await.unwrap();
        seed_notification(&store, "resource_wait").await;
        connect(&store, &server.uri(), None).await.unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        assert_eq!(send_once(&store).await.unwrap(), 1);
        let body = server.received_requests().await.unwrap();
        let payload: Value = serde_json::from_slice(&body[0].body).unwrap();
        assert_eq!(payload["kind"], "resource_wait");
        assert_eq!(payload["important"], false);
    }

    #[tokio::test]
    async fn send_once_fails_and_stalls_on_non_2xx() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        let store = Store::open_in_memory().await.unwrap();
        let id = seed_notification(&store, "plan_approval").await;
        connect(&store, &server.uri(), None).await.unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        let err = send_once(&store).await.unwrap_err();
        assert!(err.contains("500"), "{err}");
        // The watermark did not advance: the next pass retries the same event.
        let st = status(&store).await.unwrap();
        assert_eq!(st.last_delivered_id, Some(0));
        assert_ne!(st.last_delivered_id, Some(id));
    }

    #[tokio::test]
    async fn send_once_is_a_noop_when_disabled_or_unconfigured() {
        let store = Store::open_in_memory().await.unwrap();
        seed_notification(&store, "review_gate").await;
        assert_eq!(send_once(&store).await.unwrap(), 0);
        connect(&store, "http://10.0.0.9:8080/hook", None)
            .await
            .unwrap();
        disconnect(&store).await.unwrap();
        assert_eq!(send_once(&store).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn secret_rides_as_a_bearer_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header("authorization", "Bearer s3cret"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let store = Store::open_in_memory().await.unwrap();
        seed_notification(&store, "command_approval").await;
        connect(&store, &server.uri(), Some("s3cret"))
            .await
            .unwrap();
        store.set_setting(WATERMARK_KEY, "0").await.unwrap();
        assert_eq!(send_once(&store).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn test_webhook_posts_a_probe_and_validates_override_urls() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let store = Store::open_in_memory().await.unwrap();
        connect(&store, &server.uri(), None).await.unwrap();
        test_webhook(&store, None).await.unwrap();
        let body = server.received_requests().await.unwrap();
        let payload: Value = serde_json::from_slice(&body[0].body).unwrap();
        assert_eq!(payload["event"], "test");
        // A bad override fails without touching the endpoint.
        assert!(test_webhook(&store, Some("gopher://x.y")).await.is_err());
        // Without a stored url and without an override there is nothing to hit.
        let fresh = Store::open_in_memory().await.unwrap();
        assert!(test_webhook(&fresh, None).await.is_err());
    }
}
