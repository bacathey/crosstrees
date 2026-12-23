//! crosstrees-shell — Tauri app: window, tray, IPC commands, event fan-out. Thin.
//! The only crate allowed to depend on Tauri (ADR 0002/0018).
//!
//! The commands here are a skin over [`manager::RunManager`], which is
//! GUI-free and unit-tested without Tauri.

pub mod manager;

use manager::{RunManager, StartRunParams};
use tauri::{Manager as _, State};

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
) -> Result<i64, String> {
    let kind = match provider.as_deref() {
        None | Some("") => crosstrees_harness::ProviderKind::default(),
        Some(s) => crosstrees_harness::ProviderKind::parse(s)
            .ok_or_else(|| format!("unknown provider {s:?} — use \"openai\" or \"anthropic\""))?,
    };
    manager
        .start_run(StartRunParams {
            goal,
            provider: kind,
            base_url,
            api_key,
            model,
            repo_path: std::path::PathBuf::from(repo_path),
            token_budget,
        })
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

/// Pause a running run.
#[tauri::command]
async fn pause_run(manager: State<'_, RunManager>, run_id: i64) -> Result<(), String> {
    manager.pause(run_id).await
}

/// Resume a paused run.
#[tauri::command]
async fn resume_run(manager: State<'_, RunManager>, run_id: i64) -> Result<(), String> {
    manager.resume(run_id).await
}

/// Cancel a run.
#[tauri::command]
async fn cancel_run(manager: State<'_, RunManager>, run_id: i64) -> Result<(), String> {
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

/// The run's cumulative diff.
#[tauri::command]
async fn run_diff(manager: State<'_, RunManager>, run_id: i64) -> Result<String, String> {
    manager.diff(run_id).await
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

/// Runs the Crosstrees desktop application.
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            start_run,
            provider_health,
            provider_models,
            pause_run,
            resume_run,
            cancel_run,
            run_events,
            run_diff,
            get_dispatch_policy,
            set_dispatch_policy,
            dispatch_ready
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
            app.manage(RunManager::new(store, config));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Crosstrees shell");
}
