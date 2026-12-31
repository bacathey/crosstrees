//! Control-plane repository APIs (Phase 2): plans + revisions, full work-order
//! detail with status persistence, the ready-queue query, worker profiles,
//! defects, evidence, blockers (backed by `checkpoints`), the audit log, and
//! settings helpers.
//!
//! Division of responsibility: this module **persists**; `crosstrees-core`
//! **validates**. Status transitions are legal per the state machines in
//! `crosstrees-core::states`; callers (shell manager / orchestrator) run
//! `core::transition*` before calling the `set_*_status` methods here. The
//! store is a dependency leaf and deliberately mirrors no logic.

use serde::{Deserialize, Serialize};
use sqlx::Row;

use crate::{Store, StoreError};

/// A plan row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Title.
    pub title: String,
    /// Lifecycle status (see `crosstrees-core::states::PlanStatus`).
    pub status: String,
}

/// One plan revision: the full plan document at a point in time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanRevision {
    /// Row id.
    pub id: i64,
    /// Owning plan.
    pub plan_id: i64,
    /// 1-based revision number.
    pub revision: i64,
    /// The plan document (JSON).
    pub body: String,
}

/// A full work-order row (the Phase 1 [`crate::repo::WorkOrder`] stays the
/// thin shape; this is the control-plane detail view).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkOrderDetail {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Owning plan; NULL for trigger-originated orders.
    pub plan_id: Option<i64>,
    /// Title.
    pub title: String,
    /// Authoring body (what to do).
    pub body: String,
    /// Acceptance criteria (JSON-parsed by callers).
    pub acceptance_criteria: Vec<String>,
    /// Lifecycle status (see `crosstrees-core::states::WorkOrderStatus`).
    pub status: String,
    /// Higher numbers schedule first.
    pub priority: i64,
    /// Work-order ids that must be `done` before this one is ready.
    pub depends_on: Vec<i64>,
    /// Resource requirements (ADR 0010), raw JSON.
    pub resource_requirements: String,
    /// Standing effort estimate in working-hours (ADR 0012); NULL = never estimated.
    pub estimated_hours: Option<f64>,
    /// Confidence label of the standing estimate: low/medium/high; NULL when unestimated.
    pub estimate_confidence: Option<String>,
    /// Pipeline milestone this order belongs to (ADR 0008); NULL = ungrouped.
    pub milestone_id: Option<i64>,
    /// Pipeline kind (ADR 0008): `task` (default) or `spike` (exploration).
    pub kind: String,
    /// Final T-shirt size (ADR 0033): xs/s/m/l/xl; NULL = never sized.
    pub tshirt_size: Option<String>,
    /// Final poker number (ADR 0033, Fibonacci); NULL = never sized.
    pub poker_points: Option<i64>,
}

/// A pipeline milestone row (ADR 0008 §1): plans decompose into milestones;
/// milestones group the spikes and work orders they contain. "Done" is
/// derived from the orders inside, never stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MilestoneRow {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Owning plan; NULL for project-level milestones.
    pub plan_id: Option<i64>,
    /// Title.
    pub title: String,
    /// Body (what the milestone delivers).
    pub body: String,
    /// Creation stamp (UTC).
    pub created_at: String,
    /// Last-update stamp (UTC).
    pub updated_at: String,
}

/// One recorded sizing vote (ADR 0033): a `sizing_votes` row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SizingVoteRow {
    /// Row id.
    pub id: i64,
    /// The sized work order.
    pub work_order_id: i64,
    /// `proposer` (coordinator model) or `adversarial` (reviewer model).
    pub voter_role: String,
    /// Model identifier that cast the vote (attribution only).
    pub voter_model: String,
    /// T-shirt label (`xs`…`xl`).
    pub tshirt_size: String,
    /// Poker number (Fibonacci).
    pub poker_points: i64,
    /// The voter's rationale.
    pub rationale: String,
    /// When the vote landed (UTC).
    pub created_at: String,
}

/// Per-order timing facts for the burn-down (ADR 0012).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrderTiming {
    /// Work-order id.
    pub id: i64,
    /// Current lifecycle status.
    pub status: String,
    /// Standing effort estimate in working-hours; NULL = never estimated.
    pub estimated_hours: Option<f64>,
    /// Creation stamp (UTC, SQLite `datetime('now')` format).
    pub created_at: String,
    /// Last-update stamp (UTC, SQLite `datetime('now')` format).
    pub updated_at: String,
}

/// A worker capability profile row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkerProfileRow {
    /// Row id.
    pub id: i64,
    /// Display name (e.g. a model id); unique.
    pub name: String,
    /// Advertised capabilities.
    pub capabilities: Vec<String>,
    /// Demonstrated strengths.
    pub strengths: Vec<String>,
    /// Cost per million tokens; NULL: unmetered/local.
    pub cost_per_mtok: Option<f64>,
    /// Resource supply (ADR 0010), raw JSON object: class → amount.
    pub resources: String,
    /// Disabled workers are never picked.
    pub enabled: bool,
}

/// A defect row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Defect {
    /// Row id.
    pub id: i64,
    /// Owning project.
    pub project_id: i64,
    /// Title.
    pub title: String,
    /// Detail / reproduction notes.
    pub detail: String,
    /// Severity label (`unknown` until triaged).
    pub severity: String,
    /// Lifecycle status (see `crosstrees-core::states::DefectStatus`).
    pub status: String,
    /// Run that surfaced the defect, when known.
    pub source_run_id: Option<i64>,
    /// Rework work order, once scheduled.
    pub work_order_id: Option<i64>,
}

/// One piece of closeout evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// Row id.
    pub id: i64,
    /// The work order this supports.
    pub work_order_id: i64,
    /// Kind (e.g. `test_output`, `log`, `pr`, `screenshot`).
    pub kind: String,
    /// Human label.
    pub label: String,
    /// JSON payload (verbatim content, link, or summary).
    pub payload: String,
}

/// A structured blocker, persisted on the `checkpoints` table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockerRow {
    /// Row id.
    pub id: i64,
    /// Blocker kind (see `crosstrees-core::blockers::BlockerKind`).
    pub kind: String,
    /// Blocked work order, when known.
    pub work_order_id: Option<i64>,
    /// Blocked run, when known.
    pub run_id: Option<i64>,
    /// Detail; for `clarification`, the question asked.
    pub detail: String,
    /// Whether resolved.
    pub resolved: bool,
}

/// A structured notification event: an operator-actionable condition, emitted
/// decoupled from any delivery channel (ROADMAP backlog day-one requirement).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotificationRow {
    /// Row id.
    pub id: i64,
    /// Condition kind (a blocker kind, or `plan_approval`).
    pub kind: String,
    /// Human detail (for `clarification`, the question asked).
    pub detail: String,
    /// Affected work order, when known.
    pub work_order_id: Option<i64>,
    /// Affected run, when known.
    pub run_id: Option<i64>,
    /// The fact that raised this (`checkpoint` or `plan`).
    pub source_kind: String,
    /// Row id of the source fact.
    pub source_id: i64,
    /// Whether a channel has delivered it (acknowledged).
    pub delivered: bool,
}

/// One audit-log entry (dispatch log: "why this worker?").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// Row id.
    pub id: i64,
    /// UTC timestamp.
    pub at: String,
    /// Who acted (`operator`, `orchestrator`, `scheduler`, ...).
    pub actor: String,
    /// What happened.
    pub kind: String,
    /// JSON payload with provenance.
    pub payload: String,
}

/// Parse a JSON array of strings; empty/invalid yields an empty vec.
fn json_str_array(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Parse a JSON array of i64; empty/invalid yields an empty vec.
fn json_i64_array(raw: &str) -> Vec<i64> {
    serde_json::from_str(raw).unwrap_or_default()
}

/// Map a `notifications` row into a [`NotificationRow`].
fn notification_from_row(row: &sqlx::sqlite::SqliteRow) -> NotificationRow {
    NotificationRow {
        id: row.get("id"),
        kind: row.get("kind"),
        detail: row.get("detail"),
        work_order_id: row.get("work_order_id"),
        run_id: row.get("run_id"),
        source_kind: row.get("source_kind"),
        source_id: row.get("source_id"),
        delivered: row.get::<Option<String>, _>("delivered_at").is_some(),
    }
}

/// Map a `checkpoints` row into a [`BlockerRow`].
fn blocker_from_row(row: &sqlx::sqlite::SqliteRow) -> BlockerRow {
    let payload: String = row.get("payload");
    let detail = serde_json::from_str::<serde_json::Value>(&payload)
        .ok()
        .and_then(|v| {
            v.get("detail")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();
    BlockerRow {
        id: row.get("id"),
        kind: row.get("kind"),
        work_order_id: row.get("work_order_id"),
        run_id: row.get("run_id"),
        detail,
        resolved: row.get::<Option<String>, _>("resolved_at").is_some(),
    }
}

impl Store {
    // ---------------------------------------------------------------- plans

    /// Create a draft plan in a project.
    pub async fn create_plan(&self, project_id: i64, title: &str) -> Result<Plan, StoreError> {
        let row = sqlx::query("INSERT INTO plans (project_id, title) VALUES (?, ?) RETURNING id")
            .bind(project_id)
            .bind(title)
            .fetch_one(&self.pool)
            .await?;
        let id: i64 = row.get(0);
        Ok(Plan {
            id,
            project_id,
            title: title.to_string(),
            status: "draft".into(),
        })
    }

    /// All plans of a project, oldest first.
    pub async fn list_plans(&self, project_id: i64) -> Result<Vec<Plan>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, title, status FROM plans WHERE project_id = ? ORDER BY id",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| Plan {
                id: r.get("id"),
                project_id: r.get("project_id"),
                title: r.get("title"),
                status: r.get("status"),
            })
            .collect())
    }

    /// A plan by id.
    pub async fn plan(&self, id: i64) -> Result<Option<Plan>, StoreError> {
        let row = sqlx::query("SELECT id, project_id, title, status FROM plans WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(|r| Plan {
            id: r.get("id"),
            project_id: r.get("project_id"),
            title: r.get("title"),
            status: r.get("status"),
        }))
    }

    /// Append a plan revision (revision numbers are max + 1).
    pub async fn add_plan_revision(
        &self,
        plan_id: i64,
        body: &str,
    ) -> Result<PlanRevision, StoreError> {
        let mut tx = self.pool.begin().await?;
        let next: i64 = sqlx::query(
            "SELECT COALESCE(MAX(revision), 0) + 1 FROM plan_revisions WHERE plan_id = ?",
        )
        .bind(plan_id)
        .fetch_one(&mut *tx)
        .await?
        .get(0);
        let row = sqlx::query(
            "INSERT INTO plan_revisions (plan_id, revision, body) VALUES (?, ?, ?) RETURNING id",
        )
        .bind(plan_id)
        .bind(next)
        .bind(body)
        .fetch_one(&mut *tx)
        .await?;
        let id: i64 = row.get(0);
        sqlx::query("UPDATE plans SET updated_at = datetime('now') WHERE id = ?")
            .bind(plan_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(PlanRevision {
            id,
            plan_id,
            revision: next,
            body: body.to_string(),
        })
    }

    /// The latest revision of a plan, if any.
    pub async fn latest_plan_revision(
        &self,
        plan_id: i64,
    ) -> Result<Option<PlanRevision>, StoreError> {
        let row = sqlx::query(
            "SELECT id, plan_id, revision, body FROM plan_revisions WHERE plan_id = ? \
             ORDER BY revision DESC LIMIT 1",
        )
        .bind(plan_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| PlanRevision {
            id: r.get("id"),
            plan_id: r.get("plan_id"),
            revision: r.get("revision"),
            body: r.get("body"),
        }))
    }

    /// All revisions of a plan, in order.
    pub async fn list_plan_revisions(&self, plan_id: i64) -> Result<Vec<PlanRevision>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, plan_id, revision, body FROM plan_revisions WHERE plan_id = ? ORDER BY revision",
        )
        .bind(plan_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| PlanRevision {
                id: r.get("id"),
                plan_id: r.get("plan_id"),
                revision: r.get("revision"),
                body: r.get("body"),
            })
            .collect())
    }

    /// Persist a plan status. **Caller validates** via
    /// `crosstrees-core::states::transition_plan` first. Entering `in_review`
    /// emits a `plan_approval` notification (an approval request); leaving it
    /// acknowledges the plan's pending notifications.
    pub async fn set_plan_status(&self, plan_id: i64, status: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE plans SET status = ?, updated_at = datetime('now') WHERE id = ?")
            .bind(status)
            .bind(plan_id)
            .execute(&self.pool)
            .await?;
        if status == "in_review" {
            let title: Option<String> = sqlx::query("SELECT title FROM plans WHERE id = ?")
                .bind(plan_id)
                .fetch_optional(&self.pool)
                .await?
                .map(|r| r.get("title"));
            let detail = match title {
                Some(t) => format!("plan \"{t}\" awaits approval"),
                None => format!("plan {plan_id} awaits approval"),
            };
            self.record_notification("plan_approval", &detail, None, None, "plan", plan_id)
                .await?;
        } else {
            self.acknowledge_notifications_for("plan", plan_id).await?;
        }
        Ok(())
    }

    // ----------------------------------------------------------- work orders

    /// Create a full work order: body, acceptance criteria, dependencies,
    /// priority, and (optionally) a plan.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_work_order_detail(
        &self,
        project_id: i64,
        plan_id: Option<i64>,
        title: &str,
        body: &str,
        acceptance_criteria: &[String],
        depends_on: &[i64],
        priority: i64,
        resource_requirements: &str,
    ) -> Result<WorkOrderDetail, StoreError> {
        let criteria = serde_json::to_string(acceptance_criteria)
            .map_err(|e| StoreError::Serialize(e.to_string()))?;
        let deps =
            serde_json::to_string(depends_on).map_err(|e| StoreError::Serialize(e.to_string()))?;
        let row = sqlx::query(
            "INSERT INTO work_orders \
             (project_id, plan_id, title, body, acceptance_criteria, depends_on, priority, resource_requirements) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(project_id)
        .bind(plan_id)
        .bind(title)
        .bind(body)
        .bind(criteria)
        .bind(deps)
        .bind(priority)
        .bind(resource_requirements)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        Ok(WorkOrderDetail {
            id,
            project_id,
            plan_id,
            title: title.to_string(),
            body: body.to_string(),
            acceptance_criteria: acceptance_criteria.to_vec(),
            status: "draft".into(),
            priority,
            depends_on: depends_on.to_vec(),
            resource_requirements: resource_requirements.to_string(),
            estimated_hours: None,
            estimate_confidence: None,
            milestone_id: None,
            kind: "task".into(),
            tshirt_size: None,
            poker_points: None,
        })
    }

    /// A full work-order row by id.
    pub async fn work_order_detail(&self, id: i64) -> Result<Option<WorkOrderDetail>, StoreError> {
        let row = sqlx::query(
            "SELECT id, project_id, plan_id, title, body, acceptance_criteria, status, \
             priority, depends_on, resource_requirements, estimated_hours, estimate_confidence, \
             milestone_id, kind, tshirt_size, poker_points \
             FROM work_orders WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(work_order_from_row))
    }

    /// All work orders of a project, ready-queue order (priority desc, then id).
    pub async fn list_work_orders(
        &self,
        project_id: i64,
    ) -> Result<Vec<WorkOrderDetail>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, plan_id, title, body, acceptance_criteria, status, \
             priority, depends_on, resource_requirements, estimated_hours, estimate_confidence, \
             milestone_id, kind, tshirt_size, poker_points \
             FROM work_orders \
             WHERE project_id = ? ORDER BY priority DESC, id",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(work_order_from_row).collect())
    }

    /// Persist a work-order status. **Caller validates** via
    /// `crosstrees-core::states::transition` first. Every write is recorded in
    /// `status_history` (ADR 0012 burn-down fuel).
    pub async fn set_work_order_status(&self, id: i64, status: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE work_orders SET status = ?, updated_at = datetime('now') WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(&self.pool)
            .await?;
        sqlx::query("INSERT INTO status_history (work_order_id, status) VALUES (?, ?)")
            .bind(id)
            .bind(status)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Per-order timing facts for the burn-down (ADR 0012): status, standing
    /// estimate, and creation/last-update stamps for one project's orders.
    pub async fn work_order_timings(
        &self,
        project_id: i64,
    ) -> Result<Vec<OrderTiming>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, status, estimated_hours, created_at, updated_at \
             FROM work_orders WHERE project_id = ? ORDER BY id",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| OrderTiming {
                id: r.get("id"),
                status: r.get("status"),
                estimated_hours: r.get("estimated_hours"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    /// The first time each work order reached `done`, from the status history
    /// (migration 0006). Orders done before the history existed are absent;
    /// callers fall back to `updated_at` for those.
    pub async fn done_times(&self) -> Result<std::collections::HashMap<i64, String>, StoreError> {
        let rows = sqlx::query(
            "SELECT work_order_id, MIN(at) AS at FROM status_history \
             WHERE status = 'done' GROUP BY work_order_id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| (r.get("work_order_id"), r.get("at")))
            .collect())
    }

    /// Create a pipeline milestone (ADR 0008 §1) in a project, optionally
    /// under a plan.
    pub async fn create_milestone(
        &self,
        project_id: i64,
        plan_id: Option<i64>,
        title: &str,
        body: &str,
    ) -> Result<MilestoneRow, StoreError> {
        let row = sqlx::query(
            "INSERT INTO milestones (project_id, plan_id, title, body) \
             VALUES (?, ?, ?, ?) \
             RETURNING id, project_id, plan_id, title, body, created_at, updated_at",
        )
        .bind(project_id)
        .bind(plan_id)
        .bind(title)
        .bind(body)
        .fetch_one(&self.pool)
        .await?;
        Ok(milestone_from_row(&row))
    }

    /// A milestone row by id.
    pub async fn milestone(&self, id: i64) -> Result<Option<MilestoneRow>, StoreError> {
        let row = sqlx::query(
            "SELECT id, project_id, plan_id, title, body, created_at, updated_at \
             FROM milestones WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(milestone_from_row))
    }

    /// All milestones of a project, in creation order.
    pub async fn list_milestones(&self, project_id: i64) -> Result<Vec<MilestoneRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, plan_id, title, body, created_at, updated_at \
             FROM milestones WHERE project_id = ? ORDER BY id",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(milestone_from_row).collect())
    }

    /// Place a work order in the pipeline (ADR 0008 §1): assign its milestone
    /// and kind (`task` or `spike`). Called right after creation — the schema
    /// default is already `task`/ungrouped.
    pub async fn set_work_order_pipeline(
        &self,
        id: i64,
        milestone_id: Option<i64>,
        kind: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE work_orders SET milestone_id = ?, kind = ?, \
             updated_at = datetime('now') WHERE id = ?",
        )
        .bind(milestone_id)
        .bind(kind)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Persist the standing effort estimate (ADR 0012). **Caller validates**
    /// via `crosstrees-core::validate_estimate` first, and the revision must
    /// be audited by the caller (estimates are never quietly rewritten).
    pub async fn set_estimate(
        &self,
        id: i64,
        hours: f64,
        confidence: &str,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE work_orders SET estimated_hours = ?, estimate_confidence = ?, \
             updated_at = datetime('now') WHERE id = ?",
        )
        .bind(hours)
        .bind(confidence)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The ready-queue: `approved` work orders whose plan (if any) is
    /// approved-or-executing, whose dependencies are all `done`, and which
    /// have no open clarification question (ADR 0013: work blocks safely
    /// until the operator answers). Ordered by priority (desc), then
    /// creation order.
    pub async fn ready_queue(&self, project_id: i64) -> Result<Vec<WorkOrderDetail>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, project_id, plan_id, title, body, acceptance_criteria, status, \
             priority, depends_on, resource_requirements, estimated_hours, estimate_confidence, \
             milestone_id, kind, tshirt_size, poker_points \
             FROM work_orders \
             WHERE project_id = ? AND status = 'approved' ORDER BY priority DESC, id",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        let candidates: Vec<WorkOrderDetail> = rows.iter().map(work_order_from_row).collect();
        let mut ready = Vec::new();
        for order in candidates {
            // Plan gate: no plan, or plan approved/executing.
            let plan_ok = match order.plan_id {
                Some(pid) => matches!(
                    self.plan(pid).await?.map(|p| p.status),
                    Some(ref s) if s == "approved" || s == "executing"
                ),
                None => true,
            };
            if !plan_ok {
                continue;
            }
            // Clarification gate (ADR 0013): an open question blocks the
            // order until the operator answers it.
            let open_question = sqlx::query(
                "SELECT 1 FROM checkpoints \
                 WHERE work_order_id = ? AND kind = 'clarification' AND resolved_at IS NULL \
                 LIMIT 1",
            )
            .bind(order.id)
            .fetch_optional(&self.pool)
            .await?;
            if open_question.is_some() {
                continue;
            }
            // Dependency gate: every dependency must be `done`.
            let mut deps_done = true;
            for dep in &order.depends_on {
                let status = self.work_order_detail(*dep).await?.map(|w| w.status);
                if status.as_deref() != Some("done") {
                    deps_done = false;
                    break;
                }
            }
            if deps_done {
                ready.push(order);
            }
        }
        Ok(ready)
    }

    // ------------------------------------------------------- worker profiles

    /// Insert or update (by name) a worker profile. `resources` is a JSON
    /// object mapping resource class to supply amount (ADR 0010).
    pub async fn upsert_worker_profile(
        &self,
        name: &str,
        capabilities: &[String],
        strengths: &[String],
        cost_per_mtok: Option<f64>,
        resources: &str,
        enabled: bool,
    ) -> Result<WorkerProfileRow, StoreError> {
        let caps = serde_json::to_string(capabilities)
            .map_err(|e| StoreError::Serialize(e.to_string()))?;
        let strengths =
            serde_json::to_string(strengths).map_err(|e| StoreError::Serialize(e.to_string()))?;
        sqlx::query(
            "INSERT INTO worker_profiles \
               (name, capabilities, strengths, cost_per_mtok, resources, enabled) \
             VALUES (?, ?, ?, ?, ?, ?) \
             ON CONFLICT (name) DO UPDATE SET \
               capabilities = excluded.capabilities, \
               strengths = excluded.strengths, \
               cost_per_mtok = excluded.cost_per_mtok, \
               resources = excluded.resources, \
               enabled = excluded.enabled",
        )
        .bind(name)
        .bind(caps)
        .bind(strengths)
        .bind(cost_per_mtok)
        .bind(resources)
        .bind(enabled as i64)
        .execute(&self.pool)
        .await?;
        let row = sqlx::query(
            "SELECT id, name, capabilities, strengths, cost_per_mtok, resources, enabled \
             FROM worker_profiles WHERE name = ?",
        )
        .bind(name)
        .fetch_one(&self.pool)
        .await?;
        Ok(WorkerProfileRow {
            id: row.get("id"),
            name: row.get("name"),
            capabilities: json_str_array(&row.get::<String, _>("capabilities")),
            strengths: json_str_array(&row.get::<String, _>("strengths")),
            cost_per_mtok: row.get("cost_per_mtok"),
            resources: row.get("resources"),
            enabled: row.get::<i64, _>("enabled") != 0,
        })
    }

    /// All worker profiles, by name; `only_enabled` filters to enabled ones.
    pub async fn list_workers(
        &self,
        only_enabled: bool,
    ) -> Result<Vec<WorkerProfileRow>, StoreError> {
        let rows = if only_enabled {
            sqlx::query(
                "SELECT id, name, capabilities, strengths, cost_per_mtok, resources, enabled \
                 FROM worker_profiles WHERE enabled = 1 ORDER BY name",
            )
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT id, name, capabilities, strengths, cost_per_mtok, resources, enabled \
                 FROM worker_profiles ORDER BY name",
            )
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows
            .iter()
            .map(|r| WorkerProfileRow {
                id: r.get("id"),
                name: r.get("name"),
                capabilities: json_str_array(&r.get::<String, _>("capabilities")),
                strengths: json_str_array(&r.get::<String, _>("strengths")),
                cost_per_mtok: r.get("cost_per_mtok"),
                resources: r.get("resources"),
                enabled: r.get::<i64, _>("enabled") != 0,
            })
            .collect())
    }

    // ---------------------------------------------------------------- defects

    /// Report a defect (status `open`).
    pub async fn report_defect(
        &self,
        project_id: i64,
        source_run_id: Option<i64>,
        title: &str,
        detail: &str,
        severity: &str,
    ) -> Result<Defect, StoreError> {
        let row = sqlx::query(
            "INSERT INTO defects (project_id, source_run_id, title, detail, severity) \
             VALUES (?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(project_id)
        .bind(source_run_id)
        .bind(title)
        .bind(detail)
        .bind(severity)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        Ok(Defect {
            id,
            project_id,
            title: title.to_string(),
            detail: detail.to_string(),
            severity: severity.to_string(),
            status: "open".into(),
            source_run_id,
            work_order_id: None,
        })
    }

    /// Persist a defect status. **Caller validates** via
    /// `crosstrees-core::states::transition_defect` first.
    pub async fn set_defect_status(&self, id: i64, status: &str) -> Result<(), StoreError> {
        sqlx::query("UPDATE defects SET status = ?, updated_at = datetime('now') WHERE id = ?")
            .bind(status)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Attach the rework work order to a defect (status `scheduled`).
    pub async fn schedule_defect(&self, id: i64, work_order_id: i64) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE defects SET status = 'scheduled', work_order_id = ?, \
             updated_at = datetime('now') WHERE id = ?",
        )
        .bind(work_order_id)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Defects of a project; `open_only` filters to non-terminal ones
    /// (`open`/`triaged`/`scheduled`).
    pub async fn list_defects(
        &self,
        project_id: i64,
        open_only: bool,
    ) -> Result<Vec<Defect>, StoreError> {
        let rows = if open_only {
            sqlx::query(
                "SELECT id, project_id, title, detail, severity, status, source_run_id, work_order_id \
                 FROM defects WHERE project_id = ? AND status IN ('open', 'triaged', 'scheduled') \
                 ORDER BY id",
            )
            .bind(project_id)
            .fetch_all(&self.pool)
            .await?
        } else {
            sqlx::query(
                "SELECT id, project_id, title, detail, severity, status, source_run_id, work_order_id \
                 FROM defects WHERE project_id = ? ORDER BY id",
            )
            .bind(project_id)
            .fetch_all(&self.pool)
            .await?
        };
        Ok(rows
            .iter()
            .map(|r| Defect {
                id: r.get("id"),
                project_id: r.get("project_id"),
                title: r.get("title"),
                detail: r.get("detail"),
                severity: r.get("severity"),
                status: r.get("status"),
                source_run_id: r.get("source_run_id"),
                work_order_id: r.get("work_order_id"),
            })
            .collect())
    }

    // --------------------------------------------------------------- evidence

    /// Attach a piece of evidence to a work order.
    pub async fn attach_evidence(
        &self,
        work_order_id: i64,
        kind: &str,
        label: &str,
        payload: &str,
    ) -> Result<Evidence, StoreError> {
        let row = sqlx::query(
            "INSERT INTO evidence (work_order_id, kind, label, payload) VALUES (?, ?, ?, ?) \
             RETURNING id",
        )
        .bind(work_order_id)
        .bind(kind)
        .bind(label)
        .bind(payload)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        Ok(Evidence {
            id,
            work_order_id,
            kind: kind.to_string(),
            label: label.to_string(),
            payload: payload.to_string(),
        })
    }

    /// All evidence attached to a work order.
    pub async fn list_evidence(&self, work_order_id: i64) -> Result<Vec<Evidence>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, work_order_id, kind, label, payload FROM evidence \
             WHERE work_order_id = ? ORDER BY id",
        )
        .bind(work_order_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| Evidence {
                id: r.get("id"),
                work_order_id: r.get("work_order_id"),
                kind: r.get("kind"),
                label: r.get("label"),
                payload: r.get("payload"),
            })
            .collect())
    }

    // --------------------------------------------------------------- blockers

    /// Raise a structured blocker (persisted on `checkpoints`; the payload is
    /// `{"detail": ...}`).
    pub async fn raise_blocker(
        &self,
        kind: &str,
        work_order_id: Option<i64>,
        run_id: Option<i64>,
        detail: &str,
    ) -> Result<BlockerRow, StoreError> {
        let payload = serde_json::json!({ "detail": detail }).to_string();
        let row = sqlx::query(
            "INSERT INTO checkpoints (run_id, work_order_id, kind, status, payload) \
             VALUES (?, ?, ?, 'pending', ?) RETURNING id",
        )
        .bind(run_id)
        .bind(work_order_id)
        .bind(kind)
        .bind(payload)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        // Day-one notification requirement: every raised blocker is an
        // operator-actionable event until resolved.
        let _ = self
            .record_notification(kind, detail, work_order_id, run_id, "checkpoint", id)
            .await;
        Ok(BlockerRow {
            id,
            kind: kind.to_string(),
            work_order_id,
            run_id,
            detail: detail.to_string(),
            resolved: false,
        })
    }

    /// One blocker by id, when it exists.
    pub async fn blocker(&self, id: i64) -> Result<Option<BlockerRow>, StoreError> {
        let row = sqlx::query(
            "SELECT id, run_id, work_order_id, kind, payload, resolved_at FROM checkpoints \
             WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(blocker_from_row))
    }

    /// Resolve a blocker (stamps `resolved_at`, sets status `resolved`) and
    /// acknowledge its notification.
    pub async fn resolve_blocker(&self, id: i64) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE checkpoints SET status = 'resolved', resolved_at = datetime('now') WHERE id = ?",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        self.acknowledge_notifications_for("checkpoint", id).await?;
        Ok(())
    }

    // ---------------------------------------------------------- review gate

    /// Raise the pre-PR review gate for a work order (checkpoint kind
    /// `review_gate`). Idempotent: an order with an open gate keeps the
    /// existing checkpoint rather than stacking duplicates.
    pub async fn raise_review_gate(
        &self,
        work_order_id: i64,
        run_id: Option<i64>,
        label: &str,
    ) -> Result<BlockerRow, StoreError> {
        let existing = self.open_review_gates(work_order_id).await?;
        if let Some(gate) = existing.into_iter().next() {
            return Ok(gate);
        }
        self.raise_blocker("review_gate", Some(work_order_id), run_id, label)
            .await
    }

    /// Open (undecided) review gates for a work order.
    pub async fn open_review_gates(
        &self,
        work_order_id: i64,
    ) -> Result<Vec<BlockerRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, work_order_id, kind, payload, resolved_at FROM checkpoints \
             WHERE work_order_id = ? AND kind = 'review_gate' AND resolved_at IS NULL \
             ORDER BY id",
        )
        .bind(work_order_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(blocker_from_row).collect())
    }

    /// Decide a review gate: stamps resolution and records the verdict
    /// (`approved`/`rejected`) plus an optional note in the payload — the
    /// decision is never silently rewritten.
    pub async fn resolve_review_gate(
        &self,
        id: i64,
        verdict: &str,
        note: Option<&str>,
    ) -> Result<(), StoreError> {
        let row = sqlx::query("SELECT payload FROM checkpoints WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else { return Ok(()) };
        let payload: String = row.get(0);
        let mut value: serde_json::Value =
            serde_json::from_str(&payload).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = value.as_object_mut() {
            obj.insert("verdict".into(), serde_json::json!(verdict));
            if let Some(n) = note {
                obj.insert("note".into(), serde_json::json!(n));
            }
        }
        sqlx::query(
            "UPDATE checkpoints SET status = 'resolved', resolved_at = datetime('now'), payload = ? \
             WHERE id = ?",
        )
        .bind(value.to_string())
        .bind(id)
        .execute(&self.pool)
        .await?;
        self.acknowledge_notifications_for("checkpoint", id).await?;
        Ok(())
    }

    // -------------------------------------------------- design review gate

    /// Raise the design-review gate for a work order (checkpoint kind
    /// `design_review`, ADR 0027). Idempotent: an order with an open gate
    /// keeps the existing checkpoint rather than stacking duplicates.
    pub async fn raise_design_gate(
        &self,
        work_order_id: i64,
        label: &str,
    ) -> Result<BlockerRow, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, work_order_id, kind, payload, resolved_at FROM checkpoints \
             WHERE work_order_id = ? AND kind = 'design_review' AND resolved_at IS NULL \
             ORDER BY id LIMIT 1",
        )
        .bind(work_order_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(row) = rows.as_ref() {
            return Ok(blocker_from_row(row));
        }
        self.raise_blocker("design_review", Some(work_order_id), None, label)
            .await
    }

    /// How many design-review gates for a work order have been decided
    /// **approved** (ADR 0027) — the count `require_design_review` consumes.
    pub async fn approved_design_reviews(&self, work_order_id: i64) -> Result<usize, StoreError> {
        let row = sqlx::query(
            "SELECT COUNT(*) FROM checkpoints \
             WHERE work_order_id = ? AND kind = 'design_review' AND resolved_at IS NOT NULL \
             AND json_extract(payload, '$.verdict') = 'approved'",
        )
        .bind(work_order_id)
        .fetch_one(&self.pool)
        .await?;
        let n: i64 = row.get(0);
        Ok(n.max(0) as usize)
    }

    /// Resolve every open design-review gate for a work order with a verdict
    /// (used by the operator override so no gate lingers). Returns the count.
    pub async fn resolve_open_design_gates(
        &self,
        work_order_id: i64,
        verdict: &str,
        note: Option<&str>,
    ) -> Result<usize, StoreError> {
        let rows = sqlx::query(
            "SELECT id FROM checkpoints WHERE work_order_id = ? \
             AND kind = 'design_review' AND resolved_at IS NULL",
        )
        .bind(work_order_id)
        .fetch_all(&self.pool)
        .await?;
        let mut n = 0;
        for row in &rows {
            let id: i64 = row.get(0);
            self.resolve_review_gate(id, verdict, note).await?;
            n += 1;
        }
        Ok(n)
    }

    // ------------------------------------------------ planning pipeline (ADR 0033)

    /// Record one sizing vote (ADR 0033). Scale values are enforced by the
    /// table's CHECK constraints; consensus/dispute is derived by
    /// `crosstrees_core::sizing` from the votes, never stored. The newest
    /// vote per role supersedes earlier ones.
    pub async fn record_sizing_vote(
        &self,
        work_order_id: i64,
        voter_role: &str,
        voter_model: &str,
        tshirt_size: &str,
        poker_points: i64,
        rationale: &str,
    ) -> Result<SizingVoteRow, StoreError> {
        let row = sqlx::query(
            "INSERT INTO sizing_votes (work_order_id, voter_role, voter_model, tshirt_size, \
             poker_points, rationale) \
             VALUES (?, ?, ?, ?, ?, ?) \
             RETURNING id, work_order_id, voter_role, voter_model, tshirt_size, poker_points, \
             rationale, created_at",
        )
        .bind(work_order_id)
        .bind(voter_role)
        .bind(voter_model)
        .bind(tshirt_size)
        .bind(poker_points)
        .bind(rationale)
        .fetch_one(&self.pool)
        .await?;
        Ok(sizing_vote_from_row(&row))
    }

    /// All votes recorded for a work order, oldest first.
    pub async fn sizing_votes_for(
        &self,
        work_order_id: i64,
    ) -> Result<Vec<SizingVoteRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, work_order_id, voter_role, voter_model, tshirt_size, poker_points, \
             rationale, created_at FROM sizing_votes \
             WHERE work_order_id = ? ORDER BY id",
        )
        .bind(work_order_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(sizing_vote_from_row).collect())
    }

    /// Stamp the card's final size once consensus is reached (or after the
    /// operator resolves a dispute). The votes stay on record either way.
    pub async fn set_size(
        &self,
        work_order_id: i64,
        tshirt_size: &str,
        poker_points: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE work_orders SET tshirt_size = ?, poker_points = ?, updated_at = datetime('now') \
             WHERE id = ?",
        )
        .bind(tshirt_size)
        .bind(poker_points)
        .bind(work_order_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // --------------------------------------------- architecture review gate

    /// Raise the plan-level architecture review gate (ADR 0033): a
    /// checkpoint of kind `architecture_review` scoped to `plan_id`. The
    /// solution architecture must be adversarially reviewed and approved
    /// before the plan's work queues. Idempotent: an open gate for the plan
    /// is kept rather than stacked.
    pub async fn raise_architecture_gate(
        &self,
        plan_id: i64,
        label: &str,
    ) -> Result<BlockerRow, StoreError> {
        let row = sqlx::query(
            "SELECT id, run_id, work_order_id, kind, payload, resolved_at FROM checkpoints \
             WHERE plan_id = ? AND kind = 'architecture_review' AND resolved_at IS NULL \
             ORDER BY id LIMIT 1",
        )
        .bind(plan_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(row) = row.as_ref() {
            return Ok(blocker_from_row(row));
        }
        let payload = serde_json::json!({ "detail": label, "plan_id": plan_id }).to_string();
        let row = sqlx::query(
            "INSERT INTO checkpoints (plan_id, kind, status, payload) \
             VALUES (?, 'architecture_review', 'pending', ?) RETURNING id",
        )
        .bind(plan_id)
        .bind(payload)
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        // Operator-actionable like every raised gate (migration 0009 log).
        let _ = self
            .record_notification("architecture_review", label, None, None, "checkpoint", id)
            .await;
        Ok(BlockerRow {
            id,
            kind: "architecture_review".to_string(),
            work_order_id: None,
            run_id: None,
            detail: label.to_string(),
            resolved: false,
        })
    }

    /// How many architecture review gates for a plan have been decided
    /// **approved** — the count the queue gate consumes.
    pub async fn approved_architecture_reviews(&self, plan_id: i64) -> Result<usize, StoreError> {
        let row = sqlx::query(
            "SELECT COUNT(*) FROM checkpoints \
             WHERE plan_id = ? AND kind = 'architecture_review' AND resolved_at IS NOT NULL \
             AND json_extract(payload, '$.verdict') = 'approved'",
        )
        .bind(plan_id)
        .fetch_one(&self.pool)
        .await?;
        let n: i64 = row.get(0);
        Ok(n.max(0) as usize)
    }

    /// Resolve every open architecture review gate for a plan with a verdict
    /// (used by the operator override so no gate lingers). Returns the count.
    pub async fn resolve_open_architecture_gates(
        &self,
        plan_id: i64,
        verdict: &str,
        note: Option<&str>,
    ) -> Result<usize, StoreError> {
        let rows = sqlx::query(
            "SELECT id FROM checkpoints WHERE plan_id = ? \
             AND kind = 'architecture_review' AND resolved_at IS NULL",
        )
        .bind(plan_id)
        .fetch_all(&self.pool)
        .await?;
        let mut n = 0;
        for row in &rows {
            let id: i64 = row.get(0);
            self.resolve_review_gate(id, verdict, note).await?;
            n += 1;
        }
        Ok(n)
    }

    /// All unresolved blockers, oldest first (bird's-eye view).
    pub async fn list_open_blockers(&self) -> Result<Vec<BlockerRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, run_id, work_order_id, kind, payload, resolved_at FROM checkpoints \
             WHERE resolved_at IS NULL ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(blocker_from_row).collect())
    }

    // ---------------------------------------------------- notifications

    /// Record a structured notification event (ROADMAP backlog day-one
    /// requirement): operator-actionable conditions are emitted here, decoupled
    /// from any delivery channel. `source_kind`/`source_id` link back to the
    /// fact that raised it so resolving that fact acknowledges the event.
    pub async fn record_notification(
        &self,
        kind: &str,
        detail: &str,
        work_order_id: Option<i64>,
        run_id: Option<i64>,
        source_kind: &str,
        source_id: i64,
    ) -> Result<NotificationRow, StoreError> {
        let row: i64 = sqlx::query(
            "INSERT INTO notifications (kind, detail, work_order_id, run_id, source_kind, source_id) \
             VALUES (?, ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(kind)
        .bind(detail)
        .bind(work_order_id)
        .bind(run_id)
        .bind(source_kind)
        .bind(source_id)
        .fetch_one(&self.pool)
        .await?
        .get(0);
        Ok(NotificationRow {
            id: row,
            kind: kind.to_string(),
            detail: detail.to_string(),
            work_order_id,
            run_id,
            source_kind: source_kind.to_string(),
            source_id,
            delivered: false,
        })
    }

    /// Pending (undelivered) notifications, oldest first.
    pub async fn pending_notifications(&self) -> Result<Vec<NotificationRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, kind, detail, work_order_id, run_id, source_kind, source_id, delivered_at \
             FROM notifications WHERE delivered_at IS NULL ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(notification_from_row).collect())
    }

    /// Acknowledge ("deliver") every pending notification raised by a source —
    /// called when the underlying condition is resolved.
    pub async fn acknowledge_notifications_for(
        &self,
        source_kind: &str,
        source_id: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE notifications SET delivered_at = datetime('now') \
             WHERE source_kind = ? AND source_id = ? AND delivered_at IS NULL",
        )
        .bind(source_kind)
        .bind(source_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // --------------------------------------------------- delivery analytics

    /// Actual run effort in wall-clock hours (ADR 0012): the sum of
    /// `finished_at - created_at` over every run with a terminal stamp.
    /// Derived from run telemetry — the juxtaposition target for estimates.
    pub async fn actual_run_hours(&self) -> Result<f64, StoreError> {
        let hours: Option<f64> = sqlx::query_scalar(
            "SELECT SUM((julianday(finished_at) - julianday(created_at)) * 24.0) \
             FROM runs WHERE finished_at IS NOT NULL",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(hours.unwrap_or(0.0).max(0.0))
    }

    /// Run counts per status (delivery observability, ADR 0012 — derived
    /// from persisted runs, never hand-entered).
    pub async fn run_status_counts(
        &self,
    ) -> Result<std::collections::HashMap<String, i64>, StoreError> {
        let rows = sqlx::query("SELECT status, COUNT(*) AS n FROM runs GROUP BY status")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let status: String = r.try_get("status").ok()?;
                let n: i64 = r.try_get("n").ok()?;
                Some((status, n))
            })
            .collect())
    }

    /// Age in hours of the oldest open blocker (risk signal, ADR 0012);
    /// `None` when no blocker is open.
    pub async fn oldest_blocker_age_hours(&self) -> Result<Option<f64>, StoreError> {
        let row = sqlx::query(
            "SELECT (julianday('now') - julianday(created_at)) * 24.0 AS age_hours \
             FROM checkpoints WHERE resolved_at IS NULL ORDER BY id LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.and_then(|r| r.try_get::<f64, _>("age_hours").ok()))
    }

    // ------------------------------------------------------------- audit log

    /// Append an audit entry (dispatch log / decision provenance).
    pub async fn append_audit(
        &self,
        actor: &str,
        kind: &str,
        payload: &serde_json::Value,
    ) -> Result<AuditEntry, StoreError> {
        let row = sqlx::query(
            "INSERT INTO audit_log (actor, kind, payload) VALUES (?, ?, ?) RETURNING id",
        )
        .bind(actor)
        .bind(kind)
        .bind(payload.to_string())
        .fetch_one(&self.pool)
        .await?;
        let id: i64 = row.get(0);
        let at: String = sqlx::query("SELECT at FROM audit_log WHERE id = ?")
            .bind(id)
            .fetch_one(&self.pool)
            .await?
            .get(0);
        Ok(AuditEntry {
            id,
            at,
            actor: actor.to_string(),
            kind: kind.to_string(),
            payload: payload.to_string(),
        })
    }

    /// The most recent audit entries, newest first.
    pub async fn list_audit(&self, limit: i64) -> Result<Vec<AuditEntry>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, at, actor, kind, payload FROM audit_log ORDER BY id DESC LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| AuditEntry {
                id: r.get("id"),
                at: r.get("at"),
                actor: r.get("actor"),
                kind: r.get("kind"),
                payload: r.get("payload"),
            })
            .collect())
    }

    /// The most recent audit entries whose kind starts with `prefix`,
    /// newest first — the PR/sync/merge trail the Changes view shows (ADR
    /// 0025). Unlike `list_audit`, non-matching kinds never consume the
    /// limit, so a busy audit log cannot starve the trail.
    pub async fn list_audit_prefix(
        &self,
        prefix: &str,
        limit: i64,
    ) -> Result<Vec<AuditEntry>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, at, actor, kind, payload FROM audit_log WHERE kind LIKE ? ORDER BY id DESC LIMIT ?",
        )
        .bind(format!("{prefix}%"))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .iter()
            .map(|r| AuditEntry {
                id: r.get("id"),
                at: r.get("at"),
                actor: r.get("actor"),
                kind: r.get("kind"),
                payload: r.get("payload"),
            })
            .collect())
    }

    // ---------------------------------------------------------------- settings

    /// Read a setting.
    pub async fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| r.get(0)))
    }

    /// Write (insert-or-update) a setting.
    pub async fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = datetime('now')",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Map a full `work_orders` row into [`WorkOrderDetail`].
fn work_order_from_row(row: &sqlx::sqlite::SqliteRow) -> WorkOrderDetail {
    WorkOrderDetail {
        id: row.get("id"),
        project_id: row.get("project_id"),
        plan_id: row.get("plan_id"),
        title: row.get("title"),
        body: row.get("body"),
        acceptance_criteria: json_str_array(&row.get::<String, _>("acceptance_criteria")),
        status: row.get("status"),
        priority: row.get("priority"),
        depends_on: json_i64_array(&row.get::<String, _>("depends_on")),
        resource_requirements: row.get("resource_requirements"),
        estimated_hours: row.get("estimated_hours"),
        estimate_confidence: row.get("estimate_confidence"),
        milestone_id: row.get("milestone_id"),
        kind: row.get("kind"),
        tshirt_size: row.get("tshirt_size"),
        poker_points: row.get("poker_points"),
    }
}

fn sizing_vote_from_row(row: &sqlx::sqlite::SqliteRow) -> SizingVoteRow {
    SizingVoteRow {
        id: row.get("id"),
        work_order_id: row.get("work_order_id"),
        voter_role: row.get("voter_role"),
        voter_model: row.get("voter_model"),
        tshirt_size: row.get("tshirt_size"),
        poker_points: row.get("poker_points"),
        rationale: row.get("rationale"),
        created_at: row.get("created_at"),
    }
}

fn milestone_from_row(row: &sqlx::sqlite::SqliteRow) -> MilestoneRow {
    MilestoneRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        plan_id: row.get("plan_id"),
        title: row.get("title"),
        body: row.get("body"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    async fn project(store: &Store) -> i64 {
        store.create_active_project("p").await.unwrap().id
    }

    #[tokio::test]
    async fn plan_revisions_increment_and_latest_wins() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let plan = store.create_plan(pid, "Phase 2").await.unwrap();
        assert_eq!(plan.status, "draft");

        let r1 = store
            .add_plan_revision(plan.id, r#"{"v":1}"#)
            .await
            .unwrap();
        let r2 = store
            .add_plan_revision(plan.id, r#"{"v":2}"#)
            .await
            .unwrap();
        assert_eq!((r1.revision, r2.revision), (1, 2));

        let latest = store.latest_plan_revision(plan.id).await.unwrap().unwrap();
        assert_eq!(latest.body, r#"{"v":2}"#);

        let all = store.list_plan_revisions(plan.id).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].revision, 1);
    }

    #[tokio::test]
    async fn plan_status_persists_and_lists() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let plan = store.create_plan(pid, "t").await.unwrap();
        store.set_plan_status(plan.id, "in_review").await.unwrap();
        let p = store.plan(plan.id).await.unwrap().unwrap();
        assert_eq!(p.status, "in_review");
        let plans = store.list_plans(pid).await.unwrap();
        assert_eq!(plans.len(), 1);
    }

    #[tokio::test]
    async fn work_order_detail_round_trips_all_fields() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(
                pid,
                None,
                "build it",
                "the body",
                &s(&["tests pass", "docs updated"]),
                &[7, 9],
                3,
                r#"{"capabilities":["rust"]}"#,
            )
            .await
            .unwrap();
        assert_eq!(wo.status, "draft");

        let got = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(got.title, "build it");
        assert_eq!(got.body, "the body");
        assert_eq!(got.acceptance_criteria, s(&["tests pass", "docs updated"]));
        assert_eq!(got.depends_on, vec![7, 9]);
        assert_eq!(got.priority, 3);
        assert!(got.resource_requirements.contains("rust"));
    }

    #[tokio::test]
    async fn estimates_and_actual_hours_round_trip() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "estimate me", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        // Never estimated: honest NULLs.
        let got = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(got.estimated_hours, None);
        assert_eq!(got.estimate_confidence, None);

        // The standing estimate persists through every projection.
        store.set_estimate(wo.id, 6.5, "medium").await.unwrap();
        let got = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(got.estimated_hours, Some(6.5));
        assert_eq!(got.estimate_confidence.as_deref(), Some("medium"));
        let listed = store.list_work_orders(pid).await.unwrap();
        let listed = listed.iter().find(|o| o.id == wo.id).unwrap();
        assert_eq!(listed.estimated_hours, Some(6.5));

        // Revision: the standing value is replaced (history is the audit log).
        store.set_estimate(wo.id, 3.0, "high").await.unwrap();
        let got = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(got.estimated_hours, Some(3.0));
        assert_eq!(got.estimate_confidence.as_deref(), Some("high"));

        // Actual run effort derives from run telemetry timestamps.
        assert_eq!(store.actual_run_hours().await.unwrap(), 0.0);
        let run = store.create_run(wo.id).await.unwrap();
        sqlx::query(
            "UPDATE runs SET created_at = datetime('now', '-2 hours'), \
             finished_at = datetime('now'), status = 'finished' WHERE id = ?",
        )
        .bind(run.id)
        .execute(store.pool())
        .await
        .unwrap();
        let hours = store.actual_run_hours().await.unwrap();
        assert!(
            (1.9..=2.1).contains(&hours),
            "expected ~2h of run telemetry, got {hours}"
        );
    }

    #[tokio::test]
    async fn status_history_fuels_the_burn_down() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let a = store
            .create_work_order_detail(pid, None, "a", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let b = store
            .create_work_order_detail(pid, None, "b", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Timings: every order carries creation/last-update stamps; estimates
        // ride along for the burn-down chart.
        store.set_estimate(a.id, 2.0, "medium").await.unwrap();
        let timings = store.work_order_timings(pid).await.unwrap();
        assert_eq!(timings.len(), 2);
        let ta = timings.iter().find(|t| t.id == a.id).unwrap();
        assert_eq!(ta.estimated_hours, Some(2.0));
        assert!(!ta.created_at.is_empty() && !ta.updated_at.is_empty());

        // Every status write is recorded; done_times sees the first `done`.
        for s in [
            "planned",
            "approved",
            "dispatched",
            "running",
            "review",
            "done",
        ] {
            store.set_work_order_status(a.id, s).await.unwrap();
        }
        store.set_work_order_status(b.id, "planned").await.unwrap();
        let done = store.done_times().await.unwrap();
        assert_eq!(done.len(), 1, "only the done order appears");
        assert!(done.contains_key(&a.id));
        assert!(!done.contains_key(&b.id));
    }

    #[tokio::test]
    async fn ready_queue_gates_on_plan_approval_and_dependencies() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;

        // Plan-gated order: not ready while the plan is a draft.
        let plan = store.create_plan(pid, "p").await.unwrap();
        let gated = store
            .create_work_order_detail(pid, Some(plan.id), "gated", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_status(gated.id, "approved")
            .await
            .unwrap();
        assert!(store.ready_queue(pid).await.unwrap().is_empty());

        // Approve the plan: now the order is ready.
        store.set_plan_status(plan.id, "approved").await.unwrap();
        let q = store.ready_queue(pid).await.unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].id, gated.id);

        // Dependency gate: a second order waiting on the first is not ready.
        let dep = store
            .create_work_order_detail(pid, None, "dep", "", &[], &[gated.id], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_status(dep.id, "approved")
            .await
            .unwrap();
        let q = store.ready_queue(pid).await.unwrap();
        assert_eq!(q.len(), 1); // only `gated`
        assert_eq!(q[0].id, gated.id);

        // Complete the first: the dependent becomes ready.
        store.set_work_order_status(gated.id, "done").await.unwrap();
        let q = store.ready_queue(pid).await.unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].id, dep.id);
    }

    #[tokio::test]
    async fn ready_queue_gates_on_open_clarification() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "ask me", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        assert_eq!(store.ready_queue(pid).await.unwrap().len(), 1);

        // An open clarification question blocks the order (ADR 0013).
        let q = store
            .raise_blocker("clarification", Some(wo.id), None, "Which target OS?")
            .await
            .unwrap();
        assert!(store.ready_queue(pid).await.unwrap().is_empty());

        // Other kinds do not block.
        store
            .raise_blocker("resource_wait", Some(wo.id), None, "needs gpu")
            .await
            .unwrap();
        assert!(store.ready_queue(pid).await.unwrap().is_empty());

        // Answering (resolving) unblocks.
        store.resolve_blocker(q.id).await.unwrap();
        assert_eq!(store.ready_queue(pid).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn ready_queue_orders_by_priority_then_creation() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let lo = store
            .create_work_order_detail(pid, None, "lo", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let hi = store
            .create_work_order_detail(pid, None, "hi", "", &[], &[], 10, "{}")
            .await
            .unwrap();
        for id in [lo.id, hi.id] {
            store.set_work_order_status(id, "approved").await.unwrap();
        }
        let q = store.ready_queue(pid).await.unwrap();
        assert_eq!(
            q.iter().map(|w| w.id).collect::<Vec<_>>(),
            vec![hi.id, lo.id]
        );
    }

    #[tokio::test]
    async fn worker_profile_upsert_is_idempotent_and_filterable() {
        let store = Store::open_in_memory().await.unwrap();
        let w = store
            .upsert_worker_profile(
                "qwen",
                &s(&["rust", "testing"]),
                &s(&["rust"]),
                Some(0.0),
                r#"{"gpu": 1}"#,
                true,
            )
            .await
            .unwrap();
        assert!(w.enabled);
        assert_eq!(w.capabilities, s(&["rust", "testing"]));
        assert_eq!(w.resources, r#"{"gpu": 1}"#);

        // Upsert by name updates in place.
        let w2 = store
            .upsert_worker_profile(
                "qwen",
                &s(&["rust"]),
                &s(&["rust", "docs"]),
                None,
                "{}",
                false,
            )
            .await
            .unwrap();
        assert_eq!(w.id, w2.id);
        assert!(!w2.enabled);
        assert_eq!(w2.cost_per_mtok, None);
        assert_eq!(w2.resources, "{}");

        let all = store.list_workers(false).await.unwrap();
        let enabled = store.list_workers(true).await.unwrap();
        assert_eq!(all.len(), 1);
        assert!(enabled.is_empty());
    }

    #[tokio::test]
    async fn defect_lifecycle_and_rework_link() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let d = store
            .report_defect(pid, None, "segfault", "on startup", "high")
            .await
            .unwrap();
        assert_eq!(d.status, "open");

        store.set_defect_status(d.id, "triaged").await.unwrap();
        let rework = store
            .create_work_order_detail(pid, None, "fix segfault", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store.schedule_defect(d.id, rework.id).await.unwrap();

        let open = store.list_defects(pid, true).await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].work_order_id, Some(rework.id));
        assert_eq!(open[0].status, "scheduled");

        store.set_defect_status(d.id, "resolved").await.unwrap();
        let open = store.list_defects(pid, true).await.unwrap();
        assert!(open.is_empty());
        let all = store.list_defects(pid, false).await.unwrap();
        assert_eq!(all.len(), 1);
    }

    #[tokio::test]
    async fn evidence_attaches_and_lists() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "18 passed")
            .await
            .unwrap();
        store
            .attach_evidence(wo.id, "pr", "PR #1", "https://example.invalid/pr/1")
            .await
            .unwrap();
        let ev = store.list_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].kind, "test_output");
        assert_eq!(ev[1].payload, "https://example.invalid/pr/1");
    }

    #[tokio::test]
    async fn blockers_round_trip_through_checkpoints() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        let b = store
            .raise_blocker(
                "clarification",
                Some(wo.id),
                None,
                "Which DB should we use?",
            )
            .await
            .unwrap();
        assert!(!b.resolved);
        assert_eq!(b.kind, "clarification");

        let open = store.list_open_blockers().await.unwrap();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].detail, "Which DB should we use?");
        assert_eq!(open[0].work_order_id, Some(wo.id));

        store.resolve_blocker(b.id).await.unwrap();
        assert!(store.list_open_blockers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn review_gate_round_trip_is_deduplicated_and_records_verdict() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        let gate = store
            .raise_review_gate(wo.id, None, "review before landing")
            .await
            .unwrap();
        assert_eq!(gate.kind, "review_gate");
        assert_eq!(gate.work_order_id, Some(wo.id));

        // Idempotent: a second raise keeps the same checkpoint.
        let again = store.raise_review_gate(wo.id, None, "again").await.unwrap();
        assert_eq!(again.id, gate.id);
        assert_eq!(store.open_review_gates(wo.id).await.unwrap().len(), 1);
        // Review gates also surface on the bird's-eye blocker list.
        assert_eq!(store.list_open_blockers().await.unwrap().len(), 1);

        store
            .resolve_review_gate(gate.id, "approved", Some("lgtm"))
            .await
            .unwrap();
        assert!(store.open_review_gates(wo.id).await.unwrap().is_empty());
        assert!(store.list_open_blockers().await.unwrap().is_empty());

        let payload: String = sqlx::query_scalar("SELECT payload FROM checkpoints WHERE id = ?")
            .bind(gate.id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(v["verdict"], "approved");
        assert_eq!(v["note"], "lgtm");
        assert_eq!(v["detail"], "review before landing");
    }

    #[tokio::test]
    async fn raising_a_blocker_emits_a_pending_notification_and_resolving_acknowledges_it() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        assert!(store.pending_notifications().await.unwrap().is_empty());
        let b = store
            .raise_blocker("clarification", Some(wo.id), None, "Which DB?")
            .await
            .unwrap();
        let pending = store.pending_notifications().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "clarification");
        assert_eq!(pending[0].detail, "Which DB?");
        assert_eq!(pending[0].work_order_id, Some(wo.id));
        assert_eq!(pending[0].source_kind, "checkpoint");
        assert_eq!(pending[0].source_id, b.id);
        assert!(!pending[0].delivered);

        store.resolve_blocker(b.id).await.unwrap();
        assert!(store.pending_notifications().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn review_gate_notifications_are_acknowledged_by_the_verdict() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        let gate = store
            .raise_review_gate(wo.id, None, "review before landing")
            .await
            .unwrap();
        let pending = store.pending_notifications().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "review_gate");

        // A second (deduplicated) raise must not stack a notification.
        store.raise_review_gate(wo.id, None, "again").await.unwrap();
        assert_eq!(store.pending_notifications().await.unwrap().len(), 1);

        store
            .resolve_review_gate(gate.id, "rejected", None)
            .await
            .unwrap();
        assert!(store.pending_notifications().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn plan_approval_request_notifies_and_approval_acknowledges() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let plan = store.create_plan(pid, "ship it").await.unwrap();

        store.set_plan_status(plan.id, "in_review").await.unwrap();
        let pending = store.pending_notifications().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].kind, "plan_approval");
        assert_eq!(pending[0].source_kind, "plan");
        assert_eq!(pending[0].source_id, plan.id);
        assert!(pending[0].detail.contains("ship it"));

        store.set_plan_status(plan.id, "approved").await.unwrap();
        assert!(store.pending_notifications().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn audit_log_appends_and_lists_newest_first() {
        let store = Store::open_in_memory().await.unwrap();
        let e1 = store
            .append_audit("scheduler", "dispatch", &json!({"worker": "qwen"}))
            .await
            .unwrap();
        let e2 = store
            .append_audit("operator", "approve", &json!({"plan": 1}))
            .await
            .unwrap();
        assert!(e2.id > e1.id);
        assert!(!e1.at.is_empty());

        let log = store.list_audit(10).await.unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].actor, "operator"); // newest first
        assert!(log[1].payload.contains("qwen"));
    }

    #[tokio::test]
    async fn audit_prefix_filter_keeps_only_matching_kinds() {
        let store = Store::open_in_memory().await.unwrap();
        store
            .append_audit("system", "pr_opened", &json!({"pull_request_id": 1}))
            .await
            .unwrap();
        store
            .append_audit("scheduler", "dispatch", &json!({"worker": "qwen"}))
            .await
            .unwrap();
        store
            .append_audit("operator", "pr_merged", &json!({"pull_request_id": 1}))
            .await
            .unwrap();

        // Only `pr_` kinds come back, newest first; the `dispatch` entry is
        // invisible to the filter.
        let trail = store.list_audit_prefix("pr_", 10).await.unwrap();
        assert_eq!(trail.len(), 2);
        assert_eq!(trail[0].kind, "pr_merged");
        assert_eq!(trail[1].kind, "pr_opened");

        // The limit applies to matching entries only.
        let limited = store.list_audit_prefix("pr_", 1).await.unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].kind, "pr_merged");
    }

    #[tokio::test]
    async fn settings_round_trip() {
        let store = Store::open_in_memory().await.unwrap();
        assert!(store
            .get_setting("dispatch_policy")
            .await
            .unwrap()
            .is_none());
        store
            .set_setting("dispatch_policy", "capability_match")
            .await
            .unwrap();
        store
            .set_setting("dispatch_policy", "manual_assign_only")
            .await
            .unwrap();
        assert_eq!(
            store
                .get_setting("dispatch_policy")
                .await
                .unwrap()
                .as_deref(),
            Some("manual_assign_only")
        );
    }

    #[tokio::test]
    async fn design_gate_is_idempotent_and_counts_only_approved() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "major module", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Raising twice keeps one open gate.
        let g1 = store
            .raise_design_gate(wo.id, "design review")
            .await
            .unwrap();
        let g2 = store
            .raise_design_gate(wo.id, "design review")
            .await
            .unwrap();
        assert_eq!(g1.id, g2.id);
        assert_eq!(store.approved_design_reviews(wo.id).await.unwrap(), 0);

        // A rejection does not clear the gate.
        store
            .resolve_review_gate(g1.id, "rejected", Some("redo the design"))
            .await
            .unwrap();
        assert_eq!(store.approved_design_reviews(wo.id).await.unwrap(), 0);

        // A fresh gate decided approved clears it — and stacking works: a
        // second review cycle raises a new gate independently.
        let g3 = store.raise_design_gate(wo.id, "re-review").await.unwrap();
        assert_ne!(g3.id, g1.id);
        store
            .resolve_review_gate(g3.id, "approved", Some("lgtm"))
            .await
            .unwrap();
        assert_eq!(store.approved_design_reviews(wo.id).await.unwrap(), 1);
    }

    // ------------------------------------------ planning pipeline (ADR 0033)

    #[tokio::test]
    async fn sizing_votes_record_and_list_oldest_first() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        assert!(store.sizing_votes_for(wo.id).await.unwrap().is_empty());

        let v1 = store
            .record_sizing_vote(
                wo.id,
                "proposer",
                "coordinator-model",
                "m",
                5,
                "looks like a 5",
            )
            .await
            .unwrap();
        let v2 = store
            .record_sizing_vote(
                wo.id,
                "adversarial",
                "reviewer-model",
                "l",
                8,
                "bigger than it looks",
            )
            .await
            .unwrap();
        let v3 = store
            .record_sizing_vote(wo.id, "proposer", "coordinator-model", "m", 5, "reaffirmed")
            .await
            .unwrap();

        // Oldest first; every vote stays on record (supersession happens in
        // crosstrees_core::sizing::consensus, not here).
        let votes = store.sizing_votes_for(wo.id).await.unwrap();
        assert_eq!(votes.len(), 3);
        assert!(v1.id < v2.id && v2.id < v3.id);
        assert_eq!(votes[0].voter_role, "proposer");
        assert_eq!(votes[1].voter_model, "reviewer-model");
        assert_eq!(votes[2].tshirt_size, "m");
        assert_eq!(votes[2].poker_points, 5);
        assert_eq!(votes[0].rationale, "looks like a 5");
        assert!(!votes[0].created_at.is_empty());
    }

    #[tokio::test]
    async fn sizing_votes_enforce_scale_constraints() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Off-scale poker number, t-shirt label and voter role are all rejected.
        assert!(store
            .record_sizing_vote(wo.id, "proposer", "m1", "m", 4, "nope")
            .await
            .is_err());
        assert!(store
            .record_sizing_vote(wo.id, "proposer", "m1", "huge", 5, "nope")
            .await
            .is_err());
        assert!(store
            .record_sizing_vote(wo.id, "bystander", "m1", "m", 5, "nope")
            .await
            .is_err());
        assert!(store.sizing_votes_for(wo.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn set_size_stamps_the_card() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let wo = store
            .create_work_order_detail(pid, None, "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // A fresh card has never been sized.
        let fresh = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(fresh.tshirt_size, None);
        assert_eq!(fresh.poker_points, None);

        store.set_size(wo.id, "l", 8).await.unwrap();
        let sized = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(sized.tshirt_size.as_deref(), Some("l"));
        assert_eq!(sized.poker_points, Some(8));
    }

    #[tokio::test]
    async fn architecture_gate_is_idempotent_resolvable_and_notifies() {
        let store = Store::open_in_memory().await.unwrap();
        let pid = project(&store).await;
        let plan = store.create_plan(pid, "Phase 1").await.unwrap();

        // Raising twice keeps one open gate, and the raise notifies the operator.
        let g1 = store
            .raise_architecture_gate(plan.id, "architecture review")
            .await
            .unwrap();
        let g2 = store
            .raise_architecture_gate(plan.id, "architecture review")
            .await
            .unwrap();
        assert_eq!(g1.id, g2.id);
        assert_eq!(g1.kind, "architecture_review");
        assert_eq!(
            store.approved_architecture_reviews(plan.id).await.unwrap(),
            0
        );
        let notes = store.pending_notifications().await.unwrap();
        assert!(notes.iter().any(|n| n.kind == "architecture_review"));

        // A rejection does not clear the gate; resolve-open sweeps them with a
        // verdict so nothing lingers.
        store
            .resolve_review_gate(g1.id, "rejected", Some("rework the seams"))
            .await
            .unwrap();
        assert_eq!(
            store.approved_architecture_reviews(plan.id).await.unwrap(),
            0
        );

        let g3 = store
            .raise_architecture_gate(plan.id, "re-review")
            .await
            .unwrap();
        assert_ne!(g3.id, g1.id);
        assert_eq!(
            store
                .resolve_open_architecture_gates(plan.id, "approved", Some("lgtm"))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store.approved_architecture_reviews(plan.id).await.unwrap(),
            1
        );

        // Nothing open remains for the sweep to clear.
        assert_eq!(
            store
                .resolve_open_architecture_gates(plan.id, "approved", None)
                .await
                .unwrap(),
            0
        );
    }
}
