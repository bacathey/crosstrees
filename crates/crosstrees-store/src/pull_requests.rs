//! Local pull requests (ADR 0023): git-native landing records. The store
//! owns the rows and their state machine (open → merged | closed); the
//! actual git merge lives in the landing layer (crosstrees-agents-native).

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// One pull-request row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PullRequestRow {
    pub id: i64,
    pub project_id: i64,
    pub work_order_id: Option<i64>,
    pub run_id: Option<i64>,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    /// `open` | `merged` | `closed`.
    pub status: String,
    pub created_at: String,
    pub merged_at: Option<String>,
    pub merge_commit: Option<String>,
    pub notes: String,
}

fn pr_from_row(row: &sqlx::sqlite::SqliteRow) -> PullRequestRow {
    PullRequestRow {
        id: row.try_get("id").unwrap_or_default(),
        project_id: row.try_get("project_id").unwrap_or_default(),
        work_order_id: row.try_get("work_order_id").ok().flatten(),
        run_id: row.try_get("run_id").ok().flatten(),
        source_branch: row.try_get("source_branch").unwrap_or_default(),
        target_branch: row.try_get("target_branch").unwrap_or_default(),
        title: row.try_get("title").unwrap_or_default(),
        status: row.try_get("status").unwrap_or_default(),
        created_at: row.try_get("created_at").unwrap_or_default(),
        merged_at: row.try_get("merged_at").ok().flatten(),
        merge_commit: row.try_get("merge_commit").ok().flatten(),
        notes: row.try_get("notes").unwrap_or_default(),
    }
}

impl Store {
    /// Open a pull request. An existing **open** PR for the same
    /// (source, target) pair is returned instead of duplicated — re-runs
    /// and re-dispatch never stack records for the same merge.
    pub async fn create_pull_request(
        &self,
        project_id: i64,
        work_order_id: Option<i64>,
        run_id: Option<i64>,
        source_branch: &str,
        target_branch: &str,
        title: &str,
    ) -> Result<PullRequestRow, StoreError> {
        let existing = sqlx::query(
            "SELECT * FROM pull_requests \
             WHERE source_branch = ?1 AND target_branch = ?2 AND status = 'open'",
        )
        .bind(source_branch)
        .bind(target_branch)
        .fetch_optional(self.pool())
        .await?;
        if let Some(row) = existing {
            return Ok(pr_from_row(&row));
        }
        let row = sqlx::query(
            "INSERT INTO pull_requests \
                (project_id, work_order_id, run_id, source_branch, target_branch, title) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) RETURNING *",
        )
        .bind(project_id)
        .bind(work_order_id)
        .bind(run_id)
        .bind(source_branch)
        .bind(target_branch)
        .bind(title)
        .fetch_one(self.pool())
        .await?;
        Ok(pr_from_row(&row))
    }

    /// All pull requests of a project, newest first.
    pub async fn pull_requests(&self, project_id: i64) -> Result<Vec<PullRequestRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM pull_requests WHERE project_id = ?1 \
             ORDER BY id DESC",
        )
        .bind(project_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.iter().map(pr_from_row).collect())
    }

    /// One pull request by id.
    pub async fn pull_request(&self, id: i64) -> Result<Option<PullRequestRow>, StoreError> {
        let row = sqlx::query("SELECT * FROM pull_requests WHERE id = ?1")
            .bind(id)
            .fetch_optional(self.pool())
            .await?;
        Ok(row.as_ref().map(pr_from_row))
    }

    /// Open pull requests linked to a work order.
    pub async fn open_pull_requests_for_order(
        &self,
        work_order_id: i64,
    ) -> Result<Vec<PullRequestRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT * FROM pull_requests \
             WHERE work_order_id = ?1 AND status = 'open' ORDER BY id",
        )
        .bind(work_order_id)
        .fetch_all(self.pool())
        .await?;
        Ok(rows.iter().map(pr_from_row).collect())
    }

    /// Stamp a PR merged. Refuses anything but an open PR (the state
    /// machine is enforced here, not by callers).
    pub async fn mark_pull_request_merged(
        &self,
        id: i64,
        merge_commit: &str,
    ) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE pull_requests \
             SET status = 'merged', merged_at = datetime('now'), merge_commit = ?2 \
             WHERE id = ?1 AND status = 'open'",
        )
        .bind(id)
        .bind(merge_commit)
        .execute(self.pool())
        .await?;
        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!(
                "pull request {id} is not open"
            )));
        }
        Ok(())
    }

    /// Close a PR without merging. Refuses anything but an open PR.
    pub async fn close_pull_request(&self, id: i64) -> Result<(), StoreError> {
        let result = sqlx::query(
            "UPDATE pull_requests SET status = 'closed' WHERE id = ?1 AND status = 'open'",
        )
        .bind(id)
        .execute(self.pool())
        .await?;
        if result.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!(
                "pull request {id} is not open"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn seeded() -> (Store, i64) {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        (store, project.id)
    }

    #[tokio::test]
    async fn create_and_list_pull_requests() {
        let (store, project_id) = seeded().await;
        let pr = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "land a")
            .await
            .unwrap();
        assert_eq!(pr.status, "open");
        assert_eq!(pr.source_branch, "feat/a");
        assert_eq!(pr.target_branch, "main");

        let list = store.pull_requests(project_id).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, pr.id);
    }

    #[tokio::test]
    async fn duplicate_open_pr_is_not_stacked() {
        let (store, project_id) = seeded().await;
        let first = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "one")
            .await
            .unwrap();
        let second = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "two")
            .await
            .unwrap();
        assert_eq!(first.id, second.id);
        let list = store.pull_requests(project_id).await.unwrap();
        assert_eq!(list.len(), 1);
    }

    #[tokio::test]
    async fn merged_pr_frees_the_pair_for_a_new_open_pr() {
        let (store, project_id) = seeded().await;
        let pr = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "one")
            .await
            .unwrap();
        store
            .mark_pull_request_merged(pr.id, "deadbeef")
            .await
            .unwrap();
        let again = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "two")
            .await
            .unwrap();
        assert_ne!(again.id, pr.id);
        assert_eq!(again.status, "open");
    }

    #[tokio::test]
    async fn merge_and_close_refuse_non_open_prs() {
        let (store, project_id) = seeded().await;
        let pr = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "one")
            .await
            .unwrap();
        store.close_pull_request(pr.id).await.unwrap();
        let err = store
            .mark_pull_request_merged(pr.id, "abc")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not open"));
        let err = store.close_pull_request(pr.id).await.unwrap_err();
        assert!(err.to_string().contains("not open"));

        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "closed");
        assert!(row.merge_commit.is_none());
    }

    #[tokio::test]
    async fn merged_pr_records_commit_and_timestamp() {
        let (store, project_id) = seeded().await;
        let pr = store
            .create_pull_request(project_id, None, None, "feat/a", "main", "one")
            .await
            .unwrap();
        store
            .mark_pull_request_merged(pr.id, "c0ffee")
            .await
            .unwrap();
        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "merged");
        assert_eq!(row.merge_commit.as_deref(), Some("c0ffee"));
        assert!(row.merged_at.is_some());
    }

    #[tokio::test]
    async fn open_prs_for_order_are_scoped() {
        let (store, project_id) = seeded().await;
        let order_a = store.create_work_order(project_id, "a").await.unwrap();
        let order_b = store.create_work_order(project_id, "b").await.unwrap();
        store
            .create_pull_request(project_id, Some(order_a.id), None, "run/1", "feat/a", "w")
            .await
            .unwrap();
        store
            .create_pull_request(project_id, Some(order_b.id), None, "run/2", "feat/b", "w")
            .await
            .unwrap();
        let open = store
            .open_pull_requests_for_order(order_a.id)
            .await
            .unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].work_order_id, Some(order_a.id));
    }
}
