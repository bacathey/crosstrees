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
use crosstrees_harness::{
    AnthropicConfig, AnthropicProvider, Health, ModelProvider, OpenAiConfig, OpenAiProvider,
    ProviderBudget, ProviderKind, RunBudget,
};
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
