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
                self.expire_and_clear(id).await;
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
                        self.expire_and_clear(id).await;
                        return false;
                    }
                }
            }
        }
    }
}

impl StoreApprover {
    /// Expire the request and clear its notification, so a cancelled or
    /// timed-out wait never leaves a stale "approval required" in the bell.
    async fn expire_and_clear(&self, id: i64) {
        let _ = self.store.expire_command_approval(id).await;
        let _ = self
            .store
            .acknowledge_notifications_for("command_approval", id)
            .await;
    }
}

/// The `agent_review` level: put the command to the coordinator model for
/// an approve/deny verdict. A strict protocol — the reply must contain
/// `APPROVE` or `DENY`; anything else (or a transport error) refuses.
pub struct ModelReviewApprover {
    provider: Arc<dyn ModelProvider>,
    model: String,
    /// Optional (store, run_id, project_id): when present, every verdict is
    /// best-effort recorded as a decided approval row and an audit entry, so
    /// the operator can see what the coordinator decided (ADR 0028: every
    /// decision audited). Recording never changes the verdict.
    audit: Option<(Store, i64, i64)>,
}

impl ModelReviewApprover {
    pub fn new(provider: Arc<dyn ModelProvider>, model: String) -> Arc<Self> {
        Arc::new(ModelReviewApprover {
            provider,
            model,
            audit: None,
        })
    }

    /// [`new`](Self::new) with the approval-ledger/audit trail wired for
    /// this reviewer's verdicts.
    pub fn audited(
        provider: Arc<dyn ModelProvider>,
        model: String,
        store: Store,
        run_id: i64,
        project_id: i64,
    ) -> Arc<Self> {
        Arc::new(ModelReviewApprover {
            provider,
            model,
            audit: Some((store, run_id, project_id)),
        })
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
        let verdict = upper.contains("APPROVE") && !upper.contains("DENY");
        if let Some((store, run_id, project_id)) = &self.audit {
            // Best-effort ledger entry: the row records the request, the
            // verdict decides it, and the audit entry names the reviewer.
            if let Ok(id) = store
                .record_command_approval(*run_id, *project_id, argv, &cwd.to_string_lossy())
                .await
            {
                let _ = store.resolve_command_approval(id, verdict).await;
                let _ = store
                    .append_audit(
                        "coordinator_model",
                        if verdict {
                            "command_approved"
                        } else {
                            "command_denied"
                        },
                        &serde_json::json!({
                            "approval_id": id,
                            "run_id": run_id,
                            "argv": argv,
                            "reviewer": "agent_review",
                        }),
                    )
                    .await;
            }
        }
        // DENY, ambiguity, or an empty/garbled reply: fail closed.
        verdict
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crosstrees_agents_native::control::RunControl;
    use crosstrees_harness::{HarnessError, Health, ModelInfo};
    use futures::StreamExt;

    /// A provider that answers every completion with one fixed word.
    struct FixedReplyProvider(&'static str);

    #[async_trait]
    impl ModelProvider for FixedReplyProvider {
        fn id(&self) -> &str {
            "fixed"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "stub".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let reply = self.0;
            futures::stream::iter(vec![
                Ok(StreamEvent::ContentDelta(reply.into())),
                Ok(StreamEvent::Done),
            ])
            .boxed()
        }
    }

    async fn fixture() -> (Store, i64, i64) {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "work").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();
        (store, run.id, project.id)
    }

    #[tokio::test]
    async fn approve_verdict_lands_on_the_ledger_audited() {
        let (store, run_id, project_id) = fixture().await;
        let approver = ModelReviewApprover::audited(
            Arc::new(FixedReplyProvider("APPROVE")),
            "m".into(),
            store.clone(),
            run_id,
            project_id,
        );
        let argv = vec!["cargo".to_string(), "test".into()];
        assert!(approver.approve(&argv, std::path::Path::new("/ws")).await);

        let ledger = store.command_approvals_for_run(run_id).await.unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].status, "approved");
        assert_eq!(ledger[0].argv, argv);

        let audit = store.list_audit(50).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "command_approved")
            .expect("the verdict is audited");
        assert_eq!(entry.actor, "coordinator_model");
    }

    #[tokio::test]
    async fn deny_and_garbled_replies_refuse_and_audit() {
        // An explicit DENY.
        let (store, run_id, project_id) = fixture().await;
        let approver = ModelReviewApprover::audited(
            Arc::new(FixedReplyProvider("DENY")),
            "m".into(),
            store.clone(),
            run_id,
            project_id,
        );
        assert!(
            !approver
                .approve(&["ls".into()], std::path::Path::new("/ws"))
                .await
        );
        let ledger = store.command_approvals_for_run(run_id).await.unwrap();
        assert_eq!(ledger[0].status, "denied");
        let audit = store.list_audit(50).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "command_denied"));

        // A garbled reply fails closed the same way.
        let (store2, run2, project2) = fixture().await;
        let approver2 = ModelReviewApprover::audited(
            Arc::new(FixedReplyProvider("perhaps, maybe")),
            "m".into(),
            store2.clone(),
            run2,
            project2,
        );
        assert!(
            !approver2
                .approve(&["ls".into()], std::path::Path::new("/ws"))
                .await
        );
        let ledger2 = store2.command_approvals_for_run(run2).await.unwrap();
        assert_eq!(ledger2[0].status, "denied");
    }

    #[tokio::test]
    async fn cancel_expires_the_request_and_clears_its_notification() {
        let (store, run_id, project_id) = fixture().await;
        let control = RunControl::new();
        let approver = StoreApprover::new(store.clone(), run_id, project_id, None, control.clone());
        let wait = tokio::spawn(async move {
            approver
                .approve(&["ls".into()], std::path::Path::new("/ws"))
                .await
        });

        // Wait for the request to land and its notification to fire.
        let approval_id = loop {
            let pending = store.pending_command_approvals().await.unwrap();
            if let Some(first) = pending.first() {
                break first.id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        assert!(
            !store.pending_notifications().await.unwrap().is_empty(),
            "the operator was notified"
        );

        control.cancel();
        assert!(
            !tokio::time::timeout(Duration::from_secs(5), wait)
                .await
                .expect("the wait ends")
                .unwrap(),
            "cancellation refuses the command"
        );
        assert_eq!(
            store
                .command_approval_status(approval_id)
                .await
                .unwrap()
                .as_deref(),
            Some("expired")
        );
        assert!(
            store.pending_notifications().await.unwrap().is_empty(),
            "no stale approval notification survives the cancel"
        );
    }

    #[tokio::test]
    async fn unaudited_reviewer_stays_stateless() {
        let (store, run_id, _project_id) = fixture().await;
        let approver =
            ModelReviewApprover::new(Arc::new(FixedReplyProvider("APPROVE")), "m".into());
        assert!(
            approver
                .approve(&["ls".into()], std::path::Path::new("/ws"))
                .await
        );
        assert!(
            store
                .command_approvals_for_run(run_id)
                .await
                .unwrap()
                .is_empty(),
            "no ledger wiring, no rows"
        );
        assert!(store.list_audit(50).await.unwrap().is_empty());
    }
}
