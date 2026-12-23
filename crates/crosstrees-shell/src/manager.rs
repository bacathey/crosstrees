//! Run manager: starts agent runs, keeps their controls, and answers
//! spectate queries. GUI-free so it can be tested without Tauri (ADR 0018);
//! the Tauri commands in `lib.rs` are a thin skin over this.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crosstrees_agents_native::{
    default_tools, run_agent, AgentConfig, AgentEvent, Budgets, RunControl, RunOutcome, RunSpec,
    RunWorkspace,
};
use crosstrees_core::{
    decide, states, DispatchDecision, DispatchPolicyKind, ReadyOrder, WorkerProfile,
};
use crosstrees_harness::{
    AnthropicConfig, AnthropicProvider, Health, ModelProvider, OpenAiConfig, OpenAiProvider,
    ProviderBudget, ProviderKind, RunBudget,
};
use crosstrees_store::control_plane::{WorkOrderDetail, WorkerProfileRow};
use crosstrees_store::{repo::RunEvent, Store};
use tokio::sync::{mpsc, Mutex};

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

/// Owns live runs and the store they persist to.
pub struct RunManager {
    store: Store,
    config: ManagerConfig,
    runs: Mutex<HashMap<i64, LiveRun>>,
    provider_budgets: Mutex<HashMap<String, Arc<ProviderBudget>>>,
}

impl RunManager {
    /// A manager over an open store.
    pub fn new(store: Store, config: ManagerConfig) -> Self {
        Self {
            store,
            config,
            runs: Mutex::new(HashMap::new()),
            provider_budgets: Mutex::new(HashMap::new()),
        }
    }

    /// Start a run: create store records, a worktree, and the agent loop.
    /// Returns the run id.
    pub async fn start_run(&self, params: StartRunParams) -> Result<i64, String> {
        // Validate the repository before writing anything, so a bad path
        // never leaves junk rows or a confusing io error behind.
        validate_repo_path(&params.repo_path).await?;

        // Project + work order + run rows (ADR 0011: one active project).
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
        let run = self.store.create_run(work_order.id).await.map_err(fmt)?;
        self.store
            .set_run_status(run.id, "running")
            .await
            .map_err(fmt)?;

        // Dedicated worktree on a feature branch (ADR 0006).
        let workspace = RunWorkspace::create(
            &params.repo_path,
            &self.config.worktrees_dir,
            &run.id.to_string(),
        )
        .await
        .map_err(|e| format!("worktree: {e}"))?;

        // Provider + budget + controls.
        let provider = build_provider(
            params.provider,
            &params.base_url,
            params.api_key.as_deref(),
            &params.model,
        );
        let budget = RunBudget::new(params.token_budget);
        let provider_key = format!("{}|{}|{}", params.provider, params.base_url, params.model);
        let provider_budget = {
            let mut table = self.provider_budgets.lock().await;
            table
                .entry(provider_key)
                .or_insert_with(|| Arc::new(ProviderBudget::new(self.config.provider_budget_cap)))
                .clone()
        };
        let budgets = Budgets {
            run: budget,
            provider: Some(provider_budget),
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
                if let AgentEvent::RunFinished { outcome } = &event {
                    let status = match outcome {
                        RunOutcome::FinalAnswer { .. } => "finished",
                        RunOutcome::Cancelled => "cancelled",
                        RunOutcome::BudgetExceeded { .. }
                        | RunOutcome::MaxIterations { .. }
                        | RunOutcome::ProviderError { .. } => "failed",
                    };
                    let _ = store.set_run_status(run.id, status).await;
                }
            }
        });

        let spec = RunSpec {
            goal: params.goal.clone(),
            config: AgentConfig {
                model: params.model.clone(),
                ..Default::default()
            },
        };
        let workspace_path = self
            .runs
            .lock()
            .await
            .get(&run.id)
            .map(|live| live.workspace.path().to_path_buf())
            .ok_or_else(|| "run vanished".to_string())?;
        tokio::spawn(async move {
            let outcome = run_agent(
                provider,
                default_tools(),
                workspace_path,
                spec,
                control,
                budgets,
                tx,
            )
            .await;
            let _ = outcome; // terminal status is stamped by the drainer task
        });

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

    /// The operator's dispatch policy (settings key `dispatch_policy`);
    /// defaults to `manual_assign_only` until configured.
    pub async fn dispatch_policy(&self) -> Result<DispatchPolicyKind, String> {
        match self
            .store
            .get_setting(DISPATCH_POLICY_KEY)
            .await
            .map_err(fmt)?
        {
            Some(s) => DispatchPolicyKind::parse(&s)
                .ok_or_else(|| format!("unknown dispatch policy {s:?}")),
            None => Ok(DispatchPolicyKind::ManualOnly),
        }
    }

    /// Set the operator's dispatch policy.
    pub async fn set_dispatch_policy(&self, kind: DispatchPolicyKind) -> Result<(), String> {
        self.store
            .set_setting(DISPATCH_POLICY_KEY, kind.as_str())
            .await
            .map_err(fmt)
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
        let project = match self.store.active_project().await.map_err(fmt)? {
            Some(p) => p,
            None => return Ok(Vec::new()),
        };
        let ready = self.store.ready_queue(project.id).await.map_err(fmt)?;
        if ready.is_empty() {
            return Ok(Vec::new());
        }
        let policy = self.dispatch_policy().await?;
        let workers: Vec<WorkerProfile> = self
            .store
            .list_workers(true)
            .await
            .map_err(fmt)?
            .into_iter()
            .map(worker_profile_from_row)
            .collect();

        let mut decisions = Vec::new();
        for order in &ready {
            let decision = self
                .dispatch_one(policy, order, &workers)
                .await?
                .ok_or_else(|| "dispatch vanished".to_string())?;
            decisions.push(decision);
        }
        Ok(decisions)
    }

    /// Decide one ready order and persist its provenance (plus the
    /// `approved → dispatched` transition when a worker was chosen).
    async fn dispatch_one(
        &self,
        policy: DispatchPolicyKind,
        order: &WorkOrderDetail,
        workers: &[WorkerProfile],
    ) -> Result<Option<DispatchDecision>, String> {
        let ready_order =
            ReadyOrder::from_requirements(order.id, &order.title, &order.resource_requirements);
        let decision = decide(&ready_order, workers, policy);

        self.store
            .append_audit(
                "scheduler",
                "dispatch_decision",
                &serde_json::to_value(&decision).unwrap_or_default(),
            )
            .await
            .map_err(fmt)?;

        if let Some(worker) = &decision.worker {
            let from = states::WorkOrderStatus::parse(&order.status).ok_or_else(|| {
                format!(
                    "work order {} has unknown status {:?}",
                    order.id, order.status
                )
            })?;
            states::transition(from, states::WorkOrderStatus::Dispatched)
                .map_err(|e| e.to_string())?;
            self.store
                .set_work_order_status(order.id, states::WorkOrderStatus::Dispatched.as_str())
                .await
                .map_err(fmt)?;
            self.store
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

    /// Events of a run after `after_seq`, in order (spectate polling).
    pub async fn events(&self, run_id: i64, after_seq: i64) -> Result<Vec<RunEvent>, String> {
        let all = self.store.list_run_events(run_id).await.map_err(fmt)?;
        Ok(all.into_iter().filter(|e| e.seq > after_seq).collect())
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
}

fn fmt<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// Settings key holding the operator's dispatch policy.
pub const DISPATCH_POLICY_KEY: &str = "dispatch_policy";

/// Persisted profile row → core policy input.
fn worker_profile_from_row(w: WorkerProfileRow) -> WorkerProfile {
    WorkerProfile {
        id: w.id,
        name: w.name,
        capabilities: w.capabilities,
        strengths: w.strengths,
        cost_per_mtok: w.cost_per_mtok,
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
            .upsert_worker_profile("rusty", &caps(&["rust"]), &caps(&["rust"]), None, true)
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
            .upsert_worker_profile("cheap", &caps(&["rust"]), &[], Some(5.0), true)
            .await
            .unwrap();
        store
            .upsert_worker_profile(
                "strong",
                &caps(&["rust"]),
                &caps(&["rust"]),
                Some(1.0),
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
            .upsert_worker_profile("pricey", &caps(&["rust"]), &[], Some(5.0), true)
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
}
