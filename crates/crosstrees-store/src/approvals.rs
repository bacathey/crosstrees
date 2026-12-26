//! Command approvals (ADR 0028): the persistence behind `ask`-level
//! projects. The tool layer blocks on a decision; the shell records the
//! request here, notifies the operator, and the UI resolves it. Status is
//! re-read by polling — the row is the source of truth, so no in-process
//! signaling can lose a decision across restarts.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// One command-approval request and its outcome.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandApproval {
    pub id: i64,
    pub run_id: i64,
    pub project_id: i64,
    /// The requested command, argv as supplied by the model.
    pub argv: Vec<String>,
    /// Working directory the command would run in (already sandboxed).
    pub cwd: String,
    /// `pending` | `approved` | `denied` | `expired`.
    pub status: String,
    pub requested_at: String,
    pub decided_at: Option<String>,
}

impl Store {
    /// Record a pending approval request; returns its id.
    pub async fn record_command_approval(
        &self,
        run_id: i64,
        project_id: i64,
        argv: &[String],
        cwd: &str,
    ) -> Result<i64, StoreError> {
        let argv_json =
            serde_json::to_string(argv).map_err(|e| StoreError::Serialize(e.to_string()))?;
        let row = sqlx::query(
            "INSERT INTO command_approvals (run_id, project_id, argv, cwd) VALUES (?, ?, ?, ?) RETURNING id",
        )
        .bind(run_id)
        .bind(project_id)
        .bind(argv_json)
        .bind(cwd)
        .fetch_one(&self.pool)
        .await?;
        Ok(row.get(0))
    }

    /// Every approval still awaiting the operator (newest first).
    pub async fn pending_command_approvals(&self) -> Result<Vec<CommandApproval>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, project_id, argv, cwd, status, requested_at, decided_at
             FROM command_approvals WHERE status = 'pending' ORDER BY id DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(approval_from_row).collect()
    }

    /// The current status of one approval (`None` when unknown). The tool
    /// layer polls this while it waits on the operator.
    pub async fn command_approval_status(&self, id: i64) -> Result<Option<String>, StoreError> {
        let row = sqlx::query("SELECT status FROM command_approvals WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("status")))
    }

    /// Record the operator's decision. Only pending approvals can be
    /// decided; deciding twice is an error, not a silent no-op.
    pub async fn resolve_command_approval(
        &self,
        id: i64,
        approve: bool,
    ) -> Result<CommandApproval, StoreError> {
        let status = if approve { "approved" } else { "denied" };
        let res = sqlx::query(
            "UPDATE command_approvals
             SET status = ?, decided_at = datetime('now')
             WHERE id = ? AND status = 'pending'",
        )
        .bind(status)
        .bind(id)
        .execute(&self.pool)
        .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!(
                "no pending command approval: {id}"
            )));
        }
        self.approval(id)
            .await?
            .ok_or_else(|| StoreError::NotFound(format!("no such command approval: {id}")))
    }

    /// Mark a pending approval expired (timeout at the tool layer).
    pub async fn expire_command_approval(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE command_approvals SET status = 'expired', decided_at = datetime('now')
             WHERE id = ? AND status = 'pending'",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Every approval row for one run (newest first), whatever its status —
    /// the run's approval ledger, operator and coordinator verdicts alike.
    pub async fn command_approvals_for_run(
        &self,
        run_id: i64,
    ) -> Result<Vec<CommandApproval>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, project_id, argv, cwd, status, requested_at, decided_at
             FROM command_approvals WHERE run_id = ? ORDER BY id DESC",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(approval_from_row).collect()
    }

    /// One approval row by id.
    pub async fn approval(&self, id: i64) -> Result<Option<CommandApproval>, StoreError> {
        let row = sqlx::query(
            "SELECT id, run_id, project_id, argv, cwd, status, requested_at, decided_at
             FROM command_approvals WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        row.map(approval_from_row).transpose()
    }
}

fn approval_from_row(r: sqlx::sqlite::SqliteRow) -> Result<CommandApproval, StoreError> {
    let argv_json: String = r.get("argv");
    let argv: Vec<String> = serde_json::from_str(&argv_json)
        .map_err(|e| StoreError::Serialize(format!("argv: {e}")))?;
    Ok(CommandApproval {
        id: r.get("id"),
        run_id: r.get("run_id"),
        project_id: r.get("project_id"),
        argv,
        cwd: r.get("cwd"),
        status: r.get("status"),
        requested_at: r.get("requested_at"),
        decided_at: r.get("decided_at"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture(store: &Store) -> (i64, i64) {
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "work").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();
        (project.id, run.id)
    }

    #[tokio::test]
    async fn record_pending_resolve_round_trip() {
        let store = Store::open_in_memory().await.unwrap();
        let (project_id, run_id) = fixture(&store).await;
        let argv = vec!["cargo".to_string(), "test".to_string()];
        let id = store
            .record_command_approval(run_id, project_id, &argv, "/ws")
            .await
            .unwrap();
        let pending = store.pending_command_approvals().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, id);
        assert_eq!(pending[0].argv, argv);
        assert_eq!(pending[0].cwd, "/ws");
        assert_eq!(pending[0].status, "pending");

        let decided = store.resolve_command_approval(id, true).await.unwrap();
        assert_eq!(decided.status, "approved");
        assert!(decided.decided_at.is_some());
        assert!(store.pending_command_approvals().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn approvals_for_run_list_the_whole_ledger_newest_first() {
        let store = Store::open_in_memory().await.unwrap();
        let (project_id, run_id) = fixture(&store).await;
        let first = store
            .record_command_approval(run_id, project_id, &["ls".into()], "/ws")
            .await
            .unwrap();
        let second = store
            .record_command_approval(run_id, project_id, &["pwd".into()], "/ws")
            .await
            .unwrap();
        store.resolve_command_approval(first, true).await.unwrap();
        store.expire_command_approval(second).await.unwrap();

        let ledger = store.command_approvals_for_run(run_id).await.unwrap();
        assert_eq!(ledger.len(), 2, "decided rows stay on the ledger");
        assert_eq!(ledger[0].id, second);
        assert_eq!(ledger[0].status, "expired");
        assert_eq!(ledger[1].id, first);
        assert_eq!(ledger[1].status, "approved");

        // Another run's approvals never bleed in.
        let other = store.create_run(1).await;
        if let Ok(other) = other {
            assert!(store
                .command_approvals_for_run(other.id)
                .await
                .unwrap()
                .is_empty());
        }
    }

    #[tokio::test]
    async fn deciding_twice_is_an_error() {
        let store = Store::open_in_memory().await.unwrap();
        let (project_id, run_id) = fixture(&store).await;
        let id = store
            .record_command_approval(run_id, project_id, &["ls".into()], "/ws")
            .await
            .unwrap();
        store.resolve_command_approval(id, true).await.unwrap();
        let err = store.resolve_command_approval(id, false).await.unwrap_err();
        assert!(matches!(err, StoreError::NotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn expire_marks_pending_without_deciding() {
        let store = Store::open_in_memory().await.unwrap();
        let (project_id, run_id) = fixture(&store).await;
        let id = store
            .record_command_approval(run_id, project_id, &["ls".into()], "/ws")
            .await
            .unwrap();
        store.expire_command_approval(id).await.unwrap();
        assert_eq!(
            store.command_approval_status(id).await.unwrap().as_deref(),
            Some("expired")
        );
        assert!(store.pending_command_approvals().await.unwrap().is_empty());
    }
}
