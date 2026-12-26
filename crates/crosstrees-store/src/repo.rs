//! Repository APIs over schema v1 (Phase 1 surface): projects, work orders,
//! runs, and the run event log. Deliberately narrow — only what Phase 1
//! needs; Phase 2 grows the rest (no speculative surface).

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// A project row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    /// Row id.
    pub id: i64,
    /// Display name.
    pub name: String,
    /// Whether this is the single active project (ADR 0011).
    pub is_active: bool,
    /// The project's directory — its sandbox root (ADR 0028). NULL for
    /// pre-ADR projects until an operator assigns one.
    pub repo_path: Option<String>,
    /// Command execution level for this project (ADR 0028): `ask`,
    /// `agent_review`, or `allow_all`.
    pub execution_level: String,
}

impl Project {
    /// A pre-ADR project row (no directory, default execution level).
    fn legacy(id: i64, name: String, is_active: bool) -> Self {
        Project {
            id,
            name,
            is_active,
            repo_path: None,
            execution_level: "ask".into(),
        }
    }
}

/// Map a projects-table row (with the ADR 0028 columns) into a [`Project`].
fn project_from_row(r: sqlx::sqlite::SqliteRow) -> Project {
    Project {
        id: r.get("id"),
        name: r.get("name"),
        is_active: r.get::<i64, _>("is_active") != 0,
        repo_path: r.get("repo_path"),
        execution_level: r.get("execution_level"),
    }
}

/// A work order row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkOrder {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Title.
    pub title: String,
    /// Status (draft/ready/running/done/…; Phase 2 defines the state machine).
    pub status: String,
}

/// A run row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// Row id.
    pub id: i64,
    /// The work order this run executes.
    pub work_order_id: i64,
    /// Lifecycle status (`pending`, `running`, `paused`, `finished`, `failed`, `cancelled`).
    pub status: String,
    /// Provider dialect that ran it (empty when unrecorded, e.g. legacy rows).
    pub provider_kind: String,
    /// Model identifier that ran it (empty when unrecorded).
    pub model: String,
    /// Run role: `implement` (executes the work order) or `review`
    /// (adversarial cross-model review, ADR 0006).
    pub kind: String,
}

/// One persisted run event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    /// Row id.
    pub id: i64,
    /// Monotonic per-run sequence number.
    pub seq: i64,
    /// Event kind (matches `AgentEvent` tag names).
    pub kind: String,
    /// JSON payload.
    pub payload: String,
}

impl Store {
    /// Create (and activate) a project. Deactivates any other active project,
    /// per the single-active-project rule (ADR 0011).
    pub async fn create_active_project(&self, name: &str) -> Result<Project, StoreError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE projects SET is_active = 0 WHERE is_active = 1")
            .execute(&mut *tx)
            .await?;
        // Ids come from RETURNING, never last_insert_rowid(): the latter is
        // per-connection and lies when a pooled statement lands elsewhere.
        let row = sqlx::query("INSERT INTO projects (name, is_active) VALUES (?, 1) RETURNING id")
            .bind(name)
            .fetch_one(&mut *tx)
            .await?;
        let id: i64 = row.get(0);
        tx.commit().await?;
        Ok(Project::legacy(id, name.to_string(), true))
    }

    /// Create (and activate) a project whose sandbox root is `repo_path`
    /// (ADR 0028). The caller validates the directory; the store persists it.
    pub async fn create_project_in_dir(
        &self,
        name: &str,
        repo_path: &str,
    ) -> Result<Project, StoreError> {
        let project = self.create_active_project(name).await?;
        self.set_project_repo_path(project.id, repo_path).await?;
        Ok(Project {
            repo_path: Some(repo_path.to_string()),
            ..project
        })
    }

    /// Assign (or reassign) a project's sandbox root directory (ADR 0028).
    pub async fn set_project_repo_path(&self, id: i64, repo_path: &str) -> Result<(), StoreError> {
        let res = sqlx::query("UPDATE projects SET repo_path = ? WHERE id = ?")
            .bind(repo_path)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!("no such project: {id}")));
        }
        Ok(())
    }

    /// Set a project's command execution level (ADR 0028).
    pub async fn set_execution_level(&self, id: i64, level: &str) -> Result<(), StoreError> {
        if !matches!(level, "ask" | "agent_review" | "allow_all") {
            return Err(StoreError::Invalid(format!(
                "unknown execution level: {level} (ask | agent_review | allow_all)"
            )));
        }
        let res = sqlx::query("UPDATE projects SET execution_level = ? WHERE id = ?")
            .bind(level)
            .bind(id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NotFound(format!("no such project: {id}")));
        }
        Ok(())
    }

    /// The currently active project, if any.
    pub async fn active_project(&self) -> Result<Option<Project>, StoreError> {
        let row =
            sqlx::query("SELECT id, name, is_active, repo_path, execution_level FROM projects WHERE is_active = 1")
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(project_from_row))
    }

    /// Every project, oldest first (the sidebar's project list).
    pub async fn list_projects(&self) -> Result<Vec<Project>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, name, is_active, repo_path, execution_level FROM projects ORDER BY id ASC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(project_from_row).collect())
    }

    /// Make an existing project the active one (ADR 0011: exactly one).
    /// Errors when the project does not exist — the caller should not
    /// silently create-and-activate on a typo.
    pub async fn activate_project(&self, id: i64) -> Result<Project, StoreError> {
        let mut tx = self.pool.begin().await?;
        let exists: Option<i64> = sqlx::query("SELECT id FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .map(|r| r.get(0));
        if exists.is_none() {
            return Err(StoreError::NotFound(format!("no such project: {id}")));
        }
        sqlx::query("UPDATE projects SET is_active = 0 WHERE is_active = 1")
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE projects SET is_active = 1 WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        // Re-read so the activated row carries its sandbox root and level.
        let row = sqlx::query(
            "SELECT id, name, is_active, repo_path, execution_level FROM projects WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        Ok(project_from_row(row))
    }

    /// One project by id, with its sandbox root and execution level
    /// (ADR 0028).
    pub async fn project(&self, id: i64) -> Result<Option<Project>, StoreError> {
        let row = sqlx::query(
            "SELECT id, name, is_active, repo_path, execution_level FROM projects WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(project_from_row))
    }

    /// A project's display name, if it exists.
    pub async fn project_name(&self, id: i64) -> Result<Option<String>, StoreError> {
        let row = sqlx::query("SELECT name FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get("name")))
    }

    /// Create a work order in a project.
    pub async fn create_work_order(
        &self,
        project_id: i64,
        title: &str,
    ) -> Result<WorkOrder, StoreError> {
        let row =
            sqlx::query("INSERT INTO work_orders (project_id, title) VALUES (?, ?) RETURNING id")
                .bind(project_id)
                .bind(title)
                .fetch_one(&self.pool)
                .await?;
        let id: i64 = row.get(0);
        Ok(WorkOrder {
            id,
            project_id,
            title: title.to_string(),
            status: "draft".into(),
        })
    }

    /// A work order by id.
    pub async fn work_order(&self, id: i64) -> Result<Option<WorkOrder>, StoreError> {
        let row = sqlx::query("SELECT id, project_id, title, status FROM work_orders WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| WorkOrder {
            id: r.get("id"),
            project_id: r.get("project_id"),
            title: r.get("title"),
            status: r.get("status"),
        }))
    }

    /// A run by id.
    pub async fn run(&self, id: i64) -> Result<Option<Run>, StoreError> {
        let row = sqlx::query(
            "SELECT id, work_order_id, status, provider_kind, model, kind FROM runs WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| Self::run_from_row(&r)))
    }

    fn run_from_row(r: &sqlx::sqlite::SqliteRow) -> Run {
        Run {
            id: r.get("id"),
            work_order_id: r.get("work_order_id"),
            status: r.get("status"),
            provider_kind: r.get("provider_kind"),
            model: r.get("model"),
            kind: r.get("kind"),
        }
    }

    /// Create a pending run for a work order; marks the order `running`.
    pub async fn create_run(&self, work_order_id: i64) -> Result<Run, StoreError> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query("INSERT INTO runs (work_order_id) VALUES (?) RETURNING id")
            .bind(work_order_id)
            .fetch_one(&mut *tx)
            .await?;
        let id: i64 = row.get(0);
        sqlx::query(
            "UPDATE work_orders SET status = 'running', updated_at = datetime('now') WHERE id = ?",
        )
        .bind(work_order_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Run {
            id,
            work_order_id,
            status: "pending".into(),
            provider_kind: String::new(),
            model: String::new(),
            kind: "implement".into(),
        })
    }

    /// Create a pending run with its attribution recorded up front (provider
    /// kind, model, and role kind `implement`/`review`). Does NOT touch the
    /// work order status — review runs must not move an order in `review`
    /// back to `running`.
    pub async fn create_run_with_meta(
        &self,
        work_order_id: i64,
        provider_kind: &str,
        model: &str,
        kind: &str,
    ) -> Result<Run, StoreError> {
        let row = sqlx::query(
            "INSERT INTO runs (work_order_id, provider_kind, model, kind) VALUES (?, ?, ?, ?) \
             RETURNING id",
        )
        .bind(work_order_id)
        .bind(provider_kind)
        .bind(model)
        .bind(kind)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        Ok(Run {
            id,
            work_order_id,
            status: "pending".into(),
            provider_kind: provider_kind.to_string(),
            model: model.to_string(),
            kind: kind.to_string(),
        })
    }

    /// The most recent run of a given role for a work order (newest first),
    /// used to find the implementing run behind a review (ADR 0006).
    pub async fn latest_run_for_work_order(
        &self,
        work_order_id: i64,
        kind: &str,
    ) -> Result<Option<Run>, StoreError> {
        let row = sqlx::query(
            "SELECT id, work_order_id, status, provider_kind, model, kind FROM runs \
             WHERE work_order_id = ? AND kind = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(work_order_id)
        .bind(kind)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(Self::run_from_row))
    }

    /// Update a run's status; sets `finished_at` for terminal statuses.
    pub async fn set_run_status(&self, run_id: i64, status: &str) -> Result<(), StoreError> {
        let terminal = matches!(status, "finished" | "failed" | "cancelled");
        if terminal {
            sqlx::query("UPDATE runs SET status = ?, finished_at = datetime('now') WHERE id = ?")
                .bind(status)
                .bind(run_id)
                .execute(&self.pool)
                .await?;
        } else {
            sqlx::query("UPDATE runs SET status = ? WHERE id = ?")
                .bind(status)
                .bind(run_id)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    /// Run ids for a project, filtered by status (for project-level pause/resume).
    pub async fn project_run_ids(
        &self,
        project_id: i64,
        statuses: &[&str],
    ) -> Result<Vec<i64>, StoreError> {
        // The only dynamic fragment is a run of `?` placeholders — one per
        // status — matched by bound parameters below; no value text lands in
        // the SQL string.
        let placeholders = statuses.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let query = format!(
            "SELECT r.id FROM runs r JOIN work_orders w ON r.work_order_id = w.id \
             WHERE w.project_id = ? AND r.status IN ({placeholders})"
        );
        let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(query)).bind(project_id);
        for status in statuses {
            q = q.bind(status);
        }
        let ids = q.fetch_all(&self.pool).await?;
        Ok(ids)
    }

    /// Append one event to a run's log; sequence numbers are assigned
    /// automatically (max + 1).
    pub async fn append_run_event(
        &self,
        run_id: i64,
        kind: &str,
        payload: &str,
    ) -> Result<RunEvent, StoreError> {
        let mut tx = self.pool.begin().await?;
        let next: i64 =
            sqlx::query("SELECT COALESCE(MAX(seq), 0) + 1 FROM run_events WHERE run_id = ?")
                .bind(run_id)
                .fetch_one(&mut *tx)
                .await?
                .get(0);
        let row = sqlx::query(
            "INSERT INTO run_events (run_id, seq, kind, payload) VALUES (?, ?, ?, ?) RETURNING id",
        )
        .bind(run_id)
        .bind(next)
        .bind(kind)
        .bind(payload)
        .fetch_one(&mut *tx)
        .await?;
        let id: i64 = row.get(0);
        tx.commit().await?;
        Ok(RunEvent {
            id,
            seq: next,
            kind: kind.to_string(),
            payload: payload.to_string(),
        })
    }

    /// All events of a run, in sequence order.
    pub async fn list_run_events(&self, run_id: i64) -> Result<Vec<RunEvent>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, seq, kind, payload FROM run_events WHERE run_id = ? ORDER BY seq",
        )
        .bind(run_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| RunEvent {
                id: r.get("id"),
                seq: r.get("seq"),
                kind: r.get("kind"),
                payload: r.get("payload"),
            })
            .collect())
    }

    /// Persist one [`AgentEvent`] (serialized) against a run.
    pub async fn record_agent_event<S: Serialize>(
        &self,
        run_id: i64,
        event: &S,
    ) -> Result<(), StoreError> {
        let payload =
            serde_json::to_string(event).map_err(|e| StoreError::Serialize(e.to_string()))?;
        let kind = event_kind(event);
        self.append_run_event(run_id, &kind, &payload).await?;
        Ok(())
    }
}

/// Derive the event kind from an `AgentEvent`-shaped value (tag "kind").
fn event_kind<S: Serialize>(event: &S) -> String {
    serde_json::to_value(event)
        .ok()
        .and_then(|v| {
            v.get("kind")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn project_lifecycle_single_active() {
        let store = Store::open_in_memory().await.unwrap();
        let p1 = store.create_active_project("first").await.unwrap();
        assert!(p1.is_active);
        let p2 = store.create_active_project("second").await.unwrap();
        // ADR 0011: only one active project at a time.
        let active = store.active_project().await.unwrap().unwrap();
        assert_eq!(active.id, p2.id);
        assert_eq!(active.name, "second");
    }

    #[tokio::test]
    async fn list_and_activate_projects_switches_active() {
        let store = Store::open_in_memory().await.unwrap();
        let p1 = store.create_active_project("first").await.unwrap();
        let p2 = store.create_active_project("second").await.unwrap();
        // The sidebar lists every project, oldest first, with the flag.
        let all = store.list_projects().await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, p1.id);
        assert!(!all[0].is_active);
        assert_eq!(all[1].id, p2.id);
        assert!(all[1].is_active);
        // Activating an existing project moves the single-active flag (ADR 0011).
        let activated = store.activate_project(p1.id).await.unwrap();
        assert_eq!(activated.name, "first");
        let active = store.active_project().await.unwrap().unwrap();
        assert_eq!(active.id, p1.id);
        let all = store.list_projects().await.unwrap();
        assert!(all[0].is_active && !all[1].is_active);
    }

    #[tokio::test]
    async fn project_directory_and_execution_level_round_trip() {
        let store = Store::open_in_memory().await.unwrap();
        // ADR 0028: pre-ADR-shaped projects carry no directory and default
        // to the fail-closed 'ask' level.
        let p = store.create_active_project("legacy").await.unwrap();
        assert_eq!(p.repo_path, None);
        assert_eq!(p.execution_level, "ask");

        let with_dir = store
            .create_project_in_dir("sandboxed", "/home/op/proj")
            .await
            .unwrap();
        assert_eq!(with_dir.repo_path.as_deref(), Some("/home/op/proj"));

        store.set_execution_level(p.id, "allow_all").await.unwrap();
        let active = store.active_project().await.unwrap().unwrap();
        assert_eq!(active.id, with_dir.id);
        assert_eq!(active.execution_level, "ask");
        let all = store.list_projects().await.unwrap();
        let legacy = all.iter().find(|x| x.id == p.id).unwrap();
        assert_eq!(legacy.execution_level, "allow_all");

        // Invalid levels and unknown projects are errors, not silent writes.
        let err = store.set_execution_level(p.id, "yolo").await.unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");
        let err = store.set_execution_level(999, "ask").await.unwrap_err();
        assert!(matches!(err, StoreError::NotFound(_)), "{err:?}");
    }

    #[tokio::test]
    async fn activate_missing_project_is_an_error_not_a_silent_create() {
        let store = Store::open_in_memory().await.unwrap();
        let err = store.activate_project(999).await.unwrap_err();
        assert!(matches!(err, StoreError::NotFound(_)), "got {err:?}");
        // And the active-project state is untouched by the failed attempt.
        assert!(store.active_project().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn run_creation_marks_work_order_running() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order(project.id, "fix the bug")
            .await
            .unwrap();
        assert_eq!(wo.status, "draft");
        let run = store.create_run(wo.id).await.unwrap();
        assert_eq!(run.status, "pending");
        let wo = store.work_order(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "running");
    }

    #[tokio::test]
    async fn created_ids_are_correct_under_repeated_creates() {
        // Regression: insert + last_insert_rowid() as separate pool statements
        // could land on different connections and return the wrong id, causing
        // FOREIGN KEY constraint failures downstream. RETURNING is airtight.
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        assert!(project.id >= 1);
        for i in 0..20 {
            let wo = store
                .create_work_order(project.id, &format!("order {i}"))
                .await
                .unwrap();
            assert!(wo.id >= 1, "work order id must be real, got {}", wo.id);
            let run = store.create_run(wo.id).await.unwrap();
            assert!(run.id >= 1, "run id must be real, got {}", run.id);
            assert!(store.work_order(wo.id).await.unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn project_run_ids_filters_by_status() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo1 = store
            .create_work_order(project.id, "order 1")
            .await
            .unwrap();
        let wo2 = store
            .create_work_order(project.id, "order 2")
            .await
            .unwrap();

        // Create runs in different states.
        let run1 = store.create_run(wo1.id).await.unwrap();
        let run2 = store.create_run(wo2.id).await.unwrap();

        store.set_run_status(run1.id, "running").await.unwrap();
        store.set_run_status(run2.id, "paused").await.unwrap();

        // Query for running runs.
        let running = store
            .project_run_ids(project.id, &["running"])
            .await
            .unwrap();
        assert_eq!(running, vec![run1.id]);

        // Query for paused runs.
        let paused = store
            .project_run_ids(project.id, &["paused"])
            .await
            .unwrap();
        assert_eq!(paused, vec![run2.id]);

        // Query for multiple statuses.
        let both = store
            .project_run_ids(project.id, &["running", "paused"])
            .await
            .unwrap();
        assert_eq!(both.len(), 2);
        assert!(both.contains(&run1.id));
        assert!(both.contains(&run2.id));

        // Query for a status with no matches.
        let finished = store
            .project_run_ids(project.id, &["finished"])
            .await
            .unwrap();
        assert_eq!(finished, Vec::<i64>::new());
    }

    #[tokio::test]
    async fn run_events_are_sequential_and_ordered() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "t").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        for kind in ["run_started", "turn_started", "content_delta"] {
            store
                .append_run_event(run.id, kind, r#"{"x":1}"#)
                .await
                .unwrap();
        }
        let events = store.list_run_events(run.id).await.unwrap();
        let seqs: Vec<i64> = events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![1, 2, 3]);
        assert_eq!(events[2].kind, "content_delta");
    }

    #[tokio::test]
    async fn agent_events_persist_with_kind_from_tag() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "t").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        let ev = json!({"kind": "tool_result", "call_id": "c1", "ok": true});
        store.record_agent_event(run.id, &ev).await.unwrap();
        let events = store.list_run_events(run.id).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "tool_result");
        assert!(events[0].payload.contains("c1"));
    }

    #[tokio::test]
    async fn terminal_run_status_stamps_finished_at() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "t").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();
        store.set_run_status(run.id, "running").await.unwrap();
        store.set_run_status(run.id, "finished").await.unwrap();
        let row = sqlx::query("SELECT status, finished_at FROM runs WHERE id = ?")
            .bind(run.id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        let status: String = sqlx::Row::get(&row, "status");
        let finished: Option<String> = sqlx::Row::get(&row, "finished_at");
        assert_eq!(status, "finished");
        assert!(finished.is_some());
    }
}
