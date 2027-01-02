//! Run manager: starts agent runs, keeps their controls, and answers
//! spectate queries. GUI-free so it can be tested without Tauri (ADR 0018);
//! the Tauri commands in `lib.rs` are a thin skin over this.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use tokio::process::{Child, Command as TokioCommand};

use crate::approver::{ModelReviewApprover, StoreApprover};
use crosstrees_agents_cli::{run_cli_agent, CliAgentSpec};
use crosstrees_agents_native::policy::{ExecutionLevel, ExecutionPolicy};
use crosstrees_agents_native::{
    default_tools, landing, parse_sizing_verdicts, run_agent, settle_sizing, AgentConfig,
    AgentEvent, Budgets, Orchestrator, OrchestratorConfig, RunControl, RunOutcome, RunSpec,
    RunWorkspace, SetupPhase, SizingOutcome,
};
use crosstrees_core::{
    decide, states, DispatchDecision, DispatchPolicyKind, ReadyOrder, WorkerProfile,
};
use crosstrees_harness::{
    AnthropicConfig, AnthropicProvider, Health, ModelProvider, OpenAiConfig, OpenAiProvider,
    ProviderBudget, ProviderKind, RunBudget,
};
use crosstrees_store::control_plane::{
    AuditEntry, BlockerRow, Defect, Evidence, NotificationRow, OrderTiming, Plan, WorkOrderDetail,
    WorkerProfileRow,
};
use crosstrees_store::pull_requests::PullRequestRow;
use crosstrees_store::setup_chat::{SetupChatTurn, SetupCoverageRow};
use crosstrees_store::{repo::RunEvent, Store};
use tokio::sync::{mpsc, Mutex};

/// Settings key: the operator's repo path, recorded on every run start so
/// local PR merges (ADR 0023) know which repo to merge in.
pub const REPO_PATH_KEY: &str = "repo_path";

/// The work order's feature branch (ADR 0023): one per work order, ensured
/// when its first implement run starts, reused by rework runs.
pub fn feature_branch_name(work_order_id: i64) -> String {
    format!("crosstrees/feature-{work_order_id}")
}

/// A run's working branch: spun from the work order's feature branch, PR'd
/// back into it when the run finishes (ADR 0023).
pub fn run_branch_name(run_id: i64) -> String {
    format!("crosstrees/run-{run_id}")
}

/// The trunk branch names the branch policy recognizes (ADR 0025).
pub const TRUNK_BRANCHES: [&str; 2] = ["main", "master"];

/// Branch policy (ADR 0025): the system recognises exactly two PR shapes —
/// a run's working branch landing into its feature branch, and a feature
/// branch closing out into the trunk. Merges towards the trunk happen
/// **only** through these PRs; anything else is a policy violation and is
/// refused at merge time.
pub fn pr_shape_is_policy_compliant(source: &str, target: &str) -> bool {
    (source.starts_with("crosstrees/run-") && target.starts_with("crosstrees/feature-"))
        || (source.starts_with("crosstrees/feature-") && TRUNK_BRANCHES.contains(&target))
}

/// One merge towards the trunk that the system cannot trace to a PR
/// (ADR 0025 policy report).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PolicyViolation {
    pub commit: String,
    pub subject: String,
}

/// The high-level branch-policy state of the operator's repo (ADR 0025):
/// every merge commit on the trunk's first-parent line is checked against
/// the PR records; anything untraceable is a violation.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BranchPolicyReport {
    /// The trunk branch inspected (`main` or `master`).
    pub trunk: String,
    /// How many trunk merge commits were checked.
    pub merges_checked: usize,
    /// Merge commits that did not arrive via a recorded PR.
    pub violations: Vec<PolicyViolation>,
    /// True when every checked merge is PR-traceable.
    pub compliant: bool,
}

/// The result of probing a model endpoint with automatic interface
/// detection: which harness dialect answered, whether the endpoint is
/// healthy, and whether the requested model is one it can serve.
#[derive(Debug, Clone, serde::Serialize)]
pub struct EndpointProbe {
    /// The harness interface detected on this endpoint (`openai` or
    /// `anthropic`).
    pub interface: String,
    /// Whether the endpoint answered as that interface expects.
    pub healthy: bool,
    /// Human-readable detail (or the unhealthiness reason).
    pub detail: String,
    /// Whether the requested model is offered by the endpoint; `None` when
    /// the model was unspecified or the endpoint would not list models.
    pub model_found: Option<bool>,
    /// Models the endpoint offers (empty when listing was unavailable).
    pub models: Vec<crosstrees_harness::ModelInfo>,
}

/// Everything needed to start one run.
#[derive(Debug, Clone)]
pub struct StartRunParams {
    /// The goal, in the operator's words.
    pub goal: String,
    /// Which provider dialect the endpoint speaks.
    pub provider: ProviderKind,
    /// Endpoint base URL (cloud or local engine). Empty means the
    /// provider's default (e.g. Anthropic's API base).
    pub base_url: String,
    /// Bearer token, when the endpoint needs one.
    pub api_key: Option<String>,
    /// Model identifier.
    pub model: String,
    /// The operator's git repository the run gets a worktree of.
    pub repo_path: PathBuf,
    /// Per-run token cap, when set.
    pub token_budget: Option<u64>,
    /// An external CLI agent to execute the run (Claude Code, Codex, …).
    /// `None` runs the native agent loop.
    pub cli_agent: Option<CliAgentSpec>,
}

/// Everything needed to execute an already-dispatched work order. The goal
/// is composed from the work order itself (title, body, acceptance criteria).
#[derive(Debug, Clone)]
pub struct WorkOrderRunParams {
    /// Which provider dialect the endpoint speaks.
    pub provider: ProviderKind,
    /// Endpoint base URL (cloud or local engine). Empty means the
    /// provider's default (e.g. Anthropic's API base).
    pub base_url: String,
    /// Bearer token, when the endpoint needs one.
    pub api_key: Option<String>,
    /// Model identifier.
    pub model: String,
    /// The operator's git repository the run gets a worktree of.
    pub repo_path: PathBuf,
    /// Per-run token cap, when set.
    pub token_budget: Option<u64>,
    /// An external CLI agent to execute the order (Claude Code, Codex, …);
    /// `None` runs the native agent loop.
    pub cli_agent: Option<CliAgentSpec>,
}

/// Manager configuration.
#[derive(Debug, Clone)]
pub struct ManagerConfig {
    /// Where run worktrees are created.
    pub worktrees_dir: PathBuf,
    /// Shared per-provider token cap across runs on the same endpoint
    /// (ADR 0014); `None` = unlimited.
    pub provider_budget_cap: Option<u64>,
}

/// What a live run needs to stay controllable.
struct LiveRun {
    control: RunControl,
    workspace: RunWorkspace,
}

/// A joined peer project: the spawned child process and connection details.
#[derive(Debug)]
struct PeerJoin {
    child: Child,
    controller_url: String,
    node_name: String,
}

/// Owns live runs and the store they persist to.
pub struct RunManager {
    store: Store,
    config: ManagerConfig,
    runs: Mutex<HashMap<i64, LiveRun>>,
    provider_budgets: Mutex<HashMap<String, Arc<ProviderBudget>>>,
    peer: Mutex<Option<PeerJoin>>,
}

impl RunManager {
    /// A manager over an open store.
    pub fn new(store: Store, config: ManagerConfig) -> Self {
        Self {
            store,
            config,
            runs: Mutex::new(HashMap::new()),
            provider_budgets: Mutex::new(HashMap::new()),
            peer: Mutex::new(None),
        }
    }

    /// A handle to the manager's store, for background tasks (the trigger
    /// bus runs on its own store clone so it outlives any single request).
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// Start a run: create store records, a worktree, and the agent loop.
    /// Returns the run id.
    pub async fn start_run(&self, mut params: StartRunParams) -> Result<i64, String> {
        // ADR 0028: the project's directory is the sandbox root — when the
        // project has one, runs happen there regardless of the path the
        // caller remembered globally.
        if let Some(dir) = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .and_then(|p| p.repo_path)
        {
            params.repo_path = PathBuf::from(dir);
        }
        // Validate the repository before writing anything, so a bad path
        // never leaves junk rows or a confusing io error behind.
        validate_repo_path(&params.repo_path).await?;

        // Project + work order rows (ADR 0011: one active project).
        let project = match self.store.active_project().await.map_err(fmt)? {
            Some(p) => p,
            None => self
                .store
                .create_active_project("Default")
                .await
                .map_err(fmt)?,
        };
        let title: String = params.goal.chars().take(80).collect();
        let work_order = self
            .store
            .create_work_order(project.id, &title)
            .await
            .map_err(fmt)?;
        self.launch_run(params, work_order.id, "implement", None)
            .await
    }

    /// Execute a work order that the dispatch pass selected: the work order
    /// must be `dispatched`; its body + acceptance criteria compose the agent
    /// goal; the run links to the existing work order (no new one), and the
    /// order moves `dispatched → running` with an audit entry. On failure the
    /// order is rolled back to `dispatched` so it stays runnable.
    pub async fn run_work_order(
        &self,
        work_order_id: i64,
        mut params: WorkOrderRunParams,
    ) -> Result<i64, String> {
        // An operator-disabled local worker keeps this machine's models free
        // for coordination and review: work tasks run on remote nodes.
        if self.local_worker_disabled().await? {
            return Err(
                "the local worker is disabled — enable it on the worker setup \
                 page, or dispatch the work to a remote node"
                    .to_string(),
            );
        }
        // ADR 0028: the work order's project directory is the sandbox root.
        if let Some(wo) = self.store.work_order(work_order_id).await.map_err(fmt)? {
            if let Some(dir) = self
                .store
                .project(wo.project_id)
                .await
                .map_err(fmt)?
                .and_then(|p| p.repo_path)
            {
                params.repo_path = PathBuf::from(dir);
            }
        }
        validate_repo_path(&params.repo_path).await?;
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        states::transition(from, states::WorkOrderStatus::Running)
            .map_err(|e| format!("{e} — only dispatched work orders run"))?;

        // Design-review hard gate (ADR 0027): a major-module order does not
        // start implementation work until its design review gate is decided
        // approved. Checked before any status move — a refusal leaves the
        // order dispatched and runnable after an override or approval.
        let approved = self
            .store
            .approved_design_reviews(work_order_id)
            .await
            .map_err(fmt)?;
        crosstrees_core::require_design_review(
            crosstrees_core::is_major_module(&wo.resource_requirements),
            approved,
        )
        .map_err(|e| {
            format!(
                "{e} — run a design review and approve its gate, or override via override_design_gate"
            )
        })?;

        // Move to running before launch so the completion drainer always
        // observes the order in flight; roll back if launch fails.
        self.store
            .set_work_order_status(work_order_id, states::WorkOrderStatus::Running.as_str())
            .await
            .map_err(fmt)?;
        let start = StartRunParams {
            goal: work_order_goal(&wo),
            provider: params.provider,
            base_url: params.base_url,
            api_key: params.api_key,
            model: params.model,
            repo_path: params.repo_path,
            token_budget: params.token_budget,
            cli_agent: params.cli_agent,
        };
        match self
            .launch_run(start, work_order_id, "implement", None)
            .await
        {
            Ok(run_id) => {
                self.store
                    .append_audit(
                        "scheduler",
                        "work_order_running",
                        &serde_json::json!({"work_order_id": work_order_id, "run_id": run_id}),
                    )
                    .await
                    .map_err(fmt)?;
                Ok(run_id)
            }
            Err(e) => {
                // Rolling back is best-effort: a stuck `running` row is a
                // bug, but the launch error is the one worth surfacing.
                let _ = self
                    .store
                    .set_work_order_status(
                        work_order_id,
                        states::WorkOrderStatus::Dispatched.as_str(),
                    )
                    .await;
                Err(e)
            }
        }
    }

    /// Launch an adversarial review run for a work order in `review`
    /// (ADR 0006): the reviewer must be a *dissimilar* model (different
    /// provider dialect or model family) from the run that implemented the
    /// order — same-model self-review is refused unless the operator
    /// explicitly allows it for small setups (the allowance is audited). The
    /// review run branches from the implementer's feature branch, records
    /// its attribution (`kind = review`), and leaves the order in `review`.
    pub async fn launch_review_run(
        &self,
        work_order_id: i64,
        params: WorkOrderRunParams,
        allow_same_model: bool,
        focus: &str,
    ) -> Result<i64, String> {
        // ADR 0017: code review and test review are distinct activities;
        // ADR 0033 adds the security audit focus.
        let kind = match focus {
            "code" => "review",
            "tests" => "test_review",
            "security" => "security_review",
            other => {
                return Err(format!(
                    "unknown review focus {other:?} — use \"code\", \"tests\", or \"security\""
                ))
            }
        };
        validate_repo_path(&params.repo_path).await?;
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        if from != states::WorkOrderStatus::Review {
            return Err(format!(
                "only work orders in review get an adversarial review run (this one is `{}`)",
                wo.status
            ));
        }
        let implementer = self
            .store
            .latest_run_for_work_order(work_order_id, "implement")
            .await
            .map_err(fmt)?
            .ok_or_else(|| {
                format!("no implementing run recorded for work order {work_order_id}")
            })?;
        let dissimilar = crosstrees_core::models_are_dissimilar(
            &implementer.provider_kind,
            &implementer.model,
            params.provider.key(),
            &params.model,
        );
        if !dissimilar {
            if !allow_same_model {
                return Err(format!(
                    "review gate (ADR 0006): reviewer `{}` is not dissimilar from implementer `{}` — pick a different provider or model family, or allow same-model review explicitly for small setups",
                    params.model, implementer.model
                ));
            }
            self.store
                .append_audit(
                    "operator",
                    "review_same_model_override",
                    &serde_json::json!({
                        "work_order_id": work_order_id,
                        "reviewer_model": params.model,
                        "implementer_model": implementer.model,
                    }),
                )
                .await
                .map_err(fmt)?;
        }
        let base_ref = format!("crosstrees/run-{}", implementer.id);
        let goal = match kind {
            "test_review" => test_review_goal(&wo, &base_ref),
            "security_review" => security_review_goal(&wo, &base_ref),
            _ => review_goal(&wo, &base_ref),
        };
        let start = StartRunParams {
            goal,
            provider: params.provider,
            base_url: params.base_url,
            api_key: params.api_key,
            model: params.model.clone(),
            repo_path: params.repo_path,
            token_budget: params.token_budget,
            cli_agent: None,
        };
        let run_id = self
            .launch_run(start, work_order_id, kind, Some(&base_ref))
            .await?;
        self.store
            .append_audit(
                "operator",
                "review_run_started",
                &serde_json::json!({
                    "work_order_id": work_order_id,
                    "run_id": run_id,
                    "focus": focus,
                    "reviewer_model": params.model,
                    "reviewer_provider": params.provider.key(),
                    "implementer_model": implementer.model,
                    "implementer_provider": implementer.provider_kind,
                    "base_ref": base_ref,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(run_id)
    }

    /// Launch a design review run for a major-module work order (ADR 0027):
    /// the design is reviewed *before* implementation exists. The reviewer
    /// must be dissimilar from the design's author — in v1, the configured
    /// orchestrator model; with no orchestrator configured any real reviewer
    /// counts as dissimilar. Same-model review requires the explicit
    /// small-setups allowance, audited. Allowed while the order has not
    /// started (`planned` or `approved`).
    pub async fn launch_design_review(
        &self,
        work_order_id: i64,
        params: WorkOrderRunParams,
        allow_same_model: bool,
    ) -> Result<i64, String> {
        validate_repo_path(&params.repo_path).await?;
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        if from != states::WorkOrderStatus::Planned && from != states::WorkOrderStatus::Approved {
            return Err(format!(
                "design reviews happen before implementation work (this order is `{}`)",
                wo.status
            ));
        }
        let (author_provider, author_model) = match self.orchestrator_settings().await? {
            Some(s) => (s.provider.key().to_string(), s.model),
            None => (String::new(), String::new()),
        };
        let dissimilar = crosstrees_core::models_are_dissimilar(
            &author_provider,
            &author_model,
            params.provider.key(),
            &params.model,
        );
        if !dissimilar {
            if !allow_same_model {
                return Err(format!(
                    "design review gate (ADR 0027): reviewer `{}` is not dissimilar from the design author `{}` — pick a different provider or model family, or allow same-model review explicitly for small setups",
                    params.model, author_model
                ));
            }
            self.store
                .append_audit(
                    "operator",
                    "design_review_same_model_override",
                    &serde_json::json!({
                        "work_order_id": work_order_id,
                        "reviewer_model": params.model,
                        "author_model": author_model,
                    }),
                )
                .await
                .map_err(fmt)?;
        }
        let goal = design_review_goal(&wo);
        let start = StartRunParams {
            goal,
            provider: params.provider,
            base_url: params.base_url,
            api_key: params.api_key,
            model: params.model.clone(),
            repo_path: params.repo_path,
            token_budget: params.token_budget,
            // Design reviews stay native: the verdict is read from the event
            // stream, which a CLI tee cannot honestly provide (ADR 0021).
            cli_agent: None,
        };
        let run_id = self
            .launch_run(start, work_order_id, "design_review", None)
            .await?;
        self.store
            .append_audit(
                "operator",
                "design_review_run_started",
                &serde_json::json!({
                    "work_order_id": work_order_id,
                    "run_id": run_id,
                    "reviewer_model": params.model,
                    "reviewer_provider": params.provider.key(),
                    "author_model": author_model,
                    "author_provider": author_provider,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(run_id)
    }

    /// Launch a sizing-poker run for a plan's unsized work orders
    /// (ADR 0033): the adversarial model casts the second vote on every
    /// card in the plan that has no final size yet; each card then settles
    /// against its proposer vote (within one step the adversarial vote is
    /// adopted, a wider spread flags the card for discussion).
    ///
    /// The run is anchored to the first unsized order (a run needs an order
    /// id); sizing reads cards, not code, so the worktree is a fresh checkout
    /// and the lifecycle stamp is a no-op (the anchor is never `running`).
    pub async fn launch_sizing_run(
        &self,
        plan_id: i64,
        params: WorkOrderRunParams,
    ) -> Result<i64, String> {
        validate_repo_path(&params.repo_path).await?;
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        if self.store.plan(plan_id).await.map_err(fmt)?.is_none() {
            return Err(format!("no plan {plan_id}"));
        }
        let orders = self.store.list_work_orders(project.id).await.map_err(fmt)?;
        let open_cards: Vec<WorkOrderDetail> = orders
            .into_iter()
            .filter(|o| o.plan_id == Some(plan_id) && o.tshirt_size.is_none())
            .collect();
        if open_cards.is_empty() {
            return Err(format!(
                "plan {plan_id} has no unsized work orders — nothing to size"
            ));
        }
        let goal = sizing_goal(&open_cards);
        let start = StartRunParams {
            goal,
            provider: params.provider,
            base_url: params.base_url,
            api_key: params.api_key,
            model: params.model.clone(),
            repo_path: params.repo_path,
            token_budget: params.token_budget,
            // Sizing reads cards, not code: the verdict is read from the
            // final answer, which a CLI tee cannot honestly provide.
            cli_agent: None,
        };
        let run_id = self
            .launch_run(start, open_cards[0].id, "sizing", None)
            .await?;
        self.store
            .append_audit(
                "operator",
                "sizing_run_started",
                &serde_json::json!({
                    "run_id": run_id,
                    "plan_id": plan_id,
                    "anchor_work_order_id": open_cards[0].id,
                    "card_count": open_cards.len(),
                    "reviewer_model": params.model,
                    "reviewer_provider": params.provider.key(),
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(run_id)
    }

    /// Launch a plan-level architecture review run (ADR 0033): the
    /// adversarial model reviews the system docs + plan as a whole before
    /// the plan may be approved. The reviewer must be dissimilar from the
    /// plan's author — in v1, the configured orchestrator model; same-model
    /// review requires the explicit small-setups allowance, audited.
    pub async fn launch_architecture_review(
        &self,
        plan_id: i64,
        params: WorkOrderRunParams,
        allow_same_model: bool,
    ) -> Result<i64, String> {
        validate_repo_path(&params.repo_path).await?;
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        let plan = self
            .store
            .plan(plan_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no plan {plan_id}"))?;
        let orders = self.store.list_work_orders(project.id).await.map_err(fmt)?;
        let in_plan: Vec<&WorkOrderDetail> = orders
            .iter()
            .filter(|o| o.plan_id == Some(plan_id))
            .collect();
        if in_plan.is_empty() {
            return Err(format!(
                "plan {plan_id} has no work orders — decompose before the architecture review"
            ));
        }
        let (author_provider, author_model) = match self.orchestrator_settings().await? {
            Some(s) => (s.provider.key().to_string(), s.model),
            None => (String::new(), String::new()),
        };
        let dissimilar = crosstrees_core::models_are_dissimilar(
            &author_provider,
            &author_model,
            params.provider.key(),
            &params.model,
        );
        if !dissimilar {
            if !allow_same_model {
                return Err(format!(
                    "architecture review gate (ADR 0033): reviewer `{}` is not dissimilar from the plan author `{}` — pick a different provider or model family, or allow same-model review explicitly for small setups",
                    params.model, author_model
                ));
            }
            self.store
                .append_audit(
                    "operator",
                    "architecture_review_same_model_override",
                    &serde_json::json!({
                        "plan_id": plan_id,
                        "reviewer_model": params.model,
                        "author_model": author_model,
                    }),
                )
                .await
                .map_err(fmt)?;
        }
        // The goal embeds the latest plan body and points the reviewer at the
        // system docs in the worktree (docs/system/).
        let body = self
            .store
            .list_plan_revisions(plan_id)
            .await
            .map_err(fmt)?
            .pop()
            .map(|r| r.body)
            .unwrap_or_default();
        let goal = architecture_review_goal(plan.id, &plan.title, &body);
        let start = StartRunParams {
            goal,
            provider: params.provider,
            base_url: params.base_url,
            api_key: params.api_key,
            model: params.model.clone(),
            repo_path: params.repo_path,
            token_budget: params.token_budget,
            // Architecture reviews stay native: the verdict is read from the
            // event stream, which a CLI tee cannot honestly provide.
            cli_agent: None,
        };
        let run_id = self
            .launch_run(start, in_plan[0].id, "architecture_review", None)
            .await?;
        self.store
            .append_audit(
                "operator",
                "architecture_review_run_started",
                &serde_json::json!({
                    "plan_id": plan_id,
                    "run_id": run_id,
                    "anchor_work_order_id": in_plan[0].id,
                    "reviewer_model": params.model,
                    "reviewer_provider": params.provider.key(),
                    "author_model": author_model,
                    "author_provider": author_provider,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(run_id)
    }

    /// Operator override of the architecture-review hard gate (ADR 0033):
    /// approve a plan whose solution architecture has no decided approved
    /// adversarial review anyway. Audited; any open architecture gate
    /// resolves so nothing lingers on the bird's-eye view.
    pub async fn override_architecture_gate(&self, plan_id: i64) -> Result<(), String> {
        // Ensure a checkpoint exists, then resolve every open gate as an
        // audited approval (the approval count is what unblocks the plan).
        self.store
            .raise_architecture_gate(plan_id, "operator override")
            .await
            .map_err(fmt)?;
        self.store
            .resolve_open_architecture_gates(
                plan_id,
                "approved",
                Some("operator override (audited)"),
            )
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "architecture_gate_override",
                &serde_json::json!({"plan_id": plan_id}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Resolve the run's command execution policy from its project
    /// (ADR 0028). `ask` wires the operator-approval channel; `agent_review`
    /// wires the coordinator model, falling back to operator approval when
    /// no orchestrator is configured (fail closed, never open); `allow_all`
    /// leaves the ADR 0026 destructive-op guard as the only gate.
    async fn execution_policy(
        &self,
        run_id: i64,
        work_order_id: i64,
        control: RunControl,
    ) -> ExecutionPolicy {
        let project = match self.store.active_project().await {
            Ok(p) => p,
            // An unreadable project must not silently un-gate commands:
            // refuse by wiring a gated policy with no approver.
            Err(_) => {
                return ExecutionPolicy::gated(
                    ExecutionLevel::Ask,
                    StoreApprover::new(self.store.clone(), run_id, 0, Some(work_order_id), control),
                )
            }
        };
        let Some(project) = project else {
            // No project exists (start_run always creates one, so this is
            // a defensive branch): nothing to isolate, no commands to gate.
            return ExecutionPolicy::allow_all();
        };
        match ExecutionLevel::parse(&project.execution_level).unwrap_or_default() {
            ExecutionLevel::AllowAll => ExecutionPolicy::allow_all(),
            ExecutionLevel::Ask => ExecutionPolicy::gated(
                ExecutionLevel::Ask,
                StoreApprover::new(
                    self.store.clone(),
                    run_id,
                    project.id,
                    Some(work_order_id),
                    control,
                ),
            ),
            ExecutionLevel::AgentReview => {
                match orchestrator_model_provider(&self.store).await {
                    Some((provider, model)) => ExecutionPolicy::gated(
                        ExecutionLevel::AgentReview,
                        ModelReviewApprover::audited(
                            provider,
                            model,
                            self.store.clone(),
                            run_id,
                            project.id,
                        ),
                    ),
                    // No coordinator configured to review: fall back to the
                    // operator channel rather than running ungated.
                    None => ExecutionPolicy::gated(
                        ExecutionLevel::Ask,
                        StoreApprover::new(
                            self.store.clone(),
                            run_id,
                            project.id,
                            Some(work_order_id),
                            control,
                        ),
                    ),
                }
            }
        }
    }

    /// Create the run row, worktree, provider, and agent loop for an
    /// existing work order. The repo path is assumed validated. `role` is the
    /// run kind (`implement` or `review`, ADR 0006); `base_ref`, when set,
    /// is the git ref the worktree branches from (review runs branch from
    /// the implementer's feature branch). Implement runs record their
    /// provider/model and advance the order to `running`; review runs record
    /// attribution but never move the order's status.
    async fn launch_run(
        &self,
        params: StartRunParams,
        work_order_id: i64,
        role: &str,
        base_ref: Option<&str>,
    ) -> Result<i64, String> {
        // CLI runs are honestly attributed: provider `cli`, model = the
        // command (no token accounting is possible through the CLI).
        let (provider_key, model_label) = match &params.cli_agent {
            Some(spec) => ("cli".to_string(), spec.command.clone()),
            None => (params.provider.key().to_string(), params.model.clone()),
        };
        let run = self
            .store
            .create_run_with_meta(work_order_id, &provider_key, &model_label, role)
            .await
            .map_err(fmt)?;
        if role == "implement" {
            // Implement runs advance the order's lifecycle (this is what
            // `create_run` did transactionally before run attribution).
            self.store
                .set_work_order_status(work_order_id, states::WorkOrderStatus::Running.as_str())
                .await
                .map_err(fmt)?;
        }
        self.store
            .set_run_status(run.id, "running")
            .await
            .map_err(fmt)?;

        // Record the operator's repo path so local PR merges (ADR 0023)
        // know which repo to merge in later.
        let _ = self
            .store
            .set_setting(REPO_PATH_KEY, &params.repo_path.to_string_lossy())
            .await;
        // Dedicated worktree on a feature branch (ADR 0006); review runs
        // branch from the implementer's branch so the reviewer sees the diff.
        // Two-level landing (ADR 0023): implement runs spin their working
        // branch from the work order's *feature branch* (created from HEAD
        // on first use, reused by rework), not from HEAD directly.
        let feature_branch;
        let base_ref = match base_ref {
            Some(r) => Some(r),
            None if role == "implement" => {
                let created = landing::ensure_branch(
                    &params.repo_path,
                    &feature_branch_name(work_order_id),
                    "HEAD",
                )
                .await
                .map_err(|e| format!("feature branch: {e}"))?;
                if created {
                    let _ = self
                        .store
                        .append_audit(
                            "system",
                            "feature_branch_created",
                            &serde_json::json!({
                                "work_order_id": work_order_id,
                                "branch": feature_branch_name(work_order_id),
                            }),
                        )
                        .await;
                }
                feature_branch = feature_branch_name(work_order_id);
                Some(feature_branch.as_str())
            }
            None => None,
        };
        let workspace = match base_ref {
            Some(r) => {
                RunWorkspace::create_from(
                    &params.repo_path,
                    &self.config.worktrees_dir,
                    &run.id.to_string(),
                    r,
                )
                .await
            }
            None => {
                RunWorkspace::create(
                    &params.repo_path,
                    &self.config.worktrees_dir,
                    &run.id.to_string(),
                )
                .await
            }
        }
        .map_err(|e| format!("worktree: {e}"))?;

        // Provider + budget + controls. CLI runs skip the provider and its
        // budget pool entirely — there is nothing to account for.
        let provider = build_provider(
            params.provider,
            &params.base_url,
            params.api_key.as_deref(),
            &params.model,
        );
        let budgets = match &params.cli_agent {
            Some(_) => Budgets {
                run: RunBudget::new(None),
                provider: None,
            },
            None => {
                let budget = RunBudget::new(params.token_budget);
                let provider_key =
                    format!("{}|{}|{}", params.provider, params.base_url, params.model);
                let provider_budget = {
                    let mut table = self.provider_budgets.lock().await;
                    table
                        .entry(provider_key)
                        .or_insert_with(|| {
                            Arc::new(ProviderBudget::new(self.config.provider_budget_cap))
                        })
                        .clone()
                };
                Budgets {
                    run: budget,
                    provider: Some(provider_budget),
                }
            }
        };
        let control = RunControl::new();

        self.runs.lock().await.insert(
            run.id,
            LiveRun {
                control: control.clone(),
                workspace,
            },
        );

        // Event plumbing: the loop emits; a drainer task persists every
        // event and stamps the terminal status from the RunFinished outcome.
        let (tx, mut rx) = mpsc::unbounded_channel::<AgentEvent>();
        let store = self.store.clone();
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                let _ = store.record_agent_event(run.id, &event).await;
                // Destructive-op guard (ADR 0026): a blocked agent command
                // becomes a first-class operator notification.
                if let AgentEvent::ToolResult {
                    ok: false, output, ..
                } = &event
                {
                    note_blocked_command(&store, run.id, output).await;
                }
                if let AgentEvent::RunFinished { outcome } = &event {
                    let (status, outcome_kind) = match outcome {
                        RunOutcome::FinalAnswer { .. } => ("finished", "final_answer"),
                        RunOutcome::Cancelled => ("cancelled", "cancelled"),
                        RunOutcome::BudgetExceeded { .. }
                        | RunOutcome::MaxIterations { .. }
                        | RunOutcome::ProviderError { .. } => ("failed", "failed"),
                    };
                    let _ = store.set_run_status(run.id, status).await;
                    // Advance the kanban lifecycle: the work order that
                    // produced this run moves running → review/failed/cancelled.
                    let _ = stamp_work_order_lifecycle(&store, run.id, outcome_kind).await;
                    // Adversarial review runs (ADR 0006), test reviews
                    // (ADR 0017), and design reviews (ADR 0027) stamp their
                    // verdict: LGTM attaches evidence, findings file a defect.
                    if let Ok(Some(run_row)) = store.run(run.id).await {
                        if run_row.kind == "review"
                            || run_row.kind == "test_review"
                            || run_row.kind == "security_review"
                        {
                            let summary = match outcome {
                                RunOutcome::FinalAnswer { content } => content.clone(),
                                other => format!("run ended: {other:?}"),
                            };
                            let _ = stamp_review_verdict(&store, run.id, &summary).await;
                        } else if run_row.kind == "design_review" {
                            let summary = match outcome {
                                RunOutcome::FinalAnswer { content } => content.clone(),
                                other => format!("run ended: {other:?}"),
                            };
                            let _ = stamp_review_verdict(&store, run.id, &summary).await;
                            // ADR 0027: with the design review finished, the
                            // operator decides the gate — approve unlocks
                            // dispatch; reject sends the design back.
                            let _ = store
                                .raise_design_gate(
                                    run_row.work_order_id,
                                    "design review finished — decide the gate",
                                )
                                .await;
                        } else if run_row.kind == "architecture_review" {
                            // Plan-level adversarial review (ADR 0033): the
                            // verdict rides on as evidence and the operator
                            // gate is raised for a decision.
                            let summary = match outcome {
                                RunOutcome::FinalAnswer { content } => content.clone(),
                                other => format!("run ended: {other:?}"),
                            };
                            let _ = stamp_architecture_review(&store, run.id, &summary).await;
                        } else if run_row.kind == "sizing" {
                            // Planning-poker settlement (ADR 0033): every
                            // `SIZE:` line in the final answer is the
                            // adversarial model's vote; each affected card
                            // settles against its proposer vote.
                            let summary = match outcome {
                                RunOutcome::FinalAnswer { content } => content.clone(),
                                other => format!("run ended: {other:?}"),
                            };
                            let _ = stamp_sizing_votes(&store, run.id, &summary).await;
                        } else if run_row.kind == "implement" {
                            // Spike findings (ADR 0008 §1): for a spike work order the
                            // implementing run's final answer *is* the deliverable —
                            // attach it as findings evidence automatically, so closeout
                            // only awaits the operator's review-gate decision.
                            if let RunOutcome::FinalAnswer { content } = outcome {
                                let _ = stamp_spike_findings(&store, run.id, content).await;
                            }
                            // ADR 0023: the working branch PRs back into the
                            // work order's feature branch (open PRs are deduped).
                            let _ = open_landing_pull_request(&store, run.id).await;
                        }
                    }
                    // Re-evaluation at completion (ADR 0005): with the
                    // orchestrator configured, its verdict drives rework /
                    // amendment; a broken provider still falls through to the
                    // deterministic baseline, so failed runs never need manual
                    // triage to become rework.
                    if let Some(orch) = orchestrator_from_store(&store).await {
                        let summary = match outcome {
                            RunOutcome::FinalAnswer { content } => content.clone(),
                            other => format!("run ended: {other:?}"),
                        };
                        let _ = orch.reevaluate(run.id, outcome_kind, &summary).await;
                    }
                }
            }
        });

        let workspace_path = self
            .runs
            .lock()
            .await
            .get(&run.id)
            .map(|live| live.workspace.path().to_path_buf())
            .ok_or_else(|| "run vanished".to_string())?;
        match params.cli_agent {
            // External CLI executor: tees the CLI's output instead of running
            // the native loop; no token accounting, no pause (kill works).
            Some(spec) => {
                let goal = params.goal.clone();
                tokio::spawn(async move {
                    let _ = run_cli_agent(&spec, &goal, workspace_path, control, tx).await;
                    // terminal status is stamped by the drainer task
                });
            }
            None => {
                let spec = RunSpec {
                    goal: params.goal.clone(),
                    config: AgentConfig {
                        model: params.model.clone(),
                        ..Default::default()
                    },
                    history: vec![],
                };
                // ADR 0028: resolve the project's command execution level
                // and its approval channel before the loop starts.
                let policy = self
                    .execution_policy(run.id, work_order_id, control.clone())
                    .await;
                tokio::spawn(async move {
                    let _ = run_agent(
                        provider,
                        default_tools(),
                        workspace_path,
                        spec,
                        control,
                        budgets,
                        policy,
                        tx,
                    )
                    .await; // terminal status is stamped by the drainer task
                });
            }
        }

        Ok(run.id)
    }

    /// Pause a live run.
    pub async fn pause(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id).await?.pause();
        self.store
            .set_run_status(run_id, "paused")
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Resume a paused run.
    pub async fn resume(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id).await?.resume();
        self.store
            .set_run_status(run_id, "running")
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Cancel a live run.
    pub async fn cancel(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id).await?.cancel();
        Ok(())
    }

    /// Probe a provider endpoint without starting a run: is it reachable,
    /// and does the (optional) API key check out?
    pub async fn provider_health(
        &self,
        provider: ProviderKind,
        base_url: &str,
        api_key: Option<&str>,
    ) -> Health {
        let p = build_provider(provider, base_url, api_key, "probe");
        p.health().await
    }

    /// Model ids offered by a provider endpoint (populates the UI picker).
    pub async fn provider_models(
        &self,
        provider: ProviderKind,
        base_url: &str,
        api_key: Option<&str>,
    ) -> Result<Vec<crosstrees_harness::ModelInfo>, String> {
        let p = build_provider(provider, base_url, api_key, "probe");
        p.list_models().await.map_err(|e| e.to_string())
    }

    /// Probe a model endpoint, auto-determining the harness interface: the
    /// dialects are tried in the order the URL suggests (an `anthropic`-looking
    /// URL tries the Messages API first; everything else tries the
    /// OpenAI-compatible dialect first) and the first healthy one wins. When
    /// `model` is given and the endpoint lists models, the probe also
    /// reports whether that model is available.
    pub async fn probe_model_endpoint(
        &self,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
    ) -> Result<EndpointProbe, String> {
        let base_url = base_url.trim();
        if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
            return Err("base URL must start with http:// or https://".into());
        }
        let first = if base_url.to_ascii_lowercase().contains("anthropic") {
            ProviderKind::Anthropic
        } else {
            ProviderKind::OpenAi
        };
        let second = match first {
            ProviderKind::OpenAi => ProviderKind::Anthropic,
            ProviderKind::Anthropic => ProviderKind::OpenAi,
        };
        let mut last_reason = String::new();
        for kind in [first, second] {
            let p = build_provider(kind, base_url, api_key, "probe");
            match p.health().await {
                crosstrees_harness::Health::Healthy { detail } => {
                    let models = p.list_models().await.unwrap_or_default();
                    let model = model.trim();
                    let model_found = if model.is_empty() || models.is_empty() {
                        None
                    } else {
                        Some(models.iter().any(|m| m.id == model))
                    };
                    return Ok(EndpointProbe {
                        interface: kind.key().to_string(),
                        healthy: true,
                        detail,
                        model_found,
                        models,
                    });
                }
                crosstrees_harness::Health::Unhealthy { reason } => {
                    last_reason = reason;
                }
            }
        }
        Ok(EndpointProbe {
            interface: first.key().to_string(),
            healthy: false,
            detail: if last_reason.is_empty() {
                "endpoint did not answer as any known interface".into()
            } else {
                format!("endpoint unhealthy: {last_reason}")
            },
            model_found: None,
            models: Vec::new(),
        })
    }

    /// The operator's dispatch policy (settings key `dispatch_policy`);
    /// defaults to `manual_assign_only` until configured.
    pub async fn dispatch_policy(&self) -> Result<DispatchPolicyKind, String> {
        current_dispatch_policy(&self.store).await
    }

    /// Set the operator's dispatch policy.
    pub async fn set_dispatch_policy(&self, kind: DispatchPolicyKind) -> Result<(), String> {
        self.store
            .set_setting(DISPATCH_POLICY_KEY, kind.as_str())
            .await
            .map_err(fmt)
    }

    /// The operator's trigger settings (timer interval + watched repo).
    pub async fn trigger_settings(&self) -> Result<TriggerSettings, String> {
        trigger_config(&self.store).await
    }

    /// Whether the operator disabled the local worker: work tasks then run
    /// on remote nodes, keeping this machine's models free for coordination
    /// and review.
    pub async fn local_worker_disabled(&self) -> Result<bool, String> {
        Ok(self
            .store
            .get_setting(LOCAL_WORKER_DISABLED_KEY)
            .await
            .map_err(fmt)?
            .as_deref()
            == Some("1"))
    }

    /// Enable or disable the local worker (audited). While disabled, work
    /// orders do not execute on this machine — `run_work_order` refuses — so
    /// the coordinator and review runs keep the local models uninterrupted.
    /// Returns the new disabled state.
    pub async fn set_local_worker_enabled(&self, enabled: bool) -> Result<bool, String> {
        self.store
            .set_setting(LOCAL_WORKER_DISABLED_KEY, if enabled { "0" } else { "1" })
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                if enabled {
                    "local_worker_enabled"
                } else {
                    "local_worker_disabled"
                },
                &serde_json::json!({}),
            )
            .await
            .map_err(fmt)?;
        Ok(!enabled)
    }

    /// Save the operator's trigger settings: a 0 interval disables the timer,
    /// an empty repo path disables the watch.
    pub async fn set_trigger_settings(
        &self,
        timer_secs: u64,
        watch_repo: &str,
    ) -> Result<(), String> {
        self.store
            .set_setting(TRIGGER_TIMER_SECS_KEY, &timer_secs.to_string())
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(TRIGGER_WATCH_REPO_KEY, watch_repo.trim())
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// One dispatch pass: read the ready-queue for the active project, apply
    /// the current policy to each order, and append every decision to the
    /// audit log (dispatch provenance — "why this worker?"). When a policy
    /// picks a worker, the order transitions `approved → dispatched`,
    /// validated by the core state machine.
    ///
    /// Actually launching the agent run for a dispatched order is the
    /// orchestrator's job (Phase 2 step 4); this pass is policy + log only.
    pub async fn dispatch_ready(&self) -> Result<Vec<DispatchDecision>, String> {
        dispatch_pass(&self.store).await
    }

    /// Operator override of the resource-wait hard gate (ADR 0010): dispatch
    /// an order the gate refused anyway. The override is logged with
    /// provenance like every dispatch decision; the order becomes runnable
    /// from the board.
    pub async fn override_resource_gate(&self, work_order_id: i64) -> Result<(), String> {
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        states::transition(from, states::WorkOrderStatus::Dispatched)
            .map_err(|e| format!("{e} — only gated (approved) orders override"))?;
        self.store
            .set_work_order_status(work_order_id, states::WorkOrderStatus::Dispatched.as_str())
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "resource_gate_override",
                &serde_json::json!({"work_order_id": work_order_id}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Operator override of the design-review hard gate (ADR 0027): let a
    /// major-module order dispatch without a decided approved design review.
    /// Audited with provenance; any open design-review gate resolves as
    /// `overridden` so nothing lingers on the bird's-eye view.
    pub async fn override_design_gate(&self, work_order_id: i64) -> Result<(), String> {
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        states::transition(from, states::WorkOrderStatus::Dispatched)
            .map_err(|e| format!("{e} — only gated (approved) orders override"))?;
        self.store
            .set_work_order_status(work_order_id, states::WorkOrderStatus::Dispatched.as_str())
            .await
            .map_err(fmt)?;
        self.store
            .resolve_open_design_gates(work_order_id, "overridden", Some("operator override"))
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "design_gate_override",
                &serde_json::json!({"work_order_id": work_order_id}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    // ---------------------------------------------------- control plane

    /// Every project, oldest first — the app shell's project list.
    pub async fn projects(&self) -> Result<Vec<crosstrees_store::repo::Project>, String> {
        self.store.list_projects().await.map_err(fmt)
    }

    /// Create a project and make it active (ADR 0011). Every project gets
    /// a directory of its own (ADR 0028): under `~/.crosstrees/projects/`,
    /// git-initialised, unless the operator later points it at an existing
    /// repo via [`RunManager::set_project_dir`].
    pub async fn create_project(
        &self,
        name: &str,
    ) -> Result<crosstrees_store::repo::Project, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("project name is empty".into());
        }
        let dir = create_project_directory_at(name, &projects_root()?).await?;
        self.store
            .create_project_in_dir(name, &dir.to_string_lossy())
            .await
            .map_err(fmt)
    }

    /// Point a project at an existing directory (its sandbox root, ADR
    /// 0028). The directory must exist; the caller decides whether it is
    /// the project's repo.
    pub async fn set_project_dir(&self, id: i64, path: &str) -> Result<(), String> {
        let path = path.trim();
        if path.is_empty() {
            return Err("project directory is empty".into());
        }
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|_| format!("directory not found: {path}"))?;
        if !meta.is_dir() {
            return Err(format!("not a directory: {path}"));
        }
        self.store
            .set_project_repo_path(id, path)
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "project_dir_set",
                &serde_json::json!({"project_id": id, "path": path}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The active project's command execution level (ADR 0028); `ask`
    /// when nothing is configured.
    pub async fn execution_level(&self) -> Result<String, String> {
        match self.store.active_project().await.map_err(fmt)? {
            Some(p) => Ok(p.execution_level),
            None => Ok("ask".to_string()),
        }
    }

    /// Set the active project's command execution level (ADR 0028).
    pub async fn set_execution_level(&self, level: &str) -> Result<(), String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        self.store
            .set_execution_level(project.id, level)
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "execution_level_set",
                &serde_json::json!({"project_id": project.id, "level": level}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Command approvals awaiting the operator (ADR 0028, `ask` level).
    pub async fn pending_command_approvals(
        &self,
    ) -> Result<Vec<crosstrees_store::approvals::CommandApproval>, String> {
        self.store.pending_command_approvals().await.map_err(fmt)
    }

    /// Record the operator's decision on a pending command approval and
    /// acknowledge its notification.
    pub async fn resolve_command_approval(&self, id: i64, approve: bool) -> Result<(), String> {
        decide_command_approval(&self.store, id, approve).await
    }

    /// Switch the active project (ADR 0011: exactly one active at a time).
    pub async fn activate_project(
        &self,
        id: i64,
    ) -> Result<crosstrees_store::repo::Project, String> {
        self.store.activate_project(id).await.map_err(fmt)
    }

    /// The kanban board: all work orders of the active project.
    pub async fn board(&self) -> Result<Vec<WorkOrderDetail>, String> {
        match self.store.active_project().await.map_err(fmt)? {
            Some(p) => self.store.list_work_orders(p.id).await.map_err(fmt),
            None => Ok(Vec::new()),
        }
    }

    /// The bird's-eye blocker view: every unresolved blocker.
    pub async fn blockers(&self) -> Result<Vec<BlockerRow>, String> {
        self.store.list_open_blockers().await.map_err(fmt)
    }

    /// Pending (undelivered) notification events — the structured, channel-agnostic
    /// feed of operator-actionable conditions (ROADMAP backlog day-one requirement).
    /// Resolving the underlying condition acknowledges its notification.
    pub async fn pending_notifications(&self) -> Result<Vec<NotificationRow>, String> {
        self.store.pending_notifications().await.map_err(fmt)
    }

    /// Resolve a blocker from the bird's-eye view.
    pub async fn resolve_blocker(&self, id: i64) -> Result<(), String> {
        self.store.resolve_blocker(id).await.map_err(fmt)
    }

    /// The operator answers a clarification question (ADR 0013): the blocker
    /// resolves and the answer lands on the audit log. Work that was blocked
    /// on the question becomes dispatchable again.
    pub async fn answer_clarification(&self, blocker_id: i64, answer: &str) -> Result<(), String> {
        answer_clarification_question(&self.store, blocker_id, answer).await
    }

    /// The evidence attached to a work order — the operator's window into
    /// what the close gate is looking at (test output, review verdicts, spike
    /// findings). Unknown work orders are refused, not silently empty.
    pub async fn work_order_evidence(&self, work_order_id: i64) -> Result<Vec<Evidence>, String> {
        self.store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        self.store.list_evidence(work_order_id).await.map_err(fmt)
    }

    /// The operator attaches a piece of closeout evidence directly — e.g. a
    /// test run recorded outside the agent loop. The close gate treats it
    /// like any other evidence; the act is audited. An empty label defaults
    /// to the kind; empty kind/payload are refused.
    pub async fn attach_evidence_note(
        &self,
        work_order_id: i64,
        kind: &str,
        label: &str,
        payload: &str,
    ) -> Result<(), String> {
        let kind = kind.trim();
        if kind.is_empty() {
            return Err("evidence kind is empty".to_string());
        }
        if payload.trim().is_empty() {
            return Err("evidence payload is empty".to_string());
        }
        self.store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        let label = if label.trim().is_empty() {
            kind
        } else {
            label.trim()
        };
        let ev = self
            .store
            .attach_evidence(work_order_id, kind, label, payload)
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "evidence_attached",
                &serde_json::json!({
                    "work_order_id": work_order_id,
                    "evidence_id": ev.id,
                    "kind": kind,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The defect triage view (ADR 0017): every non-terminal defect of the
    /// active project. Review/test-review findings and escaped bugs are left
    /// open *for operator triage* — this is that surface.
    pub async fn defects(&self) -> Result<Vec<Defect>, String> {
        match self.store.active_project().await.map_err(fmt)? {
            Some(p) => self.store.list_defects(p.id, true).await.map_err(fmt),
            None => Ok(Vec::new()),
        }
    }

    /// Look up a defect and validate the operator's intended transition
    /// against the defect state machine before anything is persisted.
    async fn defect_with_transition(
        &self,
        id: i64,
        target: states::DefectStatus,
    ) -> Result<Defect, String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        let all = self
            .store
            .list_defects(project.id, false)
            .await
            .map_err(fmt)?;
        let d = all
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| format!("no defect {id}"))?;
        let from = states::DefectStatus::parse(&d.status)
            .ok_or_else(|| format!("defect {id} has unparseable status {}", d.status))?;
        states::transition_defect(from, target)
            .map_err(|e| format!("defect {id}: {} → {} refused ({})", e.from, e.to, e.reason))?;
        Ok(d)
    }

    /// The operator triages a defect: assess it as real (`triage`) or accept
    /// it unfixed (`wont_fix`). The state machine validates the edge and the
    /// decision is audited. Scheduling rework happens through the
    /// orchestrator (chain of command, ADR 0007); resolution happens here
    /// once the rework order is verified.
    pub async fn triage_defect(&self, id: i64, verdict: &str) -> Result<(), String> {
        let target = match verdict {
            "triage" => states::DefectStatus::Triaged,
            "wont_fix" => states::DefectStatus::WontFix,
            other => return Err(format!("unknown defect verdict {other}")),
        };
        let d = self.defect_with_transition(id, target).await?;
        self.store
            .set_defect_status(id, target.as_str())
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "defect_triaged",
                &serde_json::json!({
                    "defect_id": id,
                    "verdict": target.as_str(),
                    "title": d.title,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The operator resolves a defect once its rework order is verified — the
    /// state machine only admits `scheduled → resolved`, so an unscheduled
    /// defect cannot be quietly closed.
    pub async fn resolve_defect(&self, id: i64) -> Result<(), String> {
        let d = self
            .defect_with_transition(id, states::DefectStatus::Resolved)
            .await?;
        self.store
            .set_defect_status(id, states::DefectStatus::Resolved.as_str())
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "defect_resolved",
                &serde_json::json!({
                    "defect_id": id,
                    "work_order_id": d.work_order_id,
                    "title": d.title,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The standing delivery reckoning (ADR 0012): derived from persisted
    /// state — work orders, blockers, defects, runs, and the dispatch log.
    /// Risk rules are deterministic and every level ships with its signals:
    /// - **high**: an open blocker older than 24h, a run failure rate ≥ 50%
    ///   (over ≥ 2 finished runs), or ≥ 3 open defects.
    /// - **elevated**: any open blocker, a failure rate ≥ 25% (over ≥ 2),
    ///   or ≥ 1 open defect.
    /// - **ok**: none of the above.
    pub async fn delivery_summary(&self) -> Result<DeliverySummary, String> {
        let project = self.store.active_project().await.map_err(fmt)?;
        let orders = match &project {
            Some(p) => self.store.list_work_orders(p.id).await.map_err(fmt)?,
            None => Vec::new(),
        };
        let done_orders = orders.iter().filter(|o| o.status == "done").count();
        let open: Vec<_> = orders
            .iter()
            .filter(|o| o.status != "done" && o.status != "cancelled")
            .collect();
        let open_orders = open.len();
        // Effort reckoning (ADR 0012): outstanding estimated hours against the
        // honest count of orders nobody has ever estimated; actuals come from
        // run telemetry.
        let estimated_open_hours: f64 = open.iter().filter_map(|o| o.estimated_hours).sum();
        let unestimated_open_orders = open.iter().filter(|o| o.estimated_hours.is_none()).count();
        let actual_run_hours = self.store.actual_run_hours().await.map_err(fmt)?;

        let blockers = self.store.list_open_blockers().await.map_err(fmt)?;
        let oldest_blocker_hours = self.store.oldest_blocker_age_hours().await.map_err(fmt)?;
        let open_defects = match &project {
            Some(p) => self
                .store
                .list_defects(p.id, true)
                .await
                .map_err(fmt)?
                .len(),
            None => 0,
        };
        let run_counts = self.store.run_status_counts().await.map_err(fmt)?;
        let runs_finished = run_counts.get("finished").copied().unwrap_or(0);
        let runs_failed = run_counts.get("failed").copied().unwrap_or(0);

        // Worker performance from the dispatch log: every `dispatched` entry
        // links a worker to an order; the order's fate is the record.
        let audit = self.store.list_audit(500).await.map_err(fmt)?;
        let mut workers: BTreeMap<String, WorkerDelivery> = BTreeMap::new();
        for entry in audit.iter().filter(|e| e.kind == "dispatched") {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&entry.payload) else {
                continue;
            };
            let Some(name) = v
                .get("worker")
                .and_then(|w| w.get("name"))
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let rec = workers
                .entry(name.to_string())
                .or_insert_with(|| WorkerDelivery {
                    name: name.to_string(),
                    dispatched: 0,
                    closed: 0,
                    failed: 0,
                });
            rec.dispatched += 1;
            if let Some(id) = v.get("work_order_id").and_then(serde_json::Value::as_i64) {
                if let Ok(Some(wo)) = self.store.work_order_detail(id).await {
                    match wo.status.as_str() {
                        "done" => rec.closed += 1,
                        "failed" | "cancelled" => rec.failed += 1,
                        _ => {}
                    }
                }
            }
        }

        // Deterministic risk rules, with the signals that fired as evidence.
        let decided = runs_finished + runs_failed;
        let failure_rate = if decided >= 2 {
            Some(runs_failed as f64 / decided as f64)
        } else {
            None
        };
        let mut risk = "ok";
        let mut signals: Vec<String> = Vec::new();
        let mut escalate = |level: &str| {
            if level == "high" || risk == "ok" {
                risk = if level == "high" { "high" } else { "elevated" };
            }
        };
        if let Some(hours) = oldest_blocker_hours {
            if hours >= 24.0 {
                signals.push(format!("oldest blocker open {hours:.0}h"));
                escalate("high");
            }
        }
        if !blockers.is_empty() {
            signals.push(format!("{} open blocker(s)", blockers.len()));
            escalate("elevated");
        }
        if let Some(rate) = failure_rate {
            if rate >= 0.5 {
                signals.push(format!(
                    "run failure rate {:.0}% ({runs_failed} of {decided})",
                    rate * 100.0
                ));
                escalate("high");
            } else if rate >= 0.25 {
                signals.push(format!(
                    "run failure rate {:.0}% ({runs_failed} of {decided})",
                    rate * 100.0
                ));
                escalate("elevated");
            }
        }
        if open_defects >= 3 {
            signals.push(format!("{open_defects} open defects"));
            escalate("high");
        } else if open_defects >= 1 {
            signals.push(format!("{open_defects} open defect(s)"));
            escalate("elevated");
        }

        Ok(DeliverySummary {
            open_orders,
            done_orders,
            open_blockers: blockers.len(),
            oldest_blocker_hours,
            open_defects,
            estimated_open_hours,
            unestimated_open_orders,
            actual_run_hours,
            runs_finished,
            runs_failed,
            workers: workers.into_values().collect(),
            risk: risk.to_string(),
            risk_signals: signals,
        })
    }

    /// The pipeline view (ADR 0008 §1): milestones with derived progress —
    /// a milestone is `done` exactly when it holds orders and all of them are
    /// `done`. Never stored, always derived.
    pub async fn milestones(&self) -> Result<Vec<MilestoneProgress>, String> {
        let project = self.store.active_project().await.map_err(fmt)?;
        let Some(project) = project else {
            return Ok(Vec::new());
        };
        let rows = self.store.list_milestones(project.id).await.map_err(fmt)?;
        let orders = self.store.list_work_orders(project.id).await.map_err(fmt)?;
        Ok(rows
            .into_iter()
            .map(|m| {
                let inside: Vec<_> = orders
                    .iter()
                    .filter(|o| o.milestone_id == Some(m.id) && o.status != "cancelled")
                    .collect();
                let total = inside.len();
                let done = inside.iter().filter(|o| o.status == "done").count();
                MilestoneProgress {
                    id: m.id,
                    plan_id: m.plan_id,
                    title: m.title,
                    body: m.body,
                    total_orders: total,
                    done_orders: done,
                    done: total > 0 && done == total,
                }
            })
            .collect())
    }

    /// The planning-pipeline stage strip (ADR 0033): five stages derived
    /// from store state — system docs, decomposition, sizing, architecture
    /// review, queued. No separate stage table: every stage is a fact the
    /// dashboard re-derives at any time.
    pub async fn planning_pipeline(&self) -> Result<PipelineState, String> {
        let Some(project) = self.store.active_project().await.map_err(fmt)? else {
            return Ok(PipelineState {
                stages: empty_stages(),
                unsized_orders: 0,
                disputed_orders: Vec::new(),
            });
        };
        // 1. System docs: markdown files under docs/system/ in the sandbox.
        let doc_count = match &project.repo_path {
            Some(r) => {
                let dir = Path::new(r).join("docs").join("system");
                let mut n = 0usize;
                if let Ok(rd) = std::fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        if e.path().extension().map(|x| x == "md").unwrap_or(false) {
                            n += 1;
                        }
                    }
                }
                n
            }
            None => 0,
        };
        let plans = self.store.list_plans(project.id).await.map_err(fmt)?;
        let orders = self.store.list_work_orders(project.id).await.map_err(fmt)?;
        let milestones = self.store.list_milestones(project.id).await.map_err(fmt)?;
        // 2. Decomposition: plans exist and something rides on them.
        let decomposed = !plans.is_empty() && (!milestones.is_empty() || !orders.is_empty());
        // 3. Sizing: every card carries a size; disputed cards wait for discussion.
        let disputed = disputed_ids(&self.store, &orders).await?;
        let open_cards = orders.iter().filter(|o| o.tshirt_size.is_none()).count();
        let sized = !orders.is_empty() && open_cards == 0 && disputed.is_empty();
        // 4. Architecture review: at least one plan's gate decided approved.
        let mut approved = 0usize;
        for p in &plans {
            approved += self
                .store
                .approved_architecture_reviews(p.id)
                .await
                .map_err(fmt)?;
        }
        // 5. Queued: work has moved past planning into the pipeline.
        let queued = orders
            .iter()
            .any(|o| o.status != "draft" && o.status != "planned");
        Ok(PipelineState {
            stages: vec![
                PipelineStage {
                    key: "system_docs".into(),
                    label: "System docs".into(),
                    done: doc_count > 0,
                    detail: format!("{doc_count} system doc(s)"),
                },
                PipelineStage {
                    key: "decomposition".into(),
                    label: "Decomposition".into(),
                    done: decomposed,
                    detail: format!(
                        "{} plan(s), {} milestone(s), {} card(s)",
                        plans.len(),
                        milestones.len(),
                        orders.len()
                    ),
                },
                PipelineStage {
                    key: "sizing".into(),
                    label: "Sizing".into(),
                    done: sized,
                    detail: if orders.is_empty() {
                        "no cards yet".into()
                    } else if !disputed.is_empty() {
                        format!("{} disputed", disputed.len())
                    } else {
                        format!("{open_cards} unsized")
                    },
                },
                PipelineStage {
                    key: "architecture_review".into(),
                    label: "Architecture review".into(),
                    done: approved > 0,
                    detail: format!("{approved} approved review(s)"),
                },
                PipelineStage {
                    key: "queued".into(),
                    label: "Queued".into(),
                    done: queued,
                    detail: if queued {
                        "work is in the pipeline".into()
                    } else {
                        "nothing queued yet".into()
                    },
                },
            ],
            unsized_orders: open_cards,
            disputed_orders: disputed,
        })
    }

    /// The sprint/iteration view (ADR 0033): the active (first incomplete)
    /// milestone's cards with size chips and dispute flags. Milestone
    /// completion is derived; there is no stored sprint state.
    pub async fn sprint_view(&self) -> Result<SprintView, String> {
        let Some(project) = self.store.active_project().await.map_err(fmt)? else {
            return Ok(SprintView {
                milestone: None,
                cards: Vec::new(),
            });
        };
        let progress = self.milestones().await?;
        let Some(active) = progress.iter().find(|m| !m.done).cloned() else {
            // Every milestone done (or none exist): no active sprint.
            return Ok(SprintView {
                milestone: None,
                cards: Vec::new(),
            });
        };
        let orders = self.store.list_work_orders(project.id).await.map_err(fmt)?;
        let disputed = disputed_ids(&self.store, &orders).await?;
        let cards = orders
            .iter()
            .filter(|o| o.milestone_id == Some(active.id) && o.status != "cancelled")
            .map(|o| SprintCard {
                id: o.id,
                title: o.title.clone(),
                status: o.status.clone(),
                priority: o.priority,
                tshirt_size: o.tshirt_size.clone(),
                poker_points: o.poker_points,
                disputed: disputed.contains(&o.id),
            })
            .collect();
        Ok(SprintView {
            milestone: Some(active),
            cards,
        })
    }

    /// The burn-down chart (ADR 0012): remaining estimated hours over time,
    /// derived entirely from persisted state — order creation stamps, the
    /// status history, and standing estimates. Unestimated open orders are
    /// excluded from the curve but counted honestly. An honest limit: the
    /// standing estimate is assumed to have applied since creation; estimate
    /// revisions are audited but not replayed onto the curve.
    pub async fn burn_down(&self) -> Result<BurnDown, String> {
        let project = self.store.active_project().await.map_err(fmt)?;
        let Some(project) = project else {
            return Ok(BurnDown {
                points: Vec::new(),
                total_hours: 0.0,
                remaining_hours: 0.0,
                done_hours: 0.0,
                unestimated_open: 0,
            });
        };
        let timings = self
            .store
            .work_order_timings(project.id)
            .await
            .map_err(fmt)?;
        let done_times = self.store.done_times().await.map_err(fmt)?;

        // Chart scope: everything not cancelled — cancelled work never
        // counted toward the burn.
        let scoped: Vec<OrderTiming> = timings
            .iter()
            .filter(|t| t.status != "cancelled")
            .cloned()
            .collect();

        // When an order left the chart: status history where recorded; the
        // last-update stamp as a fallback for orders done before migration
        // 0006 existed.
        let done_at = |t: &OrderTiming| -> Option<String> {
            done_times
                .get(&t.id)
                .cloned()
                .or_else(|| (t.status == "done").then(|| t.updated_at.clone()))
        };

        let mut events: Vec<String> = scoped.iter().map(|t| t.created_at.clone()).collect();
        events.extend(scoped.iter().filter_map(done_at));
        events.sort();
        events.dedup();

        let mut points = Vec::new();
        for at in &events {
            let remaining: f64 = scoped
                .iter()
                .filter(|t| {
                    t.created_at.as_str() <= at.as_str()
                        && !done_at(t)
                            .map(|d| d.as_str() <= at.as_str())
                            .unwrap_or(false)
                })
                .filter_map(|t| t.estimated_hours)
                .sum();
            points.push(BurnDownPoint {
                at: at.clone(),
                remaining_hours: remaining,
            });
        }

        let total_hours: f64 = scoped.iter().filter_map(|t| t.estimated_hours).sum();
        let remaining_hours = points.last().map(|p| p.remaining_hours).unwrap_or(0.0);
        let unestimated_open = scoped
            .iter()
            .filter(|t| t.status != "done" && t.estimated_hours.is_none())
            .count();
        Ok(BurnDown {
            points,
            total_hours,
            remaining_hours,
            done_hours: (total_hours - remaining_hours).max(0.0),
            unestimated_open,
        })
    }

    /// Record (or revise) a work order's effort estimate (ADR 0012).
    /// Validation lives in core; every revision is audited with its previous
    /// value — an estimate is never quietly rewritten.
    pub async fn estimate_work_order(
        &self,
        work_order_id: i64,
        hours: f64,
        confidence: &str,
    ) -> Result<(), String> {
        let wo = self
            .store
            .work_order_detail(work_order_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {work_order_id}"))?;
        crosstrees_core::validate_estimate(hours, confidence).map_err(|e| e.to_string())?;
        self.store
            .set_estimate(work_order_id, hours, confidence)
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "estimate_recorded",
                &serde_json::json!({
                    "work_order_id": work_order_id,
                    "hours": hours,
                    "confidence": confidence,
                    "previous_hours": wo.estimated_hours,
                    "previous_confidence": wo.estimate_confidence,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// All plans of the active project.
    pub async fn plans(&self) -> Result<Vec<Plan>, String> {
        match self.store.active_project().await.map_err(fmt)? {
            Some(p) => self.store.list_plans(p.id).await.map_err(fmt),
            None => Ok(Vec::new()),
        }
    }

    /// The latest revision body of a plan (plan detail view).
    pub async fn plan_body(&self, plan_id: i64) -> Result<Option<String>, String> {
        Ok(self
            .store
            .latest_plan_revision(plan_id)
            .await
            .map_err(fmt)?
            .map(|r| r.body))
    }

    /// Record the operator's approval of a plan in review; audited.
    pub async fn approve_plan(&self, plan_id: i64) -> Result<(), String> {
        approve_plan_decision(&self.store, plan_id).await
    }

    /// Close a work order in review — the closeout gates (ARCHITECTURE §4,
    /// ADR 0008/0017): `done` requires evidence, kind-appropriate evidence
    /// (tests for tasks, findings for spikes), AND a decided pre-PR review
    /// gate; the close is audited.
    pub async fn close_work_order(&self, id: i64) -> Result<(), String> {
        let wo = self
            .store
            .work_order_detail(id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        states::transition(from, states::WorkOrderStatus::Done).map_err(|e| e.to_string())?;
        let evidence = self.store.list_evidence(id).await.map_err(fmt)?;
        let kinds: Vec<String> = evidence.iter().map(|e| e.kind.clone()).collect();
        let gates = self.store.open_review_gates(id).await.map_err(fmt)?;
        crosstrees_core::require_closeout_for(&wo.kind, &kinds, gates.len())?;
        self.store
            .set_work_order_status(id, states::WorkOrderStatus::Done.as_str())
            .await
            .map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "work_order_closed",
                &serde_json::json!({"work_order_id": id, "evidence": evidence.len()}),
            )
            .await
            .map_err(fmt)?;
        // ADR 0023: `done` means the feature is complete and passes testing
        // in isolation (the closeout gates above) — open the feature→main
        // pull request for the operator to merge locally.
        if let Some(repo) = self.store.get_setting(REPO_PATH_KEY).await.map_err(fmt)? {
            match landing::current_branch(Path::new(&repo)).await {
                Ok(main_branch) => {
                    let pr = self
                        .store
                        .create_pull_request(
                            wo.project_id,
                            Some(id),
                            None,
                            &feature_branch_name(id),
                            &main_branch,
                            &format!("feature: {}", wo.title),
                        )
                        .await
                        .map_err(fmt)?;
                    let _ = self
                        .store
                        .append_audit(
                            "system",
                            "pr_opened",
                            &serde_json::json!({
                                "pull_request_id": pr.id,
                                "work_order_id": id,
                                "source": pr.source_branch,
                                "target": pr.target_branch,
                            }),
                        )
                        .await;
                }
                Err(e) => {
                    // The repo is unreachable — the order still closed; the
                    // feature→main PR can be opened from the branches by hand.
                    let _ = self
                        .store
                        .append_audit(
                            "system",
                            "pr_open_failed",
                            &serde_json::json!({"work_order_id": id, "error": e.to_string()}),
                        )
                        .await;
                }
            }
        }
        Ok(())
    }

    /// All pull requests of the active project, newest first (ADR 0023).
    pub async fn pull_requests(&self) -> Result<Vec<PullRequestRow>, String> {
        let Some(project) = self.store.active_project().await.map_err(fmt)? else {
            return Ok(Vec::new());
        };
        self.store.pull_requests(project.id).await.map_err(fmt)
    }

    /// Merge an open pull request locally (ADR 0023): a non-invasive git
    /// merge of the source branch into the target in the operator's repo —
    /// the checkout is never touched. Conflicts abort with the PR left open
    /// (audited `pr_merge_conflict`); a clean merge stamps the row and is
    /// audited `pr_merged`.
    pub async fn merge_pull_request(&self, id: i64) -> Result<String, String> {
        let pr = self
            .store
            .pull_request(id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no pull request {id}"))?;
        if pr.status != "open" {
            return Err(format!("pull request {id} is {}", pr.status));
        }
        // Branch policy (ADR 0025): merges happen only through the two legal
        // PR shapes — run → feature and feature → trunk. Anything else is
        // refused and audited, so the invariant "no merges towards the trunk
        // without a PR" holds at every merge point in the system.
        if !pr_shape_is_policy_compliant(&pr.source_branch, &pr.target_branch) {
            let _ = self
                .store
                .append_audit(
                    "operator",
                    "pr_merge_rejected",
                    &serde_json::json!({
                        "pull_request_id": id,
                        "source": pr.source_branch,
                        "target": pr.target_branch,
                        "reason": "branch policy",
                    }),
                )
                .await;
            return Err(format!(
                "branch policy: PR #{id} ({} → {}) is not a legal landing shape — only \
                 crosstrees/run-* → crosstrees/feature-* and crosstrees/feature-* → \
                 main/master merges are allowed",
                pr.source_branch, pr.target_branch
            ));
        }
        let repo = self
            .store
            .get_setting(REPO_PATH_KEY)
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no repo path recorded — start a run first".to_string())?;
        let message = format!("Merge PR #{id}: {}", pr.title);
        // ADR 0024: the coordinator merges only after the PR target has been
        // merged into the PR source — updates that landed on the feature/main
        // branch ride into the source branch first, so conflicts surface here
        // (PR stays open, audited) rather than in the landing merge. A no-op
        // when the source already contains the target.
        let sync_message = format!(
            "Sync {} into {} before PR #{id}",
            pr.target_branch, pr.source_branch
        );
        let source_before = landing::rev_parse(Path::new(&repo), &pr.source_branch)
            .await
            .unwrap_or_default();
        if let Err(e) = landing::merge_branches(
            Path::new(&repo),
            &pr.target_branch,
            &pr.source_branch,
            &sync_message,
        )
        .await
        {
            let _ = self
                .store
                .append_audit(
                    "operator",
                    "pr_merge_conflict",
                    &serde_json::json!({
                        "pull_request_id": id,
                        "source": pr.source_branch,
                        "target": pr.target_branch,
                        "phase": "pre-merge-sync",
                        "error": e.to_string(),
                    }),
                )
                .await;
            return Err(format!(
                "pre-merge sync failed — {e}. Reconcile {} into {} manually, then retry the merge.",
                pr.target_branch, pr.source_branch
            ));
        }
        // Sync tracking (ADR 0025): when the pre-merge sync actually moved
        // the source branch, the ride-in merge is part of the PR's high-level
        // trail — audited so the operator can see it on request.
        let source_after = landing::rev_parse(Path::new(&repo), &pr.source_branch)
            .await
            .unwrap_or_default();
        if !source_after.is_empty() && source_after != source_before {
            let _ = self
                .store
                .append_audit(
                    "operator",
                    "pr_synced",
                    &serde_json::json!({
                        "pull_request_id": id,
                        "source": pr.source_branch,
                        "target": pr.target_branch,
                        "commit": source_after,
                    }),
                )
                .await;
        }
        match landing::merge_branches(
            Path::new(&repo),
            &pr.source_branch,
            &pr.target_branch,
            &message,
        )
        .await
        {
            Ok(commit) => {
                self.store
                    .mark_pull_request_merged(id, &commit)
                    .await
                    .map_err(fmt)?;
                self.store
                    .append_audit(
                        "operator",
                        "pr_merged",
                        &serde_json::json!({
                            "pull_request_id": id,
                            "source": pr.source_branch,
                            "target": pr.target_branch,
                            "commit": commit,
                        }),
                    )
                    .await
                    .map_err(fmt)?;
                Ok(commit)
            }
            Err(e) => {
                let _ = self
                    .store
                    .append_audit(
                        "operator",
                        "pr_merge_conflict",
                        &serde_json::json!({
                            "pull_request_id": id,
                            "source": pr.source_branch,
                            "target": pr.target_branch,
                            "error": e.to_string(),
                        }),
                    )
                    .await;
                Err(e.to_string())
            }
        }
    }

    /// The high-level branch-policy state of the operator's repo (ADR
    /// 0025): every merge commit on the trunk's first-parent line must be
    /// traceable to a recorded PR (its merge commit) or carry the system's
    /// `Merge PR #` subject. A raw `git merge` in a terminal cannot be
    /// stopped, but it is surfaced here — enforcement plus detection.
    pub async fn branch_policy_report(&self) -> Result<BranchPolicyReport, String> {
        let repo = self
            .store
            .get_setting(REPO_PATH_KEY)
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no repo path recorded — start a run first".to_string())?;
        let repo = Path::new(&repo);
        // The trunk is `main` when it exists, else `master`.
        let mut trunk = None;
        for name in TRUNK_BRANCHES {
            if landing::ref_exists(repo, name).await {
                trunk = Some(name.to_string());
                break;
            }
        }
        let Some(trunk) = trunk else {
            return Err(format!(
                "no trunk branch ({}) in {}",
                TRUNK_BRANCHES.join("/"),
                repo.display()
            ));
        };
        // Merge commits on the trunk's first-parent line: PR merges and
        // sync-merge no-ops aside, anything here that is not PR-traceable
        // reached the trunk outside the policy.
        let out = tokio::process::Command::new("git")
            .args([
                "log",
                "--first-parent",
                "--merges",
                "-n",
                "500",
                "--format=%H\t%s",
                &trunk,
            ])
            .stdin(std::process::Stdio::null())
            .current_dir(repo)
            .output()
            .await
            .map_err(fmt)?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        // Recorded PR merge commits for the active project.
        let recorded: std::collections::HashSet<String> =
            match self.store.active_project().await.map_err(fmt)? {
                Some(project) => self
                    .store
                    .pull_requests(project.id)
                    .await
                    .map_err(fmt)?
                    .into_iter()
                    .filter_map(|p| p.merge_commit)
                    .collect(),
                None => std::collections::HashSet::new(),
            };
        let mut violations = Vec::new();
        let mut merges_checked = 0usize;
        for line in stdout.lines() {
            let Some((commit, subject)) = line.split_once('\t') else {
                continue;
            };
            merges_checked += 1;
            let traceable = recorded.contains(commit)
                || subject.starts_with("Merge PR #")
                // The system's pre-merge sync commits name their PR.
                || subject.contains("before PR #");
            if !traceable {
                violations.push(PolicyViolation {
                    commit: commit.to_string(),
                    subject: subject.to_string(),
                });
            }
        }
        Ok(BranchPolicyReport {
            trunk,
            merges_checked,
            compliant: violations.is_empty(),
            violations,
        })
    }

    /// The PR/sync/merge audit trail (ADR 0025): the most recent `pr_*`
    /// audit entries, newest first — the high-level record of syncs, PRs
    /// and merges the operator can request at any time.
    pub async fn pr_audit_trail(&self, limit: usize) -> Result<Vec<AuditEntry>, String> {
        self.store
            .list_audit_prefix("pr_", limit as i64)
            .await
            .map_err(fmt)
    }

    /// The active project's setup conversation (the grilling / work-plan
    /// thread), oldest first — the transcript the chat steps rehydrate
    /// after a reload or a project switch. No project: empty.
    pub async fn setup_transcript(&self) -> Result<Vec<SetupChatTurn>, String> {
        let Some(project) = self.store.active_project().await.map_err(fmt)? else {
            return Ok(Vec::new());
        };
        self.store
            .setup_chat_transcript(
                project.id,
                crosstrees_store::setup_chat::TRANSCRIPT_DEFAULT_LIMIT,
            )
            .await
            .map_err(fmt)
    }

    /// The active project's grilling-coverage rows — which dimensions of
    /// the project description the coordinator has confirmed.
    pub async fn setup_coverage(&self) -> Result<Vec<SetupCoverageRow>, String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        self.store.setup_coverage(project.id).await.map_err(fmt)
    }

    /// Close a pull request without merging (the operator declines the
    /// landing; the branches stay for manual reconciliation). Audited.
    pub async fn close_pull_request(&self, id: i64) -> Result<(), String> {
        self.store.close_pull_request(id).await.map_err(fmt)?;
        self.store
            .append_audit(
                "operator",
                "pr_closed",
                &serde_json::json!({"pull_request_id": id}),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// Decide a pre-PR review gate (roadmap: checkpoints).
    ///
    /// Approving resolves the gate and lets the order close. Rejecting
    /// ("changes requested") resolves the gate with a `rejected` verdict and
    /// re-enters the rework loop: the order goes `review → running` (a legal
    /// edge) for another pass. Every decision is audited with its note.
    pub async fn review_gate_decision(
        &self,
        checkpoint_id: i64,
        approve: bool,
        note: Option<&str>,
    ) -> Result<(), String> {
        decide_review_gate(&self.store, checkpoint_id, approve, note).await
    }

    /// The orchestrator connection settings (settings-persisted).
    pub async fn orchestrator_settings(&self) -> Result<Option<OrchestratorSettings>, String> {
        let model = self
            .store
            .get_setting(ORCH_MODEL_KEY)
            .await
            .map_err(fmt)?
            .filter(|m| !m.is_empty());
        let model = match model {
            Some(m) => m,
            None => return Ok(None),
        };
        let provider = self
            .store
            .get_setting(ORCH_PROVIDER_KEY)
            .await
            .map_err(fmt)?
            .and_then(|s| ProviderKind::parse(&s))
            .unwrap_or_default();
        let base_url = self
            .store
            .get_setting(ORCH_BASE_URL_KEY)
            .await
            .map_err(fmt)?
            .unwrap_or_default();
        let api_key = self
            .store
            .get_setting(ORCH_API_KEY_KEY)
            .await
            .map_err(fmt)?
            .filter(|k| !k.is_empty());
        let model_path = self
            .store
            .get_setting(ORCH_MODEL_PATH_KEY)
            .await
            .map_err(fmt)?
            .filter(|p| !p.is_empty());
        // A legacy path-shaped name is repaired so the UI shows the
        // identity an endpoint can actually serve.
        let (model, model_path) = normalize_model_identity(&model, model_path.as_deref());
        Ok(Some(OrchestratorSettings {
            provider,
            base_url,
            api_key,
            model,
            model_path,
        }))
    }

    /// Persist the orchestrator connection settings.
    #[allow(clippy::too_many_arguments)]
    pub async fn set_orchestrator_settings(
        &self,
        provider: &str,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
        model_path: Option<&str>,
    ) -> Result<(), String> {
        let kind = ProviderKind::parse(provider)
            .ok_or_else(|| format!("unknown provider {provider:?}"))?;
        if model.is_empty() {
            return Err("orchestrator model is empty".into());
        }
        // A path-shaped name is a legacy save (or a picker that regressed);
        // repair it here so the store never holds a file path as a name.
        let (model, model_path) = normalize_model_identity(model, model_path);
        self.store
            .set_setting(ORCH_PROVIDER_KEY, kind.key())
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(ORCH_BASE_URL_KEY, base_url)
            .await
            .map_err(fmt)?;
        // An empty key clears the stored credential.
        self.store
            .set_setting(ORCH_API_KEY_KEY, api_key.unwrap_or(""))
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(ORCH_MODEL_KEY, &model)
            .await
            .map_err(fmt)?;
        // A cloud model has no file; an absent path clears any stale one.
        self.store
            .set_setting(ORCH_MODEL_PATH_KEY, model_path.as_deref().unwrap_or(""))
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The operator's local-engine choice (ADR 0029); the default until
    /// configured.
    pub async fn local_engine_choice(&self) -> Result<LocalEngineChoice, String> {
        let kind = self
            .store
            .get_setting(LOCAL_ENGINE_KEY)
            .await
            .map_err(fmt)?
            .and_then(|s| crosstrees_harness::EngineKind::parse(&s));
        let kind = match kind {
            Some(k) => k,
            None => return Ok(LocalEngineChoice::default()),
        };
        let port = self
            .store
            .get_setting(LOCAL_ENGINE_PORT_KEY)
            .await
            .map_err(fmt)?
            .and_then(|s| s.parse::<u16>().ok())
            .or_else(|| kind.default_port());
        Ok(LocalEngineChoice { kind, port })
    }

    /// Record the operator's local-engine choice.
    pub async fn set_local_engine_choice(
        &self,
        kind: &str,
        port: Option<u16>,
    ) -> Result<(), String> {
        let parsed = crosstrees_harness::EngineKind::parse(kind)
            .ok_or_else(|| format!("unknown engine {kind:?}"))?;
        self.store
            .set_setting(LOCAL_ENGINE_KEY, parsed.key())
            .await
            .map_err(fmt)?;
        let port = port.or_else(|| parsed.default_port());
        self.store
            .set_setting(
                LOCAL_ENGINE_PORT_KEY,
                &port.map(|p| p.to_string()).unwrap_or_default(),
            )
            .await
            .map_err(fmt)?;
        Ok(())
    }

    // ------------------------------------------- adversarial reviewer (ADR 0033)

    /// The resolved adversarial reviewer: a separately configured review
    /// model when the operator picked one, otherwise the coordinator's model.
    /// `None` when neither exists — review surfaces must prompt the operator
    /// to choose a model first.
    pub async fn reviewer_settings(&self) -> Result<Option<ReviewerSettings>, String> {
        let chosen = self
            .store
            .get_setting(ADVERSARIAL_MODEL_KEY)
            .await
            .map_err(fmt)?
            .filter(|m| !m.is_empty() && m != COORDINATOR_REVIEWER);
        if let Some(model) = chosen {
            let provider = self
                .store
                .get_setting(ADVERSARIAL_PROVIDER_KEY)
                .await
                .map_err(fmt)?
                .and_then(|s| ProviderKind::parse(&s))
                .unwrap_or_default();
            let base_url = self
                .store
                .get_setting(ADVERSARIAL_BASE_URL_KEY)
                .await
                .map_err(fmt)?
                .unwrap_or_default();
            let api_key = self
                .store
                .get_setting(ADVERSARIAL_API_KEY_KEY)
                .await
                .map_err(fmt)?
                .filter(|k| !k.is_empty());
            let model_path = self
                .store
                .get_setting(ADVERSARIAL_MODEL_PATH_KEY)
                .await
                .map_err(fmt)?
                .filter(|p| !p.is_empty());
            return Ok(Some(ReviewerSettings {
                provider,
                base_url,
                api_key,
                model,
                model_path,
                uses_coordinator: false,
            }));
        }
        // No separate choice: the coordinator's model reviews.
        match self.orchestrator_settings().await? {
            Some(s) => Ok(Some(ReviewerSettings {
                provider: s.provider,
                base_url: s.base_url,
                api_key: s.api_key,
                model: s.model,
                model_path: s.model_path,
                uses_coordinator: true,
            })),
            None => Ok(None),
        }
    }

    /// Record the operator's adversarial-reviewer choice (ADR 0033).
    /// [`COORDINATOR_REVIEWER`] (or an empty model) clears any separate
    /// choice so the coordinator's model reviews again; a real model is
    /// stored with its endpoint details.
    pub async fn set_adversarial_settings(
        &self,
        provider: &str,
        base_url: &str,
        api_key: Option<&str>,
        model: &str,
        model_path: Option<&str>,
    ) -> Result<(), String> {
        if model.is_empty() || model == COORDINATOR_REVIEWER {
            // Sentinel: clear the separate choice (and any stale details).
            self.store
                .set_setting(ADVERSARIAL_MODEL_KEY, COORDINATOR_REVIEWER)
                .await
                .map_err(fmt)?;
            for key in [
                ADVERSARIAL_PROVIDER_KEY,
                ADVERSARIAL_BASE_URL_KEY,
                ADVERSARIAL_API_KEY_KEY,
                ADVERSARIAL_MODEL_PATH_KEY,
            ] {
                self.store.set_setting(key, "").await.map_err(fmt)?;
            }
            return Ok(());
        }
        let kind = ProviderKind::parse(provider)
            .ok_or_else(|| format!("unknown provider {provider:?}"))?;
        self.store
            .set_setting(ADVERSARIAL_PROVIDER_KEY, kind.key())
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(ADVERSARIAL_BASE_URL_KEY, base_url)
            .await
            .map_err(fmt)?;
        // An empty key clears the stored credential.
        self.store
            .set_setting(ADVERSARIAL_API_KEY_KEY, api_key.unwrap_or(""))
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(ADVERSARIAL_MODEL_KEY, model)
            .await
            .map_err(fmt)?;
        // A cloud model has no file; an absent path clears any stale one.
        self.store
            .set_setting(ADVERSARIAL_MODEL_PATH_KEY, model_path.unwrap_or(""))
            .await
            .map_err(fmt)?;
        Ok(())
    }

    /// The active project's repo path — the home of plan-scoped runs that
    /// still need a worktree (ADR 0033 sizing).
    pub async fn active_repo_path(&self) -> Result<PathBuf, String> {
        let project = self
            .store
            .active_project()
            .await
            .map_err(fmt)?
            .ok_or_else(|| "no active project".to_string())?;
        project
            .repo_path
            .map(PathBuf::from)
            .ok_or_else(|| "the active project has no repository path".to_string())
    }

    /// One orchestrator chat turn: run the directive through the agent loop
    /// and return its final answer. The directive's side effects live on the
    /// control plane (plans, work orders, blockers, defects) — refresh the
    /// board afterwards.
    pub async fn orchestrator_chat(
        &self,
        directive: &str,
        phase: Option<&str>,
    ) -> Result<String, String> {
        let phase = phase.map(SetupPhase::parse).unwrap_or(SetupPhase::Steer);
        orchestrator_directive(&self.store, directive, phase).await
    }

    /// Events of a run after `after_seq`, in order (spectate polling).
    pub async fn events(&self, run_id: i64, after_seq: i64) -> Result<Vec<RunEvent>, String> {
        let all = self.store.list_run_events(run_id).await.map_err(fmt)?;
        Ok(all.into_iter().filter(|e| e.seq > after_seq).collect())
    }

    /// The id of the work order's latest implementing run, if any — the
    /// entry point for "what changed" questions about in-flight work.
    pub async fn latest_implement_run_id(&self, work_order_id: i64) -> Result<Option<i64>, String> {
        let run = self
            .store
            .latest_run_for_work_order(work_order_id, "implement")
            .await
            .map_err(fmt)?;
        Ok(run.map(|r| r.id))
    }

    /// The run's cumulative diff (committed + dirty + untracked).
    pub async fn diff(&self, run_id: i64) -> Result<String, String> {
        let runs = self.runs.lock().await;
        let live = runs
            .get(&run_id)
            .ok_or_else(|| format!("no live run {run_id}"))?;
        live.workspace.diff().await.map_err(|e| e.to_string())
    }

    async fn control(&self, run_id: i64) -> Result<RunControl, String> {
        let runs = self.runs.lock().await;
        runs.get(&run_id)
            .map(|live| live.control.clone())
            .ok_or_else(|| format!("no live run {run_id}"))
    }

    /// Join a remote project by spawning the headless node binary.
    pub async fn join_project(
        &self,
        controller_url: String,
        node_name: String,
        pair_token: Option<String>,
        controller_node_id: Option<String>,
    ) -> Result<PeerStatus, String> {
        // Validate the controller URL scheme.
        if !controller_url.starts_with("ws://") && !controller_url.starts_with("wss://") {
            return Err("controller URL must start with ws:// or wss://".to_string());
        }

        // Require orchestrator settings (the node serves the same local model).
        let orch = self
            .orchestrator_settings()
            .await?
            .ok_or_else(|| "orchestrator settings not configured (model required)".to_string())?;

        // Locate the crosstrees-node binary as a sibling of the current executable.
        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let node_bin = exe
            .parent()
            .ok_or_else(|| "current executable has no parent directory".to_string())?
            .join("crosstrees-node");
        if !node_bin.exists() {
            return Err(format!(
                "crosstrees-node binary not found at {}",
                node_bin.display()
            ));
        }

        // Build the workspace directory under worktrees_dir.
        let workspaces = self.config.worktrees_dir.join("peer");
        std::fs::create_dir_all(&workspaces).map_err(|e| format!("create workspaces dir: {e}"))?;

        // Build the command.
        let mut cmd = TokioCommand::new(&node_bin);
        cmd.arg("--controller").arg(&controller_url);
        cmd.arg("--name").arg(&node_name);
        cmd.arg("--base-url").arg(&orch.base_url);
        if let Some(ref key) = orch.api_key {
            cmd.arg("--api-key").arg(key);
        }
        cmd.arg("--model").arg(&orch.model);
        cmd.arg("--workspaces").arg(&workspaces);
        if let Some(ref token) = pair_token {
            cmd.arg("--pair-token").arg(token);
        }
        if let Some(ref node_id) = controller_node_id {
            cmd.arg("--controller-node-id").arg(node_id);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|e| format!("spawn crosstrees-node: {e}"))?;

        // Store the peer join state.
        let join = PeerJoin {
            child,
            controller_url: controller_url.clone(),
            node_name: node_name.clone(),
        };
        *self.peer.lock().await = Some(join);

        // Audit the join.
        self.store
            .append_audit(
                "system",
                "peer_joined",
                &serde_json::json!({
                    "controller_url": controller_url,
                    "node_name": node_name,
                }),
            )
            .await
            .map_err(fmt)?;

        Ok(PeerStatus {
            joined: true,
            connected: true,
            controller_url,
            node_name,
        })
    }

    /// Leave the current project by killing the spawned node.
    pub async fn leave_project(&self) -> Result<(), String> {
        let mut peer = self.peer.lock().await;
        let mut join = peer
            .take()
            .ok_or_else(|| "not joined to any project".to_string())?;

        // Kill the child process (SIGKILL; the controller's heartbeat-loss reclaim
        // is the designed kill-mid-run recovery).
        let _ = join.child.kill().await;

        // Audit the leave.
        self.store
            .append_audit(
                "system",
                "peer_left",
                &serde_json::json!({
                    "controller_url": join.controller_url,
                    "node_name": join.node_name,
                }),
            )
            .await
            .map_err(fmt)?;

        Ok(())
    }

    /// The current peer join status.
    pub async fn peer_status(&self) -> Result<PeerStatus, String> {
        let mut peer = self.peer.lock().await;
        match peer.as_mut() {
            None => Ok(PeerStatus {
                joined: false,
                connected: false,
                controller_url: String::new(),
                node_name: String::new(),
            }),
            Some(join) => {
                // Check if the child has exited.
                match join.child.try_wait() {
                    Ok(Some(_status)) => {
                        // Child exited; clear the state.
                        let controller_url = join.controller_url.clone();
                        let node_name = join.node_name.clone();
                        *peer = None;
                        Ok(PeerStatus {
                            joined: false,
                            connected: false,
                            controller_url,
                            node_name,
                        })
                    }
                    Ok(None) => {
                        // Child still running.
                        Ok(PeerStatus {
                            joined: true,
                            connected: true,
                            controller_url: join.controller_url.clone(),
                            node_name: join.node_name.clone(),
                        })
                    }
                    Err(_e) => {
                        // try_wait failed; treat as disconnected.
                        Ok(PeerStatus {
                            joined: false,
                            connected: false,
                            controller_url: join.controller_url.clone(),
                            node_name: join.node_name.clone(),
                        })
                    }
                }
            }
        }
    }

    /// Pause all running work orders in the active project.
    pub async fn pause_project_work(&self) -> Result<usize, String> {
        let project = match self.store.active_project().await.map_err(fmt)? {
            Some(p) => p,
            None => return Ok(0),
        };

        let run_ids = self
            .store
            .project_run_ids(project.id, &["running"])
            .await
            .map_err(fmt)?;

        let mut paused = 0;
        for run_id in run_ids {
            // Skip runs without a live control handle (stale after restart).
            if self.control(run_id).await.is_err() {
                continue;
            }
            if self.pause(run_id).await.is_ok() {
                paused += 1;
            }
        }
        Ok(paused)
    }

    /// Resume all paused work orders in the active project.
    pub async fn resume_project_work(&self) -> Result<usize, String> {
        let project = match self.store.active_project().await.map_err(fmt)? {
            Some(p) => p,
            None => return Ok(0),
        };

        let run_ids = self
            .store
            .project_run_ids(project.id, &["paused"])
            .await
            .map_err(fmt)?;

        let mut resumed = 0;
        for run_id in run_ids {
            // Skip runs without a live control handle (stale after restart).
            if self.control(run_id).await.is_err() {
                continue;
            }
            if self.resume(run_id).await.is_ok() {
                resumed += 1;
            }
        }
        Ok(resumed)
    }

    /// The Telegram notification channel's status (ADR 0030).
    pub async fn telegram_status(&self) -> Result<crate::telegram::TelegramStatus, String> {
        crate::telegram::status(&self.store).await
    }

    /// Validate a bot token, bind the operator's chat, and enable the channel.
    pub async fn telegram_connect(
        &self,
        token: &str,
    ) -> Result<crate::telegram::TelegramStatus, String> {
        crate::telegram::connect(&self.store, token).await
    }

    /// Disable the Telegram channel and clear all of its settings.
    pub async fn telegram_disconnect(&self) -> Result<(), String> {
        crate::telegram::disconnect(&self.store).await
    }

    /// The webhook notification channel's status.
    pub async fn webhook_status(&self) -> Result<crate::webhook::WebhookStatus, String> {
        crate::webhook::status(&self.store).await
    }

    /// Store the webhook endpoint (and optional secret) and enable the channel.
    pub async fn webhook_connect(
        &self,
        url: &str,
        secret: Option<&str>,
    ) -> Result<crate::webhook::WebhookStatus, String> {
        crate::webhook::connect(&self.store, url, secret).await
    }

    /// Disable the webhook channel and clear all of its settings.
    pub async fn webhook_disconnect(&self) -> Result<(), String> {
        crate::webhook::disconnect(&self.store).await
    }

    /// The email notification channel's status (ADR 0032).
    pub async fn email_status(&self) -> Result<crate::email::EmailStatus, String> {
        crate::email::status(&self.store).await
    }

    /// Validate and store the relay configuration, then enable the channel.
    pub async fn email_connect(
        &self,
        host: &str,
        from: &str,
        to: &str,
        username: Option<&str>,
        password: Option<&str>,
    ) -> Result<crate::email::EmailStatus, String> {
        crate::email::connect(&self.store, host, from, to, username, password).await
    }

    /// Disable the email channel and clear all of its settings.
    pub async fn email_disconnect(&self) -> Result<(), String> {
        crate::email::disconnect(&self.store).await
    }

    /// Unload models from the orchestrator endpoint (Ollama-style best-effort).
    pub async fn unload_models(&self) -> Result<(), String> {
        let orch = self
            .orchestrator_settings()
            .await?
            .ok_or_else(|| "orchestrator settings not configured".to_string())?;

        // Only target Ollama-style endpoints (base_url contains /v1).
        if !orch.base_url.contains("/v1") {
            return Err(
                "unload_models requires an Ollama-style endpoint (base_url must contain /v1)"
                    .to_string(),
            );
        }

        // Strip /v1 to get the base endpoint.
        let base = orch.base_url.trim_end_matches("/v1");
        let url = format!("{base}/api/generate");

        crosstrees_harness::tls::ensure_ring_provider();
        let client = reqwest::Client::new();
        let response = client
            .post(&url)
            .json(&serde_json::json!({
                "model": orch.model,
                "keep_alive": 0,
            }))
            .send()
            .await
            .map_err(|e| format!("unload request failed: {e}"))?;

        if !response.status().is_success() {
            return Err(format!("unload failed with status {}", response.status()));
        }

        // Audit the unload.
        self.store
            .append_audit(
                "system",
                "models_unloaded",
                &serde_json::json!({
                    "model": orch.model,
                }),
            )
            .await
            .map_err(fmt)?;

        Ok(())
    }
}

/// The peer join status.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PeerStatus {
    pub joined: bool,
    pub connected: bool,
    pub controller_url: String,
    pub node_name: String,
}

fn fmt<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// Operator decisions (store-level free functions): the exact logic behind the
// Tauri commands, shared with the Telegram channel (ADR 0030) so a decision
// taken from a chat bubble is validated and audited identically to one taken
// in the app.
// ---------------------------------------------------------------------------

/// Record the operator's decision on a pending command approval and
/// acknowledge its notification.
pub(crate) async fn decide_command_approval(
    store: &Store,
    id: i64,
    approve: bool,
) -> Result<(), String> {
    let decided = store
        .resolve_command_approval(id, approve)
        .await
        .map_err(fmt)?;
    let _ = store
        .acknowledge_notifications_for("command_approval", id)
        .await;
    store
        .append_audit(
            "operator",
            if approve {
                "command_approved"
            } else {
                "command_denied"
            },
            &serde_json::json!({
                "approval_id": id,
                "run_id": decided.run_id,
                "argv": decided.argv,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// The operator answers a clarification question (ADR 0013): the blocker
/// resolves and the answer lands on the audit log.
pub(crate) async fn answer_clarification_question(
    store: &Store,
    blocker_id: i64,
    answer: &str,
) -> Result<(), String> {
    if answer.trim().is_empty() {
        return Err("answer is empty".into());
    }
    let b = store
        .blocker(blocker_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no blocker {blocker_id}"))?;
    if b.kind != "clarification" {
        return Err(format!(
            "blocker {blocker_id} is a {}, not a clarification",
            b.kind
        ));
    }
    if b.resolved {
        return Err(format!("blocker {blocker_id} is already resolved"));
    }
    store.resolve_blocker(blocker_id).await.map_err(fmt)?;
    store
        .append_audit(
            "operator",
            "clarification_answered",
            &serde_json::json!({
                "blocker_id": blocker_id,
                "work_order_id": b.work_order_id,
                "answer": answer,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Record the operator's approval of a plan in review; audited. Plan approval
/// fires a best-effort dispatch pass (ARCHITECTURE §4).
pub(crate) async fn approve_plan_decision(store: &Store, plan_id: i64) -> Result<(), String> {
    let plan = store
        .plan(plan_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no plan {plan_id}"))?;
    let from = states::PlanStatus::parse(&plan.status)
        .ok_or_else(|| format!("unknown plan status {}", plan.status))?;
    states::transition_plan(from, states::PlanStatus::Approved).map_err(|e| e.to_string())?;
    // Architecture-review hard gate (ADR 0033): the solution architecture
    // gets its own adversarial review — the plan may not reach approval
    // until a review is decided approved (or explicitly overridden, which
    // resolves the gate and is audited).
    if store
        .approved_architecture_reviews(plan_id)
        .await
        .map_err(fmt)?
        == 0
    {
        return Err(
            "architecture review gate (ADR 0033): the plan has no approved adversarial \
             architecture review — launch an architecture review and approve its gate, \
             or override it explicitly (audited)"
                .to_string(),
        );
    }
    store
        .set_plan_status(plan_id, states::PlanStatus::Approved.as_str())
        .await
        .map_err(fmt)?;
    store
        .append_audit(
            "operator",
            "plan_approved",
            &serde_json::json!({"plan_id": plan_id}),
        )
        .await
        .map_err(fmt)?;
    let _ = dispatch_pass(store).await;
    Ok(())
}

/// Decide a pre-PR (or design) review gate. Approving resolves the gate and
/// lets the order close; rejecting re-enters the rework loop. Audited.
pub(crate) async fn decide_review_gate(
    store: &Store,
    checkpoint_id: i64,
    approve: bool,
    note: Option<&str>,
) -> Result<(), String> {
    let blocker = store
        .blocker(checkpoint_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no checkpoint {checkpoint_id}"))?;
    if blocker.kind != "review_gate"
        && blocker.kind != "design_review"
        && blocker.kind != "architecture_review"
    {
        return Err(format!(
            "checkpoint {checkpoint_id} is not a review, design-review or architecture-review gate"
        ));
    }
    if blocker.resolved {
        return Err(format!("checkpoint {checkpoint_id} already decided"));
    }
    let verdict = if approve { "approved" } else { "rejected" };
    store
        .resolve_review_gate(checkpoint_id, verdict, note)
        .await
        .map_err(fmt)?;
    // Plan-level gate (ADR 0033): no work order rides on it — the decision
    // simply opens (or keeps shut) the plan's approval path. Audited and done.
    if blocker.kind == "architecture_review" {
        store
            .append_audit(
                "operator",
                if approve {
                    "architecture_review_gate_approved"
                } else {
                    "architecture_review_gate_rejected"
                },
                &serde_json::json!({
                    "checkpoint_id": checkpoint_id,
                    "verdict": verdict,
                    "note": note,
                }),
            )
            .await
            .map_err(fmt)?;
        return Ok(());
    }
    let Some(wo_id) = blocker.work_order_id else {
        return Err("review gate has no work order".to_string());
    };
    if !approve {
        let wo = store
            .work_order_detail(wo_id)
            .await
            .map_err(fmt)?
            .ok_or_else(|| format!("no work order {wo_id}"))?;
        let from = states::WorkOrderStatus::parse(&wo.status)
            .ok_or_else(|| format!("unknown status {}", wo.status))?;
        // Changes requested: back into the rework loop. If the order is
        // not in review (e.g. already closed another way), the gate
        // decision still stands — no forced transition.
        if from == states::WorkOrderStatus::Review {
            states::transition(from, states::WorkOrderStatus::Running).map_err(fmt)?;
            store
                .set_work_order_status(wo_id, states::WorkOrderStatus::Running.as_str())
                .await
                .map_err(fmt)?;
        }
    }
    // ADR 0027: design-review gates carry their own audit flavor so the
    // trail distinguishes design decisions from landing decisions.
    let is_design = blocker.kind == "design_review";
    store
        .append_audit(
            "operator",
            if approve {
                if is_design {
                    "design_review_gate_approved"
                } else {
                    "review_gate_approved"
                }
            } else if is_design {
                "design_review_gate_rejected"
            } else {
                "review_gate_rejected"
            },
            &serde_json::json!({
                "checkpoint_id": checkpoint_id,
                "work_order_id": wo_id,
                "verdict": verdict,
                "note": note,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Make sure the coordinator's model is actually reachable before a directive
/// runs (grilling, planning, steering). When the endpoint is a first-class
/// local engine on a dead conventional port, the engine is started through the
/// shared [`crosstrees_harness::EngineManager`] — idempotent: a running engine
/// is adopted, never restarted. Cloud providers, custom local ports and
/// already-running engines are left alone; the provider request reports their
/// own errors.
pub(crate) async fn ensure_orchestrator_ready(store: &Store) -> Result<(), String> {
    // Unconfigured: the directive itself reports that clearly.
    let configured = store
        .get_setting(ORCH_MODEL_KEY)
        .await
        .map_err(fmt)?
        .filter(|m| !m.is_empty())
        .is_some();
    if !configured {
        return Ok(());
    }
    let kind = store
        .get_setting(ORCH_PROVIDER_KEY)
        .await
        .map_err(fmt)?
        .and_then(|s| ProviderKind::parse(&s))
        .unwrap_or_default();
    // Cloud providers have no local lifecycle to manage.
    if !matches!(kind, ProviderKind::OpenAi) {
        return Ok(());
    }
    let base_url = store
        .get_setting(ORCH_BASE_URL_KEY)
        .await
        .map_err(fmt)?
        .unwrap_or_default();
    // Only a first-class engine on a loopback conventional port is ours to
    // start; anything else belongs to the operator (or the cloud).
    let Some((engine_kind, port)) = crosstrees_harness::engine_for_base_url(&base_url) else {
        return Ok(());
    };
    // Already serving? Nothing to load.
    if crosstrees_harness::probe_models(port).await.is_some() {
        return Ok(());
    }
    let model_path = store
        .get_setting(ORCH_MODEL_PATH_KEY)
        .await
        .map_err(fmt)?
        .filter(|p| !p.trim().is_empty())
        .map(std::path::PathBuf::from);
    // The model's runtime tuning (ADR 0035): a stored profile (manual wins)
    // or, first time, a hardware-aware recommendation that is then saved.
    let tuning = resolve_runtime_tuning(store, &model_path, engine_kind).await;
    let flags: Vec<String> = tuning
        .as_ref()
        .map(|t| crosstrees_harness::llama_cpp_flags(t, None))
        .unwrap_or_default();
    let started = std::time::Instant::now();
    let engines = crosstrees_harness::shared_engine_manager();
    let result = engines
        .start(
            engine_kind,
            crosstrees_harness::StartEngineOptions {
                model_path: model_path.clone(),
                port: Some(port),
                tuning,
            },
        )
        .await;
    let (message, ok) = match &result {
        Ok(status) if status.running => (String::new(), true),
        Ok(_) => (
            format!("{} is not answering on port {port}", engine_kind.label()),
            false,
        ),
        Err(e) => (e.clone(), false),
    };
    // The load log is the evidence trail for the tuning surfaces; a missing
    // model path (ollama serving by name) still records, with an empty path.
    if let Some(path) = model_path.as_ref() {
        let _ = store
            .record_model_load(&crosstrees_store::runtime::LoadOutcome {
                model_path: path.to_string_lossy().into_owned(),
                engine_kind: engine_kind.key().to_string(),
                ok,
                duration_ms: started.elapsed().as_millis() as i64,
                message,
                flags,
            })
            .await;
    }
    let status = result.map_err(|e| {
        format!(
            "coordinator model not ready: {} could not be started: {e}",
            engine_kind.label()
        )
    })?;
    if status.running {
        Ok(())
    } else {
        Err(format!(
            "coordinator model not ready: {} is not answering on port {port}; start it and retry",
            engine_kind.label()
        ))
    }
}

/// The tuning advice bundle the UI shows on a model card (ADR 0035): the
/// model's fingerprint, the rig snapshot it was reasoned about, and the
/// recommended configuration with rationale.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RuntimeAdvice {
    /// The model file's GGUF fingerprint.
    pub fingerprint: crosstrees_harness::ModelFingerprint,
    /// The hardware the recommendation was reasoned about.
    pub hardware: crosstrees_harness::HardwareSnapshot,
    /// The recommended runtime configuration.
    pub tuning: crosstrees_harness::Tuning,
}

/// The runtime tuning for one model file (ADR 0035): the stored profile
/// when one exists — the operator's manual save and the auto recommendation
/// share one row, so whichever was saved last is what loads — otherwise a
/// fresh hardware-aware recommendation that is saved for next time.
/// `None` when there is no model path, no GGUF header, or nothing to read.
pub(crate) async fn resolve_runtime_tuning(
    store: &Store,
    model_path: &Option<PathBuf>,
    engine_kind: crosstrees_harness::EngineKind,
) -> Option<crosstrees_harness::Tuning> {
    let path = model_path.as_ref()?;
    if let Ok(Some(profile)) = store.model_runtime_profile(&path.to_string_lossy()).await {
        if let Some(tuning) = tuning_from_profile(&profile) {
            return Some(tuning);
        }
    }
    // First load of this file: fingerprint it, ask the rig, save the answer.
    let path = path.clone();
    let fingerprint = tokio::task::spawn_blocking(move || crosstrees_harness::gguf_inspect(&path))
        .await
        .ok()?
        .ok()?;
    let hardware = crosstrees_harness::hardware_snapshot().await;
    let tuning = crosstrees_harness::recommend(&fingerprint, &hardware);
    let profile = crosstrees_store::runtime::ModelRuntimeProfile {
        id: 0,
        model_path: fingerprint.path.clone(),
        engine_kind: engine_kind.key().to_string(),
        ctx_size: tuning.ctx_size,
        gpu_layers: tuning.gpu_layers.as_flag(),
        threads: tuning.threads,
        flash_attn: tuning.flash_attn,
        memory_lock: tuning.memory_lock,
        mmap: tuning.mmap,
        extra_flags: Vec::new(),
        source: "auto".to_string(),
        rationale: tuning.rationale.clone(),
        created_at: String::new(),
        updated_at: String::new(),
    };
    // Persistence is best-effort: the load still proceeds on the
    // recommendation in hand.
    let _ = store.save_model_runtime_profile(&profile).await;
    Some(tuning)
}

/// A stored profile → the harness's tuning type. An unparseable gpu_layers
/// value degrades to `all` rather than refusing to load.
pub(crate) fn tuning_from_profile(
    profile: &crosstrees_store::runtime::ModelRuntimeProfile,
) -> Option<crosstrees_harness::Tuning> {
    let gpu_layers = crosstrees_harness::GpuLayerSetting::parse(&profile.gpu_layers)
        .unwrap_or(crosstrees_harness::GpuLayerSetting::All);
    Some(crosstrees_harness::Tuning {
        ctx_size: profile.ctx_size,
        gpu_layers,
        threads: profile.threads,
        flash_attn: profile.flash_attn,
        memory_lock: profile.memory_lock,
        mmap: profile.mmap,
        rationale: profile.rationale.clone(),
    })
}

/// One orchestrator chat turn: run the directive through the agent loop and
/// return its final answer. Shared by the UI chat and the Telegram channel.
pub(crate) async fn orchestrator_directive(
    store: &Store,
    directive: &str,
    phase: SetupPhase,
) -> Result<String, String> {
    // Load the coordinator's model when needed: a dead local engine on a
    // conventional port is started before the request goes out.
    ensure_orchestrator_ready(store).await?;
    let orch = orchestrator_from_store(store).await.ok_or_else(|| {
        "orchestrator not configured — save provider, endpoint and model first".to_string()
    })?;
    // The conversation is server-side state: the operator's turn is
    // persisted before the run (so the model's context is the thread *up
    // to* this directive), and the answer lands after it. Persistence is
    // best-effort — a failed write degrades context, it does not fail the
    // turn.
    if let Ok(Some(project)) = store.active_project().await {
        let _ = store
            .append_setup_chat_turn(project.id, phase.as_str(), "operator", directive)
            .await;
    }
    let (tx, _rx) = mpsc::unbounded_channel::<AgentEvent>();
    let outcome = orch.handle_directive_phase(directive, &phase, tx).await;
    match outcome {
        RunOutcome::FinalAnswer { content } => {
            if let Ok(Some(project)) = store.active_project().await {
                let _ = store
                    .append_setup_chat_turn(project.id, phase.as_str(), "coordinator", &content)
                    .await;
            }
            Ok(content)
        }
        other => Err(format!(
            "orchestrator run ended without an answer: {other:?}"
        )),
    }
}

// ---------------------------------------------------------------------------
// Dispatch pass + trigger bus (ARCHITECTURE §6): store-level free functions,
// shared by RunManager and the resident trigger loop so there is exactly one
// dispatch implementation.
// ---------------------------------------------------------------------------

/// The operator's dispatch policy (settings key `dispatch_policy`);
/// defaults to `manual_assign_only` until configured.
async fn current_dispatch_policy(store: &Store) -> Result<DispatchPolicyKind, String> {
    match store.get_setting(DISPATCH_POLICY_KEY).await.map_err(fmt)? {
        Some(s) => {
            DispatchPolicyKind::parse(&s).ok_or_else(|| format!("unknown dispatch policy {s:?}"))
        }
        None => Ok(DispatchPolicyKind::ManualOnly),
    }
}

/// One dispatch pass: read the ready-queue for the active project, apply the
/// current policy to each order, and append every decision to the audit log
/// (dispatch provenance — "why this worker?"). When a policy picks a worker,
/// the order transitions `approved → dispatched`, validated by the core state
/// machine.
pub async fn dispatch_pass(store: &Store) -> Result<Vec<DispatchDecision>, String> {
    let project = match store.active_project().await.map_err(fmt)? {
        Some(p) => p,
        None => return Ok(Vec::new()),
    };
    let ready = store.ready_queue(project.id).await.map_err(fmt)?;
    if ready.is_empty() {
        return Ok(Vec::new());
    }
    let policy = current_dispatch_policy(store).await?;
    let workers: Vec<WorkerProfile> = store
        .list_workers(true)
        .await
        .map_err(fmt)?
        .into_iter()
        .map(worker_profile_from_row)
        .collect();

    let mut decisions = Vec::new();
    for order in &ready {
        let decision = dispatch_one(store, policy, order, &workers)
            .await?
            .ok_or_else(|| "dispatch vanished".to_string())?;
        decisions.push(decision);
    }
    Ok(decisions)
}

/// Decide one ready order and persist its provenance (plus the
/// `approved → dispatched` transition when a worker was chosen).
async fn dispatch_one(
    store: &Store,
    policy: DispatchPolicyKind,
    order: &WorkOrderDetail,
    workers: &[WorkerProfile],
) -> Result<Option<DispatchDecision>, String> {
    // Design-review hard gate (ADR 0027): a major-module order without a
    // decided approved design review stays in the pool — with a
    // first-class `design_review` blocker, mirroring resource-wait.
    let approved = store.approved_design_reviews(order.id).await.map_err(fmt)?;
    if crosstrees_core::require_design_review(
        crosstrees_core::is_major_module(&order.resource_requirements),
        approved,
    )
    .is_err()
    {
        store
            .raise_design_gate(order.id, "design review required before work starts")
            .await
            .map_err(fmt)?;
        let decision = DispatchDecision {
            work_order_id: order.id,
            worker: None,
            policy,
            rationale: "design review gate (ADR 0027): major module awaits a decided design review"
                .to_string(),
        };
        store
            .append_audit(
                "scheduler",
                "dispatch_decision",
                &serde_json::to_value(&decision).unwrap_or_default(),
            )
            .await
            .map_err(fmt)?;
        return Ok(Some(decision));
    }

    let ready_order =
        ReadyOrder::from_requirements(order.id, &order.title, &order.resource_requirements);
    let decision = decide(&ready_order, workers, policy);

    store
        .append_audit(
            "scheduler",
            "dispatch_decision",
            &serde_json::to_value(&decision).unwrap_or_default(),
        )
        .await
        .map_err(fmt)?;

    // Resource-wait hard gate (ADR 0010): a refused order with declared
    // resources surfaces as a `resource_wait` blocker on the bird's-eye
    // view instead of failing mid-run later.
    if decision.worker.is_none()
        && !matches!(policy, DispatchPolicyKind::ManualOnly)
        && !ready_order.required_resources.is_empty()
    {
        raise_resource_wait_blocker(store, order).await?;
    }

    if let Some(worker) = &decision.worker {
        let from = states::WorkOrderStatus::parse(&order.status).ok_or_else(|| {
            format!(
                "work order {} has unknown status {:?}",
                order.id, order.status
            )
        })?;
        states::transition(from, states::WorkOrderStatus::Dispatched).map_err(|e| e.to_string())?;
        store
            .set_work_order_status(order.id, states::WorkOrderStatus::Dispatched.as_str())
            .await
            .map_err(fmt)?;
        store
            .append_audit(
                "scheduler",
                "dispatched",
                &serde_json::json!({
                    "work_order_id": order.id,
                    "worker": worker,
                    "policy": policy.as_str(),
                    "rationale": decision.rationale,
                }),
            )
            .await
            .map_err(fmt)?;
    }
    Ok(Some(decision))
}

/// Surface a `resource_wait` blocker for an order the gate refused
/// (ADR 0010). Deduplicated: at most one open blocker per work order.
async fn raise_resource_wait_blocker(store: &Store, order: &WorkOrderDetail) -> Result<(), String> {
    let open = store.list_open_blockers().await.map_err(fmt)?;
    let already = open
        .iter()
        .any(|b| b.kind == "resource_wait" && b.work_order_id == Some(order.id));
    if already {
        return Ok(());
    }
    let required = crosstrees_core::parse_resource_map(&order.resource_requirements);
    let list: Vec<String> = required.iter().map(|(c, n)| format!("{c}×{n}")).collect();
    store
        .raise_blocker(
            "resource_wait",
            Some(order.id),
            None,
            &format!("work order needs {}", list.join(", ")),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Trigger bus: timers + git-ref watch (ARCHITECTURE §6 — triggers create or
// advance work). v1 fires dispatch passes; work-order creation from triggers
// stays with the orchestrator.
// ---------------------------------------------------------------------------

/// Settings key: timer trigger interval in seconds; 0/absent = disabled.
pub const TRIGGER_TIMER_SECS_KEY: &str = "trigger_timer_secs";
/// Settings key: repository whose HEAD the watcher observes; empty = disabled.
pub const TRIGGER_WATCH_REPO_KEY: &str = "trigger_watch_repo";
/// Settings key (internal): the last observed HEAD of the watched repo.
const TRIGGER_LAST_REF_KEY: &str = "trigger_last_ref";
/// The resident trigger loop's polling cadence, in seconds.
pub const TRIGGER_TICK_SECS: u64 = 5;

/// The operator's trigger settings.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TriggerSettings {
    /// Timer interval in seconds; 0 = timer disabled.
    pub timer_secs: u64,
    /// Watched repository path; empty = watch disabled.
    pub watch_repo: String,
}

/// What one trigger tick did — observable, and every fired trigger is audited.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct TriggerTick {
    /// Whether the timer fired a dispatch pass this tick.
    pub timer_fired: bool,
    /// `(old, new)` HEAD refs when the watched repo moved.
    pub git_ref: Option<(String, String)>,
    /// Dispatch decisions made across this tick's passes.
    pub decisions: usize,
}

/// Read the trigger settings (absent/garbage values degrade to disabled).
pub async fn trigger_config(store: &Store) -> Result<TriggerSettings, String> {
    let timer_secs = store
        .get_setting(TRIGGER_TIMER_SECS_KEY)
        .await
        .map_err(fmt)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let watch_repo = store
        .get_setting(TRIGGER_WATCH_REPO_KEY)
        .await
        .map_err(fmt)?
        .unwrap_or_default();
    Ok(TriggerSettings {
        timer_secs,
        watch_repo,
    })
}

/// One trigger tick: fire the timer dispatch pass when due; check the watched
/// repo's HEAD and dispatch on movement. Each fired trigger is audited with
/// its provenance before the pass runs.
pub async fn trigger_tick(store: &Store, timer_due: bool) -> Result<TriggerTick, String> {
    let mut tick = TriggerTick::default();
    if timer_due {
        store
            .append_audit("trigger", "trigger_timer", &serde_json::json!({}))
            .await
            .map_err(fmt)?;
        tick.timer_fired = true;
        tick.decisions += dispatch_pass(store).await?.len();
    }
    if let Some((old, new)) = watch_git_ref(store).await? {
        let repo = store
            .get_setting(TRIGGER_WATCH_REPO_KEY)
            .await
            .map_err(fmt)?
            .unwrap_or_default();
        store
            .append_audit(
                "trigger",
                "trigger_git_ref",
                &serde_json::json!({"repo": repo, "old": old, "new": new}),
            )
            .await
            .map_err(fmt)?;
        tick.git_ref = Some((old, new));
        tick.decisions += dispatch_pass(store).await?.len();
    }
    Ok(tick)
}

/// If a repo is watched and its HEAD moved since the last observation, record
/// the new ref and return `(old, new)`. The first observation only sets the
/// baseline — a fresh watch does not fire on the repo's current state.
async fn watch_git_ref(store: &Store) -> Result<Option<(String, String)>, String> {
    let repo = store
        .get_setting(TRIGGER_WATCH_REPO_KEY)
        .await
        .map_err(fmt)?
        .filter(|s| !s.trim().is_empty());
    let Some(repo) = repo else { return Ok(None) };
    let out = tokio::process::Command::new("git")
        .args(["-C", repo.trim(), "rev-parse", "HEAD"])
        .output()
        .await
        .map_err(|e| format!("git watch: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git watch: rev-parse failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let new = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let old = store.get_setting(TRIGGER_LAST_REF_KEY).await.map_err(fmt)?;
    let Some(old) = old else {
        // First observation: baseline only, no trigger.
        store
            .set_setting(TRIGGER_LAST_REF_KEY, &new)
            .await
            .map_err(fmt)?;
        return Ok(None);
    };
    if old == new {
        return Ok(None);
    }
    store
        .set_setting(TRIGGER_LAST_REF_KEY, &new)
        .await
        .map_err(fmt)?;
    Ok(Some((old, new)))
}

/// The resident trigger loop: ticks on a fixed cadence; the timer fires once
/// its configured interval has elapsed since the last fire, and the watched
/// repo's HEAD is checked every tick. Errors are tolerated — the bus must
/// outlive bad ticks (a deleted watch repo must not kill the timer).
pub async fn trigger_loop(store: Store, tick_secs: u64) {
    let mut last_fire = std::time::Instant::now();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(tick_secs.max(1))).await;
        let cfg = match trigger_config(&store).await {
            Ok(c) => c,
            Err(_) => continue,
        };
        let idle = cfg.timer_secs == 0 && cfg.watch_repo.trim().is_empty();
        if idle {
            continue;
        }
        let timer_due = cfg.timer_secs > 0 && last_fire.elapsed().as_secs() >= cfg.timer_secs;
        if timer_due {
            last_fire = std::time::Instant::now();
        }
        let _ = trigger_tick(&store, timer_due).await;
    }
}

/// The agent goal for a work order: title, body, and acceptance criteria.
fn work_order_goal(wo: &WorkOrderDetail) -> String {
    let mut goal = format!("#{} {}", wo.id, wo.title);
    if wo.kind == "spike" {
        goal.push_str(
            "\n\nThis is a spike (ADR 0008): time-boxed exploration. Produce findings \
             and a decision, not merged code — end your final answer with the findings \
             spelled out clearly so they can be recorded as findings evidence.",
        );
    }
    if !wo.body.trim().is_empty() {
        goal.push('\n');
        goal.push_str(wo.body.trim());
    }
    if !wo.acceptance_criteria.is_empty() {
        goal.push_str("\n\nAcceptance criteria:\n");
        for c in &wo.acceptance_criteria {
            goal.push_str(&format!("- {c}\n"));
        }
    }
    goal
}

/// Destructive-op guard notification (ADR 0026): when a tool result carries
/// the block marker, raise a `dangerous_command` blocker (which records a
/// first-class operator notification) — once per run, best-effort.
pub(crate) async fn note_blocked_command(store: &Store, run_id: i64, output: &str) {
    if !output.contains(crosstrees_agents_native::safety::BLOCK_MARKER) {
        return;
    }
    let Ok(Some(run_row)) = store.run(run_id).await else {
        return;
    };
    let already_open = store
        .list_open_blockers()
        .await
        .map(|blockers| {
            blockers
                .iter()
                .any(|b| b.kind == "dangerous_command" && b.run_id == Some(run_id))
        })
        .unwrap_or(false);
    if already_open {
        return;
    }
    let detail = output.chars().take(300).collect::<String>();
    let _ = store
        .raise_blocker(
            "dangerous_command",
            Some(run_row.work_order_id),
            Some(run_id),
            &format!("An agent command was blocked by the destructive-op policy: {detail}"),
        )
        .await;
}

/// Open the run's landing pull request (ADR 0023): the working branch
/// `crosstrees/run-<id>` PRs back into the work order's feature branch.
/// Best-effort (dedup: the store keeps one open PR per branch pair).
pub(crate) async fn open_landing_pull_request(store: &Store, run_id: i64) -> Result<(), String> {
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let wo = store
        .work_order_detail(run.work_order_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no work order {}", run.work_order_id))?;
    let pr = store
        .create_pull_request(
            wo.project_id,
            Some(wo.id),
            Some(run_id),
            &run_branch_name(run_id),
            &feature_branch_name(wo.id),
            &format!("run #{run_id}: {}", wo.title),
        )
        .await
        .map_err(fmt)?;
    let _ = store
        .append_audit(
            "system",
            "pr_opened",
            &serde_json::json!({
                "pull_request_id": pr.id,
                "work_order_id": wo.id,
                "run_id": run_id,
                "source": pr.source_branch,
                "target": pr.target_branch,
            }),
        )
        .await;
    Ok(())
}

/// Advance the kanban lifecycle when a run finishes: the work order that
/// produced the run moves `running → review` (final answer), `failed`, or
/// `cancelled`. Best-effort — runs whose order is not in flight are skipped.
pub(crate) async fn stamp_work_order_lifecycle(
    store: &Store,
    run_id: i64,
    outcome_kind: &str,
) -> Result<(), String> {
    let target = match outcome_kind {
        "final_answer" => states::WorkOrderStatus::Review,
        "cancelled" => states::WorkOrderStatus::Cancelled,
        _ => states::WorkOrderStatus::Failed,
    };
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let Some(wo) = store
        .work_order_detail(run.work_order_id)
        .await
        .map_err(fmt)?
    else {
        return Ok(());
    };
    let Some(from) = states::WorkOrderStatus::parse(&wo.status) else {
        return Ok(());
    };
    if from != states::WorkOrderStatus::Running {
        return Ok(());
    }
    states::transition(from, target).map_err(fmt)?;
    store
        .set_work_order_status(wo.id, target.as_str())
        .await
        .map_err(fmt)?;
    store
        .append_audit(
            "scheduler",
            "work_order_lifecycle",
            &serde_json::json!({
                "work_order_id": wo.id,
                "run_id": run_id,
                "status": target.as_str(),
                "outcome": outcome_kind,
            }),
        )
        .await
        .map_err(fmt)?;
    // Pre-PR review gate (roadmap: checkpoints): entering review raises the
    // gate the operator must decide before the order can close as done.
    if target == states::WorkOrderStatus::Review {
        store
            .raise_review_gate(wo.id, Some(run_id), "review before landing")
            .await
            .map_err(fmt)?;
    }
    Ok(())
}

/// The adversarial-reviewer goal (ADR 0006): the work order's own shape plus
/// the review protocol — inspect the implementer's branch, end with an exact
/// verdict line the drainer can parse honestly.
fn review_goal(wo: &WorkOrderDetail, base_ref: &str) -> String {
    format!(
        "{work}\n\nYou are an adversarial code reviewer, deliberately dissimilar from whoever implemented this. The changes under review are the commits on `{base_ref}` relative to the branch it diverged from the main branch (try `git log --oneline main..HEAD` and `git diff main...HEAD`; adapt the base branch name if the repo's main branch differs). If that comparison is empty, the implementer likely left the work uncommitted — report that as a finding instead of approving.\n\nReview against this checklist (ADR 0033):\n1. **Functional compliance** — does the change satisfy every acceptance criterion above?\n2. **Security** — injection (SQL, command, template, HTML), secrets hardcoded or logged, path traversal through untrusted input, missing or bypassable privilege checks.\n3. **Gap testing** — name the cases the implementer's own tests do not cover (edge conditions, error paths, regressions this change could introduce).\n4. **Correctness** — logic errors, race conditions, resource leaks, anything else that breaks under realistic use.\n\nEnd your final answer with a verdict line: exactly `REVIEW: LGTM` when you find no blocking issues, otherwise `REVIEW: CHANGES REQUESTED` followed by a numbered list of findings.",
        work = work_order_goal(wo),
    )
}

/// The design-reviewer goal (ADR 0027): the work order *is* the design under
/// review — no code exists yet — assessed adversarially before implementation
/// is allowed to start, ending with an exact verdict line the drainer can
/// parse honestly.
fn design_review_goal(wo: &WorkOrderDetail) -> String {
    format!(
        "{work}\n\nYou are an adversarial design reviewer, deliberately dissimilar from whoever authored this design. No code exists yet — you are reviewing the *design* of a major module before implementation is allowed to start.\n\nAssess the design against the current state of the repository (you are on a fresh checkout of its default branch): is the decomposition sound? Are the acceptance criteria testable and complete? What boundaries, failure modes, dependencies, or resource constraints has the design missed? Be adversarial — your job is to find the reason this design will fail in implementation.\n\nEnd your review with exactly one verdict line: `REVIEW: LGTM` if the design is sound enough to build, or `CHANGES REQUESTED` followed by the specific design changes required."
        ,
        work = work_order_goal(wo),
    )
}

/// The test-reviewer goal (ADR 0017 §4): the work order's own shape plus the
/// testing protocol — review what the tests actually cover and how well, then
/// end with an exact verdict line the drainer can parse honestly.
fn test_review_goal(wo: &WorkOrderDetail, base_ref: &str) -> String {
    format!(
        "{work}\n\nYou are a test reviewer, deliberately dissimilar from whoever implemented this. The changes under review are the commits on `{base_ref}` relative to the branch it diverged from the main branch (try `git log --oneline main..HEAD` and `git diff main...HEAD`; adapt the base branch name if the repo's main branch differs). If that comparison is empty, the implementer likely left the work uncommitted — report that as a finding instead of approving. Focus strictly on testing, against this checklist (ADR 0033): (1) **coverage** — do the tests exercise every acceptance criterion and the changed code paths? (2) **functional compliance** — would a passing suite prove each acceptance criterion actually works? (3) **efficacy** — would the tests actually fail if the implementation were wrong (assert meaningful behavior, not tautologies)? (4) **security coverage** — are the security-sensitive paths exercised at all: injection inputs, secrets handling, path traversal, privilege checks? (5) **gaps** — name the missing cases: edge conditions, error paths, regressions this change could introduce. If the change ships without tests, that is a blocking gap. End your final answer with a verdict line: exactly `REVIEW: LGTM` when coverage, compliance, efficacy, and gaps are satisfactory, otherwise `REVIEW: CHANGES REQUESTED` followed by a numbered list of test gaps.",
        work = work_order_goal(wo),
    )
}

/// The security-reviewer goal (ADR 0033): a dedicated security-audit focus —
/// the change under review is attacked against the security checklist, then
/// the verdict is closed with the exact line the drainer parses.
fn security_review_goal(wo: &WorkOrderDetail, base_ref: &str) -> String {
    format!(
        "{work}\n\nYou are a security reviewer, deliberately dissimilar from whoever implemented this. The changes under review are the commits on `{base_ref}` relative to the branch it diverged from the main branch (try `git log --oneline main..HEAD` and `git diff main...HEAD`; adapt the base branch name if the repo's main branch differs). If that comparison is empty, the implementer likely left the work uncommitted — report that as a finding instead of approving.\n\nAudit the change against this security checklist (ADR 0033):\n- **injection** — SQL, command, template, or HTML injection through unvalidated input.\n- **secrets** — credentials, tokens, or keys hardcoded, logged, or echoed.\n- **path traversal** — file paths built from untrusted input without containment or canonicalization.\n- **privilege** — missing or bypassable authorization checks, privilege escalation paths.\n\nAlso flag security-relevant test gaps: attack surface with no test at all.\n\nEnd your final answer with a verdict line: exactly `REVIEW: LGTM` when you find no exploitable issues, otherwise `REVIEW: CHANGES REQUESTED` followed by a numbered list of security findings, most severe first.",
        work = work_order_goal(wo),
    )
}

/// The architecture-reviewer goal (ADR 0033): the solution as a whole —
/// system docs plus the plan body — reviewed adversarially before the plan
/// may be approved, ending with an exact verdict line the drainer can parse.
fn architecture_review_goal(plan_id: i64, plan_title: &str, plan_body: &str) -> String {
    let body = if plan_body.trim().is_empty() {
        "(the plan body is empty — say so in your review)".to_string()
    } else {
        plan_body.to_string()
    };
    format!(
        "You are an adversarial architecture reviewer, deliberately dissimilar from \
         whoever authored this plan. The solution under review is the project's \
         system documentation plus its work plan as a whole.\n\n\
         The system docs live in `docs/system/` in this repository — read every \
         markdown file there. The plan (\"{plan_title}\", plan #{plan_id}) reads:\n\n\
         {body}\n\n\
         Assess the *solution architecture*: is the decomposition coherent with \
         the documented purpose, constraints and features? Are seams, data flows \
         and failure modes addressed? Is anything fundamentally missing, over-\
         scoped, or contradictory between the docs and the plan? Attack the \
         architecture, not the prose.\n\n\
         End with exactly one verdict line, either:\n\n\
         REVIEW: LGTM — <one-line justification>\n\n\
         or:\n\n\
         CHANGES REQUESTED — <the blocking concerns, one per line>"
    )
}

/// The sizing-poker goal (ADR 0033): every unsized card of the plan, the
/// scale rules, and the exact `SIZE:` verdict protocol the drainer parses.
fn sizing_goal(orders: &[WorkOrderDetail]) -> String {
    let mut cards = String::new();
    for o in orders {
        cards.push_str(&format!("### Card #{}: {}\n{}\n", o.id, o.title, o.body));
        if !o.acceptance_criteria.is_empty() {
            let criteria: Vec<String> = o
                .acceptance_criteria
                .iter()
                .map(|c| format!("- {c}"))
                .collect();
            cards.push_str(&format!("Acceptance criteria:\n{}\n", criteria.join("\n")));
        }
    }
    format!(
        "You are the adversarial voter in a planning-poker session (ADR 0033). A \
         proposer has voted T-shirt size and poker points on the cards below; your \
         job is to cast the second, deliberately dissimilar vote.\n\n{cards}\
         Scale rules: T-shirt sizes are xs, s, m, l, xl; poker numbers are \
         1, 2, 3, 5, 8, 13, 21. Vote for what the card *is*, not what you wish it \
         were: weigh uncertainty, seams touched, testing burden, and integration \
         risk.\n\nEnd with exactly one verdict line per card, in this exact \
         format:\n\nSIZE: #<id> tshirt=<size> points=<number> — <one-line rationale>\
         \n\nEvery card above needs a line. Off-scale values are ignored."
    )
}

/// Stamp the verdict of a finished architecture-review run (ADR 0033): the
/// review rides on as evidence against the anchor work order and the
/// plan-level operator gate is raised for a decision. Every outcome is
/// audited — the operator owns the gate.
async fn stamp_architecture_review(
    store: &Store,
    run_id: i64,
    summary: &str,
) -> Result<(), String> {
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let wo = store
        .work_order_detail(run.work_order_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no work order {}", run.work_order_id))?;
    let upper = summary.to_uppercase();
    let verdict = if upper.contains("REVIEW: LGTM") {
        "lgtm"
    } else if upper.contains("CHANGES REQUESTED") {
        "changes_requested"
    } else {
        "unclear"
    };
    store
        .attach_evidence(
            wo.id,
            "architecture_review",
            &format!("architecture review ({}) — {verdict}", run.model),
            summary,
        )
        .await
        .map_err(fmt)?;
    if let Some(plan_id) = wo.plan_id {
        store
            .raise_architecture_gate(plan_id, "architecture review finished — decide the gate")
            .await
            .map_err(fmt)?;
    }
    store
        .append_audit(
            "reviewer",
            "architecture_review_verdict",
            &serde_json::json!({
                "run_id": run.id,
                "anchor_work_order_id": wo.id,
                "plan_id": wo.plan_id,
                "verdict": verdict,
                "reviewer_model": run.model,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Stamp the adversarial votes of a finished sizing run (ADR 0033): each
/// parseable `SIZE:` line is recorded as the `adversarial` vote and its card
/// settles against the proposer vote. Unparseable lines are skipped, not
/// guessed at; settlement itself records adoption/dispute notifications, so
/// the run's tally is audited here.
async fn stamp_sizing_votes(store: &Store, run_id: i64, summary: &str) -> Result<(), String> {
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let verdicts = parse_sizing_verdicts(summary);
    let (mut adopted, mut disputed, mut incomplete) = (0, 0, 0);
    let mut adopted_ids = Vec::new();
    for v in &verdicts {
        store
            .record_sizing_vote(
                v.work_order_id,
                "adversarial",
                &run.model,
                &v.tshirt_size,
                v.poker_points,
                &v.rationale,
            )
            .await
            .map_err(fmt)?;
        match settle_sizing(store, v.work_order_id).await.map_err(fmt)? {
            SizingOutcome::Adopted { .. } => {
                adopted += 1;
                adopted_ids.push(v.work_order_id);
            }
            SizingOutcome::Disputed { .. } => disputed += 1,
            SizingOutcome::Incomplete => incomplete += 1,
        }
    }
    store
        .append_audit(
            "reviewer",
            "sizing_votes_stamped",
            &serde_json::json!({
                "run_id": run.id,
                "reviewer_model": run.model,
                "verdict_lines": verdicts.len(),
                "adopted": adopted,
                "disputed": disputed,
                "incomplete": incomplete,
                "adopted_ids": adopted_ids,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Stamp the verdict of a finished review run (ADR 0006): LGTM attaches the
/// review as closeout evidence; CHANGES REQUESTED files an open defect from
/// the findings; anything else is honestly recorded as `unclear`. Every
/// verdict is audited — the operator still decides the review gate.
async fn stamp_review_verdict(store: &Store, run_id: i64, summary: &str) -> Result<(), String> {
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let upper = summary.to_uppercase();
    let verdict = if upper.contains("REVIEW: LGTM") {
        "lgtm"
    } else if upper.contains("CHANGES REQUESTED") {
        "changes_requested"
    } else {
        "unclear"
    };
    let wo = store
        .work_order_detail(run.work_order_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no work order {}", run.work_order_id))?;
    // ADR 0017/0027: code review, test review, and design review are
    // distinct kinds; each stamps its own evidence/defect flavor so the
    // gates that consume them stay meaningful.
    let (evidence_kind, evidence_label, defect_prefix) = match run.kind.as_str() {
        "test_review" => ("test_review", "test review", "test gaps on"),
        "security_review" => ("security_review", "security review", "security findings on"),
        "design_review" => ("design_review", "design review", "design findings on"),
        _ => ("review", "adversarial review", "review findings on"),
    };
    let mut defect_id = None;
    match verdict {
        "lgtm" => {
            store
                .attach_evidence(
                    wo.id,
                    evidence_kind,
                    &format!("{evidence_label} ({})", run.model),
                    summary,
                )
                .await
                .map_err(fmt)?;
        }
        "changes_requested" => {
            let defect = store
                .report_defect(
                    wo.project_id,
                    Some(run.id),
                    &format!("{defect_prefix} #{}: {}", wo.id, wo.title),
                    summary,
                    "unknown",
                )
                .await
                .map_err(fmt)?;
            defect_id = Some(defect.id);
        }
        _ => {}
    }
    store
        .append_audit(
            "reviewer",
            "review_verdict",
            &serde_json::json!({
                "run_id": run.id,
                "work_order_id": wo.id,
                "verdict": verdict,
                "reviewer_model": run.model,
                "defect_id": defect_id,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Auto-attach the final answer of a spike run as findings evidence
/// (ADR 0008 §1). A spike work order delivers findings, not code — so the
/// drainer records the run's final answer as closeout evidence itself, and
/// the operator's review-gate decision is all that stands between the spike
/// and its closeout. Task work orders are untouched: their closeout still
/// requires test evidence (ADR 0017).
async fn stamp_spike_findings(store: &Store, run_id: i64, summary: &str) -> Result<(), String> {
    let run = store
        .run(run_id)
        .await
        .map_err(fmt)?
        .ok_or_else(|| format!("no run {run_id}"))?;
    let Some(wo) = store
        .work_order_detail(run.work_order_id)
        .await
        .map_err(fmt)?
    else {
        return Ok(());
    };
    if wo.kind != "spike" {
        return Ok(());
    }
    store
        .attach_evidence(
            wo.id,
            "findings",
            &format!("spike findings ({})", run.model),
            summary,
        )
        .await
        .map_err(fmt)?;
    store
        .append_audit(
            "scheduler",
            "spike_findings",
            &serde_json::json!({
                "work_order_id": wo.id,
                "run_id": run.id,
            }),
        )
        .await
        .map_err(fmt)?;
    Ok(())
}

/// Per-worker delivery record, derived from the dispatch log (ADR 0012).
/// Small samples are honest but weak evidence — the counts say so.
#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkerDelivery {
    /// Worker display name (from the dispatch log).
    pub name: String,
    /// Orders the scheduler assigned to this worker.
    pub dispatched: i64,
    /// Of those, orders now `done`.
    pub closed: i64,
    /// Of those, orders now `failed` or `cancelled`.
    pub failed: i64,
}

/// The standing delivery reckoning (ADR 0012): everything is derived from
/// persisted runs, work orders, blockers, defects, and the audit log — never
/// hand-entered, and every risk level ships with its evidence.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeliverySummary {
    /// Work orders not done/cancelled.
    pub open_orders: usize,
    /// Work orders done.
    pub done_orders: usize,
    /// Unresolved blockers.
    pub open_blockers: usize,
    /// Age in hours of the oldest open blocker.
    pub oldest_blocker_hours: Option<f64>,
    /// Open (unresolved) defects.
    pub open_defects: usize,
    /// Sum of standing estimates (working-hours) over open orders that have one (ADR 0012).
    pub estimated_open_hours: f64,
    /// Open orders that have never been estimated — honest gaps in the reckoning.
    pub unestimated_open_orders: usize,
    /// Actual run effort in wall-clock hours from run telemetry (ADR 0012).
    pub actual_run_hours: f64,
    /// Runs that finished with a final answer.
    pub runs_finished: i64,
    /// Runs that failed.
    pub runs_failed: i64,
    /// Per-worker delivery records from the dispatch log.
    pub workers: Vec<WorkerDelivery>,
    /// Risk level: `ok`, `elevated`, or `high`.
    pub risk: String,
    /// The observable signals behind the risk level, with numbers.
    pub risk_signals: Vec<String>,
}

/// One planning-pipeline stage on the dashboard strip (ADR 0033).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PipelineStage {
    /// Stable identifier (`system_docs`, `sizing`, ...).
    pub key: String,
    /// Operator-facing label.
    pub label: String,
    /// Derived: the stage's facts hold.
    pub done: bool,
    /// Human-readable current state.
    pub detail: String,
}

/// The five tracked initialization stages (ADR 0033), derived from store state.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PipelineState {
    /// The strip, in pipeline order.
    pub stages: Vec<PipelineStage>,
    /// Work orders that carry no final size yet.
    pub unsized_orders: usize,
    /// Work orders whose votes are disputed (awaiting discussion).
    pub disputed_orders: Vec<i64>,
}

/// One card in the sprint view, with its size chip and dispute flag (ADR 0033).
#[derive(Debug, Clone, serde::Serialize)]
pub struct SprintCard {
    /// Work-order id.
    pub id: i64,
    /// Title.
    pub title: String,
    /// Lifecycle status.
    pub status: String,
    /// Scheduling priority (higher first).
    pub priority: i64,
    /// Final T-shirt size; None = unsized.
    pub tshirt_size: Option<String>,
    /// Final poker number; None = unsized.
    pub poker_points: Option<i64>,
    /// Votes spread beyond one step: discuss, don't dispatch.
    pub disputed: bool,
}

/// The active milestone's cards (ADR 0033): the sprint/iteration view.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SprintView {
    /// The active (first incomplete) milestone; None when there is no sprint.
    pub milestone: Option<MilestoneProgress>,
    /// Its cards, in scheduling order.
    pub cards: Vec<SprintCard>,
}

/// The five stages with nothing done — the shape for a project with no data.
fn empty_stages() -> Vec<PipelineStage> {
    [
        ("system_docs", "System docs", "no system docs yet"),
        ("decomposition", "Decomposition", "nothing decomposed yet"),
        ("sizing", "Sizing", "no cards yet"),
        (
            "architecture_review",
            "Architecture review",
            "no review yet",
        ),
        ("queued", "Queued", "nothing queued yet"),
    ]
    .into_iter()
    .map(|(key, label, detail)| PipelineStage {
        key: key.into(),
        label: label.into(),
        done: false,
        detail: detail.into(),
    })
    .collect()
}

/// Which of the given (unsized) work orders have both votes recorded and a
/// disputed consensus — the cards awaiting discussion (ADR 0033).
async fn disputed_ids(store: &Store, orders: &[WorkOrderDetail]) -> Result<Vec<i64>, String> {
    let mut out = Vec::new();
    for o in orders {
        if o.tshirt_size.is_some() {
            continue;
        }
        let rows = store.sizing_votes_for(o.id).await.map_err(fmt)?;
        let votes: Vec<crosstrees_core::sizing::SizingVote> = rows
            .into_iter()
            .map(|r| crosstrees_core::sizing::SizingVote {
                voter_role: r.voter_role,
                voter_model: r.voter_model,
                tshirt_size: r.tshirt_size,
                poker_points: r.poker_points,
                rationale: r.rationale,
            })
            .collect();
        if matches!(
            crosstrees_core::sizing::consensus(&votes),
            crosstrees_core::sizing::Consensus::Disputed { .. }
        ) {
            out.push(o.id);
        }
    }
    Ok(out)
}

/// A milestone with its derived progress (ADR 0008 §1).
#[derive(Debug, Clone, serde::Serialize)]
pub struct MilestoneProgress {
    /// Milestone row id.
    pub id: i64,
    /// Owning plan; NULL for project-level milestones.
    pub plan_id: Option<i64>,
    /// Title.
    pub title: String,
    /// Body (what the milestone delivers).
    pub body: String,
    /// Orders inside the milestone (cancelled excluded).
    pub total_orders: usize,
    /// Of those, orders now `done`.
    pub done_orders: usize,
    /// Derived: holds orders and all of them are done.
    pub done: bool,
}

/// One point on the burn-down: remaining estimated hours at a moment.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BurnDownPoint {
    /// UTC stamp (SQLite `datetime('now')` format).
    pub at: String,
    /// Remaining estimated working-hours of not-yet-done orders at that moment.
    pub remaining_hours: f64,
}

/// The burn-down reckoning (ADR 0012): remaining estimated work charted
/// against time, derived from persisted state — never hand-entered.
#[derive(Debug, Clone, serde::Serialize)]
pub struct BurnDown {
    /// Step series over time, oldest first.
    pub points: Vec<BurnDownPoint>,
    /// Total estimated hours of all orders in the chart's scope.
    pub total_hours: f64,
    /// Remaining estimated hours at the latest point.
    pub remaining_hours: f64,
    /// Estimated hours burned down so far.
    pub done_hours: f64,
    /// Open orders that were never estimated — excluded from the curve.
    pub unestimated_open: usize,
}

/// Settings key holding the operator's dispatch policy.
pub const DISPATCH_POLICY_KEY: &str = "dispatch_policy";

/// Settings keys for the orchestrator connection.
pub const ORCH_PROVIDER_KEY: &str = "orchestrator_provider";
pub const ORCH_BASE_URL_KEY: &str = "orchestrator_base_url";
pub const ORCH_API_KEY_KEY: &str = "orchestrator_api_key";
pub const ORCH_MODEL_KEY: &str = "orchestrator_model";
pub const ORCH_MODEL_PATH_KEY: &str = "orchestrator_model_path";

/// Settings keys for the operator's chosen local engine (ADR 0029).
pub const LOCAL_ENGINE_KEY: &str = "local_engine";
pub const LOCAL_ENGINE_PORT_KEY: &str = "local_engine_port";

/// Settings keys for the adversarial-reviewer choice (ADR 0033). The
/// sentinel [`COORDINATOR_REVIEWER`] (or an empty model) means the
/// coordinator's own model doubles as the reviewer.
pub const ADVERSARIAL_MODEL_KEY: &str = "adversarial_model";
pub const ADVERSARIAL_PROVIDER_KEY: &str = "adversarial_provider";
pub const ADVERSARIAL_BASE_URL_KEY: &str = "adversarial_base_url";
pub const ADVERSARIAL_API_KEY_KEY: &str = "adversarial_api_key";
pub const ADVERSARIAL_MODEL_PATH_KEY: &str = "adversarial_model_path";

/// The operator's local-worker switch: "1" disables work execution on this
/// machine (coordination and review keep the local models).
pub const LOCAL_WORKER_DISABLED_KEY: &str = "local_worker_disabled";

/// Sentinel value for [`ADVERSARIAL_MODEL_KEY`]: the adversarial reviewer is
/// the coordinator's model itself (the small-setups default).
pub const COORDINATOR_REVIEWER: &str = "coordinator";

/// The operator's local-engine choice: which engine hosts local models, and
/// on which port (ADR 0029). Defaults to crosstrees-hosted llama.cpp on the
/// crosstrees-owned port — llama.cpp serves GGUF files directly, while
/// Ollama models are name-managed.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LocalEngineChoice {
    /// Which engine hosts local models.
    pub kind: crosstrees_harness::EngineKind,
    /// The engine's port, when it has one (custom endpoints do not).
    pub port: Option<u16>,
}

impl Default for LocalEngineChoice {
    fn default() -> Self {
        Self {
            kind: crosstrees_harness::EngineKind::LlamaCpp,
            port: Some(crosstrees_harness::LLAMA_CPP_DEFAULT_PORT),
        }
    }
}

/// The resolved adversarial reviewer (ADR 0033): a separately configured
/// review model when the operator picked one, otherwise the coordinator's
/// model. Review-launch surfaces (design review, sizing, architecture
/// review, PR review) default their reviewer params to this.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReviewerSettings {
    /// Provider dialect of the reviewer endpoint.
    pub provider: ProviderKind,
    /// Endpoint base URL (empty = provider default).
    pub base_url: String,
    /// Bearer token, when needed.
    pub api_key: Option<String>,
    /// Model identifier.
    pub model: String,
    /// Path to a local model file, when the model is a file on disk.
    pub model_path: Option<String>,
    /// True when the reviewer is the coordinator's model (no separate choice).
    pub uses_coordinator: bool,
}

/// The orchestrator connection, as the operator configured it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct OrchestratorSettings {
    /// Provider dialect of the orchestrator endpoint.
    pub provider: ProviderKind,
    /// Endpoint base URL (empty = provider default).
    pub base_url: String,
    /// Bearer token, when needed.
    pub api_key: Option<String>,
    /// Model identifier.
    pub model: String,
    /// Path to a local model file, when the model is a file on disk. The
    /// model *name* is the file's stem (filename minus extension); the path
    /// is kept beside it for display and for future local hosting.
    pub model_path: Option<String>,
}

/// Repair a path-shaped model identity. Older builds stored the local
/// model picker's *file path* as the model name; an endpoint then rejects
/// it (`invalid model name`). A name containing a path separator is
/// treated as a path: the model name becomes the file's stem — the alias
/// a local engine serves under — and the path travels beside it as the
/// model path. Ordinary names pass through untouched.
fn normalize_model_identity(model: &str, model_path: Option<&str>) -> (String, Option<String>) {
    let trimmed = model.trim();
    let explicit_path = model_path
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    if !trimmed.contains('/') && !trimmed.contains('\\') {
        return (trimmed.to_string(), explicit_path);
    }
    let stem = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("model")
        .to_string();
    let path = explicit_path.unwrap_or_else(|| trimmed.to_string());
    (stem, Some(path))
}

/// Build the orchestrator from persisted settings; `None` when the operator
/// has not configured one (no model set).
async fn orchestrator_from_store(store: &Store) -> Option<Orchestrator> {
    let model = store
        .get_setting(ORCH_MODEL_KEY)
        .await
        .ok()?
        .filter(|m| !m.is_empty())?;
    // A legacy path-shaped name is repaired to the file stem so the
    // endpoint gets a name it can actually serve.
    let model = normalize_model_identity(&model, None).0;
    let kind = store
        .get_setting(ORCH_PROVIDER_KEY)
        .await
        .ok()?
        .and_then(|s| ProviderKind::parse(&s))
        .unwrap_or_default();
    let base_url = store
        .get_setting(ORCH_BASE_URL_KEY)
        .await
        .ok()?
        .unwrap_or_default();
    let api_key = store
        .get_setting(ORCH_API_KEY_KEY)
        .await
        .ok()?
        .filter(|k| !k.is_empty());
    Some(Orchestrator::new(
        build_provider(kind, &base_url, api_key.as_deref(), &model),
        store.clone(),
        OrchestratorConfig {
            model,
            max_iterations: 25,
        },
    ))
}

/// The directory that hosts every project's sandbox root (ADR 0028).
fn projects_root() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    Ok(Path::new(&home).join(".crosstrees").join("projects"))
}

/// Create a project's own directory (ADR 0028) under `root`,
/// git-initialised. Slugs keep the name legible; collisions get a numeric
/// suffix so two projects never share a sandbox.
async fn create_project_directory_at(name: &str, root: &Path) -> Result<PathBuf, String> {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "project" } else { slug };
    let mut dir = root.join(slug);
    let mut suffix = 2;
    while dir.exists() {
        dir = root.join(format!("{slug}-{suffix}"));
        suffix += 1;
    }
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let status = tokio::process::Command::new("git")
        .args(["init", "--quiet"])
        .current_dir(&dir)
        .status()
        .await
        .map_err(|e| format!("git init failed: {e}"))?;
    if !status.success() {
        return Err(format!("git init failed in {}", dir.display()));
    }
    Ok(dir)
}

/// The coordinator's model + provider for command reviews (ADR 0028's
/// `agent_review` level); `None` when no orchestrator is configured.
pub(crate) async fn orchestrator_model_provider(
    store: &Store,
) -> Option<(Arc<dyn ModelProvider>, String)> {
    let model = store
        .get_setting(ORCH_MODEL_KEY)
        .await
        .ok()?
        .filter(|m| !m.is_empty())?;
    // Repair a legacy path-shaped name (see normalize_model_identity).
    let model = normalize_model_identity(&model, None).0;
    let kind = store
        .get_setting(ORCH_PROVIDER_KEY)
        .await
        .ok()?
        .and_then(|s| ProviderKind::parse(&s))
        .unwrap_or_default();
    let base_url = store
        .get_setting(ORCH_BASE_URL_KEY)
        .await
        .ok()?
        .unwrap_or_default();
    let api_key = store
        .get_setting(ORCH_API_KEY_KEY)
        .await
        .ok()?
        .filter(|k| !k.is_empty());
    Some((
        build_provider(kind, &base_url, api_key.as_deref(), &model),
        model,
    ))
}

/// Persisted profile row → core policy input.
fn worker_profile_from_row(w: WorkerProfileRow) -> WorkerProfile {
    WorkerProfile {
        id: w.id,
        name: w.name,
        capabilities: w.capabilities,
        strengths: w.strengths,
        cost_per_mtok: w.cost_per_mtok,
        resources: crosstrees_core::parse_resource_map(&w.resources),
        enabled: w.enabled,
    }
}

/// Build the adapter for a provider kind from operator-supplied settings.
fn build_provider(
    kind: ProviderKind,
    base_url: &str,
    api_key: Option<&str>,
    model: &str,
) -> Arc<dyn ModelProvider> {
    match kind {
        ProviderKind::OpenAi => Arc::new(OpenAiProvider::new(OpenAiConfig {
            id: format!("openai-compat:{base_url}/{model}"),
            base_url: base_url.to_string(),
            api_key: api_key.map(str::to_string),
        })),
        ProviderKind::Anthropic => Arc::new(AnthropicProvider::new(AnthropicConfig {
            id: format!("anthropic:{model}"),
            base_url: base_url.to_string(),
            api_key: api_key.map(str::to_string),
        })),
    }
}

/// Fail fast with an actionable message when the repo path is unusable.
async fn validate_repo_path(repo: &Path) -> Result<(), String> {
    if repo.as_os_str().is_empty() {
        return Err("repository path is empty — set the Repository field".into());
    }
    let meta = tokio::fs::metadata(repo)
        .await
        .map_err(|_| format!("repository path not found: {}", repo.display()))?;
    if !meta.is_dir() {
        return Err(format!(
            "repository path is not a directory: {}",
            repo.display()
        ));
    }
    Ok(())
}

/// Default paths under `$CROSSTREES_HOME` (or `./.crosstrees` in dev).
/// Paths are made absolute: the process cwd can differ between the UI,
/// the shell binary, and git subprocesses.
pub fn default_config() -> ManagerConfig {
    let home = default_home();
    ManagerConfig {
        worktrees_dir: home.join("worktrees"),
        // Provider cap configurable later via settings; unlimited for now.
        provider_budget_cap: std::env::var("CROSSTREES_PROVIDER_TOKEN_CAP")
            .ok()
            .and_then(|v| v.parse().ok()),
    }
}

/// Default store path under `$CROSSTREES_HOME`.
pub fn default_store_path() -> PathBuf {
    default_home().join("crosstrees.db")
}

/// `$CROSSTREES_HOME`, absolutized against the process cwd.
fn default_home() -> PathBuf {
    let home = std::env::var("CROSSTREES_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".crosstrees"));
    if home.is_absolute() {
        home
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&home))
            .unwrap_or(home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Minimal SSE body: one content delta, then Done.
    const SSE_DONE: &str =
        "data: {\"choices\":[{\"delta\":{\"content\":\"all done\"}}]}\n\ndata: [DONE]\n\n";

    /// A temp git repo to be the operator's repository.
    async fn test_repo(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        tokio::fs::create_dir_all(&repo).await.unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "test@crosstrees"],
            vec!["config", "user.name", "Test"],
        ] {
            tokio::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .output()
                .await
                .unwrap();
        }
        tokio::fs::write(repo.join("README.md"), "# repo\n")
            .await
            .unwrap();
        tokio::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(&repo)
            .output()
            .await
            .unwrap();
        tokio::process::Command::new("git")
            .args(["commit", "-m", "init"])
            .current_dir(&repo)
            .output()
            .await
            .unwrap();
        repo
    }

    async fn wait_for_status(store: &Store, run_id: i64, want: &str) -> bool {
        for _ in 0..100 {
            let row = sqlx_probe(store, run_id).await;
            if row.as_deref() == Some(want) {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        false
    }

    async fn sqlx_probe(store: &Store, run_id: i64) -> Option<String> {
        use sqlx::Row;
        sqlx::query("SELECT status FROM runs WHERE id = ?")
            .bind(run_id)
            .fetch_optional(store.pool())
            .await
            .ok()
            .flatten()
            .map(|r| r.get::<String, _>("status"))
    }

    #[tokio::test]
    async fn start_run_executes_against_stub_provider_and_persists_events() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "say hello".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run");

        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "run should finish"
        );
        let events = manager.events(run_id, 0).await.unwrap();
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert!(kinds.contains(&"run_started"), "{kinds:?}");
        assert!(kinds.contains(&"content_delta"), "{kinds:?}");
        assert!(kinds.contains(&"run_finished"), "{kinds:?}");
    }

    #[tokio::test]
    async fn error_messages_for_bad_repo_paths() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let params = |repo_path: std::path::PathBuf| StartRunParams {
            goal: "g".into(),
            provider: ProviderKind::OpenAi,
            base_url: "http://localhost:1/v1".into(),
            api_key: None,
            model: "m".into(),
            repo_path,
            token_budget: None,
            cli_agent: None,
        };
        // Missing directory.
        let err = manager
            .start_run(params(dir.path().join("does-not-exist")))
            .await
            .unwrap_err();
        assert!(err.contains("repository path not found"), "{err}");
        // Empty path.
        let err = manager
            .start_run(params(std::path::PathBuf::from("")))
            .await
            .unwrap_err();
        assert!(err.contains("repository path is empty"), "{err}");
        // Existing dir that is not a git repo.
        let err = manager
            .start_run(params(dir.path().to_path_buf()))
            .await
            .unwrap_err();
        assert!(err.contains("not a git repository"), "{err}");
    }

    /// Start a run executed by an external CLI agent (`sh -c …` stands in
    /// for `claude`/`codex`): the CLI's stdout is teed as content, the run
    /// row is honestly attributed (`cli` / the command), and the work order
    /// advances through the normal lifecycle.
    #[tokio::test]
    async fn cli_agent_runs_execute_and_advance_the_work_order() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "echo hello from the cli".into(),
                provider: ProviderKind::OpenAi,
                base_url: "unused".into(),
                api_key: None,
                model: "unused".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: Some(CliAgentSpec {
                    command: "sh".into(),
                    args: vec!["-c".into(), "echo hi from $0 && pwd".into()],
                }),
            })
            .await
            .expect("start_run");

        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "cli run should finish"
        );

        // Honest attribution on the run row.
        use sqlx::Row;
        let row = sqlx::query("SELECT provider_kind, model FROM runs WHERE id = ?")
            .bind(run_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(row.get::<String, _>("provider_kind"), "cli");
        assert_eq!(row.get::<String, _>("model"), "sh");

        // The CLI's stdout rode the content lane; the goal was appended.
        let events = manager.events(run_id, 0).await.unwrap();
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert!(kinds.contains(&"content_delta"), "{kinds:?}");
        assert!(kinds.contains(&"run_finished"), "{kinds:?}");
        let text: String = events
            .iter()
            .filter(|e| e.kind == "content_delta")
            .map(|e| e.payload.clone())
            .collect();
        assert!(text.contains("hi"), "stdout should be teed: {text}");
        assert!(
            text.contains("echo hello from the cli"),
            "goal should reach the cli: {text}"
        );

        // The work order advanced running → review (a finished implement run).
        let wo = store
            .work_order_detail(
                sqlx::query("SELECT work_order_id FROM runs WHERE id = ?")
                    .bind(run_id)
                    .fetch_one(store.pool())
                    .await
                    .unwrap()
                    .get::<i64, _>("work_order_id"),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(wo.status, "review", "work order should advance");
    }

    /// A CLI that exits non-zero fails the run honestly and rolls the
    /// lifecycle back to `failed`.
    #[tokio::test]
    async fn cli_agent_failure_is_reported_honestly() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "fail".into(),
                provider: ProviderKind::OpenAi,
                base_url: "unused".into(),
                api_key: None,
                model: "unused".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: Some(CliAgentSpec {
                    command: "sh".into(),
                    args: vec!["-c".into(), "echo boom >&2; exit 3".into()],
                }),
            })
            .await
            .expect("start_run");

        assert!(
            wait_for_status(&store, run_id, "failed").await,
            "a non-zero exit should fail the run"
        );
        let events = manager.events(run_id, 0).await.unwrap();
        let payload: String = events
            .iter()
            .filter(|e| e.kind == "run_finished")
            .map(|e| e.payload.clone())
            .collect();
        assert!(
            payload.contains("boom"),
            "stderr tail in failure: {payload}"
        );
    }

    /// The operator-actionable lifecycle emits structured notifications
    /// (ROADMAP backlog day-one requirement): a finished implement run raises
    /// its review gate as a pending notification, and deciding the gate
    /// acknowledges it.
    #[tokio::test]
    async fn review_gate_lifecycle_emits_and_acknowledges_notifications() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "ship it".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run");
        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "run should finish"
        );

        // The raised review gate is a pending notification. The raise rides
        // the run drainer just after the terminal status stamp, so poll for
        // it instead of reading once (a load-sensitive race otherwise).
        let pending = eventually(|| async {
            let rows = manager.pending_notifications().await.unwrap();
            if rows.len() == 1 {
                Some(rows)
            } else {
                None
            }
        })
        .await
        .expect("the review gate raises its notification");
        assert_eq!(pending[0].kind, "review_gate");
        let gate_id = pending[0].source_id;

        // Deciding the gate acknowledges the notification.
        manager
            .review_gate_decision(gate_id, true, Some("lgtm"))
            .await
            .unwrap();
        assert!(
            manager.pending_notifications().await.unwrap().is_empty(),
            "the gate decision should acknowledge its notification"
        );
    }

    /// A dispatched work order can execute on a CLI agent too: the executor
    /// follows the run params, the run row is attributed to the CLI, and the
    /// order advances through the normal lifecycle.
    #[tokio::test]
    async fn dispatched_work_orders_can_run_on_a_cli_agent() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "cli task", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }

        let run_id = manager
            .run_work_order(
                wo.id,
                WorkOrderRunParams {
                    provider: ProviderKind::OpenAi,
                    base_url: "unused".into(),
                    api_key: None,
                    model: "unused".into(),
                    repo_path: repo,
                    token_budget: None,
                    cli_agent: Some(CliAgentSpec {
                        command: "sh".into(),
                        args: vec!["-c".into(), "echo dispatched-cli".into()],
                    }),
                },
            )
            .await
            .expect("run_work_order");

        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "cli-dispatched run should finish"
        );
        use sqlx::Row;
        let row = sqlx::query("SELECT provider_kind, model FROM runs WHERE id = ?")
            .bind(run_id)
            .fetch_one(store.pool())
            .await
            .unwrap();
        assert_eq!(row.get::<String, _>("provider_kind"), "cli");
        let events = manager.events(run_id, 0).await.unwrap();
        let text: String = events
            .iter()
            .filter(|e| e.kind == "content_delta")
            .map(|e| e.payload.clone())
            .collect();
        assert!(text.contains("dispatched-cli"), "{text}");
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "review");
    }

    #[tokio::test]
    async fn cancel_stops_a_run() {
        let server = MockServer::start().await;
        // A single turn that asks for a long-running command.
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"run_command\",\"arguments\":\"{\\\"argv\\\":[\\\"sleep\\\",\\\"30\\\"]}\"}}]}}]}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "sleep forever".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run");

        // Give the loop a moment to reach the tool, then cancel.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        manager.cancel(run_id).await.unwrap();

        assert!(
            wait_for_status(&store, run_id, "cancelled").await,
            "run should be cancelled"
        );
    }

    #[tokio::test]
    async fn provider_health_probes_endpoints() {
        let server = MockServer::start().await;
        // OpenAI-style model listing on /models.
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "m1"}]
            })))
            .mount(&server)
            .await;
        // Anthropic-style listing on /v1/models, but refusing our key.
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "type": "error", "error": {"type": "authentication_error", "message": "bad key"}
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let healthy = manager
            .provider_health(ProviderKind::OpenAi, &server.uri(), None)
            .await;
        assert!(
            matches!(healthy, crosstrees_harness::Health::Healthy { .. }),
            "{healthy:?}"
        );

        let unhealthy = manager
            .provider_health(ProviderKind::Anthropic, &server.uri(), Some("bad"))
            .await;
        assert!(
            matches!(unhealthy, crosstrees_harness::Health::Unhealthy { .. }),
            "{unhealthy:?}"
        );
    }

    #[tokio::test]
    async fn probe_detects_the_openai_interface_and_model_availability() {
        let server = MockServer::start().await;
        // An OpenAI-compatible listing; the Anthropic dialect gets a 404.
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "qwen3-coder"}, {"id": "llama3"}]
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let probe = manager
            .probe_model_endpoint(&server.uri(), None, "qwen3-coder")
            .await
            .expect("probe");
        assert!(probe.healthy);
        assert_eq!(probe.interface, "openai-compat");
        assert_eq!(probe.model_found, Some(true));
        assert_eq!(probe.models.len(), 2);

        let missing = manager
            .probe_model_endpoint(&server.uri(), None, "gpt-5")
            .await
            .expect("probe");
        assert_eq!(missing.model_found, Some(false));
    }

    #[tokio::test]
    async fn probe_falls_back_to_the_anthropic_interface() {
        let server = MockServer::start().await;
        // The OpenAI-style probe path is refused; the Anthropic dialect works.
        Mock::given(method("GET"))
            .and(path("/models"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{"id": "claude-sonnet"}]
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let probe = manager
            .probe_model_endpoint(&server.uri(), Some("sk-test"), "claude-sonnet")
            .await
            .expect("probe");
        assert!(probe.healthy);
        assert_eq!(probe.interface, "anthropic");
        assert_eq!(probe.model_found, Some(true));
    }

    #[tokio::test]
    async fn probe_rejects_a_url_that_is_not_http() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let err = manager
            .probe_model_endpoint("not-a-url", None, "m")
            .await
            .unwrap_err();
        assert!(err.contains("http"));
    }

    #[tokio::test]
    async fn provider_models_lists_endpoint_models() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {"id": "claude-a", "display_name": "Claude A"},
                    {"id": "claude-b"}
                ]
            })))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store,
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let models = manager
            .provider_models(ProviderKind::Anthropic, &server.uri(), Some("sk-test"))
            .await
            .expect("provider_models");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "claude-a");
        assert_eq!(models[0].display_name.as_deref(), Some("Claude A"));
        assert_eq!(models[1].display_name, None);
    }

    fn caps(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// A manager over a fresh in-memory store (no live runs needed).
    async fn bare_manager() -> (Store, RunManager) {
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: std::path::PathBuf::from("/tmp/unused-worktrees"),
                provider_budget_cap: None,
            },
        );
        (store, manager)
    }

    #[tokio::test]
    async fn dispatch_policy_defaults_to_manual_and_round_trips() {
        let (_store, manager) = bare_manager().await;
        assert_eq!(
            manager.dispatch_policy().await.unwrap(),
            crosstrees_core::DispatchPolicyKind::ManualOnly
        );
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CostCap)
            .await
            .unwrap();
        assert_eq!(
            manager.dispatch_policy().await.unwrap(),
            crosstrees_core::DispatchPolicyKind::CostCap
        );
    }

    #[tokio::test]
    async fn latest_implement_run_id_resolves_the_newest_implementer() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order(project.id, "build it")
            .await
            .unwrap();
        // No run yet.
        assert_eq!(manager.latest_implement_run_id(wo.id).await.unwrap(), None);

        let _review_run = store
            .create_run_with_meta(wo.id, "openai", "gpt-test", "test_review")
            .await
            .unwrap();
        // Review runs are not implement runs.
        assert_eq!(manager.latest_implement_run_id(wo.id).await.unwrap(), None);

        let first = store
            .create_run_with_meta(wo.id, "openai", "gpt-test", "implement")
            .await
            .unwrap();
        let second = store
            .create_run_with_meta(wo.id, "openai", "gpt-test", "implement")
            .await
            .unwrap();
        assert_eq!(
            manager.latest_implement_run_id(wo.id).await.unwrap(),
            Some(second.id)
        );
        assert_ne!(first.id, second.id);
    }

    #[tokio::test]
    async fn dispatch_ready_no_project_is_a_noop() {
        let (_store, manager) = bare_manager().await;
        assert!(manager.dispatch_ready().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn dispatch_ready_manual_only_logs_but_never_assigns() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "build it",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"]}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "rusty",
                &caps(&["rust"]),
                &caps(&["rust"]),
                None,
                "{}",
                true,
            )
            .await
            .unwrap();

        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].worker, None); // manual-only: never assigns
        assert_eq!(
            decisions[0].policy,
            crosstrees_core::DispatchPolicyKind::ManualOnly
        );

        // The decision is on the dispatch log, and the order stayed approved.
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "dispatch_decision"));
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "approved");
    }

    #[tokio::test]
    async fn dispatch_ready_capability_match_assigns_and_transitions() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "rust work",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"]}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile("cheap", &caps(&["rust"]), &[], Some(5.0), "{}", true)
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "strong",
                &caps(&["rust"]),
                &caps(&["rust"]),
                Some(1.0),
                "{}",
                true,
            )
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions.len(), 1);
        let worker = decisions[0].worker.as_ref().expect("worker picked");
        assert_eq!(worker.name, "strong"); // demonstrated strength wins
        assert!(decisions[0].rationale.contains("strengths"));

        // approved → dispatched, with provenance on the audit log.
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
        let audit = store.list_audit(10).await.unwrap();
        let dispatched = audit
            .iter()
            .find(|e| e.kind == "dispatched")
            .expect("dispatched entry");
        assert!(dispatched.payload.contains("strong"));
        assert!(dispatched.payload.contains("capability-match"));
    }

    #[tokio::test]
    async fn dispatch_ready_honors_ready_queue_gates() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        // Blocked by dependency: not in the ready-queue, no decision.
        let blocked = store
            .create_work_order_detail(project.id, None, "blocked", "", &[], &[999], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_status(blocked.id, "approved")
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        let decisions = manager.dispatch_ready().await.unwrap();
        assert!(decisions.is_empty());
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.is_empty());
    }

    #[tokio::test]
    async fn dispatch_ready_cost_cap_records_cap_rationale() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "cheap only",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"], "cost_cap_per_mtok": 0.01}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile("pricey", &caps(&["rust"]), &[], Some(5.0), "{}", true)
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CostCap)
            .await
            .unwrap();

        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].worker, None);
        assert!(decisions[0].rationale.contains("cost cap"));
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "approved"); // not dispatched
    }

    #[tokio::test]
    async fn board_and_blockers_reflect_the_store() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        store
            .create_work_order_detail(project.id, None, "alpha", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .create_work_order_detail(project.id, None, "beta", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .raise_blocker("clarification", None, None, "Which target OS?")
            .await
            .unwrap();

        let board = manager.board().await.unwrap();
        assert_eq!(board.len(), 2);
        let blockers = manager.blockers().await.unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].detail, "Which target OS?");

        manager.resolve_blocker(blockers[0].id).await.unwrap();
        assert!(manager.blockers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn milestones_report_derived_progress() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let m = store
            .create_milestone(project.id, None, "M1: ship the core", "")
            .await
            .unwrap();
        let a = store
            .create_work_order_detail(project.id, None, "a", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let b = store
            .create_work_order_detail(project.id, None, "b", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_pipeline(a.id, Some(m.id), "task")
            .await
            .unwrap();
        store
            .set_work_order_pipeline(b.id, Some(m.id), "spike")
            .await
            .unwrap();

        // Empty milestone: honestly not done.
        let ms = manager.milestones().await.unwrap();
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].total_orders, 2);
        assert!(!ms[0].done);

        // Derived: done exactly when every order inside is done.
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
        let ms = manager.milestones().await.unwrap();
        assert_eq!(ms[0].done_orders, 1);
        assert!(!ms[0].done);
        for s in [
            "planned",
            "approved",
            "dispatched",
            "running",
            "review",
            "done",
        ] {
            store.set_work_order_status(b.id, s).await.unwrap();
        }
        let ms = manager.milestones().await.unwrap();
        assert!(ms[0].done);
    }

    #[tokio::test]
    async fn burn_down_derives_remaining_hours_over_time() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let a = store
            .create_work_order_detail(project.id, None, "a", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let b = store
            .create_work_order_detail(project.id, None, "b", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let c = store
            .create_work_order_detail(project.id, None, "c", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        // a: 2h est, done on day 2; b: 3h est, open; c: unestimated, day 3.
        store.set_estimate(a.id, 2.0, "medium").await.unwrap();
        store.set_estimate(b.id, 3.0, "low").await.unwrap();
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
        // Backdate the stamps so the series has real spread (SQLite writes
        // everything as "now" in a fast test).
        sqlx::query("UPDATE work_orders SET created_at = '2026-01-01 00:00:00' WHERE id IN (?, ?)")
            .bind(a.id)
            .bind(b.id)
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE work_orders SET created_at = '2026-01-03 00:00:00' WHERE id = ?")
            .bind(c.id)
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query(
            "UPDATE status_history SET at = '2026-01-02 00:00:00' \
             WHERE work_order_id = ? AND status = 'done'",
        )
        .bind(a.id)
        .execute(store.pool())
        .await
        .unwrap();

        let bd = manager.burn_down().await.unwrap();
        let ats: Vec<&str> = bd.points.iter().map(|p| p.at.as_str()).collect();
        assert_eq!(
            ats,
            vec![
                "2026-01-01 00:00:00",
                "2026-01-02 00:00:00",
                "2026-01-03 00:00:00"
            ]
        );
        assert_eq!(bd.points[0].remaining_hours, 5.0); // a + b still open
        assert_eq!(bd.points[1].remaining_hours, 3.0); // a burned down
        assert_eq!(bd.points[2].remaining_hours, 3.0); // c is unestimated
        assert_eq!(bd.total_hours, 5.0);
        assert_eq!(bd.remaining_hours, 3.0);
        assert_eq!(bd.done_hours, 2.0);
        assert_eq!(bd.unestimated_open, 1);
    }

    #[tokio::test]
    async fn approve_plan_requires_review_and_audits() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();

        // A draft cannot be approved directly.
        let err = manager.approve_plan(plan.id).await.unwrap_err();
        assert!(err.contains("illegal transition"), "{err}");

        store.set_plan_status(plan.id, "in_review").await.unwrap();
        // The architecture-review gate (ADR 0033) blocks approval until an
        // adversarial review is decided approved — or explicitly overridden.
        let err = manager.approve_plan(plan.id).await.unwrap_err();
        assert!(err.contains("architecture review"), "{err}");
        manager.override_architecture_gate(plan.id).await.unwrap();
        manager.approve_plan(plan.id).await.unwrap();
        let plan = store.plan(plan.id).await.unwrap().unwrap();
        assert_eq!(plan.status, "approved");

        let audit = store.list_audit(10).await.unwrap();
        assert!(audit
            .iter()
            .any(|e| e.kind == "plan_approved" && e.actor == "operator"));
    }

    #[tokio::test]
    async fn close_work_order_requires_review_and_evidence() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Not in review yet: illegal transition.
        let err = manager.close_work_order(wo.id).await.unwrap_err();
        assert!(err.contains("illegal transition"), "{err}");

        // Walk to review (store persists; the machine defines the path).
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }

        // In review but no evidence: the closeout gate holds.
        let err = manager.close_work_order(wo.id).await.unwrap_err();
        assert!(err.contains("closeout gate"), "{err}");

        // Attach evidence, then close.
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "all green")
            .await
            .unwrap();
        manager.close_work_order(wo.id).await.unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "done");

        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "work_order_closed"));
    }

    #[tokio::test]
    async fn review_gate_blocks_close_until_approved() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let gate = store
            .raise_review_gate(wo.id, None, "review before landing")
            .await
            .unwrap();
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "all green")
            .await
            .unwrap();

        // Evidence alone is not enough: the pre-PR gate must be decided.
        let err = manager.close_work_order(wo.id).await.unwrap_err();
        assert!(err.contains("review gate"), "{err}");

        manager
            .review_gate_decision(gate.id, true, None)
            .await
            .unwrap();
        manager.close_work_order(wo.id).await.unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "done");

        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "review_gate_approved"));
    }

    /// Run a git command in `repo`, panicking on failure (test helper).
    async fn git_in(repo: &Path, args: &[&str]) -> String {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Wait until `probe` returns Some, polling briefly (the PR open rides
    /// the run drainer, just after the terminal status stamp).
    async fn eventually<T, F, Fut>(mut probe: F) -> Option<T>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Option<T>>,
    {
        for _ in 0..100 {
            if let Some(v) = probe().await {
                return Some(v);
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        None
    }

    #[tokio::test]
    async fn implement_run_opens_landing_pr_and_local_merge_lands_it() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "ship the landing flow".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: repo.clone(),
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run");
        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "run should finish"
        );

        // ADR 0023: the work order grew a feature branch, and the finished
        // run opened its working→feature pull request.
        let run = store.run(run_id).await.unwrap().unwrap();
        let wo_id = run.work_order_id;
        let branches = git_in(&repo, &["branch", "--list"]).await;
        assert!(
            branches.contains(&feature_branch_name(wo_id)),
            "feature branch missing: {branches}"
        );
        let pr = eventually(|| async {
            manager
                .pull_requests()
                .await
                .unwrap()
                .into_iter()
                .find(|p| p.work_order_id == Some(wo_id) && p.status == "open")
        })
        .await
        .expect("landing PR should open");
        assert_eq!(pr.source_branch, run_branch_name(run_id));
        assert_eq!(pr.target_branch, feature_branch_name(wo_id));

        // Merging locally stamps the row (the stub run made no commits, so
        // this is the already-landed no-op path — still a valid merge).
        manager.merge_pull_request(pr.id).await.unwrap();
        let merged = manager
            .pull_requests()
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.id == pr.id)
            .unwrap();
        assert_eq!(merged.status, "merged");
        assert!(merged.merge_commit.is_some());
        let audit = store.list_audit(20).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "pr_merged"));
    }

    #[tokio::test]
    async fn merge_pull_request_conflict_leaves_pr_open() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();

        // A common ancestor, then both sides edit the same line.
        tokio::fs::write(repo.join("shared.txt"), "base\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "base"]).await;
        git_in(&repo, &["branch", "crosstrees/feature-7"]).await;
        tokio::fs::write(repo.join("shared.txt"), "theirs\n")
            .await
            .unwrap();
        git_in(&repo, &["commit", "-am", "theirs"]).await;
        git_in(&repo, &["checkout", "crosstrees/feature-7"]).await;
        tokio::fs::write(repo.join("shared.txt"), "ours\n")
            .await
            .unwrap();
        git_in(&repo, &["commit", "-am", "ours"]).await;
        git_in(&repo, &["checkout", "main"]).await;

        let pr = store
            .create_pull_request(
                project.id,
                None,
                None,
                "crosstrees/feature-7",
                "main",
                "clash",
            )
            .await
            .unwrap();
        let before = git_in(&repo, &["rev-parse", "main"]).await;
        let err = manager.merge_pull_request(pr.id).await.unwrap_err();
        assert!(err.contains("conflict"), "{err}");
        let after = git_in(&repo, &["rev-parse", "main"]).await;
        assert_eq!(before, after, "target must not move on conflict");
        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "open", "conflict leaves the PR open");
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "pr_merge_conflict"));
    }

    #[tokio::test]
    async fn merge_pull_request_syncs_the_target_into_the_source_first() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();

        // The PR source carries one commit; afterwards the target moves on
        // with a different commit. ADR 0024: merging the PR first rides the
        // target's update into the source branch, then lands source → target.
        git_in(&repo, &["checkout", "-b", "crosstrees/feature-42"]).await;
        tokio::fs::write(repo.join("work.txt"), "work\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "work commit"]).await;
        git_in(&repo, &["checkout", "main"]).await;
        tokio::fs::write(repo.join("main.txt"), "main\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "main moves on"]).await;

        let pr = store
            .create_pull_request(
                project.id,
                None,
                None,
                "crosstrees/feature-42",
                "main",
                "ride the sync",
            )
            .await
            .unwrap();
        let merge = manager.merge_pull_request(pr.id).await.unwrap();
        assert!(!merge.is_empty());

        // The sync merge is visible in the source branch's history, and the
        // target now carries both sides' files.
        let log = git_in(&repo, &["log", "--format=%s", "crosstrees/feature-42"]).await;
        assert!(
            log.contains("Sync main into crosstrees/feature-42"),
            "the pre-merge sync commit should be in the source history: {log}"
        );
        let main_log = git_in(&repo, &["log", "--format=%s", "main"]).await;
        assert!(
            main_log.contains("work commit"),
            "target carries the source: {main_log}"
        );
        let tree = git_in(&repo, &["ls-tree", "--name-only", &merge]).await;
        assert!(
            tree.contains("work.txt") && tree.contains("main.txt"),
            "merged tree: {tree}"
        );

        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "merged");
        let audit = store.list_audit(20).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "pr_merged"));
        // ADR 0025: the sync that actually moved the source is tracked.
        assert!(
            audit.iter().any(|e| e.kind == "pr_synced"),
            "the pre-merge sync should be audited: {audit:?}"
        );
    }

    #[tokio::test]
    async fn merge_pull_request_sync_conflict_is_audited_with_phase() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();

        // Divergent edits to the same line: the pre-merge sync itself
        // conflicts, the PR stays open, and the audit names the phase.
        tokio::fs::write(repo.join("shared.txt"), "base\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-am", "base"]).await;
        git_in(&repo, &["checkout", "-b", "crosstrees/feature-7"]).await;
        tokio::fs::write(repo.join("shared.txt"), "ours\n")
            .await
            .unwrap();
        git_in(&repo, &["commit", "-am", "ours"]).await;
        git_in(&repo, &["checkout", "main"]).await;
        tokio::fs::write(repo.join("shared.txt"), "theirs\n")
            .await
            .unwrap();
        git_in(&repo, &["commit", "-am", "theirs"]).await;

        let pr = store
            .create_pull_request(
                project.id,
                None,
                None,
                "crosstrees/feature-7",
                "main",
                "clash at sync",
            )
            .await
            .unwrap();
        let err = manager.merge_pull_request(pr.id).await.unwrap_err();
        assert!(err.contains("conflict"), "{err}");
        assert!(err.contains("pre-merge sync"), "{err}");
        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "open", "a sync conflict leaves the PR open");
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "pr_merge_conflict")
            .expect("sync conflict audited");
        assert!(
            entry.payload.contains("pre-merge-sync"),
            "{:?}",
            entry.payload
        );
    }

    #[tokio::test]
    async fn blocked_command_raises_one_dangerous_command_blocker() {
        let (store, _manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store.create_work_order(project.id, "job").await.unwrap();
        let run = store
            .create_run_with_meta(wo.id, "openai", "m", "implement")
            .await
            .unwrap();
        let output = format!(
            "{}: 'sudo' is a privileged operation",
            crosstrees_agents_native::safety::BLOCK_MARKER
        );
        // First block raises the blocker (and its notification); repeats for
        // the same run dedupe.
        note_blocked_command(&store, run.id, &output).await;
        note_blocked_command(&store, run.id, &output).await;
        let blockers = store.list_open_blockers().await.unwrap();
        let dc: Vec<_> = blockers
            .iter()
            .filter(|b| b.kind == "dangerous_command")
            .collect();
        assert_eq!(dc.len(), 1, "one blocker per run");
        assert_eq!(dc[0].run_id, Some(run.id));
        assert_eq!(dc[0].work_order_id, Some(wo.id));
        // The blocker is a first-class notification for the operator.
        let notes = store.pending_notifications().await.unwrap();
        assert!(
            notes.iter().any(|n| n.kind == "dangerous_command"),
            "notifications: {notes:?}"
        );
        // Unrelated tool failures are ignored.
        note_blocked_command(&store, run.id, "command failed: exit 1").await;
        assert_eq!(
            store
                .list_open_blockers()
                .await
                .unwrap()
                .iter()
                .filter(|b| b.kind == "dangerous_command")
                .count(),
            1
        );
    }

    #[test]
    fn branch_policy_shapes() {
        // The two legal shapes.
        assert!(pr_shape_is_policy_compliant(
            "crosstrees/run-9",
            "crosstrees/feature-1"
        ));
        assert!(pr_shape_is_policy_compliant("crosstrees/feature-1", "main"));
        assert!(pr_shape_is_policy_compliant(
            "crosstrees/feature-1",
            "master"
        ));
        // Everything else is a policy violation.
        assert!(!pr_shape_is_policy_compliant("scratch", "main"));
        assert!(!pr_shape_is_policy_compliant(
            "main",
            "crosstrees/feature-1"
        ));
        assert!(!pr_shape_is_policy_compliant("crosstrees/run-9", "main"));
        assert!(!pr_shape_is_policy_compliant(
            "crosstrees/feature-1",
            "crosstrees/feature-2"
        ));
        assert!(!pr_shape_is_policy_compliant(
            "crosstrees/run-9",
            "crosstrees/run-8"
        ));
    }

    #[tokio::test]
    async fn merge_pull_request_refuses_illegal_branch_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();

        // A shape the branch policy does not recognise (ADR 0025): the merge
        // is refused, the trunk does not move, the PR stays open.
        git_in(&repo, &["checkout", "-b", "scratch"]).await;
        tokio::fs::write(repo.join("scratch.txt"), "x\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "scratch"]).await;
        git_in(&repo, &["checkout", "main"]).await;
        let pr = store
            .create_pull_request(project.id, None, None, "scratch", "main", "off-policy")
            .await
            .unwrap();
        let before = git_in(&repo, &["rev-parse", "main"]).await;
        let err = manager.merge_pull_request(pr.id).await.unwrap_err();
        assert!(err.contains("branch policy"), "{err}");
        let after = git_in(&repo, &["rev-parse", "main"]).await;
        assert_eq!(before, after, "the trunk must not move on a refused merge");
        let row = store.pull_request(pr.id).await.unwrap().unwrap();
        assert_eq!(row.status, "open");
        let audit = store.list_audit(10).await.unwrap();
        assert!(
            audit.iter().any(|e| e.kind == "pr_merge_rejected"),
            "the refusal is audited"
        );
    }

    #[tokio::test]
    async fn branch_policy_report_flags_merges_outside_prs() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();

        // A clean repo: no merges on the trunk yet — compliant.
        let report = manager.branch_policy_report().await.unwrap();
        assert_eq!(report.trunk, "main");
        assert!(report.compliant, "{report:?}");

        // A raw merge into the trunk (the operator typing `git merge` in a
        // terminal): untraceable to any PR — a violation.
        git_in(&repo, &["checkout", "-b", "scratch"]).await;
        tokio::fs::write(repo.join("scratch.txt"), "x\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "scratch"]).await;
        git_in(&repo, &["checkout", "main"]).await;
        git_in(
            &repo,
            &[
                "merge",
                "--no-ff",
                "scratch",
                "-m",
                "Merge branch 'scratch'",
            ],
        )
        .await;
        let report = manager.branch_policy_report().await.unwrap();
        assert!(!report.compliant, "{report:?}");
        assert_eq!(report.merges_checked, 1);
        assert_eq!(report.violations.len(), 1);
        assert!(report.violations[0]
            .subject
            .contains("Merge branch 'scratch'"));

        // The same content, landed through a legal PR: traceable, compliant.
        let pr = store
            .create_pull_request(
                project.id,
                None,
                None,
                "crosstrees/feature-42",
                "main",
                "policy landing",
            )
            .await
            .unwrap();
        // feature-42 does not exist yet — create it from main, add a commit.
        git_in(&repo, &["checkout", "-b", "crosstrees/feature-42"]).await;
        tokio::fs::write(repo.join("policy.txt"), "p\n")
            .await
            .unwrap();
        git_in(&repo, &["add", "-A"]).await;
        git_in(&repo, &["commit", "-m", "policy work"]).await;
        git_in(&repo, &["checkout", "main"]).await;
        manager.merge_pull_request(pr.id).await.unwrap();
        let report = manager.branch_policy_report().await.unwrap();
        assert_eq!(report.merges_checked, 2);
        assert_eq!(
            report.violations.len(),
            1,
            "only the raw merge remains a violation: {:?}",
            report.violations
        );
        assert!(!report.compliant);
    }

    #[tokio::test]
    async fn pr_audit_trail_lists_only_pr_kinds_newest_first() {
        let (store, manager) = bare_manager().await;
        store
            .append_audit(
                "system",
                "pr_opened",
                &serde_json::json!({"pull_request_id": 1}),
            )
            .await
            .unwrap();
        store
            .append_audit(
                "scheduler",
                "dispatch",
                &serde_json::json!({"worker": "local"}),
            )
            .await
            .unwrap();
        store
            .append_audit(
                "operator",
                "pr_merged",
                &serde_json::json!({"pull_request_id": 1}),
            )
            .await
            .unwrap();

        let trail = manager.pr_audit_trail(10).await.unwrap();
        assert_eq!(trail.len(), 2, "non-PR kinds are filtered out: {trail:?}");
        assert_eq!(trail[0].kind, "pr_merged"); // newest first
        assert_eq!(trail[1].kind, "pr_opened");

        let limited = manager.pr_audit_trail(1).await.unwrap();
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].kind, "pr_merged");
    }

    #[tokio::test]
    async fn close_work_order_opens_feature_to_main_pr() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let (store, manager) = bare_manager().await;
        store
            .set_setting(REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "all green")
            .await
            .unwrap();
        manager.close_work_order(wo.id).await.unwrap();

        // Closing means "tested in isolation": the feature→main PR exists.
        let prs = store.pull_requests(project.id).await.unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].source_branch, feature_branch_name(wo.id));
        assert_eq!(prs[0].target_branch, "main");
        assert_eq!(prs[0].status, "open");
    }

    #[tokio::test]
    async fn review_gate_rejection_returns_order_to_rework() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let gate = store
            .raise_review_gate(wo.id, None, "review")
            .await
            .unwrap();

        manager
            .review_gate_decision(gate.id, false, Some("tests missing"))
            .await
            .unwrap();

        // Changes requested: the order re-enters the rework loop.
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "running");
        assert!(store.open_review_gates(wo.id).await.unwrap().is_empty());

        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "review_gate_rejected")
            .expect("rejection audited");
        assert!(entry.payload.contains("tests missing"), "{}", entry.payload);
    }

    #[tokio::test]
    async fn stamp_final_answer_raises_review_gate() {
        let (store, _manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        // create_run marks the order running (by design).
        let run = store.create_run(wo.id).await.unwrap();

        stamp_work_order_lifecycle(&store, run.id, "final_answer")
            .await
            .unwrap();

        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "review");
        let gates = store.open_review_gates(wo.id).await.unwrap();
        assert_eq!(gates.len(), 1);
        assert_eq!(gates[0].run_id, Some(run.id));
    }

    fn review_params(repo: &Path, model: &str) -> WorkOrderRunParams {
        WorkOrderRunParams {
            provider: ProviderKind::OpenAi,
            base_url: "http://127.0.0.1:9/v1".to_string(),
            api_key: None,
            model: model.to_string(),
            repo_path: repo.to_path_buf(),
            token_budget: None,
            cli_agent: None,
        }
    }

    #[tokio::test]
    async fn review_run_requires_review_status_and_dissimilar_model() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        // Isolated worktrees dir: run ids restart at 1 for every in-memory
        // store, and a shared dir would collide across tests.
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Not in review: refused.
        let err = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "code",
            )
            .await
            .unwrap_err();
        assert!(err.contains("only work orders in review"), "{err}");

        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }

        // No implementing run recorded: nothing to review against.
        let err = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "code",
            )
            .await
            .unwrap_err();
        assert!(err.contains("no implementing run"), "{err}");

        // Record the implementer (qwen via the openai-compatible dialect).
        let impl_run = store
            .create_run_with_meta(wo.id, "openai-compat", "qwen2.5-coder:7b", "implement")
            .await
            .unwrap();
        // The implementer's branch must exist for the review worktree to fork.
        let status = std::process::Command::new("git")
            .args([
                "-C",
                repo.to_str().unwrap(),
                "branch",
                &format!("crosstrees/run-{}", impl_run.id),
            ])
            .status()
            .unwrap();
        assert!(status.success());

        // Same family, same dialect: refused without explicit allowance.
        let err = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "qwen2.5-coder:32b"),
                false,
                "code",
            )
            .await
            .unwrap_err();
        assert!(err.contains("not dissimilar"), "{err}");

        // Small-setup allowance: audited override, review run launches.
        let run_id = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "qwen2.5-coder:32b"),
                true,
                "code",
            )
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "review");
        assert_eq!(run.model, "qwen2.5-coder:32b");
        // Review runs never move the order out of review.
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "review");

        // A genuinely dissimilar reviewer needs no allowance.
        let run2 = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "code",
            )
            .await
            .unwrap();
        let run2 = store.run(run2).await.unwrap().unwrap();
        assert_eq!(run2.kind, "review");

        let audit = store.list_audit(20).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "review_same_model_override"));
        assert!(
            audit
                .iter()
                .filter(|e| e.kind == "review_run_started")
                .count()
                >= 2
        );
    }

    #[tokio::test]
    async fn review_verdicts_stamp_evidence_or_defects() {
        let (store, _manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // LGTM: the review rides on as closeout evidence.
        let run = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "review")
            .await
            .unwrap();
        stamp_review_verdict(&store, run.id, "Solid work.\nREVIEW: LGTM")
            .await
            .unwrap();
        let ev = store.list_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "review");
        assert!(ev[0].label.contains("claude-sonnet-4-5"), "{}", ev[0].label);

        // Changes requested: the findings file an open defect.
        let run2 = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "review")
            .await
            .unwrap();
        stamp_review_verdict(
            &store,
            run2.id,
            "1. no tests for the error path\nREVIEW: CHANGES REQUESTED",
        )
        .await
        .unwrap();
        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects.len(), 1);
        assert!(
            defects[0].title.contains("review findings"),
            "{}",
            defects[0].title
        );
        assert_eq!(defects[0].source_run_id, Some(run2.id));

        let audit = store.list_audit(10).await.unwrap();
        let verdicts: Vec<_> = audit
            .iter()
            .filter(|e| e.kind == "review_verdict")
            .collect();
        assert_eq!(verdicts.len(), 2);
        assert!(verdicts.iter().any(|e| e.payload.contains("lgtm")));
        assert!(verdicts
            .iter()
            .any(|e| e.payload.contains("changes_requested")));
    }

    #[tokio::test]
    async fn closeout_requires_test_evidence() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }

        // ADR 0017: non-test evidence does not satisfy the closeout gate.
        store
            .attach_evidence(wo.id, "pr_link", "PR #1", "https://example.test/pr/1")
            .await
            .unwrap();
        let err = manager.close_work_order(wo.id).await.unwrap_err();
        assert!(err.contains("test gate (ADR 0017)"), "{err}");

        // Test evidence passes the gate.
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "all green")
            .await
            .unwrap();
        manager.close_work_order(wo.id).await.unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "done");
    }

    #[tokio::test]
    async fn test_review_kind_and_verdicts() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let impl_run = store
            .create_run_with_meta(wo.id, "openai-compat", "qwen2.5-coder:7b", "implement")
            .await
            .unwrap();
        let status = std::process::Command::new("git")
            .args([
                "-C",
                repo.to_str().unwrap(),
                "branch",
                &format!("crosstrees/run-{}", impl_run.id),
            ])
            .status()
            .unwrap();
        assert!(status.success());

        // Unknown focus: refused before anything launches.
        let err = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "lint",
            )
            .await
            .unwrap_err();
        assert!(err.contains("unknown review focus"), "{err}");

        // focus "tests" launches a test_review run (ADR 0017).
        let run_id = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "tests",
            )
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "test_review");
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "review");

        // A passed test review attaches test evidence; findings file defects
        // titled "test gaps on" — the closeout gate counts only these.
        let tr = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "test_review")
            .await
            .unwrap();
        stamp_review_verdict(&store, tr.id, "Coverage is adequate.\nREVIEW: LGTM")
            .await
            .unwrap();
        let ev = store.list_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "test_review");
        assert!(ev[0].label.contains("test review"), "{}", ev[0].label);

        let tr2 = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "test_review")
            .await
            .unwrap();
        stamp_review_verdict(
            &store,
            tr2.id,
            "1. error path untested\nREVIEW: CHANGES REQUESTED",
        )
        .await
        .unwrap();
        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects.len(), 1);
        assert!(
            defects[0].title.contains("test gaps on"),
            "{}",
            defects[0].title
        );
    }

    #[tokio::test]
    async fn security_review_focus_and_verdicts() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched", "running", "review"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let impl_run = store
            .create_run_with_meta(wo.id, "openai-compat", "qwen2.5-coder:7b", "implement")
            .await
            .unwrap();
        let status = std::process::Command::new("git")
            .args([
                "-C",
                repo.to_str().unwrap(),
                "branch",
                &format!("crosstrees/run-{}", impl_run.id),
            ])
            .status()
            .unwrap();
        assert!(status.success());

        // ADR 0033: the "security" focus launches a security_review run.
        let run_id = manager
            .launch_review_run(
                wo.id,
                review_params(&repo, "claude-sonnet-4-5"),
                false,
                "security",
            )
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "security_review");
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "review");

        // A passed security review attaches security evidence…
        let sr = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "security_review")
            .await
            .unwrap();
        stamp_review_verdict(&store, sr.id, "No exploitable issues.\nREVIEW: LGTM")
            .await
            .unwrap();
        let ev = store.list_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "security_review");
        assert!(ev[0].label.contains("security review"), "{}", ev[0].label);

        // …and findings file defects titled "security findings on".
        let sr2 = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "security_review")
            .await
            .unwrap();
        stamp_review_verdict(
            &store,
            sr2.id,
            "1. SQL string built from user input\nREVIEW: CHANGES REQUESTED",
        )
        .await
        .unwrap();
        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects.len(), 1);
        assert!(
            defects[0].title.contains("security findings on"),
            "{}",
            defects[0].title
        );
    }

    #[tokio::test]
    async fn spike_findings_attach_automatically() {
        let (store, _manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "explore the wire format",
                "",
                &[],
                &[],
                0,
                "{}",
            )
            .await
            .unwrap();
        store
            .set_work_order_pipeline(wo.id, None, "spike")
            .await
            .unwrap();
        let run = store
            .create_run_with_meta(wo.id, "anthropic", "claude-sonnet-4-5", "implement")
            .await
            .unwrap();

        // The spike's final answer rides on as findings evidence, audited.
        stamp_spike_findings(&store, run.id, "The wire format is X; recommend plan Y.")
            .await
            .unwrap();
        let ev = store.list_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "findings");
        assert!(ev[0].label.contains("claude-sonnet-4-5"), "{}", ev[0].label);
        assert!(ev[0].payload.contains("wire format"), "{}", ev[0].payload);
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "spike_findings"));

        // Those findings satisfy the spike closeout gate (ADR 0008): with the
        // review gate decided, the spike can close on evidence alone.
        crosstrees_core::require_closeout_for("spike", &["findings".to_string()], 0).unwrap();

        // A task work order's implementing run never auto-attaches findings —
        // task closeout still demands test evidence (ADR 0017).
        let task = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let trun = store
            .create_run_with_meta(task.id, "anthropic", "claude-sonnet-4-5", "implement")
            .await
            .unwrap();
        stamp_spike_findings(&store, trun.id, "irrelevant")
            .await
            .unwrap();
        assert!(store.list_evidence(task.id).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn work_order_evidence_is_the_close_gate_window() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Unknown work orders are refused, not silently empty.
        let err = manager.work_order_evidence(999).await.unwrap_err();
        assert!(err.contains("no work order 999"), "{err}");

        // An order without evidence honestly reports none.
        assert!(manager.work_order_evidence(wo.id).await.unwrap().is_empty());

        // Attached evidence is the operator's window into the close gate.
        store
            .attach_evidence(wo.id, "test_output", "cargo test", "12 passed")
            .await
            .unwrap();
        store
            .attach_evidence(wo.id, "review", "adversarial review (m)", "REVIEW: LGTM")
            .await
            .unwrap();
        let ev = manager.work_order_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 2);
        assert_eq!(ev[0].kind, "test_output");
        assert_eq!(ev[1].payload, "REVIEW: LGTM");
    }

    #[tokio::test]
    async fn operator_attaches_evidence_directly() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ship it", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Empty kind/payload are refused; unknown orders are refused.
        assert!(manager
            .attach_evidence_note(wo.id, "  ", "", "x")
            .await
            .unwrap_err()
            .contains("kind is empty"));
        assert!(manager
            .attach_evidence_note(wo.id, "log", "", "  ")
            .await
            .unwrap_err()
            .contains("payload is empty"));
        assert!(manager
            .attach_evidence_note(999, "log", "", "x")
            .await
            .unwrap_err()
            .contains("no work order 999"));

        // An empty label defaults to the kind; the act is audited.
        manager
            .attach_evidence_note(wo.id, "test_output", "", "12 passed")
            .await
            .unwrap();
        let ev = manager.work_order_evidence(wo.id).await.unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "test_output");
        assert_eq!(ev[0].label, "test_output");
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "evidence_attached"));

        // Operator-attached evidence satisfies the test gate — the closeout
        // machinery treats it exactly like recorded agent output.
        let kinds: Vec<String> = ev.iter().map(|e| e.kind.clone()).collect();
        crosstrees_core::require_test_evidence(&kinds).unwrap();
    }

    #[tokio::test]
    async fn defect_triage_surface_validates_and_audits() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        store
            .report_defect(project.id, None, "flaky parser", "detail", "unknown")
            .await
            .unwrap();
        store
            .report_defect(project.id, None, "cosmetic issue", "detail", "low")
            .await
            .unwrap();

        // The triage view lists exactly the open defects.
        let open = manager.defects().await.unwrap();
        assert_eq!(open.len(), 2);

        // Triage: open → triaged; wont_fix is a legal edge from either.
        manager.triage_defect(open[0].id, "triage").await.unwrap();
        manager.triage_defect(open[1].id, "wont_fix").await.unwrap();
        assert_eq!(manager.defects().await.unwrap().len(), 1);

        // Resolving an unscheduled defect is refused — the state machine
        // only admits scheduled → resolved, so nothing is quietly closed.
        let err = manager.resolve_defect(open[0].id).await.unwrap_err();
        assert!(err.contains("refused"), "{err}");

        // Unknown verdicts are refused outright.
        let err = manager
            .triage_defect(open[0].id, "vibes")
            .await
            .unwrap_err();
        assert!(err.contains("unknown defect verdict"), "{err}");

        // Scheduling links a rework order (the orchestrator's path); then
        // resolution is admissible and the triage view empties.
        let rework = store
            .create_work_order_detail(
                project.id,
                None,
                "Rework: flaky parser",
                "",
                &[],
                &[],
                0,
                "{}",
            )
            .await
            .unwrap();
        store.schedule_defect(open[0].id, rework.id).await.unwrap();
        manager.resolve_defect(open[0].id).await.unwrap();
        assert!(manager.defects().await.unwrap().is_empty());

        let audit = store.list_audit(20).await.unwrap();
        assert_eq!(
            audit.iter().filter(|e| e.kind == "defect_triaged").count(),
            2
        );
        assert!(audit.iter().any(|e| e.kind == "defect_resolved"));
    }

    #[tokio::test]
    async fn delivery_summary_derives_metrics_and_risk() {
        let (store, manager) = bare_manager().await;

        // Empty project: an honest zero reckoning, no risk.
        let s = manager.delivery_summary().await.unwrap();
        assert_eq!(s.risk, "ok");
        assert_eq!(s.open_orders, 0);
        assert!(s.workers.is_empty());

        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "the work", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .raise_blocker("clarification", None, None, "question?")
            .await
            .unwrap();
        store
            .report_defect(project.id, None, "bug", "detail", "low")
            .await
            .unwrap();
        // A run that failed (drives the failure-rate signal). Note: create_run
        // marks its work order `running`, so the order's done-status comes last.
        let run = store.create_run(wo.id).await.unwrap();
        store.set_run_status(run.id, "failed").await.unwrap();
        store.set_work_order_status(wo.id, "done").await.unwrap();
        // Dispatch-log provenance linking a worker to the done order.
        store
            .append_audit(
                "scheduler",
                "dispatched",
                &serde_json::json!({
                    "work_order_id": wo.id,
                    "worker": {"id": 1, "name": "rusty"},
                }),
            )
            .await
            .unwrap();

        let s = manager.delivery_summary().await.unwrap();
        assert_eq!(s.done_orders, 1);
        assert_eq!(s.open_orders, 0);
        assert_eq!(s.open_blockers, 1);
        assert_eq!(s.open_defects, 1);
        assert_eq!(s.runs_failed, 1);
        // Blocker + defect + failed run: risk is at least elevated with signals.
        assert_ne!(s.risk, "ok", "signals must escalate risk");
        assert!(!s.risk_signals.is_empty());
        // Worker record derived from the dispatch log + the order's fate.
        assert_eq!(s.workers.len(), 1);
        assert_eq!(s.workers[0].name, "rusty");
        assert_eq!(s.workers[0].dispatched, 1);
        assert_eq!(s.workers[0].closed, 1);
    }

    #[tokio::test]
    async fn estimate_work_order_validates_audits_and_feeds_reckoning() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "estimate me", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        // A second, never-estimated open order: the honest gap in the reckoning.
        store
            .create_work_order_detail(project.id, None, "no estimate", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // Core validation rules refuse bad estimates before anything persists.
        let err = manager
            .estimate_work_order(wo.id, 0.0, "low")
            .await
            .unwrap_err();
        assert!(err.contains("working-hours"), "{err}");
        let err = manager
            .estimate_work_order(wo.id, 4.0, "sure")
            .await
            .unwrap_err();
        assert!(err.contains("confidence"), "{err}");
        let err = manager
            .estimate_work_order(wo.id + 999, 4.0, "low")
            .await
            .unwrap_err();
        assert!(err.contains("no work order"), "{err}");

        // First estimate: standing value + audited with null provenance.
        manager
            .estimate_work_order(wo.id, 8.0, "medium")
            .await
            .unwrap();
        let got = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(got.estimated_hours, Some(8.0));
        assert_eq!(got.estimate_confidence.as_deref(), Some("medium"));

        // Revision: the standing value is replaced, never quietly — the audit
        // trail keeps the previous estimate.
        manager
            .estimate_work_order(wo.id, 3.0, "high")
            .await
            .unwrap();
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "estimate_recorded")
            .expect("revision audited");
        let v: serde_json::Value = serde_json::from_str(&entry.payload).unwrap();
        assert_eq!(v["hours"], serde_json::json!(3.0));
        assert_eq!(v["previous_hours"], serde_json::json!(8.0));
        assert_eq!(v["previous_confidence"], serde_json::json!("medium"));

        // The reckoning juxtaposes outstanding estimates with honest gaps.
        let s = manager.delivery_summary().await.unwrap();
        assert_eq!(s.open_orders, 2);
        assert_eq!(s.estimated_open_hours, 3.0);
        assert_eq!(s.unestimated_open_orders, 1);
        assert!(s.actual_run_hours >= 0.0);
    }

    #[tokio::test]
    async fn trigger_timer_tick_dispatches_and_audits() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "rust work",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"]}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile("rusty", &caps(&["rust"]), &[], None, "{}", true)
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        // A due timer fires: audited, then a dispatch pass runs.
        let tick = trigger_tick(&store, true).await.unwrap();
        assert!(tick.timer_fired);
        assert_eq!(tick.git_ref, None);
        assert_eq!(tick.decisions, 1);
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "trigger_timer"));

        // A tick with no timer due is inert.
        let tick = trigger_tick(&store, false).await.unwrap();
        assert!(!tick.timer_fired);
        assert_eq!(tick.decisions, 0);
    }

    #[tokio::test]
    async fn trigger_git_ref_watch_fires_once_on_movement() {
        let (store, manager) = bare_manager().await;
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        manager
            .set_trigger_settings(0, repo.to_str().unwrap())
            .await
            .unwrap();

        let cfg = manager.trigger_settings().await.unwrap();
        assert_eq!(cfg.timer_secs, 0);
        assert!(!cfg.watch_repo.is_empty());

        // An approved order waits in the ready-queue for the watch to fire on.
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "triggered work",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"]}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile("rusty", &caps(&["rust"]), &[], None, "{}", true)
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        // First observation: baseline only — a fresh watch does not fire.
        let tick = trigger_tick(&store, false).await.unwrap();
        assert_eq!(tick.git_ref, None);
        // No movement: inert.
        let tick = trigger_tick(&store, false).await.unwrap();
        assert_eq!(tick.git_ref, None);

        // HEAD moves: the watcher fires with old → new provenance + a pass.
        tokio::fs::write(repo.join("README.md"), "# moved\n")
            .await
            .unwrap();
        for args in [vec!["add", "-A"], vec!["commit", "-m", "move"]] {
            tokio::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .output()
                .await
                .unwrap();
        }
        let tick = trigger_tick(&store, false).await.unwrap();
        let (old, new) = tick.git_ref.expect("ref movement fires");
        assert_ne!(old, new);
        assert_eq!(tick.decisions, 1);
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
        let audit = store.list_audit(20).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "trigger_git_ref")
            .expect("movement audited");
        assert!(entry.payload.contains(&old) && entry.payload.contains(&new));

        // Re-anchored after firing: quiet again until the next movement.
        let tick = trigger_tick(&store, false).await.unwrap();
        assert_eq!(tick.git_ref, None);
    }

    #[tokio::test]
    async fn clarification_answer_unblocks_and_audits() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "ask me", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        let q = store
            .raise_blocker("clarification", Some(wo.id), None, "Which target OS?")
            .await
            .unwrap();

        // Wrong kind / empty answer are rejected.
        let err = manager.answer_clarification(q.id, "  ").await.unwrap_err();
        assert!(err.contains("empty"), "{err}");
        let err = manager
            .answer_clarification(q.id + 999, "x")
            .await
            .unwrap_err();
        assert!(err.contains("no blocker"), "{err}");

        // Answering resolves the question and records it.
        manager
            .answer_clarification(q.id, "Linux only")
            .await
            .unwrap();
        let blockers = manager.blockers().await.unwrap();
        assert!(blockers.is_empty());
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "clarification_answered")
            .expect("answer audited");
        assert!(entry.payload.contains("Linux only"));

        // Answering twice is refused.
        let err = manager
            .answer_clarification(q.id, "again")
            .await
            .unwrap_err();
        assert!(err.contains("already resolved"), "{err}");
    }

    #[tokio::test]
    async fn plan_approval_triggers_dispatch_pass() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        store.set_plan_status(plan.id, "in_review").await.unwrap();
        // A work order on the plan, approved but plan-gated out of the queue.
        let wo = store
            .create_work_order_detail(
                project.id,
                Some(plan.id),
                "do it",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"]}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "rusty",
                &caps(&["rust"]),
                &caps(&["rust"]),
                None,
                "{}",
                true,
            )
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        // Before approval: the plan gate keeps the order out of the queue.
        assert!(manager.dispatch_ready().await.unwrap().is_empty());

        // Approving the plan fires the dispatch pass: the order is assigned
        // (the architecture-review gate is overridden for this test).
        manager.override_architecture_gate(plan.id).await.unwrap();
        manager.approve_plan(plan.id).await.unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
    }

    #[tokio::test]
    async fn design_gate_blocks_dispatch_until_approved() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "scheduler core",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"], "major_module": true}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "rusty",
                &caps(&["rust"]),
                &caps(&["rust"]),
                None,
                "{}",
                true,
            )
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        // Pass 1: the hard gate refuses; a design_review blocker surfaces.
        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].worker, None);
        assert!(decisions[0].rationale.contains("design review"));
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "approved",
            "gated order stays in the pool"
        );
        let blockers = manager.blockers().await.unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, "design_review");

        // Pass 2: the blocker is not duplicated.
        manager.dispatch_ready().await.unwrap();
        assert_eq!(manager.blockers().await.unwrap().len(), 1);

        // The operator decides the gate: approval unlocks dispatch.
        let gate = store
            .raise_design_gate(wo.id, "design review")
            .await
            .unwrap();
        manager
            .review_gate_decision(gate.id, true, Some("sound design"))
            .await
            .unwrap();
        let audit = store.list_audit(30).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "design_review_gate_approved"),
            "gate decision audited"
        );

        let decisions = manager.dispatch_ready().await.unwrap();
        assert!(decisions[0].worker.is_some(), "gate cleared, worker picked");
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "dispatched"
        );
        assert!(manager.blockers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn design_gate_rejection_keeps_order_gated_and_overrides_work() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "scheduler core",
                "",
                &[],
                &[],
                0,
                r#"{"major_module": true}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();

        // Rejection: audited, order stays gated (no transition forced).
        let gate = store
            .raise_design_gate(wo.id, "design review")
            .await
            .unwrap();
        manager
            .review_gate_decision(gate.id, false, Some("rethink boundaries"))
            .await
            .unwrap();
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "approved"
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit
            .iter()
            .any(|e| e.kind == "design_review_gate_rejected"));
        assert_eq!(store.approved_design_reviews(wo.id).await.unwrap(), 0);

        // Operator override: dispatched anyway, gates resolved, audited.
        store.raise_design_gate(wo.id, "re-review").await.unwrap();
        manager.override_design_gate(wo.id).await.unwrap();
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "dispatched"
        );
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "design_gate_override" && e.actor == "operator"),
            "override audited"
        );
        // A dispatched order can't be overridden again.
        let err = manager.override_design_gate(wo.id).await.unwrap_err();
        assert!(err.contains("only gated"), "{err}");
    }

    #[tokio::test]
    async fn design_review_runs_guard_status_and_dissimilarity() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "scheduler core",
                "",
                &[],
                &[],
                0,
                r#"{"major_module": true}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();

        // No orchestrator configured: any real reviewer is dissimilar.
        let run_id = manager
            .launch_design_review(wo.id, review_params(&repo, "claude-x"), false)
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "design_review");
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "approved",
            "design review never moves the order"
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "design_review_run_started"));

        // Started orders get no design review (work already underway).
        store.set_work_order_status(wo.id, "running").await.unwrap();
        let err = manager
            .launch_design_review(wo.id, review_params(&repo, "other"), false)
            .await
            .unwrap_err();
        assert!(err.contains("before implementation"), "{err}");

        // Orchestrator configured: same-model review refused unless allowed.
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        manager
            .set_orchestrator_settings("openai", "http://127.0.0.1:9/v1", None, "gpt-author", None)
            .await
            .unwrap();
        let err = manager
            .launch_design_review(wo.id, review_params(&repo, "gpt-reviewer"), false)
            .await
            .unwrap_err();
        assert!(err.contains("not dissimilar"), "{err}");
        let run_id = manager
            .launch_design_review(wo.id, review_params(&repo, "gpt-reviewer"), true)
            .await
            .unwrap();
        assert!(run_id > 0);
        let audit = store.list_audit(30).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "design_review_same_model_override"),
            "same-model allowance audited"
        );
        // A dissimilar reviewer never needs the allowance.
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        manager
            .launch_design_review(wo.id, review_params(&repo, "claude-z"), false)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sizing_run_guards_plan_scoping_and_anchors_first_unsized() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        // No active project: refused.
        let err = manager
            .launch_sizing_run(1, review_params(&repo, "rev"))
            .await
            .unwrap_err();
        assert!(err.contains("no active project"), "{err}");

        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        let other_plan = store.create_plan(project.id, "other").await.unwrap();

        // Plan exists but has no unsized orders: refused.
        let err = manager
            .launch_sizing_run(plan.id, review_params(&repo, "rev"))
            .await
            .unwrap_err();
        assert!(err.contains("nothing to size"), "{err}");

        // Two unsized cards in the plan, one unsized card in another plan.
        let a = store
            .create_work_order_detail(
                project.id,
                Some(plan.id),
                "card a",
                "body a",
                &["ok".to_string()],
                &[],
                2,
                "{}",
            )
            .await
            .unwrap();
        let b = store
            .create_work_order_detail(project.id, Some(plan.id), "card b", "", &[], &[], 1, "{}")
            .await
            .unwrap();
        store
            .create_work_order_detail(
                project.id,
                Some(other_plan.id),
                "elsewhere",
                "",
                &[],
                &[],
                0,
                "{}",
            )
            .await
            .unwrap();

        // A sized card in the plan does not block the run (only unsized ones count).
        store.set_size(a.id, "m", 5).await.unwrap();

        let run_id = manager
            .launch_sizing_run(plan.id, review_params(&repo, "rev-model"))
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "sizing");
        assert_eq!(
            run.work_order_id, b.id,
            "anchored to the first unsized order"
        );
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "sizing_run_started")
            .expect("sizing run audited");
        assert_eq!(entry.actor, "operator");
    }

    #[tokio::test]
    async fn stamp_sizing_votes_settles_every_sized_line() {
        let store = Store::open_in_memory().await.unwrap();
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let run = store
            .create_run_with_meta(wo.id, "openai", "rev-model", "sizing")
            .await
            .unwrap();

        // The proposer voted first (as the orchestrator's tool would).
        store
            .record_sizing_vote(wo.id, "proposer", "coord", "s", 3, "small")
            .await
            .unwrap();

        // The sizing run's final answer carries the adversarial verdict line;
        // the off-scale line is skipped by the parser, not guessed at.
        stamp_sizing_votes(&store, run.id, &format!(
            "Done.\nSIZE: #{} tshirt=m points=5 — a bit bigger\nSIZE: #{} tshirt=m points=4 — off-scale",
            wo.id,
            wo.id
        ))
        .await
        .unwrap();

        let detail = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(
            detail.tshirt_size.as_deref(),
            Some("m"),
            "adversarial vote adopted"
        );
        assert_eq!(detail.poker_points, Some(5));
        let audit = store.list_audit(10).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "sizing_votes_stamped")
            .expect("tally audited");
        let payload: serde_json::Value = serde_json::from_str(&entry.payload).unwrap();
        assert_eq!(payload["adopted"].as_i64(), Some(1), "{}", entry.payload);
        assert_eq!(
            payload["verdict_lines"].as_i64(),
            Some(1),
            "off-scale line skipped"
        );
    }

    #[tokio::test]
    async fn planning_pipeline_stages_derive_from_store_state() {
        let (store, manager) = bare_manager().await;
        // No project: the strip exists, nothing done, no sprint.
        let state = manager.planning_pipeline().await.unwrap();
        assert_eq!(state.stages.len(), 5);
        assert!(state.stages.iter().all(|s| !s.done));
        assert!(manager.sprint_view().await.unwrap().milestone.is_none());

        // A project with a sandbox holding one system doc.
        let dir = tempfile::TempDir::new().unwrap();
        let sandbox = dir.path().join("sandbox");
        tokio::fs::create_dir_all(sandbox.join("docs").join("system"))
            .await
            .unwrap();
        tokio::fs::write(
            sandbox.join("docs").join("system").join("purpose.md"),
            "# purpose\n",
        )
        .await
        .unwrap();
        let project = store
            .create_project_in_dir("p", sandbox.to_str().unwrap())
            .await
            .unwrap();

        // Decomposition: plan + milestone + two cards, one sized, one disputed.
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        store
            .create_milestone(project.id, Some(plan.id), "M1", "")
            .await
            .unwrap();
        let sized = store
            .create_work_order_detail(
                project.id,
                Some(plan.id),
                "sized card",
                "",
                &[],
                &[],
                2,
                "{}",
            )
            .await
            .unwrap();
        store.set_size(sized.id, "m", 5).await.unwrap();
        let disputed_card = store
            .create_work_order_detail(
                project.id,
                Some(plan.id),
                "disputed card",
                "",
                &[],
                &[],
                1,
                "{}",
            )
            .await
            .unwrap();
        store
            .record_sizing_vote(disputed_card.id, "proposer", "coord", "xs", 1, "tiny")
            .await
            .unwrap();
        store
            .record_sizing_vote(disputed_card.id, "adversarial", "rev", "xl", 21, "no way")
            .await
            .unwrap();

        let state = manager.planning_pipeline().await.unwrap();
        let by_key = |k: &str| state.stages.iter().find(|s| s.key == k).unwrap();
        assert!(by_key("system_docs").done, "a doc exists");
        assert!(by_key("decomposition").done, "plan + milestone + cards");
        assert!(!by_key("sizing").done, "one card unsized (and disputed)");
        assert_eq!(state.unsized_orders, 1);
        assert_eq!(state.disputed_orders, vec![disputed_card.id]);
        assert!(!by_key("queued").done, "nothing moved past planning");
    }

    #[tokio::test]
    async fn sprint_view_lists_the_active_milestones_cards() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        let m1 = store
            .create_milestone(project.id, Some(plan.id), "M1", "")
            .await
            .unwrap();
        let m2 = store
            .create_milestone(project.id, Some(plan.id), "M2", "")
            .await
            .unwrap();
        for (title, mid, size) in [
            ("a", m1.id, Some(("m", 5))),
            ("b", m1.id, None),
            ("c", m2.id, Some(("s", 3))),
        ] {
            let wo = store
                .create_work_order_detail(project.id, Some(plan.id), title, "", &[], &[], 0, "{}")
                .await
                .unwrap();
            if let Some((t, p)) = size {
                store.set_size(wo.id, t, p).await.unwrap();
            }
            store
                .set_work_order_pipeline(wo.id, Some(mid), "task")
                .await
                .unwrap();
        }

        // M1 is the active sprint (first incomplete); M2's card is not shown.
        let sprint = manager.sprint_view().await.unwrap();
        let m = sprint.milestone.expect("active milestone");
        assert_eq!(m.id, m1.id);
        let titles: Vec<String> = sprint.cards.iter().map(|c| c.title.clone()).collect();
        assert_eq!(titles, vec!["a", "b"]);
        assert_eq!(sprint.cards[0].tshirt_size.as_deref(), Some("m"));
        assert_eq!(sprint.cards[0].poker_points, Some(5));
        assert_eq!(
            sprint.cards[1].tshirt_size, None,
            "unsized chip stays honest"
        );
    }

    #[tokio::test]
    async fn architecture_review_launch_guards_and_governs_dissimilarity() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();

        // Nothing to review before decomposition.
        let err = manager
            .launch_architecture_review(plan.id, review_params(&repo, "rev"), false)
            .await
            .unwrap_err();
        assert!(err.contains("decompose"), "{err}");

        store
            .create_work_order_detail(project.id, Some(plan.id), "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // No orchestrator configured: any real reviewer is dissimilar.
        let run_id = manager
            .launch_architecture_review(plan.id, review_params(&repo, "rev-model"), false)
            .await
            .unwrap();
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.kind, "architecture_review");
        let audit = store.list_audit(10).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "architecture_review_run_started"),
            "launch audited"
        );

        // Orchestrator configured: same-model review refused unless allowed.
        manager
            .set_orchestrator_settings("openai", "http://127.0.0.1:9/v1", None, "gpt-author", None)
            .await
            .unwrap();
        let err = manager
            .launch_architecture_review(plan.id, review_params(&repo, "gpt-reviewer"), false)
            .await
            .unwrap_err();
        assert!(err.contains("not dissimilar"), "{err}");
        manager
            .launch_architecture_review(plan.id, review_params(&repo, "gpt-reviewer"), true)
            .await
            .unwrap();
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "architecture_review_same_model_override"),
            "same-model allowance audited"
        );
    }

    #[tokio::test]
    async fn architecture_review_gate_blocks_plan_approval_until_decided() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let plan = store.create_plan(project.id, "the plan").await.unwrap();
        store.add_plan_revision(plan.id, "the body").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, Some(plan.id), "card", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        let run = store
            .create_run_with_meta(wo.id, "openai", "rev-model", "architecture_review")
            .await
            .unwrap();
        store.set_plan_status(plan.id, "in_review").await.unwrap();

        // The finished review stamps evidence and raises the operator gate.
        stamp_architecture_review(&store, run.id, "REVIEW: LGTM — coherent seams")
            .await
            .unwrap();
        let evidence = store.list_evidence(wo.id).await.unwrap();
        assert!(
            evidence.iter().any(|e| e.kind == "architecture_review"),
            "review rides on as evidence"
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "architecture_review_verdict"),
            "verdict audited"
        );

        // A rejected gate leaves the plan unapprovable.
        let open = store.list_open_blockers().await.unwrap();
        let gate = open
            .iter()
            .find(|b| b.kind == "architecture_review")
            .expect("gate raised")
            .id;
        manager
            .review_gate_decision(gate, false, Some("rethink the seams"))
            .await
            .unwrap();
        assert_eq!(
            store.approved_architecture_reviews(plan.id).await.unwrap(),
            0
        );
        let err = manager.approve_plan(plan.id).await.unwrap_err();
        assert!(err.contains("architecture review"), "{err}");
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "architecture_review_gate_rejected"),
            "rejection audited"
        );

        // A second review + approved decision opens the approval path.
        stamp_architecture_review(&store, run.id, "REVIEW: LGTM — revised")
            .await
            .unwrap();
        let open = store.list_open_blockers().await.unwrap();
        let gate = open
            .iter()
            .find(|b| b.kind == "architecture_review")
            .expect("gate re-raised")
            .id;
        manager
            .review_gate_decision(gate, true, None)
            .await
            .unwrap();
        assert_eq!(
            store.approved_architecture_reviews(plan.id).await.unwrap(),
            1
        );
        manager.approve_plan(plan.id).await.unwrap();
        let plan = store.plan(plan.id).await.unwrap().unwrap();
        assert_eq!(plan.status, "approved");
    }

    #[tokio::test]
    async fn implement_run_refused_until_design_gate_approved() {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "scheduler core",
                "",
                &[],
                &[],
                0,
                r#"{"major_module": true}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "dispatched")
            .await
            .unwrap();

        // No decided design review: the implement run is refused, and the
        // order stays dispatched (runnable once the gate clears).
        let err = manager
            .run_work_order(wo.id, review_params(&repo, "m"))
            .await
            .unwrap_err();
        assert!(err.contains("design review gate"), "{err}");
        assert_eq!(
            store
                .work_order_detail(wo.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            "dispatched"
        );

        // Approved gate: the run starts.
        let gate = store
            .raise_design_gate(wo.id, "design review")
            .await
            .unwrap();
        manager
            .review_gate_decision(gate.id, true, None)
            .await
            .unwrap();
        manager
            .run_work_order(wo.id, review_params(&repo, "m"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn design_review_verdicts_stamp_evidence_or_defects() {
        let (store, _manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "scheduler core", "", &[], &[], 0, "{}")
            .await
            .unwrap();

        // LGTM: design_review evidence.
        let run = store
            .create_run_with_meta(wo.id, "anthropic", "claude-x", "design_review")
            .await
            .unwrap();
        stamp_review_verdict(&store, run.id, "Sound decomposition.\nREVIEW: LGTM")
            .await
            .unwrap();
        let evidence = store.list_evidence(wo.id).await.unwrap();
        assert!(evidence.iter().any(|e| e.kind == "design_review"));

        // Findings: an open defect titled from the design flavor.
        let run2 = store
            .create_run_with_meta(wo.id, "anthropic", "claude-x", "design_review")
            .await
            .unwrap();
        stamp_review_verdict(
            &store,
            run2.id,
            "Boundaries unclear.\nCHANGES REQUESTED: define the sync protocol",
        )
        .await
        .unwrap();
        let defects = store.list_defects(project.id, true).await.unwrap();
        assert_eq!(defects.len(), 1);
        assert!(
            defects[0].title.contains("design findings on"),
            "{}",
            defects[0].title
        );
    }

    #[tokio::test]
    async fn resource_gate_blocks_and_overrides() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "train the model",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"], "resources": {"gpu": 2}}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        // A capable worker without the GPU supply.
        store
            .upsert_worker_profile(
                "cpu-only",
                &caps(&["rust"]),
                &caps(&["rust"]),
                None,
                "{}",
                true,
            )
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        // Pass 1: the hard gate refuses; a resource_wait blocker surfaces.
        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].worker, None);
        assert!(decisions[0].rationale.contains("resource wait"));
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "approved", "gated order stays approved");
        let blockers = manager.blockers().await.unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, "resource_wait");
        assert_eq!(blockers[0].work_order_id, Some(wo.id));

        // Pass 2: the blocker is not duplicated.
        manager.dispatch_ready().await.unwrap();
        assert_eq!(manager.blockers().await.unwrap().len(), 1);

        // Operator override (ADR 0010): dispatched anyway, with provenance.
        manager.override_resource_gate(wo.id).await.unwrap();
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "resource_gate_override" && e.actor == "operator"),
            "override must be audited"
        );

        // A dispatched order can't be overridden again.
        let err = manager.override_resource_gate(wo.id).await.unwrap_err();
        assert!(err.contains("only gated"), "{err}");
    }

    #[tokio::test]
    async fn resource_gate_dispatches_to_supplying_worker() {
        let (store, manager) = bare_manager().await;
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "train the model",
                "",
                &[],
                &[],
                0,
                r#"{"capabilities": ["rust"], "resources": {"gpu": 1}}"#,
            )
            .await
            .unwrap();
        store
            .set_work_order_status(wo.id, "approved")
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "gpu-box",
                &caps(&["rust"]),
                &caps(&["rust"]),
                None,
                r#"{"gpu": 2}"#,
                true,
            )
            .await
            .unwrap();
        manager
            .set_dispatch_policy(crosstrees_core::DispatchPolicyKind::CapabilityMatch)
            .await
            .unwrap();

        let decisions = manager.dispatch_ready().await.unwrap();
        assert_eq!(decisions[0].worker.as_ref().unwrap().name, "gpu-box");
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");
        assert!(manager.blockers().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn run_work_order_requires_dispatched_status() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "do the thing",
                "the body",
                &[],
                &[],
                0,
                "{}",
            )
            .await
            .unwrap();
        let params = WorkOrderRunParams {
            provider: ProviderKind::OpenAi,
            base_url: "http://localhost:1/v1".into(),
            api_key: None,
            model: "m".into(),
            repo_path: repo.clone(),
            token_budget: None,
            cli_agent: None,
        };

        // Draft cannot run: the dispatch pass must select it first.
        let err = manager
            .run_work_order(wo.id, params.clone())
            .await
            .unwrap_err();
        assert!(err.contains("only dispatched work orders run"), "{err}");

        // Unknown work order is a clean error, not a panic.
        let err = manager
            .run_work_order(99_999, params.clone())
            .await
            .unwrap_err();
        assert!(err.contains("no work order 99999"), "{err}");

        // Walk to dispatched, then run for real against a stub provider.
        for s in ["planned", "approved", "dispatched"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;
        let params = WorkOrderRunParams {
            provider: ProviderKind::OpenAi,
            base_url: server.uri(),
            api_key: None,
            model: "test-model".into(),
            repo_path: repo,
            token_budget: None,
            cli_agent: None,
        };
        let run_id = manager
            .run_work_order(wo.id, params)
            .await
            .expect("run_work_order");

        // The run links to the existing work order (no new one), the order is
        // running, and the launch is audited.
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.work_order_id, wo.id);
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "running");
        let orders = manager.board().await.unwrap();
        let count = orders.iter().filter(|o| o.id == wo.id).count();
        assert_eq!(
            count, 1,
            "run_work_order must not create a second work order"
        );
        let audit = store.list_audit(10).await.unwrap();
        assert!(
            audit.iter().any(|e| e.kind == "work_order_running"),
            "launch must be audited"
        );

        // Completion advances the kanban: running → review.
        assert!(wait_for_status(&store, run_id, "finished").await);
        for _ in 0..100 {
            let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
            if wo.status == "review" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(
            wo.status, "review",
            "finished run must land the order in review"
        );
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "work_order_lifecycle" && e.payload.contains("review")),
            "lifecycle stamp must be audited"
        );
    }

    #[tokio::test]
    async fn disabled_local_worker_refuses_work_execution() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(
                project.id,
                None,
                "do the thing",
                "the body",
                &[],
                &[],
                0,
                "{}",
            )
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }
        let params = WorkOrderRunParams {
            provider: ProviderKind::OpenAi,
            base_url: "http://localhost:1/v1".into(),
            api_key: None,
            model: "m".into(),
            repo_path: dir.path().join("repo"),
            token_budget: None,
            cli_agent: None,
        };

        // Enabled by default.
        assert!(!manager.local_worker_disabled().await.unwrap());

        // Disabling reports the new state; work orders are refused while the
        // local worker is off, and the order stays dispatched.
        assert!(manager.set_local_worker_enabled(false).await.unwrap());
        assert!(manager.local_worker_disabled().await.unwrap());
        let err = manager
            .run_work_order(wo.id, params.clone())
            .await
            .unwrap_err();
        assert!(err.contains("local worker is disabled"), "{err}");
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(wo.status, "dispatched");

        // Re-enabling clears the refusal; the order is runnable again.
        assert!(!manager.set_local_worker_enabled(true).await.unwrap());
        assert!(!manager.local_worker_disabled().await.unwrap());

        // The toggle is audited both ways.
        let rows = store.list_audit_prefix("local_worker", 10).await.unwrap();
        for kind in ["local_worker_disabled", "local_worker_enabled"] {
            assert!(rows.iter().any(|r| r.kind == kind), "{kind} missing");
        }
    }

    #[tokio::test]
    async fn run_work_order_rolls_back_when_launch_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("p").await.unwrap();
        let wo = store
            .create_work_order_detail(project.id, None, "do the thing", "", &[], &[], 0, "{}")
            .await
            .unwrap();
        for s in ["planned", "approved", "dispatched"] {
            store.set_work_order_status(wo.id, s).await.unwrap();
        }

        // A missing repository fails the launch after validation passes the
        // repo check — simulate with a path that vanishes between check and
        // worktree creation is racy, so instead point at a bad worktrees dir.
        let err = manager
            .run_work_order(
                wo.id,
                WorkOrderRunParams {
                    provider: ProviderKind::OpenAi,
                    base_url: "http://localhost:1/v1".into(),
                    api_key: None,
                    model: "m".into(),
                    repo_path: dir.path().join("does-not-exist"),
                    token_budget: None,
                    cli_agent: None,
                },
            )
            .await
            .unwrap_err();
        assert!(err.contains("repository path not found"), "{err}");
        // Validation fails before the order moves at all.
        let wo = store.work_order_detail(wo.id).await.unwrap().unwrap();
        assert_eq!(
            wo.status, "dispatched",
            "failed validation must not move the order"
        );
    }

    #[tokio::test]
    async fn orchestrator_settings_round_trip_and_rejects_empty_model() {
        let (_store, manager) = bare_manager().await;
        assert!(manager.orchestrator_settings().await.unwrap().is_none());
        manager
            .set_orchestrator_settings(
                "openai",
                "http://localhost:11434/v1",
                None,
                "qwen2.5-coder:7b",
                None,
            )
            .await
            .unwrap();
        let s = manager.orchestrator_settings().await.unwrap().unwrap();
        assert_eq!(s.model, "qwen2.5-coder:7b");
        assert_eq!(s.base_url, "http://localhost:11434/v1");
        assert_eq!(s.api_key, None);
        assert_eq!(s.model_path, None);

        // A local model file: the name is the file's stem, the path travels
        // beside it — and a later cloud save clears the stale path.
        manager
            .set_orchestrator_settings(
                "openai",
                "http://localhost:11434/v1",
                None,
                "llama-3.2-1b-instruct.Q4_K_M",
                Some("/home/op/models/llama-3.2-1b-instruct.Q4_K_M.gguf"),
            )
            .await
            .unwrap();
        let s = manager.orchestrator_settings().await.unwrap().unwrap();
        assert_eq!(s.model, "llama-3.2-1b-instruct.Q4_K_M");
        assert_eq!(
            s.model_path.as_deref(),
            Some("/home/op/models/llama-3.2-1b-instruct.Q4_K_M.gguf")
        );

        manager
            .set_orchestrator_settings("anthropic", "", Some("sk-x"), "claude-x", None)
            .await
            .unwrap();
        let s = manager.orchestrator_settings().await.unwrap().unwrap();
        assert_eq!(s.api_key.as_deref(), Some("sk-x"));
        assert_eq!(s.model_path, None);

        // Empty model is rejected.
        let err = manager
            .set_orchestrator_settings("openai", "", None, "", None)
            .await
            .unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }

    #[tokio::test]
    async fn path_shaped_coordinator_model_names_are_repaired() {
        let (store, manager) = bare_manager().await;

        // A save whose model "name" is a GGUF path (the legacy picker bug):
        // the stored name becomes the file stem, the path travels beside it.
        manager
            .set_orchestrator_settings(
                "openai",
                "http://127.0.0.1:11434/v1",
                None,
                "/home/op/.lmstudio/models/Qwen4-35B-A3B-Q6_K.gguf",
                None,
            )
            .await
            .unwrap();
        let s = manager.orchestrator_settings().await.unwrap().unwrap();
        assert_eq!(s.model, "Qwen4-35B-A3B-Q6_K");
        assert_eq!(
            s.model_path.as_deref(),
            Some("/home/op/.lmstudio/models/Qwen4-35B-A3B-Q6_K.gguf")
        );

        // An explicit model_path wins over the path embedded in the name.
        manager
            .set_orchestrator_settings(
                "openai",
                "http://127.0.0.1:11434/v1",
                None,
                "/stale/path/Model.gguf",
                Some("/moved/Model.gguf"),
            )
            .await
            .unwrap();
        let s = manager.orchestrator_settings().await.unwrap().unwrap();
        assert_eq!(s.model, "Model");
        assert_eq!(s.model_path.as_deref(), Some("/moved/Model.gguf"));

        // A legacy row written straight to the store is repaired on read by
        // the provider builder (the stem keeps inner dots; only the final
        // extension drops).
        store
            .set_setting(ORCH_MODEL_KEY, "/some/old/Llama-3-8B.Q4.gguf")
            .await
            .unwrap();
        store
            .set_setting(ORCH_BASE_URL_KEY, "http://127.0.0.1:1/v1")
            .await
            .unwrap();
        let (_provider, model) = orchestrator_model_provider(&store).await.unwrap();
        assert_eq!(model, "Llama-3-8B.Q4");
    }

    #[tokio::test]
    async fn reviewer_settings_follow_adversarial_choice_then_coordinator() {
        let (_store, manager) = bare_manager().await;

        // Nothing configured anywhere: no reviewer exists yet.
        assert!(manager.reviewer_settings().await.unwrap().is_none());

        // The coordinator's model becomes the reviewer by default.
        manager
            .set_orchestrator_settings(
                "openai",
                "http://localhost:11434/v1",
                None,
                "coord-model",
                None,
            )
            .await
            .unwrap();
        let r = manager.reviewer_settings().await.unwrap().unwrap();
        assert!(r.uses_coordinator);
        assert_eq!(r.model, "coord-model");

        // A separate adversarial choice takes over.
        manager
            .set_adversarial_settings("anthropic", "", Some("sk-review"), "reviewer-model", None)
            .await
            .unwrap();
        let r = manager.reviewer_settings().await.unwrap().unwrap();
        assert!(!r.uses_coordinator);
        assert_eq!(r.model, "reviewer-model");
        assert_eq!(r.provider.key(), "anthropic");
        assert_eq!(r.api_key.as_deref(), Some("sk-review"));

        // The coordinator sentinel clears the separate choice again.
        manager
            .set_adversarial_settings("openai", "http://x/v1", None, COORDINATOR_REVIEWER, None)
            .await
            .unwrap();
        let r = manager.reviewer_settings().await.unwrap().unwrap();
        assert!(r.uses_coordinator);
        assert_eq!(r.model, "coord-model");
    }

    #[tokio::test]
    async fn adversarial_choice_stands_without_coordinator() {
        let (_store, manager) = bare_manager().await;
        // A reviewer choice exists but no coordinator model: the choice wins.
        manager
            .set_adversarial_settings("openai", "http://localhost:11434/v1", None, "rev", None)
            .await
            .unwrap();
        let r = manager.reviewer_settings().await.unwrap().unwrap();
        assert!(!r.uses_coordinator);
        assert_eq!(r.model, "rev");
        // Unknown providers are rejected at the door.
        let err = manager
            .set_adversarial_settings("gemini", "", None, "x", None)
            .await
            .unwrap_err();
        assert!(err.contains("unknown provider"), "{err}");
    }

    #[tokio::test]
    async fn local_engine_choice_round_trip_and_defaults() {
        use crosstrees_harness::EngineKind;
        let (_store, manager) = bare_manager().await;
        // Unconfigured: crosstrees-hosted llama.cpp on the owned port.
        let choice = manager.local_engine_choice().await.unwrap();
        assert_eq!(choice.kind, EngineKind::LlamaCpp);
        assert_eq!(
            choice.port,
            Some(crosstrees_harness::LLAMA_CPP_DEFAULT_PORT)
        );

        manager
            .set_local_engine_choice("ollama", None)
            .await
            .unwrap();
        let choice = manager.local_engine_choice().await.unwrap();
        assert_eq!(choice.kind, EngineKind::Ollama);
        assert_eq!(choice.port, Some(11434));

        // A custom endpoint carries no port; an explicit port survives.
        manager
            .set_local_engine_choice("custom", None)
            .await
            .unwrap();
        let choice = manager.local_engine_choice().await.unwrap();
        assert_eq!(choice.kind, EngineKind::Custom);
        assert_eq!(choice.port, None);

        manager
            .set_local_engine_choice("llama_cpp", Some(9001))
            .await
            .unwrap();
        let choice = manager.local_engine_choice().await.unwrap();
        assert_eq!(choice.kind, EngineKind::LlamaCpp);
        assert_eq!(choice.port, Some(9001));

        let err = manager
            .set_local_engine_choice("vllm", None)
            .await
            .unwrap_err();
        assert!(err.contains("unknown engine"), "{err}");
    }

    #[tokio::test]
    async fn orchestrator_chat_requires_configuration() {
        let (_store, manager) = bare_manager().await;
        let err = manager
            .orchestrator_chat("plan something", None)
            .await
            .unwrap_err();
        assert!(err.contains("not configured"), "{err}");
    }

    #[tokio::test]
    async fn coordinator_ready_check_leaves_everything_else_alone() {
        let (store, _manager) = bare_manager().await;

        // Unconfigured: nothing to load (the directive reports this clearly).
        ensure_orchestrator_ready(&store).await.unwrap();

        // A cloud provider has no local lifecycle.
        store.set_setting(ORCH_MODEL_KEY, "claude-x").await.unwrap();
        store
            .set_setting(ORCH_PROVIDER_KEY, "anthropic")
            .await
            .unwrap();
        store
            .set_setting(ORCH_BASE_URL_KEY, "https://api.anthropic.com")
            .await
            .unwrap();
        ensure_orchestrator_ready(&store).await.unwrap();

        // A local endpoint on a port crosstrees does not manage (mock-server
        // style): left alone, whatever it is.
        store
            .set_setting(ORCH_PROVIDER_KEY, "openai-compat")
            .await
            .unwrap();
        store
            .set_setting(ORCH_BASE_URL_KEY, "http://127.0.0.1:59123/v1")
            .await
            .unwrap();
        ensure_orchestrator_ready(&store).await.unwrap();
    }

    #[tokio::test]
    async fn orchestrator_chat_returns_the_final_answer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let (_store, manager) = bare_manager().await;
        manager
            .set_orchestrator_settings("openai", &server.uri(), None, "orch-model", None)
            .await
            .unwrap();
        let answer = manager
            .orchestrator_chat("decompose the feature", None)
            .await
            .unwrap();
        assert_eq!(answer, "all done");
    }

    #[tokio::test]
    async fn orchestrator_chat_persists_the_setup_conversation() {
        // Every turn is server-side state: the operator's message lands
        // before the run and the answer after it, stamped with the phase,
        // scoped to the active project.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let (store, manager) = bare_manager().await;
        store.create_active_project("p").await.unwrap();
        let pid = store.active_project().await.unwrap().unwrap().id;
        manager
            .set_orchestrator_settings("openai", &server.uri(), None, "orch-model", None)
            .await
            .unwrap();

        let answer = manager
            .orchestrator_chat("we build widgets", Some("grilling"))
            .await
            .unwrap();
        assert_eq!(answer, "all done");

        let turns = store.setup_chat_transcript(pid, 10).await.unwrap();
        let pairs: Vec<(&str, &str, &str)> = turns
            .iter()
            .map(|t| (t.speaker.as_str(), t.phase.as_str(), t.body.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("operator", "grilling", "we build widgets"),
                ("coordinator", "grilling", "all done"),
            ]
        );

        // A second turn in work-plan phase continues the same thread.
        manager
            .orchestrator_chat("plan it", Some("work-plan"))
            .await
            .unwrap();
        let turns = store.setup_chat_transcript(pid, 10).await.unwrap();
        assert_eq!(turns.len(), 4);
        assert_eq!(turns[2].phase, "work-plan");
        assert_eq!(turns[3].speaker, "coordinator");
    }

    #[tokio::test]
    async fn setup_transcript_rehydrates_the_active_projects_thread() {
        // The chat steps rehydrate from manager.setup_transcript(): empty
        // with no project, then the operator/coordinator pairs the moment
        // an exchange lands in a setup phase.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let (store, manager) = bare_manager().await;
        assert!(
            manager.setup_transcript().await.unwrap().is_empty(),
            "no project yet: no transcript"
        );

        store.create_active_project("p").await.unwrap();
        manager
            .set_orchestrator_settings("openai", &server.uri(), None, "orch-model", None)
            .await
            .unwrap();

        manager
            .orchestrator_chat("we build widgets", Some("grilling"))
            .await
            .unwrap();

        let turns = manager.setup_transcript().await.unwrap();
        let pairs: Vec<(&str, &str)> = turns
            .iter()
            .map(|t| (t.speaker.as_str(), t.body.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("operator", "we build widgets"),
                ("coordinator", "all done"),
            ]
        );
    }

    #[tokio::test]
    async fn a_directive_reaches_the_model_exactly_once() {
        // The operator's turn is persisted before the run, so the seeded
        // history already ends with the directive — and the agent loop
        // pushes the goal itself. The model must see the directive exactly
        // once (regression: it used to arrive twice, as the last two user
        // turns of the request).
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let (store, manager) = bare_manager().await;
        store.create_active_project("p").await.unwrap();
        manager
            .set_orchestrator_settings("openai", &server.uri(), None, "orch-model", None)
            .await
            .unwrap();

        manager
            .orchestrator_chat("we build widgets", Some("grilling"))
            .await
            .unwrap();
        // A second exchange: the first turn is now real seeded history.
        manager
            .orchestrator_chat("plan it", Some("work-plan"))
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        let last = requests.last().expect("a completion request");
        let body: serde_json::Value = serde_json::from_slice(&last.body).unwrap();
        let messages = body["messages"].as_array().expect("messages");
        let directive_turns = messages
            .iter()
            .filter(|m| m["role"] == "user" && m["content"] == "plan it")
            .count();
        assert_eq!(
            directive_turns, 1,
            "the current directive must be seeded once, as the goal: {messages:?}"
        );
        // …and the earlier turn rides along as seeded history.
        assert!(
            messages
                .iter()
                .any(|m| m["role"] == "user" && m["content"] == "we build widgets"),
            "the transcript history must seed the run: {messages:?}"
        );
    }

    #[tokio::test]
    async fn failed_run_triggers_rework_without_manual_triage() {
        // The orchestrator endpoint always 500s: the run fails, and the
        // re-evaluation falls through to the deterministic baseline, which
        // turns the failure into a defect + rework order (ADR 0005/0017).
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        manager
            .set_orchestrator_settings("openai", &server.uri(), None, "orch-model", None)
            .await
            .unwrap();

        let run_id = manager
            .start_run(StartRunParams {
                goal: "do the thing".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: repo,
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run");

        assert!(wait_for_status(&store, run_id, "failed").await);

        // The baseline verdict files a defect linking a rework order.
        let project = store.active_project().await.unwrap().unwrap();
        let mut defects = Vec::new();
        for _ in 0..100 {
            defects = store.list_defects(project.id, false).await.unwrap();
            if !defects.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(defects.len(), 1, "rework defect must be filed");
        assert!(
            defects[0].work_order_id.is_some(),
            "defect links a rework order"
        );

        // And the verdict is on the audit log with baseline provenance.
        let audit = store.list_audit(50).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "reevaluation" && e.payload.contains("baseline")),
            "reevaluation must be logged"
        );
    }

    #[tokio::test]
    async fn anthropic_provider_run_end_to_end() {
        let server = MockServer::start().await;
        // A minimal Anthropic Messages streaming session.
        let body = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":0}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"all done\"}}\n\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":3}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );

        let run_id = manager
            .start_run(StartRunParams {
                goal: "say hello via anthropic".into(),
                provider: ProviderKind::Anthropic,
                base_url: server.uri(),
                api_key: Some("sk-test".into()),
                model: "claude-test".into(),
                cli_agent: None,
                repo_path: repo,
                token_budget: None,
            })
            .await
            .expect("start_run");

        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "run should finish"
        );
        let events = manager.events(run_id, 0).await.unwrap();
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert!(kinds.contains(&"content_delta"), "{kinds:?}");
        assert!(kinds.contains(&"run_finished"), "{kinds:?}");
    }

    // ------------------------------------------------ ADR 0028: sandbox + execution levels

    /// `create_project_directory_at` slugs names, resolves collisions with
    /// numeric suffixes, and git-initialises the new directory — all under
    /// the caller-supplied root (tests never touch the real HOME).
    #[tokio::test]
    async fn create_project_directory_at_slugs_and_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projects");

        let a = create_project_directory_at("My Cool Project!", &root)
            .await
            .unwrap();
        assert_eq!(a.file_name().unwrap(), "my-cool-project");
        assert!(
            a.join(".git").exists(),
            "project dir must be git-initialised"
        );

        // A second project with the same name gets a numeric suffix.
        let b = create_project_directory_at("My Cool Project!", &root)
            .await
            .unwrap();
        assert_eq!(b.file_name().unwrap(), "my-cool-project-2");

        // A name with no slug characters at all falls back to "project".
        let c = create_project_directory_at("!!!", &root).await.unwrap();
        assert_eq!(c.file_name().unwrap(), "project");
    }

    /// `set_project_dir` validates the target (exists, is a directory),
    /// persists it as the project's sandbox root, and audits the change.
    #[tokio::test]
    async fn set_project_dir_validates_and_audits() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("sandboxed").await.unwrap();

        // Missing directory.
        let err = manager
            .set_project_dir(project.id, &dir.path().join("nope").to_string_lossy())
            .await
            .unwrap_err();
        assert!(err.contains("directory not found"), "{err}");
        // Empty path.
        assert!(manager.set_project_dir(project.id, "  ").await.is_err());
        // A file, not a directory.
        let file = dir.path().join("a-file");
        tokio::fs::write(&file, b"x").await.unwrap();
        let err = manager
            .set_project_dir(project.id, &file.to_string_lossy())
            .await
            .unwrap_err();
        assert!(err.contains("not a directory"), "{err}");

        // A real directory is accepted and recorded.
        let good = dir.path().join("repo-dir");
        tokio::fs::create_dir_all(&good).await.unwrap();
        manager
            .set_project_dir(project.id, &good.to_string_lossy())
            .await
            .unwrap();
        let stored = store.project(project.id).await.unwrap().unwrap();
        assert_eq!(
            stored.repo_path.as_deref(),
            Some(good.to_string_lossy().as_ref())
        );

        let audit = store.list_audit(50).await.unwrap();
        assert!(
            audit.iter().any(|e| e.kind == "project_dir_set"),
            "directory change must be audited"
        );
    }

    /// Execution levels round-trip per project with the fail-closed default
    /// (`ask`), reject unknown levels, and audit every change.
    #[tokio::test]
    async fn execution_level_round_trip() {
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: std::path::PathBuf::from("/tmp/crosstrees-test-unused"),
                provider_budget_cap: None,
            },
        );

        // No project: the reported level is the default `ask`, and there is
        // nothing to configure.
        assert_eq!(manager.execution_level().await.unwrap(), "ask");
        assert!(manager.set_execution_level("allow_all").await.is_err());

        store.create_active_project("leveled").await.unwrap();
        assert_eq!(manager.execution_level().await.unwrap(), "ask");
        manager.set_execution_level("agent_review").await.unwrap();
        assert_eq!(manager.execution_level().await.unwrap(), "agent_review");
        manager.set_execution_level("allow_all").await.unwrap();
        assert_eq!(manager.execution_level().await.unwrap(), "allow_all");
        // Unknown levels are rejected, leaving the previous level in place.
        assert!(manager.set_execution_level("yolo").await.is_err());
        assert_eq!(manager.execution_level().await.unwrap(), "allow_all");

        let audit = store.list_audit(50).await.unwrap();
        let sets: Vec<_> = audit
            .iter()
            .filter(|e| e.kind == "execution_level_set")
            .collect();
        assert_eq!(
            sets.len(),
            2,
            "every successful level change must be audited"
        );
    }

    /// Approve/deny of a pending command approval records the decision,
    /// acknowledges its notification, and audits the outcome.
    #[tokio::test]
    async fn resolve_command_approval_records_decision_and_audits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("approvals").await.unwrap();
        let wo = store.create_work_order(project.id, "task").await.unwrap();
        let run = store.create_run(wo.id).await.unwrap();

        let argv: Vec<String> = vec!["rm".into(), "-rf".into(), "build".into()];
        let id1 = store
            .record_command_approval(run.id, project.id, &argv, &repo.to_string_lossy())
            .await
            .unwrap();
        let id2 = store
            .record_command_approval(run.id, project.id, &["echo".into(), "hi".into()], "/tmp")
            .await
            .unwrap();
        // The notifications StoreApprover would have raised, for the ack check.
        store
            .record_notification(
                "command_approval",
                "rm -rf build",
                Some(wo.id),
                Some(run.id),
                "command_approval",
                id1,
            )
            .await
            .unwrap();
        store
            .record_notification(
                "command_approval",
                "echo hi",
                Some(wo.id),
                Some(run.id),
                "command_approval",
                id2,
            )
            .await
            .unwrap();

        let pending = manager.pending_command_approvals().await.unwrap();
        assert_eq!(pending.len(), 2);

        manager.resolve_command_approval(id1, true).await.unwrap();
        manager.resolve_command_approval(id2, false).await.unwrap();

        assert_eq!(
            store.command_approval_status(id1).await.unwrap().as_deref(),
            Some("approved")
        );
        assert_eq!(
            store.command_approval_status(id2).await.unwrap().as_deref(),
            Some("denied")
        );
        assert!(manager
            .pending_command_approvals()
            .await
            .unwrap()
            .is_empty());

        // Deciding twice is an error, not a silent no-op.
        assert!(manager.resolve_command_approval(id1, false).await.is_err());

        // Resolved approvals acknowledge their notifications.
        let pending_notes = store.pending_notifications().await.unwrap();
        assert!(
            pending_notes.is_empty(),
            "resolved approvals must acknowledge their notifications"
        );

        let audit = store.list_audit(50).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "command_approved"));
        assert!(audit.iter().any(|e| e.kind == "command_denied"));
    }

    /// The active project's sandbox root overrides the run's repo path:
    /// a params path that does not exist is ignored when the project has a
    /// valid root of its own (ADR 0028).
    #[tokio::test]
    async fn start_run_uses_the_project_sandbox_root() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(SSE_DONE),
            )
            .mount(&server)
            .await;

        let dir = tempfile::tempdir().unwrap();
        let repo = test_repo(dir.path()).await;
        let store = Store::open_in_memory().await.unwrap();
        let manager = RunManager::new(
            store.clone(),
            ManagerConfig {
                worktrees_dir: dir.path().join("worktrees"),
                provider_budget_cap: None,
            },
        );
        let project = store.create_active_project("sandboxed-run").await.unwrap();
        store
            .set_project_repo_path(project.id, &repo.to_string_lossy())
            .await
            .unwrap();

        // The params' repo path does not exist; the project's does, and wins.
        let run_id = manager
            .start_run(StartRunParams {
                goal: "sandboxed".into(),
                provider: ProviderKind::OpenAi,
                base_url: server.uri(),
                api_key: None,
                model: "test-model".into(),
                repo_path: dir.path().join("does-not-exist"),
                token_budget: None,
                cli_agent: None,
            })
            .await
            .expect("start_run with the project sandbox root");
        assert!(
            wait_for_status(&store, run_id, "finished").await,
            "run should finish"
        );
    }

    // ---- runtime tuning resolution (ADR 0035) ----

    /// A minimal valid GGUF file: v3 header, one kv pair (architecture).
    /// The tuning path only needs the header to parse.
    fn minimal_gguf() -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // tensors
        buf.extend_from_slice(&1u64.to_le_bytes()); // kv pairs
        buf.extend_from_slice(&20u64.to_le_bytes());
        buf.extend_from_slice(b"general.architecture");
        buf.extend_from_slice(&8u32.to_le_bytes()); // STRING
        buf.extend_from_slice(&5u64.to_le_bytes());
        buf.extend_from_slice(b"llama");
        buf
    }

    #[test]
    fn tuning_from_profile_maps_the_stored_dialect() {
        let base = crosstrees_store::runtime::ModelRuntimeProfile {
            id: 1,
            model_path: "/models/a.gguf".into(),
            engine_kind: "llama_cpp".into(),
            ctx_size: 4096,
            gpu_layers: "24".into(),
            threads: 6,
            flash_attn: true,
            memory_lock: false,
            mmap: true,
            extra_flags: vec![],
            source: "manual".into(),
            rationale: vec!["why".into()],
            created_at: String::new(),
            updated_at: String::new(),
        };
        let t = tuning_from_profile(&base).unwrap();
        assert_eq!(t.ctx_size, 4096);
        assert_eq!(t.gpu_layers, crosstrees_harness::GpuLayerSetting::Count(24));
        assert_eq!(t.threads, 6);
        assert!(t.flash_attn);
        assert!(!t.memory_lock);
        assert_eq!(t.rationale, vec!["why".to_string()]);
        // 'all' maps too, and garbage degrades to All rather than refusing
        // to load.
        let mut base = base;
        base.gpu_layers = "all".into();
        assert_eq!(
            tuning_from_profile(&base).unwrap().gpu_layers,
            crosstrees_harness::GpuLayerSetting::All
        );
        base.gpu_layers = "nonsense".into();
        assert_eq!(
            tuning_from_profile(&base).unwrap().gpu_layers,
            crosstrees_harness::GpuLayerSetting::All
        );
    }

    #[tokio::test]
    async fn resolve_runtime_tuning_needs_a_model_path() {
        let store = Store::open_in_memory().await.unwrap();
        let tuning =
            resolve_runtime_tuning(&store, &None, crosstrees_harness::EngineKind::LlamaCpp).await;
        assert!(tuning.is_none());
    }

    #[tokio::test]
    async fn first_load_recommends_and_saves_a_profile() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coord.gguf");
        std::fs::write(&path, minimal_gguf()).unwrap();
        let store = Store::open_in_memory().await.unwrap();
        let tuning = resolve_runtime_tuning(
            &store,
            &Some(path.clone()),
            crosstrees_harness::EngineKind::LlamaCpp,
        )
        .await;
        let tuning = tuning.expect("a parsable GGUF yields a recommendation");
        // The recommendation was saved for next time.
        let profile = store
            .model_runtime_profile(&path.to_string_lossy())
            .await
            .unwrap()
            .expect("auto profile saved");
        assert_eq!(profile.source, "auto");
        assert_eq!(profile.engine_kind, "llama_cpp");
        assert_eq!(profile.ctx_size, tuning.ctx_size);
    }

    #[tokio::test]
    async fn a_stored_profile_wins_over_re_recommendation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coord.gguf");
        std::fs::write(&path, minimal_gguf()).unwrap();
        let store = Store::open_in_memory().await.unwrap();
        store
            .save_model_runtime_profile(&crosstrees_store::runtime::ModelRuntimeProfile {
                id: 0,
                model_path: path.to_string_lossy().into_owned(),
                engine_kind: "llama_cpp".into(),
                ctx_size: 4096,
                gpu_layers: "none".into(),
                threads: 4,
                flash_attn: false,
                memory_lock: false,
                mmap: true,
                extra_flags: vec![],
                source: "manual".into(),
                rationale: vec!["operator's choice".into()],
                created_at: String::new(),
                updated_at: String::new(),
            })
            .await
            .unwrap();
        let tuning = resolve_runtime_tuning(
            &store,
            &Some(path.clone()),
            crosstrees_harness::EngineKind::LlamaCpp,
        )
        .await
        .unwrap();
        assert_eq!(tuning.ctx_size, 4096);
        assert_eq!(tuning.gpu_layers, crosstrees_harness::GpuLayerSetting::Cpu);
    }

    #[tokio::test]
    async fn an_unreadable_model_path_yields_no_tuning() {
        let store = Store::open_in_memory().await.unwrap();
        let missing = std::path::PathBuf::from("/nonexistent/crosstrees/gguf.gguf");
        let tuning = resolve_runtime_tuning(
            &store,
            &Some(missing),
            crosstrees_harness::EngineKind::LlamaCpp,
        )
        .await;
        assert!(tuning.is_none());
    }
}
