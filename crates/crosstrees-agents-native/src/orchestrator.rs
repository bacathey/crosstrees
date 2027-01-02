//! The orchestrator agent (Phase 2, ARCHITECTURE §4): the control plane's
//! brain. It speaks to the operator's directives and to run completions, and
//! it acts on the control plane through store-backed tools — plans, work
//! orders, dispatches, blockers, defects, evidence — with every status
//! change validated by the `crosstrees-core` state machines.
//!
//! Two entry points:
//! * [`Orchestrator::handle_directive`] — a full agent-loop run where the
//!   "tools" are control-plane operations (no filesystem tools).
//! * [`Orchestrator::reevaluate`] — the completion-time judgment call: the
//!   model emits a [`ReevaluationVerdict`]; when the model is unavailable or
//!   emits garbage, the deterministic baseline takes over so the pipeline
//!   never stalls (ADR 0005).

use std::sync::Arc;

use async_trait::async_trait;
use futures::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crosstrees_core::{baseline_verdict, states, ReevaluationVerdict};
use crosstrees_harness::{CompletionRequest, ModelProvider, StreamEvent, ToolSpec};
use crosstrees_store::{control_plane::WorkOrderDetail, repo::RunEvent, Store};

use crate::agent_loop::{run_agent, AgentConfig, Budgets, RunSpec};
use crate::events::{AgentEvent, RunOutcome};
use crate::planning::{settle_sizing, SizingOutcome};
use crate::tools::{Tool, ToolContext, ToolError};

/// The orchestrator's base role — the control plane. Setup-phase personas
/// ([`SetupPhase`]) layer on top of this. Repo asset: `prompts/orchestrator.md`.
pub const ORCHESTRATOR_SYSTEM_PROMPT: &str = include_str!("../prompts/orchestrator.md");

/// The project-manager persona for the grilling phase. Repo asset:
/// `prompts/grilling.md`.
pub const GRILLING_PERSONA: &str = include_str!("../prompts/grilling.md");

/// The project-manager persona for the work-plan build-out. Repo asset:
/// `prompts/work-plan.md`.
pub const WORK_PLAN_PERSONA: &str = include_str!("../prompts/work-plan.md");

/// The setup-conversation phase a directive belongs to. The phase selects
/// the persona layered onto the orchestrator's base role, and is recorded
/// on every persisted turn (`setup_chat_turns.phase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupPhase {
    /// Project grilling: describing the project to be built.
    Grilling,
    /// Work-plan build-out: phases, features, priorities, estimates.
    WorkPlan,
    /// Steady-state steering of a running project (the default).
    Steer,
}

impl SetupPhase {
    /// Parse a phase name; anything unrecognized is steering.
    pub fn parse(s: &str) -> Self {
        match s {
            "grilling" => Self::Grilling,
            "work-plan" | "work_plan" => Self::WorkPlan,
            _ => Self::Steer,
        }
    }

    /// The canonical name (the value persisted on turns).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Grilling => "grilling",
            Self::WorkPlan => "work-plan",
            Self::Steer => "steer",
        }
    }

    /// The system prompt for runs in this phase: the base control-plane
    /// role with the phase's persona layered on.
    pub fn system_prompt(&self) -> String {
        let persona = match self {
            Self::Grilling => Some(GRILLING_PERSONA),
            Self::WorkPlan => Some(WORK_PLAN_PERSONA),
            Self::Steer => None,
        };
        match persona {
            Some(p) => format!("{ORCHESTRATOR_SYSTEM_PROMPT}\n{p}"),
            None => ORCHESTRATOR_SYSTEM_PROMPT.to_string(),
        }
    }
}

/// Orchestrator configuration.
#[derive(Debug, Clone)]
pub struct OrchestratorConfig {
    /// Model identifier the provider should serve.
    pub model: String,
    /// Hard cap on model turns per directive.
    pub max_iterations: usize,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            model: "default".into(),
            max_iterations: 25,
        }
    }
}

/// The orchestrator: a model + the store it steers.
pub struct Orchestrator {
    provider: Arc<dyn ModelProvider>,
    store: Store,
    config: OrchestratorConfig,
}

impl Orchestrator {
    /// An orchestrator over a provider and store.
    pub fn new(provider: Arc<dyn ModelProvider>, store: Store, config: OrchestratorConfig) -> Self {
        Self {
            provider,
            store,
            config,
        }
    }

    /// The control-plane tool set (no filesystem tools: the orchestrator
    /// steers, it does not edit code).
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        control_plane_tools(&self.store, &self.config.model)
    }

    /// Run one operator directive through the agent loop with the
    /// control-plane tools; events stream to `events`.
    ///
    /// The directive is the latest turn of the project's setup
    /// conversation: prior turns are loaded from the store and seeded as
    /// context, so the model continues a thread instead of answering each
    /// directive stateless. Defaults to the [`SetupPhase::Steer`] persona.
    pub async fn handle_directive(
        &self,
        directive: &str,
        events: mpsc::UnboundedSender<AgentEvent>,
    ) -> RunOutcome {
        self.handle_directive_phase(directive, &SetupPhase::Steer, events)
            .await
    }

    /// [`handle_directive`](Self::handle_directive) with an explicit
    /// setup phase — the phase picks the persona layered onto the
    /// orchestrator's base role.
    pub async fn handle_directive_phase(
        &self,
        directive: &str,
        phase: &SetupPhase,
        events: mpsc::UnboundedSender<AgentEvent>,
    ) -> RunOutcome {
        let mut history = self.setup_history().await;
        // The caller persists the operator's turn before the run, so the
        // transcript already ends with this directive — and the agent loop
        // seeds the history and then pushes the goal. Trim the duplicate so
        // the model sees the directive exactly once, as the goal.
        if let Some(crosstrees_harness::Message::User(content)) = history.last() {
            if content == directive {
                history.pop();
            }
        }
        let spec = RunSpec {
            goal: directive.to_string(),
            config: AgentConfig {
                model: self.config.model.clone(),
                system_prompt: phase.system_prompt(),
                max_iterations: self.config.max_iterations,
                max_tokens: None,
            },
            history,
        };
        run_agent(
            self.provider.clone(),
            self.tools(),
            std::env::temp_dir(), // control-plane tools ignore the workspace
            spec,
            crate::control::RunControl::new(),
            Budgets::run_only(crosstrees_harness::RunBudget::new(None)),
            // Control-plane tools expose no shell commands, so there is
            // nothing for an execution level to gate (ADR 0028).
            crate::policy::ExecutionPolicy::allow_all(),
            events,
        )
        .await
    }

    /// The active project's setup-conversation turns as harness messages
    /// (operator → `User`, coordinator → `Assistant`). Projects with no
    /// conversation yet (steering before any setup, a fresh project) yield
    /// an empty history — a single directive is a complete run.
    async fn setup_history(&self) -> Vec<crosstrees_harness::Message> {
        let Ok(Some(project)) = self.store.active_project().await else {
            return Vec::new();
        };
        let Ok(turns) = self
            .store
            .setup_chat_transcript(
                project.id,
                crosstrees_store::setup_chat::TRANSCRIPT_DEFAULT_LIMIT,
            )
            .await
        else {
            return Vec::new();
        };
        turns
            .iter()
            .map(|t| match t.speaker.as_str() {
                "coordinator" => crosstrees_harness::Message::Assistant {
                    content: t.body.clone(),
                    tool_calls: vec![],
                },
                _ => crosstrees_harness::Message::User(t.body.clone()),
            })
            .collect()
    }

    /// Completion-time re-evaluation for a finished run (ADR 0005).
    ///
    /// Asks the model for a verdict; falls back to the deterministic
    /// baseline when the model is unavailable or unparseable. Applies the
    /// verdict (rework → defect + rework order; amend → plan amendment) and
    /// logs every verdict to the audit log with its provenance.
    pub async fn reevaluate(
        &self,
        run_id: i64,
        outcome_kind: &str,
        summary: &str,
    ) -> Result<ReevaluationVerdict, String> {
        let run = self
            .store
            .run(run_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no run {run_id}"))?;
        let work_order = self
            .store
            .work_order_detail(run.work_order_id)
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("no work order {}", run.work_order_id))?;

        let (verdict, source) = self.judge_verdict(outcome_kind, &work_order, summary).await;
        self.apply_verdict(run_id, &work_order, &verdict).await?;

        let payload = json!({
            "run_id": run_id,
            "work_order_id": work_order.id,
            "verdict": serde_json::to_value(&verdict).unwrap_or_default(),
            "source": source,
        });
        self.store
            .append_audit("orchestrator", "reevaluation", &payload)
            .await
            .map_err(|e| e.to_string())?;
        Ok(verdict)
    }

    /// Model judgment with the deterministic baseline as fallback. Returns
    /// the verdict and its provenance (`"model"` or `"baseline"`).
    async fn judge_verdict(
        &self,
        outcome_kind: &str,
        work_order: &WorkOrderDetail,
        summary: &str,
    ) -> (ReevaluationVerdict, &'static str) {
        let prompt = format!(
            "A pipeline run just completed.\n\
             Work order: #{} \"{}\" (status: {})\n\
             Outcome: {outcome_kind}\n\
             Summary: {summary}\n\
             Decide the next step. Reply with ONLY a JSON object: \
             {{\"verdict\": \"continue\"}} or {{\"verdict\": \"rework\", \"summary\": \"...\"}} \
             or {{\"verdict\": \"redecompose\", \"guidance\": \"...\"}} or \
             {{\"verdict\": \"amend\", \"guidance\": \"...\"}}.",
            work_order.id, work_order.title, work_order.status
        );
        let req = CompletionRequest {
            model: self.config.model.clone(),
            messages: vec![
                crosstrees_harness::Message::System(ORCHESTRATOR_SYSTEM_PROMPT.into()),
                crosstrees_harness::Message::User(prompt),
            ],
            tools: vec![],
            max_tokens: None,
            temperature: None,
        };
        let mut text = String::new();
        let mut stream = self.provider.complete(req);
        while let Some(ev) = stream.next().await {
            match ev {
                Ok(StreamEvent::ContentDelta(t)) => text.push_str(&t),
                Ok(StreamEvent::Done) => break,
                Err(_) => break, // broken model: fall through to baseline
                _ => {}
            }
        }
        match ReevaluationVerdict::parse_model_json(&text) {
            Some(v) => (v, "model"),
            None => (baseline_verdict(outcome_kind), "baseline"),
        }
    }

    /// Apply a verdict's side effects. Every branch leaves an audit trail.
    async fn apply_verdict(
        &self,
        run_id: i64,
        work_order: &WorkOrderDetail,
        verdict: &ReevaluationVerdict,
    ) -> Result<(), String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "no active project".to_string())?;
        match verdict {
            ReevaluationVerdict::Continue | ReevaluationVerdict::Redecompose { .. } => {
                // Logged by the caller (reevaluation entry); no side effects.
                let _ = run_id;
            }
            ReevaluationVerdict::Rework { summary } => {
                // Bug without manual triage: defect + rework work order (ADR 0017).
                let defect = self
                    .store
                    .report_defect(
                        project.id,
                        Some(run_id),
                        &format!("Rework: {}", work_order.title),
                        summary,
                        "unknown",
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                let rework = self
                    .store
                    .create_work_order_detail(
                        project.id,
                        work_order.plan_id,
                        &format!("Rework: {}", work_order.title),
                        summary,
                        &[],
                        &[],
                        work_order.priority,
                        &work_order.resource_requirements,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                self.store
                    .schedule_defect(defect.id, rework.id)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            ReevaluationVerdict::Amend { guidance } => {
                // Propose an amendment: an executing plan re-enters review.
                if let Some(plan_id) = work_order.plan_id {
                    if let Some(plan) = self.store.plan(plan_id).await.map_err(|e| e.to_string())? {
                        if let Some(from) = states::PlanStatus::parse(&plan.status) {
                            if states::transition_plan(from, states::PlanStatus::Amended).is_ok() {
                                self.store
                                    .set_plan_status(plan_id, states::PlanStatus::Amended.as_str())
                                    .await
                                    .map_err(|e| e.to_string())?;
                            }
                        }
                    }
                }
                let _ = guidance; // guidance travels in the audit payload
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Control-plane tools
// ---------------------------------------------------------------------------

/// One control-plane tool: a named operation over the store.
struct CpTool {
    store: Store,
    /// The orchestrator model, used for voter attribution (ADR 0033).
    model: String,
    spec: ToolSpec,
}

#[async_trait]
impl Tool for CpTool {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    async fn execute(&self, args: &Value, _ctx: &ToolContext) -> Result<String, ToolError> {
        let name = self.spec.name.as_str();
        match name {
            "list_plans" => {
                let project = active(&self.store).await?;
                let plans = self.store.list_plans(project.id).await.map_err(store_err)?;
                Ok(to_json(&plans))
            }
            "create_plan" => {
                let project = active(&self.store).await?;
                let title = str_arg(args, "title")?;
                let plan = self
                    .store
                    .create_plan(project.id, &title)
                    .await
                    .map_err(store_err)?;
                Ok(format!("plan #{} created (draft)", plan.id))
            }
            "revise_plan" => {
                let plan_id = i64_arg(args, "plan_id")?;
                let body = str_arg(args, "body")?;
                let rev = self
                    .store
                    .add_plan_revision(plan_id, &body)
                    .await
                    .map_err(store_err)?;
                Ok(format!("revision {} recorded", rev.revision))
            }
            "show_plan" => {
                let plan_id = i64_arg(args, "plan_id")?;
                let plan = self
                    .store
                    .plan(plan_id)
                    .await
                    .map_err(store_err)?
                    .ok_or_else(|| ToolError::Invalid(format!("no plan {plan_id}")))?;
                let rev = self
                    .store
                    .latest_plan_revision(plan_id)
                    .await
                    .map_err(store_err)?;
                Ok(json!({
                    "id": plan.id,
                    "title": plan.title,
                    "status": plan.status,
                    "latest_revision": rev.map(|r| r.body),
                })
                .to_string())
            }
            "submit_plan_for_review" => {
                let plan_id = i64_arg(args, "plan_id")?;
                let plan = self
                    .store
                    .plan(plan_id)
                    .await
                    .map_err(store_err)?
                    .ok_or_else(|| ToolError::Invalid(format!("no plan {plan_id}")))?;
                let from = states::PlanStatus::parse(&plan.status).ok_or_else(|| {
                    ToolError::Invalid(format!("unknown plan status {}", plan.status))
                })?;
                states::transition_plan(from, states::PlanStatus::InReview)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
                self.store
                    .set_plan_status(plan_id, states::PlanStatus::InReview.as_str())
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "plan {plan_id} is in review; awaiting operator approval"
                ))
            }
            "approve_plan" => {
                let plan_id = i64_arg(args, "plan_id")?;
                let plan = self
                    .store
                    .plan(plan_id)
                    .await
                    .map_err(store_err)?
                    .ok_or_else(|| ToolError::Invalid(format!("no plan {plan_id}")))?;
                let from = states::PlanStatus::parse(&plan.status).ok_or_else(|| {
                    ToolError::Invalid(format!("unknown plan status {}", plan.status))
                })?;
                states::transition_plan(from, states::PlanStatus::Approved)
                    .map_err(|e| ToolError::Invalid(e.to_string()))?;
                // Architecture-review hard gate (ADR 0033): the operator owns
                // the decision — without an approved (or audited-overridden)
                // adversarial architecture review the plan stays in review.
                if self
                    .store
                    .approved_architecture_reviews(plan_id)
                    .await
                    .map_err(store_err)?
                    == 0
                {
                    return Err(ToolError::Invalid(
                        "architecture review gate (ADR 0033): the plan has no approved \
                         adversarial architecture review — the operator must approve or \
                         override the architecture-review gate before the plan may be approved"
                            .into(),
                    ));
                }
                self.store
                    .set_plan_status(plan_id, states::PlanStatus::Approved.as_str())
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "plan {plan_id} approved; its work orders may dispatch"
                ))
            }
            "create_work_order" => {
                let project = active(&self.store).await?;
                let title = str_arg(args, "title")?;
                let body = args
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let criteria = str_array_arg(args, "acceptance_criteria");
                let deps = i64_array_arg(args, "depends_on");
                let priority = args.get("priority").and_then(Value::as_i64).unwrap_or(0);
                let plan_id = args.get("plan_id").and_then(Value::as_i64);
                let requirements = resource_requirements(args);
                // Pipeline placement (ADR 0008 §1): optional milestone and
                // kind (task|spike); the schema default is task/ungrouped.
                let milestone_id = args.get("milestone_id").and_then(Value::as_i64);
                let kind = args.get("kind").and_then(Value::as_str).unwrap_or("task");
                if kind != "task" && kind != "spike" {
                    return Err(ToolError::Invalid(
                        "kind must be \"task\" or \"spike\"".into(),
                    ));
                }
                if let Some(mid) = milestone_id {
                    let m = self.store.milestone(mid).await.map_err(store_err)?;
                    match m {
                        Some(m) if m.project_id == project.id => {}
                        Some(_) => {
                            return Err(ToolError::Invalid(format!(
                                "milestone {mid} belongs to another project"
                            )))
                        }
                        None => return Err(ToolError::Invalid(format!("no milestone {mid}"))),
                    }
                }
                let wo = self
                    .store
                    .create_work_order_detail(
                        project.id,
                        plan_id,
                        &title,
                        &body,
                        &criteria,
                        &deps,
                        priority,
                        &requirements,
                    )
                    .await
                    .map_err(store_err)?;
                self.store
                    .set_work_order_pipeline(wo.id, milestone_id, kind)
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "work order #{} created (draft, kind={kind}, milestone={})",
                    wo.id,
                    milestone_id
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| "none".into())
                ))
            }
            "create_milestone" => {
                let project = active(&self.store).await?;
                let title = str_arg(args, "title")?;
                let body = args
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let plan_id = args.get("plan_id").and_then(Value::as_i64);
                if let Some(pid) = plan_id {
                    let plan = self.store.plan(pid).await.map_err(store_err)?;
                    match plan {
                        Some(p) if p.project_id == project.id => {}
                        Some(_) => {
                            return Err(ToolError::Invalid(format!(
                                "plan {pid} belongs to another project"
                            )))
                        }
                        None => return Err(ToolError::Invalid(format!("no plan {pid}"))),
                    }
                }
                let m = self
                    .store
                    .create_milestone(project.id, plan_id, &title, &body)
                    .await
                    .map_err(store_err)?;
                self.store
                    .append_audit(
                        "orchestrator",
                        "milestone_created",
                        &serde_json::json!({
                            "milestone_id": m.id,
                            "plan_id": plan_id,
                            "title": m.title,
                        }),
                    )
                    .await
                    .map_err(store_err)?;
                Ok(format!("milestone #{} created: {}", m.id, m.title))
            }
            "list_milestones" => {
                let project = active(&self.store).await?;
                let rows = self
                    .store
                    .list_milestones(project.id)
                    .await
                    .map_err(store_err)?;
                let orders = self
                    .store
                    .list_work_orders(project.id)
                    .await
                    .map_err(store_err)?;
                let out: Vec<Value> = rows
                    .iter()
                    .map(|m| {
                        let inside: Vec<_> = orders
                            .iter()
                            .filter(|o| o.milestone_id == Some(m.id) && o.status != "cancelled")
                            .collect();
                        let done = inside.iter().filter(|o| o.status == "done").count();
                        serde_json::json!({
                            "id": m.id,
                            "plan_id": m.plan_id,
                            "title": m.title,
                            "body": m.body,
                            "total_orders": inside.len(),
                            "done_orders": done,
                            "done": !inside.is_empty() && done == inside.len(),
                        })
                    })
                    .collect();
                Ok(to_json(&out))
            }
            "list_work_orders" => {
                let project = active(&self.store).await?;
                let orders = self
                    .store
                    .list_work_orders(project.id)
                    .await
                    .map_err(store_err)?;
                let filter = args.get("status").and_then(Value::as_str);
                let kept: Vec<&WorkOrderDetail> = orders
                    .iter()
                    .filter(|o| filter.map(|f| o.status == f).unwrap_or(true))
                    .collect();
                Ok(to_json(&kept))
            }
            "move_work_order" => {
                let id = i64_arg(args, "work_order_id")?;
                let target = str_arg(args, "status")?;
                let wo = self
                    .store
                    .work_order_detail(id)
                    .await
                    .map_err(store_err)?
                    .ok_or_else(|| ToolError::Invalid(format!("no work order {id}")))?;
                let from = states::WorkOrderStatus::parse(&wo.status)
                    .ok_or_else(|| ToolError::Invalid(format!("unknown status {}", wo.status)))?;
                let to = states::WorkOrderStatus::parse(&target)
                    .ok_or_else(|| ToolError::Invalid(format!("unknown status {target}")))?;
                states::transition(from, to).map_err(|e| ToolError::Invalid(e.to_string()))?;
                // Closeout gates (ADR 0008/0017): `done` requires evidence,
                // kind-appropriate evidence (tests for tasks, findings for
                // spikes), and a decided pre-PR review gate.
                if to == states::WorkOrderStatus::Done {
                    let evidence = self.store.list_evidence(id).await.map_err(store_err)?;
                    let kinds: Vec<String> = evidence.iter().map(|e| e.kind.clone()).collect();
                    let gates = self.store.open_review_gates(id).await.map_err(store_err)?;
                    crosstrees_core::require_closeout_for(&wo.kind, &kinds, gates.len())
                        .map_err(ToolError::Invalid)?;
                }
                self.store
                    .set_work_order_status(id, to.as_str())
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "work order {id}: {} → {}",
                    from.as_str(),
                    to.as_str()
                ))
            }
            "show_ready_queue" => {
                let project = active(&self.store).await?;
                let ready = self
                    .store
                    .ready_queue(project.id)
                    .await
                    .map_err(store_err)?;
                Ok(to_json(&ready))
            }
            "raise_blocker" => {
                let kind = str_arg(args, "kind")?;
                let detail = str_arg(args, "detail")?;
                let work_order_id = args.get("work_order_id").and_then(Value::as_i64);
                let b = self
                    .store
                    .raise_blocker(&kind, work_order_id, None, &detail)
                    .await
                    .map_err(store_err)?;
                Ok(format!("blocker #{} raised ({kind})", b.id))
            }
            "list_blockers" => {
                let open = self.store.list_open_blockers().await.map_err(store_err)?;
                Ok(to_json(&open))
            }
            "resolve_blocker" => {
                let id = i64_arg(args, "blocker_id")?;
                self.store.resolve_blocker(id).await.map_err(store_err)?;
                Ok(format!("blocker {id} resolved"))
            }
            "report_defect" => {
                let project = active(&self.store).await?;
                let title = str_arg(args, "title")?;
                let detail = args
                    .get("detail")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let severity = args
                    .get("severity")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let d = self
                    .store
                    .report_defect(project.id, None, &title, &detail, severity)
                    .await
                    .map_err(store_err)?;
                Ok(format!("defect #{} reported (open)", d.id))
            }
            "schedule_rework" => {
                let project = active(&self.store).await?;
                let defect_id = i64_arg(args, "defect_id")?;
                let defects = self
                    .store
                    .list_defects(project.id, false)
                    .await
                    .map_err(store_err)?;
                let defect = defects
                    .into_iter()
                    .find(|d| d.id == defect_id)
                    .ok_or_else(|| ToolError::Invalid(format!("no defect {defect_id}")))?;
                let original = match defect.work_order_id {
                    Some(wo_id) => self
                        .store
                        .work_order_detail(wo_id)
                        .await
                        .map_err(store_err)?,
                    None => None,
                };
                let plan_id = original.as_ref().and_then(|o| o.plan_id);
                let rework = self
                    .store
                    .create_work_order_detail(
                        project.id,
                        plan_id,
                        &format!("Rework: {}", defect.title),
                        &defect.detail,
                        &[],
                        &[],
                        0,
                        "{}",
                    )
                    .await
                    .map_err(store_err)?;
                self.store
                    .schedule_defect(defect.id, rework.id)
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "defect {defect_id} scheduled; rework work order #{} created",
                    rework.id
                ))
            }
            "attach_evidence" => {
                let work_order_id = i64_arg(args, "work_order_id")?;
                let kind = str_arg(args, "kind")?;
                let label = args
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let payload = args.get("payload").and_then(Value::as_str).unwrap_or("{}");
                let ev = self
                    .store
                    .attach_evidence(work_order_id, &kind, &label, payload)
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "evidence #{} attached to work order {work_order_id}",
                    ev.id
                ))
            }
            "estimate_work_order" => {
                let id = i64_arg(args, "work_order_id")?;
                let hours = args
                    .get("hours")
                    .and_then(Value::as_f64)
                    .ok_or_else(|| ToolError::Invalid("missing `hours`".into()))?;
                let confidence = str_arg(args, "confidence")?;
                let wo = self
                    .store
                    .work_order_detail(id)
                    .await
                    .map_err(store_err)?
                    .ok_or_else(|| ToolError::Invalid(format!("no work order {id}")))?;
                crosstrees_core::validate_estimate(hours, &confidence)
                    .map_err(ToolError::Invalid)?;
                self.store
                    .set_estimate(id, hours, &confidence)
                    .await
                    .map_err(store_err)?;
                // Revisions are never quiet: the previous estimate rides along.
                self.store
                    .append_audit(
                        "orchestrator",
                        "estimate_recorded",
                        &json!({
                            "work_order_id": id,
                            "hours": hours,
                            "confidence": confidence,
                            "previous_hours": wo.estimated_hours,
                            "previous_confidence": wo.estimate_confidence,
                        }),
                    )
                    .await
                    .map_err(store_err)?;
                Ok(format!(
                    "work order {id}: estimated {hours}h ({confidence})"
                ))
            }
            "note" => {
                let kind = str_arg(args, "kind")?;
                let detail = str_arg(args, "detail")?;
                self.store
                    .append_audit("orchestrator", &kind, &json!({"detail": detail}))
                    .await
                    .map_err(store_err)?;
                Ok("noted".into())
            }
            "write_system_doc" => {
                let project = active(&self.store).await?;
                let root = project.repo_path.clone().ok_or_else(|| {
                    ToolError::Invalid(
                        "the project has no sandbox directory yet — system docs need one".into(),
                    )
                })?;
                let filename = str_arg(args, "filename")?;
                let title = str_arg(args, "title")?;
                let body = args
                    .get("body")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::Invalid("missing `body`".to_string()))?;
                let path = system_doc_path(&root, &filename)?;
                if let Some(dir) = path.parent() {
                    tokio::fs::create_dir_all(dir).await.map_err(|e| {
                        ToolError::Invalid(format!("cannot create docs/system: {e}"))
                    })?;
                }
                let doc = format!("# {title}\n\n{body}\n");
                tokio::fs::write(&path, doc)
                    .await
                    .map_err(|e| ToolError::Invalid(format!("cannot write system doc: {e}")))?;
                Ok(format!("wrote docs/system/{filename}"))
            }
            "propose_sizing" => {
                let work_order_id = i64_arg(args, "work_order_id")?;
                let tshirt = str_arg(args, "tshirt_size")?;
                let points = i64_arg(args, "poker_points")?;
                let rationale = args.get("rationale").and_then(Value::as_str).unwrap_or("");
                if !crosstrees_core::sizing::valid_vote(&tshirt, points) {
                    return Err(ToolError::Invalid(format!(
                        "off-scale vote {tshirt}/{points} — sizes are xs…xl and poker is 1,2,3,5,8,13,21"
                    )));
                }
                self.store
                    .record_sizing_vote(
                        work_order_id,
                        "proposer",
                        &self.model,
                        &tshirt,
                        points,
                        rationale,
                    )
                    .await
                    .map_err(store_err)?;
                let outcome = settle_sizing(&self.store, work_order_id)
                    .await
                    .map_err(store_err)?;
                Ok(match outcome {
                    SizingOutcome::Incomplete => format!(
                        "proposer vote recorded for #{work_order_id} ({tshirt}/{points}); awaiting the adversarial vote"
                    ),
                    SizingOutcome::Adopted {
                        tshirt_size,
                        poker_points,
                        ..
                    } => {
                        format!("#{work_order_id} sized {tshirt_size}/{poker_points} — consensus adopted")
                    }
                    SizingOutcome::Disputed { spread_steps } => {
                        format!("#{work_order_id} sizing disputed (spread {spread_steps}) — flagged for discussion")
                    }
                })
            }
            "list_system_docs" => {
                let project = active(&self.store).await?;
                let root = match project.repo_path {
                    Some(r) => r,
                    None => return Ok("[]".into()),
                };
                let dir = std::path::Path::new(&root).join("docs").join("system");
                let mut names: Vec<String> = Vec::new();
                let mut entries = match tokio::fs::read_dir(&dir).await {
                    Ok(rd) => rd,
                    Err(_) => return Ok("[]".into()),
                };
                while let Ok(Some(entry)) = entries.next_entry().await {
                    if let Some(name) = entry.file_name().to_str() {
                        if name.ends_with(".md") {
                            names.push(name.to_string());
                        }
                    }
                }
                names.sort();
                Ok(to_json(&names))
            }
            "read_system_doc" => {
                let project = active(&self.store).await?;
                let root = project.repo_path.clone().ok_or_else(|| {
                    ToolError::Invalid(
                        "the project has no sandbox directory yet — system docs need one".into(),
                    )
                })?;
                let filename = str_arg(args, "filename")?;
                let path = system_doc_path(&root, &filename)?;
                match tokio::fs::read_to_string(&path).await {
                    Ok(content) => Ok(content),
                    Err(_) => {
                        // A missing doc is a question the model can answer
                        // itself: list what does exist.
                        let dir = std::path::Path::new(&root).join("docs").join("system");
                        let mut names: Vec<String> = Vec::new();
                        if let Ok(mut entries) = tokio::fs::read_dir(&dir).await {
                            while let Ok(Some(entry)) = entries.next_entry().await {
                                if let Some(name) = entry.file_name().to_str() {
                                    if name.ends_with(".md") {
                                        names.push(name.to_string());
                                    }
                                }
                            }
                        }
                        names.sort();
                        Err(ToolError::Invalid(format!(
                            "no system doc {filename:?}; available: {}",
                            if names.is_empty() {
                                "(none yet)".to_string()
                            } else {
                                names.join(", ")
                            }
                        )))
                    }
                }
            }
            "record_coverage" => {
                let project = active(&self.store).await?;
                let dimension = str_arg(args, "dimension")?;
                let status = str_arg(args, "status")?;
                let summary = args.get("summary").and_then(Value::as_str).unwrap_or("");
                if !crosstrees_core::valid_coverage_dimension(&dimension) {
                    return Err(ToolError::Invalid(format!(
                        "unknown coverage dimension {dimension:?}; expected one of {}",
                        crosstrees_core::COVERAGE_DIMENSIONS
                            .iter()
                            .map(|(d, _)| *d)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )));
                }
                let parsed = crosstrees_core::CoverageStatus::parse(&status).ok_or_else(|| {
                    ToolError::Invalid(format!(
                        "unknown coverage status {status:?}; expected open, covered or skipped"
                    ))
                })?;
                self.store
                    .record_setup_coverage(project.id, &dimension, parsed.as_str(), summary)
                    .await
                    .map_err(store_err)?;
                Ok(format!("coverage: {dimension} → {}", parsed.as_str()))
            }
            other => Err(ToolError::Invalid(format!("unknown tool {other}"))),
        }
    }
}

/// Build the full control-plane tool set.
fn control_plane_tools(store: &Store, model: &str) -> Vec<Arc<dyn Tool>> {
    let defs: Vec<(&str, &str, Value)> = vec![
        (
            "list_plans",
            "List plans of the active project with id, title and status.",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "create_plan",
            "Create a draft plan in the active project.",
            json!({"type": "object", "properties": {"title": {"type": "string"}}, "required": ["title"]}),
        ),
        (
            "revise_plan",
            "Record a new revision (JSON body) of a plan.",
            json!({"type": "object", "properties": {"plan_id": {"type": "integer"}, "body": {"type": "string"}}, "required": ["plan_id", "body"]}),
        ),
        (
            "show_plan",
            "Show a plan's status and latest revision body.",
            json!({"type": "object", "properties": {"plan_id": {"type": "integer"}}, "required": ["plan_id"]}),
        ),
        (
            "submit_plan_for_review",
            "Move a plan into review, awaiting operator approval.",
            json!({"type": "object", "properties": {"plan_id": {"type": "integer"}}, "required": ["plan_id"]}),
        ),
        (
            "approve_plan",
            "Record the operator's approval of a plan that is in review.",
            json!({"type": "object", "properties": {"plan_id": {"type": "integer"}}, "required": ["plan_id"]}),
        ),
        (
            "create_milestone",
            "Create a pipeline milestone (ADR 0008): a grouping of spikes and work orders under a plan (or project-level). Its progress is derived from the orders inside.",
            json!({"type": "object", "properties": {
                "title": {"type": "string"},
                "body": {"type": "string"},
                "plan_id": {"type": "integer"},
            }, "required": ["title"]}),
        ),
        (
            "list_milestones",
            "List the active project's milestones with derived progress (orders done / total, done flag).",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "create_work_order",
            "Create a draft work order with acceptance criteria, dependencies and required capabilities. kind=\"spike\" marks time-boxed exploration (closes with findings, not code); milestone_id places it in a pipeline milestone. major_module=true marks a major module (ADR 0027): it may not dispatch or start implementation until a design review by a dissimilar model is decided approved — set it for the design of any significant, hard-to-reverse module.",
            json!({"type": "object", "properties": {
                "title": {"type": "string"},
                "body": {"type": "string"},
                "acceptance_criteria": {"type": "array", "items": {"type": "string"}},
                "depends_on": {"type": "array", "items": {"type": "integer"}},
                "capabilities": {"type": "array", "items": {"type": "string"}},
                "cost_cap_per_mtok": {"type": "number"},
                "priority": {"type": "integer"},
                "plan_id": {"type": "integer"},
                "milestone_id": {"type": "integer"},
                "kind": {"type": "string", "enum": ["task", "spike"]},
                "major_module": {"type": "boolean"},
            }, "required": ["title"]}),
        ),
        (
            "list_work_orders",
            "List work orders of the active project, optionally filtered by status.",
            json!({"type": "object", "properties": {"status": {"type": "string"}}}),
        ),
        (
            "move_work_order",
            "Move a work order to a new status (validated by the control-plane state machine).",
            json!({"type": "object", "properties": {"work_order_id": {"type": "integer"}, "status": {"type": "string"}}, "required": ["work_order_id", "status"]}),
        ),
        (
            "show_ready_queue",
            "List approved work orders that are ready to dispatch (plan approved, dependencies done).",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "raise_blocker",
            "Raise a structured blocker (kinds: dependency_wait, clarification, resource_wait, budget_halt, failed_check).",
            json!({"type": "object", "properties": {
                "kind": {"type": "string"},
                "detail": {"type": "string"},
                "work_order_id": {"type": "integer"},
            }, "required": ["kind", "detail"]}),
        ),
        (
            "list_blockers",
            "List all unresolved blockers (bird's-eye view).",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "resolve_blocker",
            "Mark a blocker resolved.",
            json!({"type": "object", "properties": {"blocker_id": {"type": "integer"}}, "required": ["blocker_id"]}),
        ),
        (
            "report_defect",
            "Report a defect (bug or test gap) in the active project.",
            json!({"type": "object", "properties": {
                "title": {"type": "string"},
                "detail": {"type": "string"},
                "severity": {"type": "string"},
            }, "required": ["title"]}),
        ),
        (
            "schedule_rework",
            "Create a rework work order for a defect and link them.",
            json!({"type": "object", "properties": {"defect_id": {"type": "integer"}}, "required": ["defect_id"]}),
        ),
        (
            "attach_evidence",
            "Attach closeout evidence (test output, logs, PR link) to a work order.",
            json!({"type": "object", "properties": {
                "work_order_id": {"type": "integer"},
                "kind": {"type": "string"},
                "label": {"type": "string"},
                "payload": {"type": "string"},
            }, "required": ["work_order_id", "kind"]}),
        ),
        (
            "estimate_work_order",
            "Record or revise a work order's effort estimate: time-boxed working-hours with a confidence label (low/medium/high). Revisions are audited with the previous value; estimate every work order you create.",
            json!({"type": "object", "properties": {
                "work_order_id": {"type": "integer"},
                "hours": {"type": "number"},
                "confidence": {"type": "string", "enum": ["low", "medium", "high"]},
            }, "required": ["work_order_id", "hours", "confidence"]}),
        ),
        (
            "note",
            "Record a decision or observation on the audit log.",
            json!({"type": "object", "properties": {"kind": {"type": "string"}, "detail": {"type": "string"}}, "required": ["kind", "detail"]}),
        ),
        (
            "write_system_doc",
            "Write a markdown system doc for the active project (ADR 0033): durable documentation that guides the work plan. Docs land under docs/system/ in the project sandbox; filename is a plain name ending in .md (no paths). Creates or overwrites.",
            json!({"type": "object", "properties": {
                "filename": {"type": "string", "description": "plain .md filename, e.g. architecture.md"},
                "title": {"type": "string"},
                "body": {"type": "string", "description": "markdown body"},
            }, "required": ["filename", "title", "body"]}),
        ),
        (
            "list_system_docs",
            "List the system docs that exist for the active project (docs/system/*.md).",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "read_system_doc",
            "Read one system doc (docs/system/<filename>.md) of the active project — the durable record of what the grilling established. Read before building or revising the plan.",
            json!({"type": "object", "properties": {
                "filename": {"type": "string", "description": "plain .md filename, e.g. architecture.md"},
            }, "required": ["filename"]}),
        ),
        (
            "record_coverage",
            "Record the grilling coverage of one dimension (purpose, users, capabilities, domain_data, integrations, platform_constraints, non_functional, risks, out_of_scope). Mark covered only when the operator's answer is concrete and confirmed; skipped when deliberately not relevant. Record as the conversation confirms each dimension.",
            json!({"type": "object", "properties": {
                "dimension": {"type": "string", "enum": ["purpose", "users", "capabilities", "domain_data", "integrations", "platform_constraints", "non_functional", "risks", "out_of_scope"]},
                "status": {"type": "string", "enum": ["open", "covered", "skipped"]},
                "summary": {"type": "string", "description": "one line: the confirmed answer"},
            }, "required": ["dimension", "status"]}),
        ),
        (
            "propose_sizing",
            "Cast the proposer's planning-poker vote (ADR 0033) on a work order: T-shirt size (xs/s/m/l/xl) and poker number (1,2,3,5,8,13,21) with a rationale. An adversarial model votes separately; when both votes land within one step the adversarial vote is adopted, a wider spread flags the card for discussion.",
            json!({"type": "object", "properties": {
                "work_order_id": {"type": "integer"},
                "tshirt_size": {"type": "string", "enum": ["xs", "s", "m", "l", "xl"]},
                "poker_points": {"type": "integer", "enum": [1, 2, 3, 5, 8, 13, 21]},
                "rationale": {"type": "string"},
            }, "required": ["work_order_id", "tshirt_size", "poker_points"]}),
        ),
    ];
    defs.into_iter()
        .map(|(name, description, parameters)| {
            Arc::new(CpTool {
                store: store.clone(),
                model: model.to_string(),
                spec: ToolSpec {
                    name: name.to_string(),
                    description: description.to_string(),
                    parameters,
                },
            }) as Arc<dyn Tool>
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------------

async fn active(store: &Store) -> Result<crosstrees_store::repo::Project, ToolError> {
    store
        .active_project()
        .await
        .map_err(store_err)?
        .ok_or_else(|| ToolError::Invalid("no active project — start with a run first".into()))
}

fn store_err(e: crosstrees_store::StoreError) -> ToolError {
    ToolError::Invalid(e.to_string())
}

/// Resolve a system-doc filename (ADR 0033) inside the project sandbox:
/// plain names only, under `{repo_path}/docs/system/`. Rejects any filename
/// that carries a path separator or an escape.
fn system_doc_path(root: &str, filename: &str) -> Result<std::path::PathBuf, ToolError> {
    let invalid = || ToolError::Invalid(format!("invalid system-doc filename {filename:?}"));
    if filename.is_empty()
        || !filename.ends_with(".md")
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.starts_with('.')
    {
        return Err(invalid());
    }
    let root = std::path::Path::new(root)
        .canonicalize()
        .map_err(|e| ToolError::Invalid(format!("project sandbox unavailable: {e}")))?;
    let path = root.join("docs").join("system").join(filename);
    match path.canonicalize() {
        Ok(canonical) if canonical.starts_with(&root) => Ok(canonical),
        // A not-yet-existing file cannot canonicalize; the strict name
        // check above plus the join keep it inside the sandbox.
        Ok(_) => Err(invalid()),
        Err(_) => Ok(path),
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| "{}".into())
}

fn str_arg(args: &Value, key: &str) -> Result<String, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::Invalid(format!("missing or empty `{key}`")))
}

fn i64_arg(args: &Value, key: &str) -> Result<i64, ToolError> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| ToolError::Invalid(format!("missing `{key}`")))
}

fn str_array_arg(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn i64_array_arg(args: &Value, key: &str) -> Vec<i64> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// ADR 0010 resource blob from tool arguments (omits absent fields).
fn resource_requirements(args: &Value) -> String {
    let mut obj = serde_json::Map::new();
    if let Some(caps) = args.get("capabilities").and_then(Value::as_array) {
        if !caps.is_empty() {
            obj.insert("capabilities".into(), Value::Array(caps.clone()));
        }
    }
    if let Some(cap) = args.get("cost_cap_per_mtok").and_then(Value::as_f64) {
        obj.insert("cost_cap_per_mtok".into(), json!(cap));
    }
    // ADR 0027: the major-module declaration rides in the same blob.
    if let Some(true_flag) = args.get("major_module").and_then(Value::as_bool) {
        if true_flag {
            obj.insert("major_module".into(), json!(true));
        }
    }
    Value::Object(obj).to_string()
}

/// The persisted run-event type, re-exported for orchestrator consumers.
pub type OrchestratorEvent = RunEvent;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Tool;
    use async_trait::async_trait;
    use crosstrees_harness::{HarnessError, Health, ModelInfo};
    use futures::stream;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A provider scripted with turn event-queues; the queue drains to
    /// `[Done]` once exhausted.
    struct Scripted {
        scripts: Mutex<VecDeque<Vec<Result<StreamEvent, HarnessError>>>>,
    }

    impl Scripted {
        fn new(scripts: Vec<Vec<Result<StreamEvent, HarnessError>>>) -> Self {
            Self {
                scripts: Mutex::new(scripts.into()),
            }
        }
    }

    #[async_trait]
    impl ModelProvider for Scripted {
        fn id(&self) -> &str {
            "scripted"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "scripted".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let script = self
                .scripts
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| vec![Ok(StreamEvent::Done)]);
            stream::iter(script).boxed()
        }
    }

    /// A provider that always replies with fixed text (verdict judgments).
    struct FixedText(&'static str);

    #[async_trait]
    impl ModelProvider for FixedText {
        fn id(&self) -> &str {
            "fixed"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "fixed".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let text = self.0;
            stream::iter(vec![
                Ok(StreamEvent::ContentDelta(text.to_string())),
                Ok(StreamEvent::Done),
            ])
            .boxed()
        }
    }

    async fn setup() -> (Store, Orchestrator) {
        let store = Store::open_in_memory().await.unwrap();
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        (store, orch)
    }

    fn ctx() -> ToolContext {
        ToolContext::new(std::env::temp_dir(), crate::control::RunControl::new())
    }

    fn find_tool(tools: &[Arc<dyn Tool>], name: &str) -> Arc<dyn Tool> {
        tools
            .iter()
            .find(|t| t.spec().name == name)
            .cloned()
            .expect("tool exists")
    }

    #[tokio::test]
    async fn read_system_doc_returns_the_doc_and_lists_what_exists() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        store
            .create_project_in_dir("p", dir.path().to_str().unwrap())
            .await
            .unwrap();
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let tools = orch.tools();
        find_tool(&tools, "write_system_doc")
            .execute(
                &json!({"filename": "purpose.md", "title": "Purpose", "body": "widgets, at scale"}),
                &ctx(),
            )
            .await
            .unwrap();

        let reader = find_tool(&tools, "read_system_doc");
        let out = reader
            .execute(&json!({"filename": "purpose.md"}), &ctx())
            .await
            .unwrap();
        assert!(out.contains("widgets, at scale"), "{out}");

        // A missing doc errors with the available listings — the model can
        // recover without a second guess.
        let err = reader
            .execute(&json!({"filename": "vibes.md"}), &ctx())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("purpose.md"),
            "{err} should list what exists"
        );
    }

    #[tokio::test]
    async fn record_coverage_validates_and_upserts() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let pid = store.active_project().await.unwrap().unwrap().id;
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let tools = orch.tools();
        let recorder = find_tool(&tools, "record_coverage");

        let out = recorder
            .execute(
                &json!({"dimension": "purpose", "status": "covered", "summary": "a game engine"}),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(out.contains("covered"), "{out}");

        // Junk in, rejected: unknown dimension and unknown status.
        let err = recorder
            .execute(&json!({"dimension": "vibes", "status": "covered"}), &ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("vibes"), "{err}");
        let err = recorder
            .execute(&json!({"dimension": "users", "status": "mostly"}), &ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("mostly"), "{err}");

        // The row is visible to the store (the UI reads the same table).
        let rows = store.setup_coverage(pid).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].dimension, "purpose");
        assert_eq!(rows[0].status, "covered");
        assert_eq!(rows[0].summary, "a game engine");
    }

    #[test]
    fn prompt_assets_carry_their_required_sections() {
        // The personas are repo assets; these tests fail loudly when an
        // edit drops the guidance they exist to provide.
        assert!(ORCHESTRATOR_SYSTEM_PROMPT.contains("Crosstrees orchestrator"));
        assert!(ORCHESTRATOR_SYSTEM_PROMPT.contains("control plane"));
        for required in [
            "one question at a time",
            "Reflect and confirm",
            "Purpose & success criteria",
            "Users",
            "Capabilities",
            "Domain & data",
            "Integrations",
            "Platform & constraints",
            "Non-functional requirements",
            "Risks",
            "Out of scope",
            "write_system_doc",
            "record_coverage",
        ] {
            assert!(
                GRILLING_PERSONA.contains(required),
                "grilling.md missing {required:?}"
            );
        }
        for required in [
            "milestones",
            "work order",
            "propose_sizing",
            "estimate_work_order",
            "major_module",
            "acceptance criteria",
            "read_system_doc",
        ] {
            assert!(
                WORK_PLAN_PERSONA.contains(required),
                "work-plan.md missing {required:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_setup_prompts_only_name_tools_the_orchestrator_exposes() {
        // Drift guard: every backtick-quoted tool reference in the persona
        // assets must be a real orchestrator tool. A rename or removal that
        // leaves a prompt naming a phantom tool fails here instead of the
        // model hallucinating a tool call at runtime.
        let store = Store::open_in_memory().await.unwrap();
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store,
            OrchestratorConfig::default(),
        );
        let names: Vec<String> = orch.tools().iter().map(|t| t.spec().name.clone()).collect();
        // Backticked words that are not tool names (record_coverage status
        // values).
        const NOT_TOOLS: &[&str] = &["covered", "skipped"];
        let mut checked = 0;
        for prompt in [
            ORCHESTRATOR_SYSTEM_PROMPT,
            GRILLING_PERSONA,
            WORK_PLAN_PERSONA,
        ] {
            for token in prompt.split('`').skip(1).step_by(2) {
                let token = token.trim();
                // Parameter mentions (`major_module=true`) and paths
                // (`docs/system/`) are not bare tool names.
                let is_bare_name = !token.is_empty()
                    && token
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit());
                if !is_bare_name || NOT_TOOLS.contains(&token) {
                    continue;
                }
                assert!(
                    names.iter().any(|n| n == token),
                    "prompt names the tool {token:?} but the orchestrator does not expose it"
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 5,
            "expected several tool references, checked {checked}"
        );
    }

    #[test]
    fn phase_prompts_layer_the_persona_over_the_base_role() {
        assert_eq!(
            SetupPhase::Steer.system_prompt(),
            ORCHESTRATOR_SYSTEM_PROMPT,
            "steering is the base role alone"
        );
        let grilling = SetupPhase::Grilling.system_prompt();
        assert!(grilling.starts_with(ORCHESTRATOR_SYSTEM_PROMPT));
        assert!(grilling.contains("senior technical consultant"));
        let work_plan = SetupPhase::WorkPlan.system_prompt();
        assert!(work_plan.starts_with(ORCHESTRATOR_SYSTEM_PROMPT));
        assert!(work_plan.contains("work-plan build-out"));
    }

    #[test]
    fn phase_parse_roundtrips_with_its_persisted_name() {
        assert_eq!(SetupPhase::parse("grilling"), SetupPhase::Grilling);
        assert_eq!(SetupPhase::parse("work-plan"), SetupPhase::WorkPlan);
        assert_eq!(SetupPhase::parse("work_plan"), SetupPhase::WorkPlan);
        // Anything unrecognized is steering, not an error.
        assert_eq!(SetupPhase::parse("nonsense"), SetupPhase::Steer);
        assert_eq!(SetupPhase::parse(""), SetupPhase::Steer);
        for phase in [
            SetupPhase::Grilling,
            SetupPhase::WorkPlan,
            SetupPhase::Steer,
        ] {
            assert_eq!(SetupPhase::parse(phase.as_str()), phase);
        }
    }

    /// A provider that captures every request's messages and replies with
    /// fixed text — for asserting what the loop actually sent the model.
    struct Capture {
        seen: Mutex<Vec<Vec<crosstrees_harness::Message>>>,
        reply: &'static str,
    }

    #[async_trait]
    impl ModelProvider for Capture {
        fn id(&self) -> &str {
            "capture"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "capture".into(),
            }
        }
        fn complete(
            &self,
            req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            self.seen.lock().unwrap().push(req.messages);
            let reply = self.reply;
            stream::iter(vec![
                Ok(StreamEvent::ContentDelta(reply.to_string())),
                Ok(StreamEvent::Done),
            ])
            .boxed()
        }
    }

    #[tokio::test]
    async fn handle_directive_seeds_the_setup_conversation() {
        // The conversation is server-side: turns persisted for the active
        // project ride into the run ahead of the directive, so the model
        // continues the thread instead of answering stateless.
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let pid = store.active_project().await.unwrap().unwrap().id;
        store
            .append_setup_chat_turn(pid, "grilling", "operator", "we build widgets")
            .await
            .unwrap();
        store
            .append_setup_chat_turn(pid, "grilling", "coordinator", "who are the users?")
            .await
            .unwrap();

        let capture = Arc::new(Capture {
            seen: Mutex::new(Vec::new()),
            reply: "onward",
        });
        let orch = Orchestrator::new(
            capture.clone(),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        let outcome = orch
            .handle_directive_phase("plan it", &SetupPhase::WorkPlan, tx)
            .await;
        assert!(
            matches!(&outcome, RunOutcome::FinalAnswer { content } if content == "onward"),
            "{outcome:?}"
        );

        let msgs = &capture.seen.lock().unwrap()[0];
        assert!(matches!(&msgs[0], crosstrees_harness::Message::System(_)));
        assert!(matches!(
            &msgs[1],
            crosstrees_harness::Message::User(m) if m == "we build widgets"
        ));
        assert!(matches!(
            &msgs[2],
            crosstrees_harness::Message::Assistant { content, .. } if content == "who are the users?"
        ));
        assert!(matches!(
            msgs[3],
            crosstrees_harness::Message::User(ref m) if m == "plan it"
        ));
    }

    #[tokio::test]
    async fn a_project_without_a_conversation_runs_clean() {
        // No turns yet: system + goal only — a single directive is a
        // complete run, no empty history noise.
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let capture = Arc::new(Capture {
            seen: Mutex::new(Vec::new()),
            reply: "done",
        });
        let orch = Orchestrator::new(
            capture.clone(),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        orch.handle_directive("steer this", tx).await;
        let msgs = &capture.seen.lock().unwrap()[0];
        assert_eq!(msgs.len(), 2);
        assert!(matches!(msgs[1], crosstrees_harness::Message::User(ref m) if m == "steer this"));
    }

    #[tokio::test]
    async fn history_never_bleeds_across_projects() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("alpha").await.unwrap();
        let alpha = store.active_project().await.unwrap().unwrap().id;
        store
            .append_setup_chat_turn(alpha, "grilling", "operator", "alpha's thread")
            .await
            .unwrap();

        // Switch the active project: the new project's run sees only its
        // own (empty) conversation.
        store.create_active_project("beta").await.unwrap();
        let capture = Arc::new(Capture {
            seen: Mutex::new(Vec::new()),
            reply: "done",
        });
        let orch = Orchestrator::new(
            capture.clone(),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let (tx, _rx) = mpsc::unbounded_channel();
        orch.handle_directive("plan beta", tx).await;
        let msgs = &capture.seen.lock().unwrap()[0];
        assert_eq!(msgs.len(), 2, "alpha's turn leaked into beta");
    }

    #[tokio::test]
    async fn directive_run_creates_plan_and_work_orders() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let orch = Orchestrator::new(
            Arc::new(Scripted::new(vec![
                vec![
                    Ok(StreamEvent::ToolCallStart {
                        index: 0,
                        call_id: Some("c1".into()),
                        name: Some("create_plan".into()),
                    }),
                    Ok(StreamEvent::ToolCallArgumentsDelta {
                        index: 0,
                        arguments: json!({"title": "ship it"}).to_string(),
                    }),
                    Ok(StreamEvent::ToolCallStart {
                        index: 1,
                        call_id: Some("c2".into()),
                        name: Some("create_work_order".into()),
                    }),
                    Ok(StreamEvent::ToolCallArgumentsDelta {
                        index: 1,
                        arguments: json!({
                            "title": "build the widget",
                            "acceptance_criteria": ["tests pass"],
                            "capabilities": ["rust"],
                            "plan_id": 1
                        })
                        .to_string(),
                    }),
                    Ok(StreamEvent::Done),
                ],
                vec![Ok(StreamEvent::Done)],
            ])),
            store.clone(),
            OrchestratorConfig::default(),
        );

        let (tx, _rx) = mpsc::unbounded_channel();
        let outcome = orch.handle_directive("plan and decompose", tx).await;
        assert!(
            matches!(outcome, RunOutcome::FinalAnswer { .. }),
            "{outcome:?}"
        );

        let plans = store.list_plans(1).await.unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].title, "ship it");

        let orders = store.list_work_orders(1).await.unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].title, "build the widget");
        assert_eq!(
            orders[0].acceptance_criteria,
            vec!["tests pass".to_string()]
        );
        assert_eq!(orders[0].plan_id, Some(1));
        let req: Value = serde_json::from_str(&orders[0].resource_requirements).unwrap();
        assert_eq!(req["capabilities"], json!(["rust"]));
    }

    #[tokio::test]
    async fn move_work_order_validates_transitions() {
        let (store, orch) = setup().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let tools = orch.tools();
        let mover = find_tool(&tools, "move_work_order");

        // Illegal: draft -> approved.
        let err = mover
            .execute(
                &json!({"work_order_id": wo.id, "status": "approved"}),
                &ctx(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("illegal transition"), "{err}");

        // Legal path: draft -> planned -> approved.
        mover
            .execute(
                &json!({"work_order_id": wo.id, "status": "planned"}),
                &ctx(),
            )
            .await
            .unwrap();
        mover
            .execute(
                &json!({"work_order_id": wo.id, "status": "approved"}),
                &ctx(),
            )
            .await
            .unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "approved");
    }

    #[tokio::test]
    async fn create_work_order_then_ready_queue_shows_it() {
        let (store, orch) = setup().await;
        store.create_active_project("p").await.unwrap();
        let tools = orch.tools();
        let maker = find_tool(&tools, "create_work_order");
        let out = maker
            .execute(
                &json!({"title": "the order", "acceptance_criteria": ["ok"]}),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(out.contains("#"), "{out}");

        let orders = store.list_work_orders(1).await.unwrap();
        let id = orders[0].id;
        let mover = find_tool(&tools, "move_work_order");
        for status in ["planned", "approved"] {
            mover
                .execute(&json!({"work_order_id": id, "status": status}), &ctx())
                .await
                .unwrap();
        }
        let ready = store.ready_queue(1).await.unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].id, id);
    }

    #[tokio::test]
    async fn create_work_order_carries_major_module_flag() {
        let (store, orch) = setup().await;
        store.create_active_project("p").await.unwrap();
        let tools = orch.tools();
        let maker = find_tool(&tools, "create_work_order");
        maker
            .execute(
                &json!({"title": "the module", "major_module": true}),
                &ctx(),
            )
            .await
            .unwrap();
        let plain = maker
            .execute(&json!({"title": "a plain order"}), &ctx())
            .await
            .unwrap();
        assert!(plain.contains("#"), "{plain}");

        let orders = store.list_work_orders(1).await.unwrap();
        let major = orders
            .iter()
            .find(|o| o.title == "the module")
            .expect("major-module order created");
        assert!(
            crosstrees_core::is_major_module(&major.resource_requirements),
            "the flag rides in the requirements blob: {}",
            major.resource_requirements
        );
        let plain_order = orders.iter().find(|o| o.title == "a plain order").unwrap();
        assert!(!crosstrees_core::is_major_module(
            &plain_order.resource_requirements
        ));
    }

    #[tokio::test]
    async fn estimate_tool_records_and_audits_revisions() {
        let (store, orch) = setup().await;
        store.create_active_project("p").await.unwrap();
        let tools = orch.tools();
        let maker = find_tool(&tools, "create_work_order");
        maker
            .execute(&json!({"title": "the order"}), &ctx())
            .await
            .unwrap();
        let id = store.list_work_orders(1).await.unwrap()[0].id;
        let estimator = find_tool(&tools, "estimate_work_order");

        // Bad estimates are refused by the core rules.
        let err = estimator
            .execute(
                &json!({"work_order_id": id, "hours": 0, "confidence": "low"}),
                &ctx(),
            )
            .await
            .unwrap_err();
        assert!(format!("{err:?}").contains("working-hours"), "{err:?}");

        // First estimate sticks and audits.
        estimator
            .execute(
                &json!({"work_order_id": id, "hours": 5, "confidence": "medium"}),
                &ctx(),
            )
            .await
            .unwrap();
        let wo = store.work_order_detail(id).await.unwrap().unwrap();
        assert_eq!(wo.estimated_hours, Some(5.0));

        // Revision: audited with the previous value carried along.
        estimator
            .execute(
                &json!({"work_order_id": id, "hours": 2, "confidence": "high"}),
                &ctx(),
            )
            .await
            .unwrap();
        let wo = store.work_order_detail(id).await.unwrap().unwrap();
        assert_eq!(wo.estimated_hours, Some(2.0));
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "estimate_recorded")
            .expect("revision audited");
        let v: serde_json::Value = serde_json::from_str(&entry.payload).unwrap();
        assert_eq!(v["previous_hours"], serde_json::json!(5.0));
    }

    #[tokio::test]
    async fn closing_without_evidence_is_refused() {
        let (store, orch) = setup().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let tools = orch.tools();
        let mover = find_tool(&tools, "move_work_order");

        let err = mover
            .execute(&json!({"work_order_id": wo.id, "status": "done"}), &ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("closeout gate"), "{err}");

        store
            .attach_evidence(wo.id, "test_output", "green", "all tests passed")
            .await
            .unwrap();
        mover
            .execute(&json!({"work_order_id": wo.id, "status": "done"}), &ctx())
            .await
            .unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "done");
    }

    #[tokio::test]
    async fn pipeline_milestones_and_spike_closeout() {
        let (store, orch) = setup().await;
        store.create_active_project("p").await.unwrap();
        let tools = orch.tools();
        let milestone_tool = find_tool(&tools, "create_milestone");
        let creator = find_tool(&tools, "create_work_order");
        let lister = find_tool(&tools, "list_milestones");
        let mover = find_tool(&tools, "move_work_order");

        // Milestones are created and audited.
        milestone_tool
            .execute(&json!({"title": "M1: pick the renderer"}), &ctx())
            .await
            .unwrap();
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "milestone_created"));

        // A spike placed in the milestone; unknown kinds are refused.
        creator
            .execute(
                &json!({"title": "explore ECS options", "kind": "spike", "milestone_id": 1}),
                &ctx(),
            )
            .await
            .unwrap();
        let err = creator
            .execute(&json!({"title": "bad kind", "kind": "lint"}), &ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("task"), "{err}");

        let spike_id = store.list_work_orders(1).await.unwrap()[0].id;
        let spike = store.work_order_detail(spike_id).await.unwrap().unwrap();
        assert_eq!(spike.kind, "spike");
        assert_eq!(spike.milestone_id, Some(1));

        // list_milestones reports derived progress.
        let listing = lister.execute(&json!({}), &ctx()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&listing).unwrap();
        assert_eq!(v[0]["total_orders"], serde_json::json!(1));
        assert_eq!(v[0]["done"], serde_json::json!(false));

        // Walk the spike to review: test evidence does NOT close a spike —
        // findings do (ADR 0008 §1).
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(spike_id, s).await.unwrap();
        }
        store
            .attach_evidence(spike_id, "test_output", "green", "all tests passed")
            .await
            .unwrap();
        let err = mover
            .execute(
                &json!({"work_order_id": spike_id, "status": "done"}),
                &ctx(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("spike gate"), "{err}");

        store
            .attach_evidence(spike_id, "findings", "decision", "ECS over inheritance")
            .await
            .unwrap();
        mover
            .execute(
                &json!({"work_order_id": spike_id, "status": "done"}),
                &ctx(),
            )
            .await
            .unwrap();

        // The milestone is now derived-done.
        let listing = lister.execute(&json!({}), &ctx()).await.unwrap();
        let v: serde_json::Value = serde_json::from_str(&listing).unwrap();
        assert_eq!(v[0]["done"], serde_json::json!(true));
    }

    #[tokio::test]
    async fn closing_with_open_review_gate_is_refused() {
        let (store, orch) = setup().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        store
            .attach_evidence(wo.id, "test_output", "green", "all tests passed")
            .await
            .unwrap();
        // The pre-PR gate (roadmap: checkpoints) holds the close even with
        // evidence attached — the operator decides it, not the orchestrator.
        store
            .raise_review_gate(wo.id, None, "review before landing")
            .await
            .unwrap();
        let tools = orch.tools();
        let mover = find_tool(&tools, "move_work_order");
        let err = mover
            .execute(&json!({"work_order_id": wo.id, "status": "done"}), &ctx())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("review gate"), "{err}");

        // Once the operator approves the gate, the close goes through.
        let gate = store.open_review_gates(wo.id).await.unwrap().remove(0);
        store
            .resolve_review_gate(gate.id, "approved", None)
            .await
            .unwrap();
        mover
            .execute(&json!({"work_order_id": wo.id, "status": "done"}), &ctx())
            .await
            .unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "done");
    }

    #[tokio::test]
    async fn reevaluate_falls_back_to_baseline_and_files_rework() {
        // Garbage model output -> deterministic baseline (failed -> Rework).
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let project = store.active_project().await.unwrap().unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "broken thing", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        let orch = Orchestrator::new(
            Arc::new(FixedText("I think we should just continue, honestly.")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let verdict = orch
            .reevaluate(run.id, "failed", "the run blew up")
            .await
            .unwrap();
        assert!(
            matches!(verdict, ReevaluationVerdict::Rework { .. }),
            "{verdict:?}"
        );

        // Defect + linked rework work order exist (no manual triage).
        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects.len(), 1);
        let rework_id = defects[0].work_order_id.expect("linked rework order");
        let rework = store.work_order_detail(rework_id).await.unwrap().unwrap();
        assert!(rework.title.contains("Rework"));

        // Verdict is on the audit log with baseline provenance.
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "reevaluation")
            .expect("logged");
        assert!(entry.payload.contains("baseline"), "{}", entry.payload);
    }

    #[tokio::test]
    async fn reevaluate_model_says_continue_is_inert() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let project = store.active_project().await.unwrap().unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "fine thing", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        let orch = Orchestrator::new(
            Arc::new(FixedText(r#"{"verdict":"continue"}"#)),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let verdict = orch
            .reevaluate(run.id, "final_answer", "all good")
            .await
            .unwrap();
        assert_eq!(verdict, ReevaluationVerdict::Continue);

        assert!(store
            .list_defects(project.id, false)
            .await
            .unwrap()
            .is_empty());
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "reevaluation")
            .expect("logged");
        assert!(entry.payload.contains("model"), "{}", entry.payload);
    }

    #[tokio::test]
    async fn reevaluate_amend_moves_executing_plan_to_amended() {
        let store = Store::open_in_memory().await.unwrap();
        store.create_active_project("p").await.unwrap();
        let project = store.active_project().await.unwrap().unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        store.set_plan_status(plan.id, "executing").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, Some(plan.id), "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        let orch = Orchestrator::new(
            Arc::new(FixedText(
                r#"{"verdict":"amend","guidance":"re-scope phase 2"}"#,
            )),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let verdict = orch
            .reevaluate(run.id, "final_answer", "scope drifted")
            .await
            .unwrap();
        assert!(matches!(verdict, ReevaluationVerdict::Amend { .. }));

        let plan = store.plan(plan.id).await.unwrap().unwrap();
        assert_eq!(plan.status, "amended");
    }

    #[tokio::test]
    async fn schedule_rework_tool_links_defect_to_new_order() {
        let (store, orch) = setup().await;
        let project = store.create_active_project("p").await.unwrap();
        let d = store
            .report_defect(project.id, None, "segfault", "on startup", "high")
            .await
            .unwrap();
        let tools = orch.tools();
        let sched = find_tool(&tools, "schedule_rework");
        let out = sched
            .execute(&json!({"defect_id": d.id}), &ctx())
            .await
            .unwrap();
        assert!(out.contains("rework"), "{out}");

        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects[0].status, "scheduled");
        let rework = store
            .work_order_detail(defects[0].work_order_id.unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(rework.title.contains("segfault"));
    }

    // -------------------------------------------- system docs (ADR 0033)

    #[tokio::test]
    async fn write_system_doc_lands_in_the_project_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        store
            .create_project_in_dir("p", dir.path().to_str().unwrap())
            .await
            .unwrap();
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let tools = orch.tools();
        let writer = find_tool(&tools, "write_system_doc");
        let out = writer
            .execute(
                &json!({"filename": "architecture.md", "title": "Architecture", "body": "seams all the way down"}),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(out.contains("architecture.md"), "{out}");

        let written = std::fs::read_to_string(dir.path().join("docs/system/architecture.md"))
            .expect("doc written under docs/system/");
        assert!(written.starts_with("# Architecture"), "{written}");
        assert!(written.contains("seams all the way down"));

        // The doc shows up in the listing.
        let lister = find_tool(&tools, "list_system_docs");
        let listing = lister.execute(&json!({}), &ctx()).await.unwrap();
        assert!(listing.contains("architecture.md"), "{listing}");
    }

    #[tokio::test]
    async fn write_system_doc_rejects_escapes_and_non_markdown() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        store
            .create_project_in_dir("p", dir.path().to_str().unwrap())
            .await
            .unwrap();
        let orch = Orchestrator::new(
            Arc::new(FixedText("{}")),
            store.clone(),
            OrchestratorConfig::default(),
        );
        let writer = find_tool(&orch.tools(), "write_system_doc");
        for bad in [
            json!({"filename": "../evil.md", "title": "t", "body": "b"}),
            json!({"filename": "nested/evil.md", "title": "t", "body": "b"}),
            json!({"filename": "notes.txt", "title": "t", "body": "b"}),
        ] {
            assert!(writer.execute(&bad, &ctx()).await.is_err(), "{bad:?}");
        }
        // Nothing leaked outside docs/system/.
        assert!(!dir.path().join("evil.md").exists());
    }

    #[tokio::test]
    async fn system_docs_need_a_sandbox_directory() {
        let (store, orch) = setup().await;
        store.create_active_project("p").await.unwrap(); // no repo_path
        let writer = find_tool(&orch.tools(), "write_system_doc");
        let err = writer
            .execute(
                &json!({"filename": "a.md", "title": "t", "body": "b"}),
                &ctx(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("sandbox"), "{err}");
        // The listing degrades to empty rather than failing.
        let lister = find_tool(&orch.tools(), "list_system_docs");
        let listing = lister.execute(&json!({}), &ctx()).await.unwrap();
        assert_eq!(listing.trim(), "[]");
    }

    #[tokio::test]
    async fn propose_sizing_records_vote_and_settles() {
        let (store, orch) = setup().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "t", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let tools = orch.tools();
        let proposer = find_tool(&tools, "propose_sizing");

        // Off-scale votes are refused outright.
        let err = proposer
            .execute(
                &json!({"work_order_id": wo.id, "tshirt_size": "xxl", "poker_points": 5}),
                &ctx(),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("off-scale"), "{err}");

        // First (proposer) vote: recorded, still waiting on the adversary.
        let out = proposer
            .execute(
                &json!({
                    "work_order_id": wo.id,
                    "tshirt_size": "m",
                    "poker_points": 5,
                    "rationale": "well-understood, few seams"
                }),
                &ctx(),
            )
            .await
            .unwrap();
        assert!(out.contains("awaiting the adversarial vote"), "{out}");
        let votes = store.sizing_votes_for(wo.id).await.unwrap();
        assert_eq!(votes.len(), 1);
        assert_eq!(votes[0].voter_role, "proposer");
        assert_eq!(
            votes[0].voter_model, "default",
            "votes carry the orchestrator model"
        );

        // Adversarial vote lands within one step: re-running settlement via a
        // second proposal path is not available (same role overwrites), so
        // settle directly and confirm adoption.
        store
            .record_sizing_vote(wo.id, "adversarial", "rev", "l", 8, "bigger")
            .await
            .unwrap();
        let outcome = crate::planning::settle_sizing(&store, wo.id).await.unwrap();
        assert!(matches!(
            outcome,
            crate::planning::SizingOutcome::Adopted { .. }
        ));
        let detail = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(detail.tshirt_size.as_deref(), Some("l"));
        assert_eq!(detail.poker_points, Some(8));
    }
}
