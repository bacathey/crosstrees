//! crosstrees-shell — Tauri app: window, tray, IPC commands, event fan-out. Thin.
//! The only crate allowed to depend on Tauri (ADR 0002/0018).
//!
//! The commands here are a skin over [`manager::RunManager`], which is
//! GUI-free and unit-tested without Tauri.

pub mod approver;
pub mod email;
pub mod fleet_host;
pub mod manager;
pub mod telegram;
pub mod webhook;

use std::sync::Arc;

use fleet_host::FleetNodeSummary;
use manager::{RunManager, StartRunParams, WorkOrderRunParams};
use tauri::{Manager as _, State};

/// Split a whitespace-separated argument string for a CLI agent spec.
fn split_cli_args(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Start an agent run; returns the run id.
// The arg list mirrors the UI form 1:1; splitting it would only move the
// unpacking around.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn start_run(
    manager: State<'_, RunManager>,
    goal: String,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    repo_path: String,
    token_budget: Option<u64>,
    cli_command: Option<String>,
    cli_args: Option<String>,
) -> Result<i64, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    let cli_agent = cli_command.filter(|c| !c.trim().is_empty()).map(|command| {
        crosstrees_agents_cli::CliAgentSpec {
            command: command.trim().to_string(),
            args: split_cli_args(cli_args.as_deref()),
        }
    });
    manager
        .start_run(StartRunParams {
            goal,
            provider: kind,
            base_url,
            api_key,
            model,
            repo_path: std::path::PathBuf::from(repo_path),
            token_budget,
            cli_agent,
        })
        .await
}

/// Execute a dispatched work order as an agent run; returns the run id.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn run_work_order(
    manager: State<'_, RunManager>,
    work_order_id: i64,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    repo_path: String,
    token_budget: Option<u64>,
    cli_command: Option<String>,
    cli_args: Option<String>,
) -> Result<i64, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    let cli_agent = cli_command.filter(|c| !c.trim().is_empty()).map(|command| {
        crosstrees_agents_cli::CliAgentSpec {
            command: command.trim().to_string(),
            args: split_cli_args(cli_args.as_deref()),
        }
    });
    manager
        .run_work_order(
            work_order_id,
            WorkOrderRunParams {
                provider: kind,
                base_url,
                api_key,
                model,
                repo_path: std::path::PathBuf::from(repo_path),
                token_budget,
                cli_agent,
            },
        )
        .await
}

/// Launch an adversarial review run for a work order in `review`
/// (ADR 0006). `focus` is "code" (adversarial review), "tests" (test
/// review, ADR 0017), or "security" (security audit, ADR 0033). The reviewer
/// must be dissimilar from the implementer
/// unless `allow_same_model` explicitly permits self-review for small setups.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn launch_review_run(
    manager: State<'_, RunManager>,
    work_order_id: i64,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    repo_path: String,
    token_budget: Option<u64>,
    allow_same_model: bool,
    focus: String,
) -> Result<i64, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    manager
        .launch_review_run(
            work_order_id,
            WorkOrderRunParams {
                provider: kind,
                base_url,
                api_key,
                model,
                repo_path: std::path::PathBuf::from(repo_path),
                token_budget,
                // Review runs stay native: the reviewer's verdict is read
                // from the event stream, which a CLI tee cannot honestly
                // provide (ADR 0021).
                cli_agent: None,
            },
            allow_same_model,
            &focus,
        )
        .await
}

/// Probe a provider endpoint: reachable + key OK?
#[tauri::command]
async fn provider_health(
    manager: State<'_, RunManager>,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
) -> Result<crosstrees_harness::Health, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    Ok(manager
        .provider_health(kind, &base_url, api_key.as_deref())
        .await)
}

/// Model ids offered by a provider endpoint.
#[tauri::command]
async fn provider_models(
    manager: State<'_, RunManager>,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<crosstrees_harness::ModelInfo>, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    manager
        .provider_models(kind, &base_url, api_key.as_deref())
        .await
}

/// Pause a running run — local or, when a peer holds it, on the peer.
#[tauri::command]
async fn pause_run(
    manager: State<'_, RunManager>,
    app: tauri::AppHandle,
    run_id: i64,
) -> Result<(), String> {
    if let Some(host) = app.try_state::<Arc<fleet_host::FleetHost>>() {
        if host.owns(run_id).await {
            return host.pause(run_id).await;
        }
    }
    manager.pause(run_id).await
}

/// Resume a paused run — local or, when a peer holds it, on the peer.
#[tauri::command]
async fn resume_run(
    manager: State<'_, RunManager>,
    app: tauri::AppHandle,
    run_id: i64,
) -> Result<(), String> {
    if let Some(host) = app.try_state::<Arc<fleet_host::FleetHost>>() {
        if host.owns(run_id).await {
            return host.resume(run_id).await;
        }
    }
    manager.resume(run_id).await
}

/// Cancel a run — local or, when a peer holds it, on the peer.
#[tauri::command]
async fn cancel_run(
    manager: State<'_, RunManager>,
    app: tauri::AppHandle,
    run_id: i64,
) -> Result<(), String> {
    if let Some(host) = app.try_state::<Arc<fleet_host::FleetHost>>() {
        if host.owns(run_id).await {
            return host.kill(run_id).await;
        }
    }
    manager.cancel(run_id).await
}

/// Spectate: run events after `after_seq`.
#[tauri::command]
async fn run_events(
    manager: State<'_, RunManager>,
    run_id: i64,
    after_seq: i64,
) -> Result<Vec<crosstrees_store::repo::RunEvent>, String> {
    manager.events(run_id, after_seq).await
}

/// The run's cumulative diff — local, or fetched from the peer that ran it
/// when the fleet holds the run's workspace.
#[tauri::command]
async fn run_diff(
    manager: State<'_, RunManager>,
    app: tauri::AppHandle,
    run_id: i64,
) -> Result<String, String> {
    if let Some(host) = app.try_state::<Arc<fleet_host::FleetHost>>() {
        if host.knows_run(run_id).await {
            return host.fetch_diff(run_id).await;
        }
    }
    manager.diff(run_id).await
}

/// The diff of a work order's latest implementing run — the "what's in
/// flight" view. Peer runs are fetched from the fleet node that holds them;
/// runs whose workspace is gone (they predate this app session) get an
/// honest note instead of a bare io error.
#[tauri::command]
async fn latest_run_diff(
    manager: State<'_, RunManager>,
    app: tauri::AppHandle,
    work_order_id: i64,
) -> Result<String, String> {
    let run_id = manager
        .latest_implement_run_id(work_order_id)
        .await?
        .ok_or_else(|| format!("no implementing run recorded for work order {work_order_id}"))?;
    if let Some(host) = app.try_state::<Arc<fleet_host::FleetHost>>() {
        if host.knows_run(run_id).await {
            return host.fetch_diff(run_id).await;
        }
    }
    manager.diff(run_id).await.map_err(|e| {
        format!("{e} — the run's live workspace is gone (it may predate this app session)")
    })
}

/// The operator's dispatch policy.
#[tauri::command]
async fn get_dispatch_policy(
    manager: State<'_, RunManager>,
) -> Result<crosstrees_core::DispatchPolicyKind, String> {
    manager.dispatch_policy().await
}

/// Set the operator's dispatch policy.
#[tauri::command]
async fn set_dispatch_policy(
    manager: State<'_, RunManager>,
    policy: crosstrees_core::DispatchPolicyKind,
) -> Result<(), String> {
    manager.set_dispatch_policy(policy).await
}

/// One dispatch pass over the ready-queue; returns the decisions taken.
#[tauri::command]
async fn dispatch_ready(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_core::DispatchDecision>, String> {
    manager.dispatch_ready().await
}

/// Join a remote project by spawning the headless node binary.
#[tauri::command]
async fn join_project(
    manager: State<'_, RunManager>,
    controller_url: String,
    node_name: String,
    pair_token: Option<String>,
    controller_node_id: Option<String>,
) -> Result<manager::PeerStatus, String> {
    manager
        .join_project(controller_url, node_name, pair_token, controller_node_id)
        .await
}

/// Leave the current project by killing the spawned node.
#[tauri::command]
async fn leave_project(manager: State<'_, RunManager>) -> Result<(), String> {
    manager.leave_project().await
}

/// The current peer join status.
#[tauri::command]
async fn peer_status(manager: State<'_, RunManager>) -> Result<manager::PeerStatus, String> {
    manager.peer_status().await
}

/// Pause all running work orders in the active project.
#[tauri::command]
async fn pause_project_work(manager: State<'_, RunManager>) -> Result<usize, String> {
    manager.pause_project_work().await
}

/// Resume all paused work orders in the active project.
#[tauri::command]
async fn resume_project_work(manager: State<'_, RunManager>) -> Result<usize, String> {
    manager.resume_project_work().await
}

/// Unload models from the orchestrator endpoint (Ollama-style best-effort).
#[tauri::command]
async fn unload_models(manager: State<'_, RunManager>) -> Result<(), String> {
    manager.unload_models().await
}

/// Every project, oldest first (the app shell's sidebar list).
#[tauri::command]
async fn projects_list(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::repo::Project>, String> {
    manager.projects().await
}

/// Create a project and make it active (ADR 0011).
#[tauri::command]
async fn project_create(
    manager: State<'_, RunManager>,
    name: String,
) -> Result<crosstrees_store::repo::Project, String> {
    manager.create_project(&name).await
}

/// Switch the active project (ADR 0011: exactly one active at a time).
#[tauri::command]
async fn project_activate(
    manager: State<'_, RunManager>,
    id: i64,
) -> Result<crosstrees_store::repo::Project, String> {
    manager.activate_project(id).await
}

/// Point a project at an existing directory — its sandbox root (ADR 0028).
#[tauri::command]
async fn project_set_dir(
    manager: State<'_, RunManager>,
    id: i64,
    path: String,
) -> Result<(), String> {
    manager.set_project_dir(id, &path).await
}

/// The active project's command execution level (ADR 0028).
#[tauri::command]
async fn execution_level(manager: State<'_, RunManager>) -> Result<String, String> {
    manager.execution_level().await
}

/// Set the active project's command execution level (ADR 0028).
#[tauri::command]
async fn set_execution_level(manager: State<'_, RunManager>, level: String) -> Result<(), String> {
    manager.set_execution_level(&level).await
}

/// Command approvals awaiting the operator (ADR 0028, `ask` level).
#[tauri::command]
async fn pending_command_approvals(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::approvals::CommandApproval>, String> {
    manager.pending_command_approvals().await
}

/// Record the operator's decision on a pending command approval.
#[tauri::command]
async fn resolve_command_approval(
    manager: State<'_, RunManager>,
    approval_id: i64,
    approve: bool,
) -> Result<(), String> {
    manager.resolve_command_approval(approval_id, approve).await
}

/// The Telegram notification channel's status (ADR 0030).
#[tauri::command]
async fn telegram_status(
    manager: State<'_, RunManager>,
) -> Result<telegram::TelegramStatus, String> {
    manager.telegram_status().await
}

/// Validate a bot token and enable the Telegram channel.
#[tauri::command]
async fn telegram_connect(
    manager: State<'_, RunManager>,
    token: String,
) -> Result<telegram::TelegramStatus, String> {
    manager.telegram_connect(&token).await
}

/// Disable the Telegram channel and clear its settings.
#[tauri::command]
async fn telegram_disconnect(manager: State<'_, RunManager>) -> Result<(), String> {
    manager.telegram_disconnect().await
}

/// The webhook notification channel's status.
#[tauri::command]
async fn webhook_status(manager: State<'_, RunManager>) -> Result<webhook::WebhookStatus, String> {
    manager.webhook_status().await
}

/// Store the endpoint (and optional shared secret) and enable the channel.
#[tauri::command]
async fn webhook_connect(
    manager: State<'_, RunManager>,
    url: String,
    secret: Option<String>,
) -> Result<webhook::WebhookStatus, String> {
    manager.webhook_connect(&url, secret.as_deref()).await
}

/// Disable the webhook channel and clear its settings.
#[tauri::command]
async fn webhook_disconnect(manager: State<'_, RunManager>) -> Result<(), String> {
    manager.webhook_disconnect().await
}

/// Fire a synthetic test event at the endpoint (optional URL override).
#[tauri::command]
async fn webhook_test(manager: State<'_, RunManager>, url: Option<String>) -> Result<(), String> {
    webhook::test_webhook(manager.store(), url.as_deref()).await
}

/// The email notification channel's status (ADR 0032).
#[tauri::command]
async fn email_status(manager: State<'_, RunManager>) -> Result<email::EmailStatus, String> {
    manager.email_status().await
}

/// Validate and store the relay configuration, then enable the channel.
#[tauri::command]
async fn email_connect(
    manager: State<'_, RunManager>,
    host: String,
    from: String,
    to: String,
    username: Option<String>,
    password: Option<String>,
) -> Result<email::EmailStatus, String> {
    manager
        .email_connect(&host, &from, &to, username.as_deref(), password.as_deref())
        .await
}

/// Disable the email channel and clear its settings.
#[tauri::command]
async fn email_disconnect(manager: State<'_, RunManager>) -> Result<(), String> {
    manager.email_disconnect().await
}

/// Send a synthetic test message through the relay (optional host override).
#[tauri::command]
async fn email_test(manager: State<'_, RunManager>, host: Option<String>) -> Result<(), String> {
    email::test_email(manager.store(), host.as_deref()).await
}

/// The kanban board: work orders of the active project.
#[tauri::command]
async fn board(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::control_plane::WorkOrderDetail>, String> {
    manager.board().await
}

/// The bird's-eye blocker view.
#[tauri::command]
async fn blockers(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::control_plane::BlockerRow>, String> {
    manager.blockers().await
}

/// Resolve a blocker from the bird's-eye view.
#[tauri::command]
async fn resolve_blocker(manager: State<'_, RunManager>, id: i64) -> Result<(), String> {
    manager.resolve_blocker(id).await
}

/// Pending (undelivered) notification events — the structured feed of
/// operator-actionable conditions (ROADMAP backlog day-one requirement).
#[tauri::command]
async fn pending_notifications(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::control_plane::NotificationRow>, String> {
    manager.pending_notifications().await
}

/// The evidence attached to a work order — what the close gate is looking at.
#[tauri::command]
async fn evidence(
    manager: State<'_, RunManager>,
    work_order_id: i64,
) -> Result<Vec<crosstrees_store::control_plane::Evidence>, String> {
    manager.work_order_evidence(work_order_id).await
}

/// The operator attaches a piece of closeout evidence directly (audited).
#[tauri::command]
async fn attach_evidence_note(
    manager: State<'_, RunManager>,
    work_order_id: i64,
    kind: String,
    label: String,
    payload: String,
) -> Result<(), String> {
    manager
        .attach_evidence_note(work_order_id, &kind, &label, &payload)
        .await
}

/// The defect triage view (ADR 0017): non-terminal defects of the active project.
#[tauri::command]
async fn defects(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::control_plane::Defect>, String> {
    manager.defects().await
}

/// The operator triages a defect: "triage" (assess as real) or
/// "wont_fix" (accept unfixed). State-machine validated, audited.
#[tauri::command]
async fn triage_defect(
    manager: State<'_, RunManager>,
    id: i64,
    verdict: String,
) -> Result<(), String> {
    manager.triage_defect(id, &verdict).await
}

/// The operator resolves a scheduled defect once its rework order is verified.
#[tauri::command]
async fn resolve_defect(manager: State<'_, RunManager>, id: i64) -> Result<(), String> {
    manager.resolve_defect(id).await
}

/// Operator override of the resource-wait hard gate (ADR 0010).
#[tauri::command]
async fn override_resource_gate(
    manager: State<'_, RunManager>,
    work_order_id: i64,
) -> Result<(), String> {
    manager.override_resource_gate(work_order_id).await
}

/// Operator override of the design-review hard gate (ADR 0027): dispatch a
/// major-module order without a decided approved design review.
#[tauri::command]
async fn override_design_gate(
    manager: State<'_, RunManager>,
    work_order_id: i64,
) -> Result<(), String> {
    manager.override_design_gate(work_order_id).await
}

/// Launch a design review run for a major-module work order (ADR 0027).
/// The reviewer must be dissimilar from the design author (the configured
/// orchestrator model) unless `allow_same_model` explicitly permits
/// self-review for small setups.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn launch_design_review(
    manager: State<'_, RunManager>,
    work_order_id: i64,
    provider: Option<String>,
    base_url: String,
    api_key: Option<String>,
    model: String,
    repo_path: String,
    token_budget: Option<u64>,
    allow_same_model: bool,
) -> Result<i64, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    manager
        .launch_design_review(
            work_order_id,
            WorkOrderRunParams {
                provider: kind,
                base_url,
                api_key,
                model,
                repo_path: std::path::PathBuf::from(repo_path),
                token_budget,
                // Design reviews stay native (ADR 0021 honesty posture).
                cli_agent: None,
            },
            allow_same_model,
        )
        .await
}

/// Launch a sizing-poker run for a plan's unsized work orders (ADR 0033).
/// The reviewer is the resolved adversarial-reviewer choice and the run gets
/// a worktree of the active project's repo — the caller only names the plan.
#[tauri::command]
async fn launch_sizing_run(manager: State<'_, RunManager>, plan_id: i64) -> Result<i64, String> {
    let reviewer = manager.reviewer_settings().await?.ok_or_else(|| {
        "no adversarial reviewer configured — choose the reviewer (or the coordinator model) in project setup first".to_string()
    })?;
    let repo_path = manager.active_repo_path().await?;
    manager
        .launch_sizing_run(
            plan_id,
            WorkOrderRunParams {
                provider: reviewer.provider,
                base_url: reviewer.base_url,
                api_key: reviewer.api_key,
                model: reviewer.model,
                repo_path,
                token_budget: None,
                // Sizing stays native: verdict lines are read from the final
                // answer (ADR 0021 honesty posture).
                cli_agent: None,
            },
        )
        .await
}

/// Launch a plan-level architecture review run (ADR 0033). The reviewer is
/// the resolved adversarial-reviewer choice and must be dissimilar from the
/// plan author unless `allow_same_model` explicitly permits self-review.
#[tauri::command]
async fn launch_architecture_review(
    manager: State<'_, RunManager>,
    plan_id: i64,
    allow_same_model: bool,
) -> Result<i64, String> {
    let reviewer = manager.reviewer_settings().await?.ok_or_else(|| {
        "no adversarial reviewer configured — choose the reviewer (or the coordinator model) in project setup first".to_string()
    })?;
    let repo_path = manager.active_repo_path().await?;
    manager
        .launch_architecture_review(
            plan_id,
            WorkOrderRunParams {
                provider: reviewer.provider,
                base_url: reviewer.base_url,
                api_key: reviewer.api_key,
                model: reviewer.model,
                repo_path,
                token_budget: None,
                // Architecture reviews stay native (ADR 0021 honesty posture).
                cli_agent: None,
            },
            allow_same_model,
        )
        .await
}

/// The planning-pipeline stage strip (ADR 0033): five stages derived from
/// store state for the dashboard.
#[tauri::command]
async fn planning_pipeline(
    manager: State<'_, RunManager>,
) -> Result<manager::PipelineState, String> {
    manager.planning_pipeline().await
}

/// The sprint/iteration view (ADR 0033): the active milestone's cards with
/// size chips and dispute flags.
#[tauri::command]
async fn sprint_view(manager: State<'_, RunManager>) -> Result<manager::SprintView, String> {
    manager.sprint_view().await
}

/// Operator override of the architecture-review hard gate (ADR 0033):
/// approve a plan without a decided approved adversarial architecture
/// review. Audited.
#[tauri::command]
async fn override_architecture_gate(
    manager: State<'_, RunManager>,
    plan_id: i64,
) -> Result<(), String> {
    manager.override_architecture_gate(plan_id).await
}

/// The operator answers a clarification question (ADR 0013).
#[tauri::command]
async fn answer_clarification(
    manager: State<'_, RunManager>,
    blocker_id: i64,
    answer: String,
) -> Result<(), String> {
    manager.answer_clarification(blocker_id, &answer).await
}

/// The operator decides a pre-PR review gate: approve lets the order close;
/// reject requests changes and re-enters the rework loop (roadmap: checkpoints).
#[tauri::command]
async fn review_gate_decision(
    manager: State<'_, RunManager>,
    checkpoint_id: i64,
    approve: bool,
    note: Option<String>,
) -> Result<(), String> {
    manager
        .review_gate_decision(checkpoint_id, approve, note.as_deref())
        .await
}

/// The standing delivery reckoning (ADR 0012).
#[tauri::command]
async fn delivery_summary(
    manager: State<'_, RunManager>,
) -> Result<manager::DeliverySummary, String> {
    manager.delivery_summary().await
}

/// The burn-down chart (ADR 0012): remaining estimated hours over time.
#[tauri::command]
async fn burn_down(manager: State<'_, RunManager>) -> Result<manager::BurnDown, String> {
    manager.burn_down().await
}

/// The pipeline view (ADR 0008 §1): milestones with derived progress.
#[tauri::command]
async fn milestones(
    manager: State<'_, RunManager>,
) -> Result<Vec<manager::MilestoneProgress>, String> {
    manager.milestones().await
}

/// Record or revise a work order's effort estimate (ADR 0012).
#[tauri::command]
async fn estimate_work_order(
    manager: State<'_, RunManager>,
    work_order_id: i64,
    hours: f64,
    confidence: String,
) -> Result<(), String> {
    manager
        .estimate_work_order(work_order_id, hours, &confidence)
        .await
}

/// The operator's trigger settings (timer interval + watched repo).
#[tauri::command]
async fn get_trigger_settings(
    manager: State<'_, RunManager>,
) -> Result<manager::TriggerSettings, String> {
    manager.trigger_settings().await
}

/// Save the operator's trigger settings.
#[tauri::command]
async fn set_trigger_settings(
    manager: State<'_, RunManager>,
    timer_secs: u64,
    watch_repo: String,
) -> Result<(), String> {
    manager.set_trigger_settings(timer_secs, &watch_repo).await
}

/// Whether the local worker is disabled: work tasks run on remote nodes and
/// this machine's models stay free for coordination and review.
#[tauri::command]
async fn local_worker_state(manager: State<'_, RunManager>) -> Result<bool, String> {
    manager.local_worker_disabled().await
}

/// Enable or disable the local worker; returns the new disabled state.
#[tauri::command]
async fn set_local_worker_enabled(
    manager: State<'_, RunManager>,
    enabled: bool,
) -> Result<bool, String> {
    manager.set_local_worker_enabled(enabled).await
}

/// All plans of the active project.
#[tauri::command]
async fn plans(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::control_plane::Plan>, String> {
    manager.plans().await
}

/// The latest revision body of a plan.
#[tauri::command]
async fn plan_body(manager: State<'_, RunManager>, plan_id: i64) -> Result<Option<String>, String> {
    manager.plan_body(plan_id).await
}

/// Record the operator's approval of a plan in review.
#[tauri::command]
async fn approve_plan(manager: State<'_, RunManager>, plan_id: i64) -> Result<(), String> {
    manager.approve_plan(plan_id).await
}

/// The orchestrator connection settings, when configured.
#[tauri::command]
async fn get_orchestrator_settings(
    manager: State<'_, RunManager>,
) -> Result<Option<manager::OrchestratorSettings>, String> {
    manager.orchestrator_settings().await
}

/// Save the orchestrator connection settings.
#[tauri::command]
async fn set_orchestrator_settings(
    manager: State<'_, RunManager>,
    provider: String,
    base_url: String,
    api_key: Option<String>,
    model: String,
    model_path: Option<String>,
) -> Result<(), String> {
    manager
        .set_orchestrator_settings(
            &provider,
            &base_url,
            api_key.as_deref(),
            &model,
            model_path.as_deref(),
        )
        .await
}

/// The resolved adversarial reviewer (ADR 0033): the separately chosen
/// review model, or the coordinator's model. `None` when nothing is set.
#[tauri::command]
async fn reviewer_settings(
    manager: State<'_, RunManager>,
) -> Result<Option<manager::ReviewerSettings>, String> {
    manager.reviewer_settings().await
}

/// Record the operator's adversarial-reviewer choice (ADR 0033). The
/// `"coordinator"` sentinel (or an empty model) restores the default: the
/// coordinator's model reviews.
#[tauri::command]
async fn set_adversarial_settings(
    manager: State<'_, RunManager>,
    provider: String,
    base_url: String,
    api_key: Option<String>,
    model: String,
    model_path: Option<String>,
) -> Result<(), String> {
    manager
        .set_adversarial_settings(
            &provider,
            &base_url,
            api_key.as_deref(),
            &model,
            model_path.as_deref(),
        )
        .await
}

/// Close a work order in review (evidence-gated).
#[tauri::command]
async fn close_work_order(
    manager: State<'_, RunManager>,
    work_order_id: i64,
) -> Result<(), String> {
    manager.close_work_order(work_order_id).await
}

/// Local pull requests of the active project (ADR 0023).
#[tauri::command]
async fn pull_requests(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::pull_requests::PullRequestRow>, String> {
    manager.pull_requests().await
}

/// Land a local PR by merging its source into its target (ADR 0023).
/// Returns the merge summary; a conflict leaves the PR open and is
/// reported in the error string.
#[tauri::command]
async fn merge_pull_request(manager: State<'_, RunManager>, id: i64) -> Result<String, String> {
    manager.merge_pull_request(id).await
}

/// Close a local PR without merging (ADR 0023).
#[tauri::command]
async fn close_pull_request(manager: State<'_, RunManager>, id: i64) -> Result<(), String> {
    manager.close_pull_request(id).await
}

/// The high-level branch-policy state of the repo (ADR 0025): PR/sync/merge
/// tracking and any merge towards the trunk that did not arrive via a PR.
#[tauri::command]
async fn branch_policy_report(
    manager: State<'_, RunManager>,
) -> Result<manager::BranchPolicyReport, String> {
    manager.branch_policy_report().await
}

/// The PR/sync/merge audit trail (ADR 0025): recent `pr_*` audit entries,
/// newest first. `limit` defaults to 20.
#[tauri::command]
async fn pr_audit_trail(
    manager: State<'_, RunManager>,
    limit: Option<u32>,
) -> Result<Vec<crosstrees_store::control_plane::AuditEntry>, String> {
    manager.pr_audit_trail(limit.unwrap_or(20) as usize).await
}

/// One orchestrator chat turn; returns the final answer. `phase` selects
/// the coordinator persona ("grilling" | "work-plan"; default steering).
#[tauri::command]
async fn orchestrator_chat(
    manager: State<'_, RunManager>,
    directive: String,
    phase: Option<String>,
) -> Result<String, String> {
    manager
        .orchestrator_chat(&directive, phase.as_deref())
        .await
}

/// The active project's setup conversation (oldest first) — the chat
/// steps rehydrate the thread from this after a reload or project switch.
#[tauri::command]
async fn setup_transcript(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::setup_chat::SetupChatTurn>, String> {
    manager.setup_transcript().await
}

/// The active project's grilling-coverage rows (the checklist the
/// coordinator records as the grilling confirms each dimension).
#[tauri::command]
async fn setup_coverage(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::setup_chat::SetupCoverageRow>, String> {
    manager.setup_coverage().await
}

// ---------------------------------------------------------------- fleet

/// The fleet view: every paired node joined with its live state.
#[tauri::command]
async fn fleet_nodes(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<Vec<FleetNodeSummary>, String> {
    host.summary().await
}

/// The WebSocket URL the fleet listener bound (what peers dial).
#[tauri::command]
async fn fleet_listener_url(host: State<'_, Arc<fleet_host::FleetHost>>) -> Result<String, String> {
    Ok(host.bound_url())
}

/// Issue a one-time WAN pairing token the operator copies onto a peer node
/// (`crosstrees-node --pair-token`); the node is auto-paired on first dial.
#[tauri::command]
async fn fleet_issue_pair_token(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<fleet_host::PairTokenInfo, String> {
    host.issue_pair_token().await
}

/// Pairing tokens still valid and unspent.
#[tauri::command]
async fn fleet_pair_tokens(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<Vec<fleet_host::PairTokenInfo>, String> {
    Ok(host.active_pair_tokens().await)
}

/// Pair a peer node by label + wire identity (ADR 0016).
#[tauri::command]
async fn fleet_pair(
    host: State<'_, Arc<fleet_host::FleetHost>>,
    label: String,
    node_id: String,
    endpoint: String,
) -> Result<i64, String> {
    host.pair(&label, &node_id, &endpoint).await
}

/// LAN pairing candidates discovered via mDNS (hints; pairing still
/// requires the wire identity, and the handshake proves it).
#[tauri::command]
async fn fleet_discovered(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<Vec<crosstrees_fleet::discovery::DiscoveredNode>, String> {
    Ok(host.discovered().await)
}

/// Controllers discovered on the LAN via mDNS — the worker-side half of
/// discovery for the join flow. A discovery is a hint, never a credential:
/// pairing still requires the controller's pairing token and handshake.
#[tauri::command]
async fn peer_discovered_controllers(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<Vec<crosstrees_fleet::discovery::DiscoveredNode>, String> {
    Ok(host.discovered_controllers().await)
}

/// Revoke a paired node (fails while it still owns runs or leases).
#[tauri::command]
async fn fleet_unpair(
    host: State<'_, Arc<fleet_host::FleetHost>>,
    node_id: String,
) -> Result<bool, String> {
    host.unpair(&node_id).await
}

/// Peer-run defaults: the repo path on the peer's filesystem + preferred model.
#[tauri::command]
async fn get_fleet_settings(
    host: State<'_, Arc<fleet_host::FleetHost>>,
) -> Result<fleet_host::FleetSettings, String> {
    host.fleet_settings().await
}

/// Save the peer-run defaults + policy firewall rules.
#[tauri::command]
async fn set_fleet_settings(
    host: State<'_, Arc<fleet_host::FleetHost>>,
    repo: String,
    model: String,
    sensitive_rules: String,
) -> Result<(), String> {
    host.set_fleet_settings(&repo, &model, &sensitive_rules)
        .await
}

/// The fleet dispatch pass: route dispatched work orders to the connected
/// peers under lease (`limit` caps how many; null = all). Returns the orders
/// actually routed.
#[tauri::command]
async fn dispatch_fleet(
    host: State<'_, Arc<fleet_host::FleetHost>>,
    limit: Option<u32>,
) -> Result<Vec<fleet_host::FleetDispatchRecord>, String> {
    host.dispatch_ready_orders(limit.map(|n| n as usize)).await
}

/// Probe a model endpoint with automatic interface detection: reports the
/// harness dialect found (OpenAI-compatible / Anthropic), health, and
/// whether the named model is available.
#[tauri::command]
async fn probe_model_endpoint(
    manager: State<'_, RunManager>,
    base_url: String,
    api_key: Option<String>,
    model: String,
) -> Result<manager::EndpointProbe, String> {
    manager
        .probe_model_endpoint(&base_url, api_key.as_deref(), &model)
        .await
}

// ------------------------------------------------- Hugging Face discovery

/// Search the Hugging Face Hub for open-weight models (local model picker).
#[tauri::command]
async fn hf_search_models(query: String) -> Result<Vec<crosstrees_harness::HfModel>, String> {
    if query.trim().is_empty() {
        return Ok(Vec::new());
    }
    crosstrees_harness::HfClient::new()
        .search(query.trim(), 20)
        .await
        .map_err(|e| e.to_string())
}

/// The hostable (GGUF/GGML) files of a Hub model repository, smallest first.
#[tauri::command]
async fn hf_model_files(repo_id: String) -> Result<Vec<crosstrees_harness::HfModelFile>, String> {
    crosstrees_harness::HfClient::new()
        .files(repo_id.trim())
        .await
        .map_err(|e| e.to_string())
}

/// A Hub repository's metadata (parameter counts, tag, license) — secondary
/// enrichment when a repo id is known (ADR 0035).
#[tauri::command]
async fn hf_model_metadata(repo_id: String) -> Result<crosstrees_harness::HfModelMetadata, String> {
    crosstrees_harness::HfClient::new()
        .model_metadata(repo_id.trim())
        .await
        .map_err(|e| e.to_string())
}

// -------------------------------------------------------- cloud workers

/// Cloud workers registered for this installation (worker setup page):
/// provider endpoints the operator authorized to execute project work.
#[tauri::command]
async fn cloud_workers(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::fleet::CloudWorkerRow>, String> {
    manager
        .store()
        .list_cloud_workers()
        .await
        .map_err(|e| e.to_string())
}

/// Register (or refresh) a cloud worker endpoint. Idempotent per
/// (provider, base_url, model); audited (the API key is never in the
/// audit payload).
#[tauri::command]
async fn cloud_worker_add(
    manager: State<'_, RunManager>,
    label: String,
    provider: String,
    base_url: String,
    api_key: Option<String>,
    model: String,
) -> Result<i64, String> {
    let label = label.trim();
    let base_url = base_url.trim();
    let model = model.trim();
    if label.is_empty() || base_url.is_empty() || model.is_empty() {
        return Err("label, base URL, and model are required".into());
    }
    if provider != "openai" && provider != "anthropic" {
        return Err(format!("unknown provider: {provider}"));
    }
    let store = manager.store();
    let id = store
        .add_cloud_worker(label, &provider, base_url, api_key.as_deref(), model)
        .await
        .map_err(|e| e.to_string())?;
    store
        .append_audit(
            "operator",
            "cloud_worker_added",
            &serde_json::json!({ "id": id, "label": label, "provider": provider, "base_url": base_url, "model": model }),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Remove a cloud worker registration. Audited.
#[tauri::command]
async fn cloud_worker_remove(manager: State<'_, RunManager>, id: i64) -> Result<bool, String> {
    let store = manager.store();
    let removed = store
        .remove_cloud_worker(id)
        .await
        .map_err(|e| e.to_string())?;
    if removed {
        store
            .append_audit(
                "operator",
                "cloud_worker_removed",
                &serde_json::json!({ "id": id }),
            )
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(removed)
}

// ------------------------------------------------ local engines (ADR 0029)

/// Every first-class engine's presence and state on this machine: installed
/// version, running state, port, base URL, and the models it serves.
#[tauri::command]
async fn local_engines_status(
    engines: State<'_, Arc<crosstrees_harness::EngineManager>>,
) -> Result<Vec<crosstrees_harness::EngineStatus>, String> {
    let mut statuses = crosstrees_harness::all_engine_status().await;
    for status in &mut statuses {
        status.managed = engines.is_managed(status.kind).await;
    }
    Ok(statuses)
}

/// Start (or adopt) a local engine. Records the choice as the operator's
/// local-engine selection so later steps know where local models are served.
#[tauri::command]
async fn start_local_engine(
    engines: State<'_, Arc<crosstrees_harness::EngineManager>>,
    manager: State<'_, RunManager>,
    kind: String,
    model_path: Option<String>,
    port: Option<u16>,
) -> Result<crosstrees_harness::EngineStatus, String> {
    let kind = crosstrees_harness::EngineKind::parse(&kind)
        .ok_or_else(|| format!("unknown engine {kind:?}"))?;
    let status = engines
        .start(
            kind,
            crosstrees_harness::StartEngineOptions {
                model_path: model_path
                    .filter(|p| !p.trim().is_empty())
                    .map(std::path::PathBuf::from),
                port,
                ..Default::default()
            },
        )
        .await?;
    manager
        .set_local_engine_choice(kind.key(), status.port)
        .await?;
    Ok(status)
}

/// Stop an engine crosstrees started. Engines the operator started
/// themselves are left alone.
#[tauri::command]
async fn stop_local_engine(
    engines: State<'_, Arc<crosstrees_harness::EngineManager>>,
    kind: String,
) -> Result<(), String> {
    let kind = crosstrees_harness::EngineKind::parse(&kind)
        .ok_or_else(|| format!("unknown engine {kind:?}"))?;
    engines.stop(kind).await
}

/// Advisory update checks against upstream release feeds (ADR 0029). Never
/// installs anything; feeds that do not answer report "unknown".
#[tauri::command]
async fn check_engine_updates() -> Result<Vec<crosstrees_harness::EngineUpdate>, String> {
    let statuses = crosstrees_harness::all_engine_status().await;
    let installed: std::collections::HashMap<crosstrees_harness::EngineKind, Option<String>> =
        statuses
            .iter()
            .map(|s| (s.kind, s.installed_version.clone()))
            .collect();
    Ok(crosstrees_harness::UpdateFeed::new()
        .check_all(&installed)
        .await)
}

/// Smart model→engine mapping: which running engine (if any) serves this
/// model name. Returns the engine's stable key.
#[tauri::command]
async fn detect_engine_for_model(model: String) -> Option<String> {
    crosstrees_harness::detect_engine_for_model(&model)
        .await
        .map(|kind| kind.key().to_string())
}

// --------------------------------------------- runtime tuning (ADR 0035)

/// A snapshot of this machine for the tuning math: CPU, RAM, GPU.
#[tauri::command]
async fn hardware_snapshot() -> crosstrees_harness::HardwareSnapshot {
    crosstrees_harness::hardware_snapshot().await
}

/// A GGUF model file's fingerprint: architecture, context ceiling, layer
/// count, head dims. The header is read straight from disk.
#[tauri::command]
async fn model_fingerprint(
    model_path: String,
) -> Result<crosstrees_harness::ModelFingerprint, String> {
    let path = std::path::PathBuf::from(&model_path);
    tokio::task::spawn_blocking(move || crosstrees_harness::gguf_inspect(&path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// The full tuning advice for one model file: its fingerprint, this rig's
/// snapshot, and the recommended runtime configuration with rationale.
#[tauri::command]
async fn recommend_runtime_config(model_path: String) -> Result<manager::RuntimeAdvice, String> {
    let path = std::path::PathBuf::from(&model_path);
    let fingerprint = tokio::task::spawn_blocking(move || crosstrees_harness::gguf_inspect(&path))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let hardware = crosstrees_harness::hardware_snapshot().await;
    let tuning = crosstrees_harness::recommend(&fingerprint, &hardware);
    Ok(manager::RuntimeAdvice {
        fingerprint,
        hardware,
        tuning,
    })
}

/// A model's stored runtime profile, if one exists.
#[tauri::command]
async fn model_runtime_profile(
    manager: State<'_, RunManager>,
    model_path: String,
) -> Result<Option<crosstrees_store::runtime::ModelRuntimeProfile>, String> {
    manager
        .store()
        .model_runtime_profile(&model_path)
        .await
        .map_err(|e| e.to_string())
}

/// Save a model's runtime profile as the operator's manual tuning (the
/// source is `manual`; rationale records what was overridden and why the
/// UI surfaced it).
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn save_model_runtime_profile(
    manager: State<'_, RunManager>,
    model_path: String,
    engine_kind: String,
    ctx_size: u32,
    gpu_layers: String,
    threads: u32,
    flash_attn: bool,
    memory_lock: bool,
    mmap: bool,
) -> Result<crosstrees_store::runtime::ModelRuntimeProfile, String> {
    if crosstrees_harness::GpuLayerSetting::parse(&gpu_layers).is_none() {
        return Err(format!("invalid gpu_layers {gpu_layers:?}"));
    }
    manager
        .store()
        .save_model_runtime_profile(&crosstrees_store::runtime::ModelRuntimeProfile {
            id: 0,
            model_path,
            engine_kind,
            ctx_size,
            gpu_layers,
            threads: threads.max(1),
            flash_attn,
            memory_lock,
            mmap,
            extra_flags: Vec::new(),
            source: "manual".to_string(),
            rationale: vec!["Tuned manually by the operator.".to_string()],
            created_at: String::new(),
            updated_at: String::new(),
        })
        .await
        .map_err(|e| e.to_string())
}

/// A model's load history, newest first.
#[tauri::command]
async fn model_load_history(
    manager: State<'_, RunManager>,
    model_path: String,
    limit: Option<i64>,
) -> Result<Vec<crosstrees_store::runtime::ModelLoadRecord>, String> {
    manager
        .store()
        .model_load_history(&model_path, limit.unwrap_or(20))
        .await
        .map_err(|e| e.to_string())
}

/// Load attempts across every model, newest first — the engines panel feed.
#[tauri::command]
async fn recent_model_loads(
    manager: State<'_, RunManager>,
    limit: Option<i64>,
) -> Result<Vec<crosstrees_store::runtime::ModelLoadRecord>, String> {
    manager
        .store()
        .recent_model_loads(limit.unwrap_or(10))
        .await
        .map_err(|e| e.to_string())
}

/// Every model with a stored runtime profile — the settings inventory.
#[tauri::command]
async fn model_runtime_profiles(
    manager: State<'_, RunManager>,
) -> Result<Vec<crosstrees_store::runtime::ModelRuntimeProfile>, String> {
    manager
        .store()
        .model_runtime_profiles()
        .await
        .map_err(|e| e.to_string())
}

/// The operator's local-engine choice (ADR 0029).
#[tauri::command]
async fn get_local_engine(
    manager: State<'_, RunManager>,
) -> Result<manager::LocalEngineChoice, String> {
    manager.local_engine_choice().await
}

/// Record the operator's local-engine choice.
#[tauri::command]
async fn set_local_engine(
    manager: State<'_, RunManager>,
    kind: String,
    port: Option<u16>,
) -> Result<(), String> {
    manager.set_local_engine_choice(&kind, port).await
}

/// Opens the file manager at a path's folder (Linux: `xdg-open` on the
/// parent directory) — the "Open folder" link beside model paths. Errors
/// when no file manager is available; the path itself is never touched.
#[tauri::command]
async fn reveal_path_in_folder(path: String) -> Result<(), String> {
    let candidate = std::path::Path::new(&path);
    let dir = candidate
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(candidate);
    std::process::Command::new("xdg-open")
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open a file manager: {e}"))
}

/// Runs the Crosstrees desktop application.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            start_run,
            run_work_order,
            launch_review_run,
            provider_health,
            provider_models,
            probe_model_endpoint,
            hf_search_models,
            hf_model_files,
            hf_model_metadata,
            pause_run,
            resume_run,
            cancel_run,
            run_events,
            run_diff,
            latest_run_diff,
            get_dispatch_policy,
            set_dispatch_policy,
            dispatch_ready,
            join_project,
            leave_project,
            peer_status,
            pause_project_work,
            resume_project_work,
            unload_models,
            projects_list,
            project_create,
            project_activate,
            project_set_dir,
            execution_level,
            set_execution_level,
            pending_command_approvals,
            resolve_command_approval,
            telegram_status,
            telegram_connect,
            telegram_disconnect,
            webhook_status,
            webhook_connect,
            webhook_disconnect,
            webhook_test,
            email_status,
            email_connect,
            email_disconnect,
            email_test,
            board,
            blockers,
            resolve_blocker,
            pending_notifications,
            defects,
            triage_defect,
            resolve_defect,
            evidence,
            attach_evidence_note,
            override_resource_gate,
            override_design_gate,
            launch_design_review,
            launch_sizing_run,
            launch_architecture_review,
            override_architecture_gate,
            planning_pipeline,
            sprint_view,
            answer_clarification,
            review_gate_decision,
            delivery_summary,
            burn_down,
            milestones,
            estimate_work_order,
            get_trigger_settings,
            set_trigger_settings,
            local_worker_state,
            set_local_worker_enabled,
            plans,
            plan_body,
            approve_plan,
            get_orchestrator_settings,
            set_orchestrator_settings,
            reviewer_settings,
            set_adversarial_settings,
            orchestrator_chat,
            setup_transcript,
            setup_coverage,
            close_work_order,
            pull_requests,
            merge_pull_request,
            close_pull_request,
            branch_policy_report,
            pr_audit_trail,
            fleet_nodes,
            fleet_listener_url,
            fleet_issue_pair_token,
            fleet_pair_tokens,
            fleet_discovered,
            peer_discovered_controllers,
            fleet_pair,
            fleet_unpair,
            get_fleet_settings,
            set_fleet_settings,
            dispatch_fleet,
            cloud_workers,
            cloud_worker_add,
            cloud_worker_remove,
            local_engines_status,
            start_local_engine,
            stop_local_engine,
            check_engine_updates,
            detect_engine_for_model,
            hardware_snapshot,
            model_fingerprint,
            recommend_runtime_config,
            model_runtime_profile,
            save_model_runtime_profile,
            model_load_history,
            recent_model_loads,
            model_runtime_profiles,
            reveal_path_in_folder,
            get_local_engine,
            set_local_engine
        ])
        .setup(|app| {
            let config = manager::default_config();
            std::fs::create_dir_all(&config.worktrees_dir)
                .map_err(|e| format!("worktrees dir: {e}"))?;
            let store_path = manager::default_store_path();
            if let Some(parent) = store_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("store dir: {e}"))?;
            }
            let store = tauri::async_runtime::block_on(crosstrees_store::Store::open(&store_path))
                .map_err(|e| format!("store: {e}"))?;
            let manager = RunManager::new(store, config);
            // Local engine lifecycle (ADR 0029): engines crosstrees started
            // are supervised through the shared manager — the same instance
            // the coordinator's auto-load path uses — and stopped when the
            // app exits.
            app.manage(crosstrees_harness::shared_engine_manager());
            // The resident trigger bus (timers + git-ref watch): fires
            // dispatch passes per the operator's trigger settings; it runs on
            // its own store handle so it outlives any single request.
            let trigger_store = manager.store().clone();
            // The Telegram notification channel (ADR 0030): one loop pushes
            // the notification log to the bound chat, one long-polls for the
            // operator's replies. Each runs on its own store handle.
            let tg_send_store = manager.store().clone();
            let tg_recv_store = manager.store().clone();
            // The webhook notification channel: one loop POSTs the
            // notification log to the operator's endpoint (watermark-based,
            // same delivery semantics as Telegram). Outbound-only in v1.
            let wh_send_store = manager.store().clone();
            // The email notification channel (ADR 0032): one loop emails
            // the notification log through the operator's SMTP relay.
            let email_store = manager.store().clone();
            // The fleet host (Phase 3) runs on its own store handle too:
            // accept, dispatch-under-lease, heartbeat, reclaim.
            let fleet_store = manager.store().clone();
            app.manage(manager);
            tauri::async_runtime::spawn(async move {
                manager::trigger_loop(trigger_store, manager::TRIGGER_TICK_SECS).await;
            });
            tauri::async_runtime::spawn(async move {
                telegram::send_loop(tg_send_store).await;
            });
            tauri::async_runtime::spawn(async move {
                telegram::recv_loop(tg_recv_store).await;
            });
            tauri::async_runtime::spawn(async move {
                webhook::send_loop(wh_send_store).await;
            });
            tauri::async_runtime::spawn(async move {
                email::send_loop(email_store).await;
            });
            // This machine's worker identity: the app *is* this machine's
            // worker (the local model is a given), so it owns the default
            // identity file — the same one `crosstrees-node` uses. A node
            // run on this box therefore presents the controller's own
            // identity, and the fleet refuses to pair a machine with itself
            // (one worker per machine). A broken identity file degrades to
            // "guard disabled", never to a failed startup.
            let mut fleet_config = fleet_host::FleetHostConfig::default();
            match std::env::var("HOME") {
                Ok(home) => {
                    let identity_path = std::path::Path::new(&home)
                        .join(".crosstrees")
                        .join("node-identity.hex");
                    match crosstrees_fleet::load_or_create_identity(&identity_path) {
                        Ok(identity) => {
                            fleet_config.self_node_id = Some(identity.node_id());
                            // TLS posture (wss://) is opt-in: with
                            // CROSSTREES_FLEET_TLS set, the listener serves
                            // identity-bound certificates and peers dial
                            // wss:// pinning the controller's node id.
                            // Plaintext ws:// stays the loopback/LAN default.
                            if std::env::var("CROSSTREES_FLEET_TLS").is_ok() {
                                eprintln!(
                                    "crosstrees: fleet listener serving wss:// (TLS, controller \
                                     node id {})",
                                    identity.node_id()
                                );
                                fleet_config.tls_identity = Some(identity);
                            }
                        }
                        Err(error) => eprintln!(
                            "crosstrees: worker identity unavailable ({error}); \
                             self-pairing guard disabled"
                        ),
                    }
                }
                Err(_) => eprintln!("crosstrees: no HOME; self-pairing guard disabled"),
            }
            // A bind failure is logged, not fatal: the app still runs
            // local-only; the fleet commands report the absence.
            match tauri::async_runtime::block_on(fleet_host::FleetHost::start(
                fleet_store,
                fleet_config,
            )) {
                Ok(host) => {
                    app.manage(host);
                }
                Err(error) => eprintln!("crosstrees: fleet host not started: {error}"),
            }
            Ok(())
        })
        .on_window_event(|app, event| {
            // Engines crosstrees started die with the app (ADR 0029). The
            // shutdown is best-effort with a hard time cap so a wedged
            // engine can never hold the exit hostage.
            if matches!(event, tauri::WindowEvent::Destroyed) {
                if let Some(engines) = app.try_state::<Arc<crosstrees_harness::EngineManager>>() {
                    tauri::async_runtime::block_on(async {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(5),
                            engines.shutdown_all(),
                        )
                        .await;
                    });
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running Crosstrees shell");
}
