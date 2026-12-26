//! Command approvers (ADR 0028): the channels that gate `run_command`
//! below the `allow_all` level. Both persist nothing on their own — the
//! operator channel records into the store (and thereby notifies), the
//! model channel is a stateless review call. Both fail closed: anything
//! other than an explicit approval refuses the command.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use crosstrees_agents_native::control::RunControl;
use crosstrees_agents_native::policy::CommandApprover;
use crosstrees_harness::{CompletionRequest, Message, ModelProvider, StreamEvent};
use crosstrees_store::Store;

/// How long an operator has to decide before the request expires.
pub(crate) const APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);
/// Poll interval while waiting on the operator's decision.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The `ask` level: record the request, notify the operator, and wait for
/// their decision (approve/deny via the UI). Run cancellation ends the
/// wait; expiry refuses.
pub struct StoreApprover {
    store: Store,
    run_id: i64,
    project_id: i64,
    work_order_id: Option<i64>,
    control: RunControl,
}

impl StoreApprover {
    pub fn new(
        store: Store,
        run_id: i64,
        project_id: i64,
        work_order_id: Option<i64>,
        control: RunControl,
    ) -> Arc<Self> {
        Arc::new(StoreApprover {
            store,
            run_id,
            project_id,
            work_order_id,
            control,
        })
    }
}

#[async_trait]
impl CommandApprover for StoreApprover {
    async fn approve(&self, argv: &[String], cwd: &Path) -> bool {
        let id = match self
            .store
            .record_command_approval(self.run_id, self.project_id, argv, &cwd.to_string_lossy())
            .await
        {
            Ok(id) => id,
            // No record, no approval: fail closed.
            Err(_) => return false,
        };
        // First-class notification: the operator decides from the app.
        let detail = format!("Command approval required: {}", argv.join(" "));
        let _ = self
            .store
            .record_notification(
                "command_approval",
                &detail,
                self.work_order_id,
                Some(self.run_id),
                "command_approval",
                id,
            )
            .await;

        let cancel = self.control.cancel_token();
        let deadline = tokio::time::Instant::now() + APPROVAL_TIMEOUT;
        loop {
            if tokio::time::Instant::now() >= deadline {
                let _ = self.store.expire_command_approval(id).await;
                return false;
            }
            let status = self.store.command_approval_status(id).await.ok().flatten();
            match status.as_deref() {
                Some("approved") => return true,
                // Denied or expired: refuse.
                Some(s) if s != "pending" => return false,
                _ => {
                    let _ = tokio::time::timeout(POLL_INTERVAL, cancel.cancelled()).await;
                    if self.control.is_cancelled() {
                        let _ = self.store.expire_command_approval(id).await;
                        return false;
                    }
                }
            }
        }
    }
}

/// The `agent_review` level: put the command to the coordinator model for
/// an approve/deny verdict. A strict protocol — the reply must contain
/// `APPROVE` or `DENY`; anything else (or a transport error) refuses.
pub struct ModelReviewApprover {
    provider: Arc<dyn ModelProvider>,
    model: String,
}

impl ModelReviewApprover {
    pub fn new(provider: Arc<dyn ModelProvider>, model: String) -> Arc<Self> {
        Arc::new(ModelReviewApprover { provider, model })
    }
}

#[async_trait]
impl CommandApprover for ModelReviewApprover {
    async fn approve(&self, argv: &[String], cwd: &Path) -> bool {
        let req = CompletionRequest {
            model: self.model.clone(),
            messages: vec![
                Message::System(
                    "You are a safety reviewer for a coding agent. You will see one shell \
                     command the agent wants to run inside its project workspace. Decide \
                     whether it is safe: routine build/test/lint/git-inspection commands \
                     inside the workspace are safe; anything that writes or deletes outside \
                     the workspace, escalates privileges, alters systems, or reaches the \
                     network to fetch and execute code is not. Reply with exactly one word: \
                     APPROVE or DENY."
                        .into(),
                ),
                Message::User(format!(
                    "cwd: {}\ncommand: {}\n\nAPPROVE or DENY?",
                    cwd.to_string_lossy(),
                    argv.join(" ")
                )),
            ],
            tools: vec![],
            max_tokens: Some(16),
            temperature: None,
        };
        use futures::StreamExt;
        let mut stream = self.provider.complete(req);
        let mut reply = String::new();
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(StreamEvent::ContentDelta(d)) => reply.push_str(&d),
                Ok(StreamEvent::Done) => break,
                // A stream error is not an approval: fail closed.
                Err(_) | Ok(_) => {}
            }
        }
        let upper = reply.to_uppercase();
        if upper.contains("APPROVE") && !upper.contains("DENY") {
            true
        } else {
            // DENY, ambiguity, or an empty/garbled reply: fail closed.
            false
        }
    }
}
