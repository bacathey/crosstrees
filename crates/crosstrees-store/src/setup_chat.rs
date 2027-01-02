//! Setup-conversation persistence: the grilling / work-plan / steering
//! thread between the operator and the coordinator, stored per project.
//!
//! The client keeps its own copy for display; this module is the durable
//! record the agent loop uses as context (every `orchestrator_chat` run
//! gets the transcript, so the model can actually drive a conversation).
//! Turns are scoped by project — context never bleeds across projects.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// The default number of turns fed back as context (bounded so a long
/// grilling does not blow the model's context window).
pub const TRANSCRIPT_DEFAULT_LIMIT: i64 = 60;

/// One persisted setup-chat turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupChatTurn {
    /// Row id.
    pub id: i64,
    /// Owning project — turns never cross projects.
    pub project_id: i64,
    /// `grilling` | `work-plan` | `steer`.
    pub phase: String,
    /// `operator` | `coordinator`.
    pub speaker: String,
    /// The message text.
    pub body: String,
    /// Creation timestamp (UTC, store default).
    pub created_at: String,
}

impl Store {
    /// Append one turn of a project's setup conversation.
    pub async fn append_setup_chat_turn(
        &self,
        project_id: i64,
        phase: &str,
        speaker: &str,
        body: &str,
    ) -> Result<SetupChatTurn, StoreError> {
        sqlx::query(
            "INSERT INTO setup_chat_turns (project_id, phase, speaker, body)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(project_id)
        .bind(phase)
        .bind(speaker)
        .bind(body)
        .execute(self.pool())
        .await?;
        let id = sqlx::query_scalar::<_, i64>("SELECT last_insert_rowid()")
            .fetch_one(self.pool())
            .await?;
        Ok(SetupChatTurn {
            id,
            project_id,
            phase: phase.to_string(),
            speaker: speaker.to_string(),
            body: body.to_string(),
            created_at: String::new(),
        })
    }

    /// The most recent `limit` turns of a project's setup conversation,
    /// oldest first — the transcript to feed the model (and to rebuild the
    /// UI after a reload).
    pub async fn setup_chat_transcript(
        &self,
        project_id: i64,
        limit: i64,
    ) -> Result<Vec<SetupChatTurn>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, phase, speaker, body, created_at FROM (
                 SELECT id, project_id, phase, speaker, body, created_at
                 FROM setup_chat_turns
                 WHERE project_id = ?1
                 ORDER BY id DESC
                 LIMIT ?2
             ) ORDER BY id ASC",
        )
        .bind(project_id)
        .bind(limit.max(1))
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(SetupChatTurn {
                    id: r.try_get("id")?,
                    project_id: r.try_get("project_id")?,
                    phase: r.try_get("phase")?,
                    speaker: r.try_get("speaker")?,
                    body: r.try_get("body")?,
                    created_at: r.try_get("created_at")?,
                })
            })
            .collect()
    }
}

/// One persisted setup-coverage row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetupCoverageRow {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Canonical dimension name (see `crosstrees_core::coverage`).
    pub dimension: String,
    /// `open` | `covered` | `skipped`.
    pub status: String,
    /// The coordinator's one-line summary of the confirmed answer.
    pub summary: String,
    /// Last update timestamp (UTC, store default).
    pub updated_at: String,
}

impl Store {
    /// Record (upsert) the coverage status of one grilling dimension for
    /// a project: the latest status wins, one row per (project, dimension).
    pub async fn record_setup_coverage(
        &self,
        project_id: i64,
        dimension: &str,
        status: &str,
        summary: &str,
    ) -> Result<SetupCoverageRow, StoreError> {
        sqlx::query(
            "INSERT INTO setup_coverage (project_id, dimension, status, summary, updated_at)
             VALUES (?1, ?2, ?3, ?4, datetime('now'))
             ON CONFLICT (project_id, dimension) DO UPDATE SET
                 status = excluded.status,
                 summary = excluded.summary,
                 updated_at = excluded.updated_at",
        )
        .bind(project_id)
        .bind(dimension)
        .bind(status)
        .bind(summary)
        .execute(self.pool())
        .await?;
        let row = sqlx::query(
            "SELECT id, project_id, dimension, status, summary, updated_at
             FROM setup_coverage WHERE project_id = ?1 AND dimension = ?2",
        )
        .bind(project_id)
        .bind(dimension)
        .fetch_one(self.pool())
        .await?;
        Ok(SetupCoverageRow {
            id: row.try_get("id")?,
            project_id: row.try_get("project_id")?,
            dimension: row.try_get("dimension")?,
            status: row.try_get("status")?,
            summary: row.try_get("summary")?,
            updated_at: row.try_get("updated_at")?,
        })
    }

    /// A project's coverage rows, in first-recorded order.
    pub async fn setup_coverage(
        &self,
        project_id: i64,
    ) -> Result<Vec<SetupCoverageRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, dimension, status, summary, updated_at
             FROM setup_coverage WHERE project_id = ?1 ORDER BY id ASC",
        )
        .bind(project_id)
        .fetch_all(self.pool())
        .await?;
        rows.iter()
            .map(|r| {
                Ok(SetupCoverageRow {
                    id: r.try_get("id")?,
                    project_id: r.try_get("project_id")?,
                    dimension: r.try_get("dimension")?,
                    status: r.try_get("status")?,
                    summary: r.try_get("summary")?,
                    updated_at: r.try_get("updated_at")?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn project(store: &Store, name: &str) -> i64 {
        sqlx::query_scalar("INSERT INTO projects (name) VALUES (?1) RETURNING id")
            .bind(name)
            .fetch_one(store.pool())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn turns_append_and_read_back_in_order() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store, "alpha").await;

        store
            .append_setup_chat_turn(pid, "grilling", "operator", "we build widgets")
            .await
            .unwrap();
        store
            .append_setup_chat_turn(pid, "grilling", "coordinator", "who are the users?")
            .await
            .unwrap();
        store
            .append_setup_chat_turn(pid, "work-plan", "operator", "plan it")
            .await
            .unwrap();

        let turns = store.setup_chat_transcript(pid, 10).await.unwrap();
        let pairs: Vec<(&str, &str)> = turns
            .iter()
            .map(|t| (t.speaker.as_str(), t.body.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("operator", "we build widgets"),
                ("coordinator", "who are the users?"),
                ("operator", "plan it"),
            ]
        );
        assert_eq!(turns[1].phase, "grilling");
        assert_eq!(turns[2].phase, "work-plan");
    }

    #[tokio::test]
    async fn transcript_is_scoped_to_its_project() {
        // Absolute isolation: another project's turns never bleed in.
        let store = Store::open_in_memory().await.unwrap();
        let a = project(&store, "alpha").await;
        let b = project(&store, "beta").await;

        store
            .append_setup_chat_turn(a, "grilling", "operator", "alpha says hi")
            .await
            .unwrap();
        store
            .append_setup_chat_turn(b, "grilling", "coordinator", "beta answers")
            .await
            .unwrap();

        let turns_a = store.setup_chat_transcript(a, 10).await.unwrap();
        let turns_b = store.setup_chat_transcript(b, 10).await.unwrap();
        assert_eq!(turns_a.len(), 1);
        assert_eq!(turns_a[0].body, "alpha says hi");
        assert_eq!(turns_a[0].project_id, a);
        assert_eq!(turns_b.len(), 1);
        assert_eq!(turns_b[0].body, "beta answers");
    }

    #[tokio::test]
    async fn transcript_keeps_the_most_recent_turns() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store, "alpha").await;
        for i in 0..20 {
            store
                .append_setup_chat_turn(pid, "steer", "operator", &format!("turn {i}"))
                .await
                .unwrap();
        }
        let turns = store.setup_chat_transcript(pid, 5).await.unwrap();
        assert_eq!(turns.len(), 5);
        assert_eq!(turns[0].body, "turn 15");
        assert_eq!(turns[4].body, "turn 19");
    }

    #[tokio::test]
    async fn a_turn_for_an_unknown_project_is_rejected() {
        let store = Store::open_in_memory().await.unwrap();
        let err = store
            .append_setup_chat_turn(999, "grilling", "operator", "orphan")
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::Sql(_)), "{err:?}");
    }

    #[tokio::test]
    async fn coverage_upserts_per_dimension() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store, "alpha").await;

        store
            .record_setup_coverage(pid, "purpose", "covered", "a game engine")
            .await
            .unwrap();
        store
            .record_setup_coverage(pid, "users", "open", "")
            .await
            .unwrap();

        let rows = store.setup_coverage(pid).await.unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].dimension, "purpose");
        assert_eq!(rows[0].status, "covered");

        // The latest status for a dimension wins; no second row.
        store
            .record_setup_coverage(pid, "purpose", "skipped", "not relevant")
            .await
            .unwrap();
        let rows = store.setup_coverage(pid).await.unwrap();
        assert_eq!(rows.len(), 2);
        let purpose = rows.iter().find(|r| r.dimension == "purpose").unwrap();
        assert_eq!(purpose.status, "skipped");
        assert_eq!(purpose.summary, "not relevant");
    }

    #[tokio::test]
    async fn coverage_is_scoped_to_its_project() {
        let store = Store::open_in_memory().await.unwrap();
        let a = project(&store, "alpha").await;
        let b = project(&store, "beta").await;
        store
            .record_setup_coverage(a, "risks", "covered", "build times")
            .await
            .unwrap();
        assert!(store.setup_coverage(b).await.unwrap().is_empty());
        assert_eq!(store.setup_coverage(a).await.unwrap().len(), 1);
    }
}
