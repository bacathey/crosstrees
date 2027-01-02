//! The peer node runtime: authenticate, accept assignments, run, stream.
//!
//! One [`PeerNode`] keeps a session to its controller. The read loop answers
//! `assign` requests (spawning an execution task per assignment) and
//! `run.pause` / `run.resume` / `run.kill` controls; a heartbeat task reports
//! liveness; when the session dies the outer loop reconnects and re-handshakes
//! with backoff. A per-assignment lease-renewal task extends the lease while
//! the run lives and cancels the run if the lease lapses — the controller is
//! then free to reclaim and re-dispatch without two nodes doing the same work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, Mutex};

use async_trait::async_trait;
use crosstrees_agents_native::{
    default_tools, landing,
    policy::{CommandApprover, ExecutionLevel, ExecutionPolicy},
    run_agent, AgentConfig, AgentEvent, Budgets, RunControl, RunSpec, RunWorkspace,
};
use crosstrees_fleet::{node_handshake_ext, NodeIdentity, Session};
use crosstrees_harness::{ModelProvider, OpenAiConfig, OpenAiProvider};
use crosstrees_protocol::jsonrpc::{error_code, Incoming, RpcError};
use crosstrees_protocol::messages::{
    method, Assignment, AssignmentAck, CommandApprovalRequest, CommandApprovalVerdict, ControlAck,
    FetchDiff, FetchDiffAck, Heartbeat, HeartbeatAck, LeaseRenew, LeaseRenewAck, NodeCapabilities,
    NodeKind, RunControl as WireRunControl, RunEvent,
};

use crate::bridge::to_run_event_kind;

/// Everything a peer node needs to join a controller.
pub struct PeerNodeConfig {
    /// Controller WebSocket endpoint, e.g. `ws://10.0.0.2:8710`.
    pub controller_url: String,
    /// Operator-chosen display name.
    pub node_name: String,
    /// This node's identity key (persisted by the caller, e.g. main.rs).
    pub identity: NodeIdentity,
    /// Advertised capabilities.
    pub capabilities: NodeCapabilities,
    /// OpenAI-compatible endpoint serving the models assignments name
    /// (v1 nodes speak OpenAI-compatible providers only — Ollama, LM Studio,
    /// or any gateway).
    pub openai_base_url: String,
    /// Bearer token for the endpoint, when it needs one.
    pub openai_api_key: Option<String>,
    /// Directory run worktrees are created under.
    pub workspaces_dir: PathBuf,
    /// Heartbeat interval in seconds.
    pub heartbeat_secs: u64,
    /// One-time WAN pairing token: presented in the hello so a controller
    /// that has never seen this node can pair it on the spot. Ignored by
    /// controllers that already have the node paired (or don't do token
    /// pairing). Kept in config and re-presented on every reconnect —
    /// harmless once spent, since the identity is then allowlisted.
    pub pair_token: Option<String>,
    /// The controller's node id, required when `controller_url` is `wss://`:
    /// the TLS layer pins the controller's identity-bound certificate to it
    /// (ADR 0016/0020). Ignored for plaintext `ws://` URLs.
    pub controller_node_id: Option<String>,
}

/// A headless peer executor.
pub struct PeerNode {
    config: PeerNodeConfig,
    provider: Arc<dyn ModelProvider>,
    /// Live runs by control-plane run id, for pause/resume/kill.
    controls: Arc<Mutex<HashMap<i64, RunControl>>>,
    /// Diff handles by run id, for `run.diff`. Registered when a workspace is
    /// created so live *and* finished runs can be diffed; worktrees are never
    /// cleaned up, so entries live for the node's lifetime. The map is in
    /// memory — a node restart loses it (runs answer RUN_NOT_FOUND until the
    /// worktree is re-registered).
    workspaces: Arc<Mutex<HashMap<i64, RunWorkspace>>>,
}

impl PeerNode {
    /// Build a node from config with its default provider: the OpenAI-compatible
    /// endpoint named in the config (Ollama, LM Studio, or any gateway).
    pub fn new(config: PeerNodeConfig) -> Self {
        let provider = OpenAiProvider::new(OpenAiConfig {
            id: format!("node-{}", config.node_name),
            base_url: config.openai_base_url.clone(),
            api_key: config.openai_api_key.clone(),
        });
        Self::with_provider(config, Arc::new(provider))
    }

    /// Build a node around an injected provider — the seam tests use to drive
    /// real assignments without a live model endpoint.
    pub fn with_provider(config: PeerNodeConfig, provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            config,
            provider,
            controls: Arc::new(Mutex::new(HashMap::new())),
            workspaces: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Run forever: connect, handshake, serve, and reconnect on failure.
    pub async fn run(self) -> ! {
        let mut backoff = std::time::Duration::from_secs(1);
        loop {
            match self.connect_and_serve().await {
                Ok(()) => {
                    // Clean exit only happens on shutdown paths; reset backoff.
                    backoff = std::time::Duration::from_secs(1);
                }
                Err(error) => {
                    eprintln!("crosstrees-node: session ended: {error}; retrying");
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(std::time::Duration::from_secs(30));
        }
    }

    async fn connect_and_serve(&self) -> Result<(), RpcError> {
        let session = self.dial().await?;
        node_handshake_ext(
            &session,
            &self.config.identity,
            &self.config.node_name,
            NodeKind::Peer,
            self.config.capabilities.clone(),
            self.config.pair_token.clone(),
        )
        .await?;
        eprintln!(
            "crosstrees-node: paired session open with {}",
            self.config.controller_url
        );
        self.serve(session).await
    }

    /// Open the transport: TLS (`wss://`, pinning the controller's node id)
    /// or plaintext (`ws://`, loopback/LAN posture).
    async fn dial(&self) -> Result<Session, RpcError> {
        if self.config.controller_url.starts_with("wss://") {
            let node_id = self.config.controller_node_id.as_deref().ok_or_else(|| {
                RpcError::new(
                    error_code::INVALID_PARAMS,
                    "a wss:// controller requires --controller-node-id \
                     (the controller's hex node id, for TLS pinning)",
                )
            })?;
            let ws = crosstrees_fleet::connect_tls(&self.config.controller_url, node_id).await?;
            Ok(Session::from_socket(ws))
        } else {
            Session::connect(&self.config.controller_url).await
        }
    }

    /// Serve one authenticated session until it dies.
    async fn serve(&self, session: Session) -> Result<(), RpcError> {
        let heartbeat = tokio::spawn(heartbeat_loop(
            session.clone(),
            self.config.identity.node_id(),
            Arc::clone(&self.controls),
            self.config.heartbeat_secs,
        ));

        let result = self.read_loop(&session).await;
        heartbeat.abort();
        result
    }

    async fn read_loop(&self, session: &Session) -> Result<(), RpcError> {
        while let Some(incoming) = session.next_incoming().await {
            match incoming {
                Incoming::Request(request) => match request.method.as_str() {
                    method::ASSIGN => {
                        let assignment: Assignment =
                            serde_json::from_value(request.params.clone().unwrap_or_default())
                                .map_err(|e| {
                                    RpcError::new(
                                        error_code::INVALID_PARAMS,
                                        format!("malformed assignment: {e}"),
                                    )
                                })?;
                        // Register the control *before* the ack: the
                        // controller may pause/kill the instant it sees the
                        // assignment accepted, and the run must be reachable.
                        let control = RunControl::new();
                        self.controls
                            .lock()
                            .await
                            .insert(assignment.run_id, control.clone());
                        session
                            .respond(
                                request.id,
                                serde_json::to_value(AssignmentAck {
                                    assignment_id: assignment.assignment_id.clone(),
                                    // A lease is 1:1 with its assignment: the
                                    // assignment id *is* the lease id.
                                    lease_id: assignment.assignment_id.clone(),
                                    lease_expires_in_secs: assignment.lease_ttl_secs,
                                })
                                .expect("ack is valid JSON"),
                            )
                            .map_err(|e| {
                                RpcError::new(error_code::INTERNAL_ERROR, e.to_string())
                            })?;
                        let task_session = session.clone();
                        let assignment_clone = assignment.clone();
                        let provider = Arc::clone(&self.provider);
                        let controls = Arc::clone(&self.controls);
                        let workspaces = Arc::clone(&self.workspaces);
                        let workspaces_dir = self.config.workspaces_dir.clone();
                        tokio::spawn(async move {
                            if let Err(e) = execute_assignment(
                                task_session,
                                assignment_clone,
                                provider,
                                controls,
                                workspaces,
                                control,
                                &workspaces_dir,
                            )
                            .await
                            {
                                eprintln!("crosstrees-node: run failed: {e}");
                            }
                        });
                    }
                    method::RUN_DIFF => {
                        // A malformed request gets an honest error — it must
                        // not take the session (and every other run) down.
                        let fetch: FetchDiff = match serde_json::from_value(
                            request.params.clone().unwrap_or_default(),
                        ) {
                            Ok(fetch) => fetch,
                            Err(e) => {
                                let _ = session.respond_err(
                                    request.id,
                                    RpcError::new(
                                        error_code::INVALID_PARAMS,
                                        format!("malformed fetch-diff: {e}"),
                                    ),
                                );
                                continue;
                            }
                        };
                        // Clone the handle out, then run git outside the lock.
                        let handle = {
                            let workspaces = self.workspaces.lock().await;
                            workspaces.get(&fetch.run_id).cloned()
                        };
                        match handle {
                            Some(workspace) => match workspace.diff().await {
                                Ok(diff) => {
                                    session
                                        .respond(
                                            request.id,
                                            serde_json::to_value(FetchDiffAck { diff })
                                                .expect("ack is valid JSON"),
                                        )
                                        .map_err(|e| {
                                            RpcError::new(error_code::INTERNAL_ERROR, e.to_string())
                                        })?;
                                }
                                Err(e) => {
                                    let _ = session.respond_err(
                                        request.id,
                                        RpcError::new(
                                            error_code::INTERNAL_ERROR,
                                            format!("diff failed: {e}"),
                                        ),
                                    );
                                }
                            },
                            None => {
                                // The registry is in memory: a node restart
                                // forgets every run it ever executed.
                                let _ = session.respond_err(
                                    request.id,
                                    RpcError::new(
                                        error_code::RUN_NOT_FOUND,
                                        format!(
                                            "no workspace record for run {} — node may have restarted",
                                            fetch.run_id
                                        ),
                                    ),
                                );
                            }
                        }
                    }
                    m @ (method::PAUSE | method::RESUME | method::KILL) => {
                        let control: WireRunControl =
                            serde_json::from_value(request.params.clone().unwrap_or_default())
                                .map_err(|e| {
                                    RpcError::new(
                                        error_code::INVALID_PARAMS,
                                        format!("malformed control: {e}"),
                                    )
                                })?;
                        let found = {
                            let controls = self.controls.lock().await;
                            controls.get(&control.run_id).cloned()
                        };
                        match found {
                            Some(run_control) => {
                                match m {
                                    method::PAUSE => run_control.pause(),
                                    method::RESUME => run_control.resume(),
                                    _ => run_control.cancel(),
                                }
                                let _ = session.respond(
                                    request.id,
                                    serde_json::to_value(ControlAck {
                                        run_id: control.run_id,
                                    })
                                    .expect("ack is valid JSON"),
                                );
                            }
                            None => {
                                let _ = session.respond_err(
                                    request.id,
                                    RpcError::new(
                                        error_code::RUN_NOT_FOUND,
                                        format!("no active run {}", control.run_id),
                                    ),
                                );
                            }
                        }
                    }
                    other => {
                        let _ = session.respond_err(
                            request.id,
                            RpcError::new(
                                error_code::METHOD_NOT_FOUND,
                                format!("unknown method {other}"),
                            ),
                        );
                    }
                },
                // The controller pushes no notifications to nodes in v1, and
                // responses are resolved by the session driver.
                Incoming::Notification(_) | Incoming::Response(_) => {}
            }
        }
        Err(RpcError::new(
            error_code::INTERNAL_ERROR,
            "controller session closed",
        ))
    }
}

/// Liveness: report heartbeats until the session dies.
async fn heartbeat_loop(
    session: Session,
    node_id: String,
    controls: Arc<Mutex<HashMap<i64, RunControl>>>,
    interval_secs: u64,
) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval_secs.max(1)));
    loop {
        ticker.tick().await;
        let active = controls.lock().await.len() as u32;
        let ok = session
            .call(
                method::HEARTBEAT,
                serde_json::to_value(Heartbeat {
                    node_id: node_id.clone(),
                    active_runs: active,
                })
                .expect("heartbeat is valid JSON"),
            )
            .await
            .and_then(|value| {
                serde_json::from_value::<HeartbeatAck>(value)
                    .map_err(|e| RpcError::new(error_code::INTERNAL_ERROR, e.to_string()))
            })
            .is_ok();
        if !ok {
            return; // session dead; the outer loop reconnects
        }
    }
}

/// ADR 0024: sync with the coordinator's remote before any work starts.
/// Returns the base ref for the run's worktree — the fetched feature branch
/// (`origin/<feature>`, then the local `<feature>`) when the assignment names
/// one and it exists, else `HEAD`. A repo with an `origin` that cannot be
/// reached is an error: workers never work from a stale base. Repos without
/// an `origin` keep the single-machine posture (sync skipped, `HEAD`).
async fn sync_base_ref(repo: &Path, feature: Option<&str>) -> Result<String, String> {
    if !landing::has_origin(repo)
        .await
        .map_err(|e| format!("origin probe: {e}"))?
    {
        return Ok("HEAD".to_string());
    }
    landing::fetch_origin(repo)
        .await
        .map_err(|e| format!("pre-work sync failed: {e}"))?;
    if let Some(fb) = feature {
        let remote = format!("origin/{fb}");
        if landing::ref_exists(repo, &remote).await {
            return Ok(remote);
        }
        if landing::ref_exists(repo, fb).await {
            return Ok(fb.to_string());
        }
    }
    Ok("HEAD".to_string())
}

/// ADR 0024: pull remote updates into the working branch, then push the
/// synced branch back to the coordinator's remote so its working → feature
/// PR records against received code. Best effort after the run: errors are
/// returned for honest logging, never fail a completed run. A sync conflict
/// leaves the branch as the agent left it — the push still happens (work is
/// never lost) and the coordinator's PR-conflict path takes it from there.
async fn sync_and_push_back(
    repo: &Path,
    worktree: &Path,
    feature: Option<&str>,
    run_id: i64,
) -> Result<(), String> {
    if !landing::has_origin(repo)
        .await
        .map_err(|e| format!("origin probe: {e}"))?
    {
        return Ok(());
    }
    if let Some(fb) = feature {
        // Re-fetch: the feature branch may have moved while the run worked.
        if let Err(e) = landing::fetch_origin(repo).await {
            eprintln!("crosstrees-node: run {run_id} finish-time fetch failed: {e}");
        }
        if let Err(e) = landing::merge_origin_into_worktree(worktree, fb).await {
            eprintln!(
                "crosstrees-node: run {run_id} sync with {fb} failed: {e} — pushing the branch as-is"
            );
        }
    }
    landing::push_working_branch(repo, &format!("crosstrees/run-{run_id}"))
        .await
        .map_err(|e| format!("push-back failed: {e}"))
}

/// How long a worker waits on the controller's verdict before refusing.
const WIRE_APPROVAL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

/// Command approver for peer runs (ADR 0028): gated commands travel to the
/// controller, which applies the project's execution-level semantics — the
/// operator's decision or a coordinator-model review — and answers. Fail
/// closed: any transport error, malformed verdict, or timeout refuses.
pub struct WireApprover {
    session: Session,
    assignment_id: String,
    run_id: i64,
}

impl WireApprover {
    pub fn new(session: Session, assignment_id: String, run_id: i64) -> Arc<Self> {
        Arc::new(Self {
            session,
            assignment_id,
            run_id,
        })
    }
}

#[async_trait]
impl CommandApprover for WireApprover {
    async fn approve(&self, argv: &[String], cwd: &Path) -> bool {
        let req = CommandApprovalRequest {
            assignment_id: self.assignment_id.clone(),
            run_id: self.run_id,
            argv: argv.to_vec(),
            cwd: cwd.to_string_lossy().to_string(),
        };
        let call = self.session.call(
            method::COMMAND_APPROVAL,
            serde_json::to_value(&req).expect("approval request is valid JSON"),
        );
        match tokio::time::timeout(WIRE_APPROVAL_TIMEOUT, call).await {
            Ok(Ok(value)) => serde_json::from_value::<CommandApprovalVerdict>(value)
                .map(|v| v.approve)
                .unwrap_or(false),
            // Timeout, transport error, or a verdict we cannot parse: refuse.
            _ => false,
        }
    }
}

/// One assignment: worktree, lease renewal, agent run, event stream.
async fn execute_assignment(
    session: Session,
    assignment: Assignment,
    provider: Arc<dyn ModelProvider>,
    controls: Arc<Mutex<HashMap<i64, RunControl>>>,
    workspaces: Arc<Mutex<HashMap<i64, RunWorkspace>>>,
    control: RunControl,
    workspaces_dir: &Path,
) -> Result<(), RpcError> {
    let run_id = assignment.run_id;
    let run_key = run_id.to_string();
    let repo_path = Path::new(&assignment.repo);
    // Kept for the WireApprover below; `assignment` is moved into the
    // lease-renewal task later.
    let assignment_id = assignment.assignment_id.clone();

    // ADR 0024: the fleet's remote is synced before any work starts — the
    // worktree branches from the fetched feature branch, never a stale HEAD.
    let base_ref = match sync_base_ref(repo_path, assignment.branch.as_deref()).await {
        Ok(base) => base,
        Err(e) => {
            controls.lock().await.remove(&run_id);
            return Err(RpcError::new(
                error_code::INTERNAL_ERROR,
                format!("pre-work sync failed: {e}"),
            ));
        }
    };

    let workspace =
        match RunWorkspace::create_from(repo_path, workspaces_dir, &run_key, &base_ref).await {
            Ok(workspace) => workspace,
            Err(e) => {
                // The control was registered at accept time; drop it so the map
                // does not leak entries for runs that never started.
                controls.lock().await.remove(&run_id);
                return Err(RpcError::new(
                    error_code::INTERNAL_ERROR,
                    format!("workspace creation failed: {e}"),
                ));
            }
        };

    // Register a diff handle so `run.diff` serves this run — live and after
    // it finishes. The worktree itself is never cleaned up, so the entry stays
    // valid for the node's lifetime.
    workspaces.lock().await.insert(run_id, workspace.clone());

    // Event pipe: local AgentEvents cross the bridge and ride to the
    // controller as an ordered run.event stream with per-run sequence numbers.
    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AgentEvent>();
    let stream_session = session.clone();
    let forwarder = tokio::spawn(async move {
        let mut seq: u64 = 0;
        while let Some(event) = event_rx.recv().await {
            seq += 1;
            let wire = RunEvent {
                run_id,
                seq,
                event: to_run_event_kind(event),
            };
            if stream_session
                .notify(
                    method::RUN_EVENT,
                    serde_json::to_value(&wire).expect("run event is valid JSON"),
                )
                .is_err()
            {
                break; // session gone; events are best-effort
            }
        }
    });

    // Lease renewal: extend while the run lives; a lapsed lease means the
    // controller reclaimed the work — cancel so two nodes never do it twice.
    let (done_tx, mut done_rx) = tokio::sync::watch::channel(false);
    let renew_session = session.clone();
    let renew_control = control.clone();
    let renewer = tokio::spawn(async move {
        let ttl = assignment.lease_ttl_secs.max(2);
        let half = std::time::Duration::from_secs(ttl / 2);
        loop {
            tokio::select! {
                _ = tokio::time::sleep(half) => {}
                _ = done_rx.changed() => {
                    if *done_rx.borrow() { return; }
                }
            }
            let renewed = renew_session
                .call(
                    method::LEASE_RENEW,
                    serde_json::to_value(LeaseRenew {
                        lease_id: assignment.assignment_id.clone(),
                    })
                    .expect("renew is valid JSON"),
                )
                .await;
            match renewed {
                Ok(value) => {
                    let _ = serde_json::from_value::<LeaseRenewAck>(value);
                }
                Err(_) => {
                    // Lease renewal failed (lapsed or session trouble): stop
                    // burning budget on work the controller may have reclaimed.
                    renew_control.cancel();
                    return;
                }
            }
        }
    });

    let config = AgentConfig {
        model: assignment
            .model
            .clone()
            .unwrap_or_else(|| "default".to_string()),
        system_prompt: crosstrees_agents_native::DEFAULT_SYSTEM_PROMPT.to_string(),
        max_iterations: assignment.max_iterations.unwrap_or(25) as usize,
        max_tokens: assignment.max_tokens.map(|t| t.min(u32::MAX as u64) as u32),
    };
    let spec = RunSpec {
        goal: assignment.goal.clone(),
        config,
        history: vec![],
    };
    let budgets = Budgets::run_only(crosstrees_harness::RunBudget::new(assignment.max_tokens));

    // Execution levels ride the assignment (ADR 0028): `allow_all` runs
    // ungated (the ADR 0026 destructive-op guard still applies); anything
    // else — including a missing level from an older controller — gates every
    // command through the controller's approval channel, fail closed.
    let level = assignment
        .execution_level
        .as_deref()
        .and_then(ExecutionLevel::parse)
        .unwrap_or_default();
    let policy = match level {
        ExecutionLevel::AllowAll => ExecutionPolicy::allow_all(),
        gated => ExecutionPolicy::gated(
            gated,
            WireApprover::new(session.clone(), assignment_id, run_id),
        ),
    };

    let outcome = run_agent(
        provider,
        default_tools(),
        workspace.path().to_path_buf(),
        spec,
        control,
        budgets,
        policy,
        event_tx,
    )
    .await;

    let _ = done_tx.send(true);
    renewer.abort();
    // Let the forwarder drain the RunFinished event before returning.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), forwarder).await;

    // Land the run's work on its feature branch so the operator can inspect
    // or merge it; the worktree itself stays for diffing.
    let _ = workspace
        .commit_all(&format!("crosstrees: peer run {run_id}"))
        .await;

    // ADR 0024: pull remote updates into the working branch, then push it
    // back to the coordinator's remote. Best effort — logged, never fatal.
    if let Err(e) = sync_and_push_back(
        repo_path,
        workspace.path(),
        assignment.branch.as_deref(),
        run_id,
    )
    .await
    {
        eprintln!("crosstrees-node: run {run_id} {e}");
    }

    controls.lock().await.remove(&run_id);
    eprintln!("crosstrees-node: run {run_id} finished: {outcome:?}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use crosstrees_fleet::{controller_handshake, transport::Listener, Allowlist, TlsListener};
    use crosstrees_harness::{
        CompletionRequest, HarnessError, Health, ModelInfo, StreamEvent, Usage,
    };
    use crosstrees_protocol::jsonrpc::error_code;
    use crosstrees_protocol::messages::{
        ControlAck, Heartbeat as WireHeartbeat, HeartbeatAck as WireHeartbeatAck, LeaseRenewAck,
        RunEvent as WireRunEvent, RunEventKind, RunOutcome as WireOutcome,
    };
    use futures::StreamExt;
    use serde_json::json;

    /// A provider that answers immediately with one fixed sentence.
    struct InstantProvider;

    #[async_trait]
    impl ModelProvider for InstantProvider {
        fn id(&self) -> &str {
            "instant"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "stub".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            futures::stream::iter(vec![
                Ok(StreamEvent::ContentDelta("hello from peer".into())),
                Ok(StreamEvent::Usage(Usage {
                    prompt_tokens: 3,
                    completion_tokens: 3,
                })),
                Ok(StreamEvent::Done),
            ])
            .boxed()
        }
    }

    /// A provider that asks for `write_file` on its first completion and
    /// answers in prose afterwards — the run leaves a real diff in its
    /// worktree, which `run.diff` must serve.
    struct WritingProvider {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ModelProvider for WritingProvider {
        fn id(&self) -> &str {
            "writing"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "stub".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if call == 0 {
                futures::stream::iter(vec![
                    Ok(StreamEvent::ToolCallStart {
                        index: 0,
                        call_id: Some("c1".into()),
                        name: Some("write_file".into()),
                    }),
                    Ok(StreamEvent::ToolCallArgumentsDelta {
                        index: 0,
                        arguments: r#"{"path":"hello.txt","content":"hi from peer"}"#.into(),
                    }),
                    Ok(StreamEvent::Done),
                ])
                .boxed()
            } else {
                futures::stream::iter(vec![
                    Ok(StreamEvent::ContentDelta("wrote the file".into())),
                    Ok(StreamEvent::Done),
                ])
                .boxed()
            }
        }
    }

    /// A provider that runs two `run_command` commands — one per turn — and
    /// answers in prose after: `echo approved-work` then `echo denied-work`.
    /// The stub controller approves the first and denies the second (its
    /// verdict keys on the argv content), so the test observes both wire
    /// verdicts of the ADR 0028 approval channel.
    struct CommandingProvider {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ModelProvider for CommandingProvider {
        fn id(&self) -> &str {
            "commanding"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "stub".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (call_id, name) = match call {
                0 => ("c1", "echo approved-work"),
                1 => ("c2", "echo denied-work"),
                _ => {
                    return futures::stream::iter(vec![
                        Ok(StreamEvent::ContentDelta("commands settled".into())),
                        Ok(StreamEvent::Done),
                    ])
                    .boxed();
                }
            };
            futures::stream::iter(vec![
                Ok(StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: Some(call_id.into()),
                    name: Some("run_command".into()),
                }),
                Ok(StreamEvent::ToolCallArgumentsDelta {
                    index: 0,
                    arguments: json!({"argv": ["sh", "-c", name]}).to_string(),
                }),
                Ok(StreamEvent::Done),
            ])
            .boxed()
        }
    }

    /// A provider that blocks every completion until the watch is set — the
    /// run stays live so controls can be exercised against it. The test holds
    /// the sender side and releases the gate when it wants the run to end.
    struct GatedProvider {
        rx: tokio::sync::watch::Receiver<bool>,
    }

    impl GatedProvider {
        fn gated() -> (Self, tokio::sync::watch::Sender<bool>) {
            let (release, rx) = tokio::sync::watch::channel(false);
            (Self { rx }, release)
        }
    }

    #[async_trait]
    impl ModelProvider for GatedProvider {
        fn id(&self) -> &str {
            "gated"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "stub".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let mut rx = self.rx.clone();
            futures::stream::once(async move {
                let _ = rx.changed().await;
                Ok(StreamEvent::ContentDelta("gate open".into()))
            })
            .chain(futures::stream::iter(vec![Ok(StreamEvent::Done)]))
            .boxed()
        }
    }

    /// A committed git repo for assignments to run in.
    async fn test_repo(dir: &Path) {
        async fn git(dir: &Path, args: &[&str]) {
            let out = tokio::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .await
                .expect("git must run");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        git(dir, &["init", "-b", "main", "."]).await;
        git(dir, &["config", "user.email", "test@crosstrees"]).await;
        git(dir, &["config", "user.name", "Test"]).await;
        std::fs::write(dir.join("README.md"), "# peer test repo\n").unwrap();
        git(dir, &["add", "-A"]).await;
        git(dir, &["commit", "-m", "init"]).await;
    }

    fn test_config(
        controller_url: String,
        identity: NodeIdentity,
        workspaces_dir: PathBuf,
    ) -> PeerNodeConfig {
        PeerNodeConfig {
            controller_url,
            node_name: "test-node".into(),
            identity,
            capabilities: NodeCapabilities::default(),
            openai_base_url: "http://127.0.0.1:9/v1".into(),
            openai_api_key: None,
            workspaces_dir,
            heartbeat_secs: 1,
            pair_token: None,
            controller_node_id: None,
        }
    }

    /// A command the test sends over the controller's session.
    enum Cmd {
        Call {
            method: &'static str,
            params: serde_json::Value,
            reply: tokio::sync::oneshot::Sender<Result<serde_json::Value, RpcError>>,
        },
    }

    /// A stub controller: accepts, handshakes against an allowlist holding the
    /// node's identity, then answers heartbeats and lease renewals, collects
    /// `run.event` notifications into a channel, and executes test-issued
    /// calls (`assign`, `run.pause`, ...) on the same session.
    fn spawn_controller(
        listener: Listener,
        identity: NodeIdentity,
        reject_renewals: bool,
    ) -> (
        mpsc::UnboundedReceiver<WireRunEvent>,
        mpsc::UnboundedSender<Cmd>,
        tokio::task::JoinHandle<()>,
    ) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            let (session, _addr) = listener.accept().await.expect("accept");
            serve_stub_session(session, identity, reject_renewals, event_tx, cmd_rx).await;
        });
        (event_rx, cmd_tx, handle)
    }

    /// TLS variant of [`spawn_controller`]: the stub accepts on a TLS
    /// listener presenting the controller's identity-bound certificate.
    fn spawn_tls_controller(
        listener: TlsListener,
        identity: NodeIdentity,
        reject_renewals: bool,
    ) -> (
        mpsc::UnboundedReceiver<WireRunEvent>,
        mpsc::UnboundedSender<Cmd>,
        tokio::task::JoinHandle<()>,
    ) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let handle = tokio::spawn(async move {
            let (ws, _addr) = listener.accept().await.expect("TLS accept");
            let session = Session::from_socket(ws);
            serve_stub_session(session, identity, reject_renewals, event_tx, cmd_rx).await;
        });
        (event_rx, cmd_tx, handle)
    }

    /// The stub controller's serve loop over an already-accepted session:
    /// handshake against an allowlist holding the node's identity, then the
    /// heartbeat/renewal/event/command loop.
    async fn serve_stub_session(
        session: Session,
        identity: NodeIdentity,
        reject_renewals: bool,
        event_tx: mpsc::UnboundedSender<WireRunEvent>,
        mut cmd_rx: mpsc::UnboundedReceiver<Cmd>,
    ) {
        let node_id = identity.node_id();
        let mut allowlist = Allowlist::new();
        allowlist.pair(&node_id, "test");
        {
            let (hello, _ack) = controller_handshake(&session, &allowlist)
                .await
                .expect("handshake");
            assert_eq!(hello.node_name, "test-node");
            loop {
                tokio::select! {
                    incoming = session.next_incoming() => {
                        let Some(incoming) = incoming else { break };
                        match incoming {
                            Incoming::Request(request) => match request.method.as_str() {
                                method::HEARTBEAT => {
                                    let hb: WireHeartbeat =
                                        serde_json::from_value(request.params.unwrap_or_default())
                                            .unwrap();
                                    assert_eq!(hb.node_id, node_id);
                                    let _ = session.respond(
                                        request.id,
                                        serde_json::to_value(WireHeartbeatAck {})
                                            .expect("ack is valid JSON"),
                                    );
                                }
                                method::LEASE_RENEW => {
                                    let reply = if reject_renewals {
                                        Err(RpcError::new(
                                            error_code::LEASE_EXPIRED,
                                            "lease lapsed (test)",
                                        ))
                                    } else {
                                        Ok(serde_json::to_value(LeaseRenewAck {
                                            lease_id: "lease".into(),
                                            lease_expires_in_secs: 60,
                                        })
                                        .expect("ack is valid JSON"))
                                    };
                                    match reply {
                                        Ok(value) => {
                                            let _ = session.respond(request.id, value);
                                        }
                                        Err(error) => {
                                            let _ = session.respond_err(request.id, error);
                                        }
                                    }
                                }
                                method::COMMAND_APPROVAL => {
                                    // ADR 0028: a gated command arrives over
                                    // the wire. The stub's verdict keys on the
                                    // command content — anything carrying
                                    // "denied" is refused, everything else is
                                    // approved.
                                    let parsed: CommandApprovalRequest =
                                        serde_json::from_value(
                                            request.params.unwrap_or_default(),
                                        )
                                        .unwrap();
                                    let approve =
                                        !parsed.argv.iter().any(|a| a.contains("denied"));
                                    let _ = session.respond(
                                        request.id,
                                        serde_json::to_value(CommandApprovalVerdict { approve })
                                            .expect("verdict is valid JSON"),
                                    );
                                }
                                other => {
                                    let _ = session.respond_err(
                                        request.id,
                                        RpcError::new(
                                            error_code::METHOD_NOT_FOUND,
                                            format!("controller: unknown method {other}"),
                                        ),
                                    );
                                }
                            },
                            Incoming::Notification(note)
                                if note.method == method::RUN_EVENT =>
                            {
                                let event: WireRunEvent =
                                    serde_json::from_value(note.params.unwrap_or_default())
                                        .unwrap();
                                if event_tx.send(event).is_err() {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            None => break, // test dropped the command side
                            Some(Cmd::Call { method, params, reply }) => {
                                let _ = reply.send(session.call(method, params).await);
                            }
                        }
                    }
                }
            }
        }
    }

    fn assignment(repo: &Path, run_id: i64) -> Assignment {
        Assignment {
            assignment_id: format!("assign-{run_id}"),
            run_id,
            work_order_id: 7,
            goal: "say the peer greeting".into(),
            repo: repo.display().to_string(),
            branch: None,
            kind: "implement".into(),
            model: Some("stub".into()),
            lease_ttl_secs: 60,
            max_iterations: Some(3),
            max_tokens: Some(1000),
            execution_level: None,
        }
    }

    /// Collect run events until a RunFinished arrives (or we give up).
    async fn collect_until_finished(
        events: &mut mpsc::UnboundedReceiver<WireRunEvent>,
    ) -> Vec<WireRunEvent> {
        let mut all = Vec::new();
        loop {
            let event = tokio::time::timeout(std::time::Duration::from_secs(20), events.recv())
                .await
                .expect("an event within 20s")
                .expect("events stay open until RunFinished");
            let finished = matches!(event.event, RunEventKind::RunFinished { .. });
            all.push(event);
            if finished {
                return all;
            }
        }
    }

    fn assert_ordered_seq(events: &[WireRunEvent]) {
        for (expected, event) in (1u64..).zip(events.iter()) {
            assert_eq!(event.seq, expected, "events must be gapless and ordered");
        }
    }

    /// Call a method on the controller's session and await the node's answer.
    async fn call_node(
        cmds: &mpsc::UnboundedSender<Cmd>,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, RpcError> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        cmds.send(Cmd::Call {
            method,
            params,
            reply: reply_tx,
        })
        .expect("controller task alive");
        tokio::time::timeout(std::time::Duration::from_secs(10), reply_rx)
            .await
            .expect("node answers within 10s")
            .expect("reply delivered")
    }

    fn start_node(
        url: String,
        identity: NodeIdentity,
        workspaces: &Path,
        provider: Arc<dyn ModelProvider>,
    ) -> tokio::task::JoinHandle<Result<(), RpcError>> {
        let node = PeerNode::with_provider(
            test_config(url, identity, workspaces.to_path_buf()),
            provider,
        );
        tokio::spawn(async move { node.connect_and_serve().await })
    }

    async fn assign(call: &mpsc::UnboundedSender<Cmd>, repo: &Path, run_id: i64) -> AssignmentAck {
        let result = call_node(
            call,
            method::ASSIGN,
            serde_json::to_value(assignment(repo, run_id)).expect("assignment is valid JSON"),
        )
        .await
        .expect("node accepts the assignment");
        serde_json::from_value(result).expect("assignment ack")
    }

    #[tokio::test]
    async fn assignment_runs_end_to_end_over_a_real_session() {
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let workspaces = tempfile::tempdir().unwrap();

        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let identity = NodeIdentity::generate();
        let (mut events, cmds, controller) = spawn_controller(listener, identity.clone(), false);
        let node = start_node(
            url,
            identity.clone(),
            workspaces.path(),
            Arc::new(InstantProvider),
        );

        let ack = assign(&cmds, repo_dir.path(), 42).await;
        // A lease is 1:1 with its assignment.
        assert_eq!(ack.assignment_id, "assign-42");
        assert_eq!(ack.lease_id, "assign-42");
        assert_eq!(ack.lease_expires_in_secs, 60);

        let collected = collect_until_finished(&mut events).await;
        assert_ordered_seq(&collected);
        match &collected.first().expect("RunStarted first").event {
            RunEventKind::RunStarted { goal, model } => {
                assert_eq!(goal, "say the peer greeting");
                assert_eq!(model, "stub");
            }
            other => panic!("expected RunStarted first, got {other:?}"),
        }
        match &collected.last().expect("RunFinished last").event {
            RunEventKind::RunFinished {
                outcome: WireOutcome::FinalAnswer { content },
            } => assert!(content.contains("hello from peer"), "{content}"),
            other => panic!("expected FinalAnswer, got {other:?}"),
        }

        // The run's worktree exists under the workspaces directory.
        let entries: Vec<_> = std::fs::read_dir(workspaces.path()).unwrap().collect();
        assert_eq!(entries.len(), 1, "exactly one run worktree");

        // Teardown: drop the controller; the node's session dies and
        // connect_and_serve reports it (the run() loop would reconnect).
        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), node)
            .await
            .expect("node notices the closed session")
            .expect("node task joins");
        assert!(outcome.is_err(), "closed session surfaces as an error");
    }

    #[tokio::test]
    async fn gated_commands_are_adjudicated_over_the_wire() {
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let workspaces = tempfile::tempdir().unwrap();

        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let identity = NodeIdentity::generate();
        let (mut events, cmds, controller) = spawn_controller(listener, identity.clone(), false);
        let node = start_node(
            url,
            identity.clone(),
            workspaces.path(),
            Arc::new(CommandingProvider {
                calls: std::sync::atomic::AtomicUsize::new(0),
            }),
        );

        // `execution_level: None` (an older controller's assignment) fails
        // closed to `ask`: every command travels to the controller (ADR 0028).
        let _ack = assign(&cmds, repo_dir.path(), 77).await;

        let collected = collect_until_finished(&mut events).await;
        assert_ordered_seq(&collected);

        fn tool_result<'a>(events: &'a [WireRunEvent], call_id: &str) -> Option<&'a WireRunEvent> {
            events.iter().find(|e| {
                matches!(
                    &e.event,
                    RunEventKind::ToolResult { call_id: id, .. } if id == call_id
                )
            })
        }

        match &tool_result(&collected, "c1")
            .expect("first command's result")
            .event
        {
            RunEventKind::ToolResult {
                ok: true, output, ..
            } => {
                assert!(output.contains("approved-work"), "{output}");
                assert!(output.contains("exit=0"), "{output}");
            }
            other => panic!("the approved command executed: {other:?}"),
        }
        match &tool_result(&collected, "c2")
            .expect("second command's result")
            .event
        {
            RunEventKind::ToolResult {
                ok: false, output, ..
            } => {
                assert!(output.contains("refused"), "{output}");
            }
            other => panic!("the denied command was refused: {other:?}"),
        }
        match &collected.last().expect("RunFinished last").event {
            RunEventKind::RunFinished {
                outcome: WireOutcome::FinalAnswer { content },
            } => assert!(content.contains("commands settled"), "{content}"),
            other => panic!("expected FinalAnswer, got {other:?}"),
        }

        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), node).await;
    }

    #[tokio::test]
    async fn session_pairs_over_tls_with_the_pinned_controller_identity() {
        let controller_identity = NodeIdentity::generate();
        let node_identity = NodeIdentity::generate();
        let workspaces = tempfile::tempdir().unwrap();

        let listener = TlsListener::bind("127.0.0.1:0", &controller_identity)
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let (mut events, cmds, controller) =
            spawn_tls_controller(listener, node_identity.clone(), false);

        // A `wss://` dial without the controller's node id is refused up
        // front — pinning is not optional on the TLS posture.
        let unpinned = test_config(
            format!("wss://{addr}"),
            node_identity.clone(),
            workspaces.path().to_path_buf(),
        );
        let node = PeerNode::with_provider(unpinned, Arc::new(InstantProvider));
        let err = match tokio::time::timeout(std::time::Duration::from_secs(5), node.dial())
            .await
            .expect("an unpinned wss dial fails fast, not hangs")
        {
            Ok(_session) => panic!("an unpinned wss dial must fail"),
            Err(error) => error,
        };
        assert!(
            err.message.contains("controller-node-id"),
            "got: {}",
            err.message
        );

        // The pinned dial completes TLS against the controller's
        // identity-bound certificate, handshakes, and serves a heartbeat.
        let mut config = test_config(
            format!("wss://{addr}"),
            node_identity.clone(),
            workspaces.path().to_path_buf(),
        );
        config.controller_node_id = Some(controller_identity.node_id());
        let node = tokio::spawn(async move {
            PeerNode::with_provider(config, Arc::new(InstantProvider))
                .connect_and_serve()
                .await
        });

        // A full assignment runs end-to-end over the TLS session.
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let ack = assign(&cmds, repo_dir.path(), 43).await;
        assert_eq!(ack.assignment_id, "assign-43");
        assert_eq!(ack.lease_id, "assign-43");
        let collected = collect_until_finished(&mut events).await;
        assert_ordered_seq(&collected);
        assert!(matches!(
            collected.last().expect("RunFinished last").event,
            RunEventKind::RunFinished { .. }
        ));

        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), node)
            .await
            .expect("node notices the closed session")
            .expect("node task joins");
        assert!(outcome.is_err(), "closed session surfaces as an error");
    }

    #[tokio::test]
    async fn run_diff_serves_the_workspace_of_a_run_it_executed() {
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let workspaces = tempfile::tempdir().unwrap();

        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let identity = NodeIdentity::generate();
        let (mut events, cmds, controller) = spawn_controller(listener, identity.clone(), false);
        let node = start_node(
            url,
            identity,
            workspaces.path(),
            Arc::new(WritingProvider {
                calls: std::sync::atomic::AtomicUsize::new(0),
            }),
        );

        let _ack = assign(&cmds, repo_dir.path(), 55).await;
        let collected = collect_until_finished(&mut events).await;
        assert_ordered_seq(&collected);
        match &collected.last().expect("RunFinished last").event {
            RunEventKind::RunFinished {
                outcome: WireOutcome::FinalAnswer { content },
            } => assert!(content.contains("wrote the file"), "{content}"),
            other => panic!("expected FinalAnswer, got {other:?}"),
        }

        // The run's tool call wrote hello.txt; the node serves its diff.
        let result = call_node(
            &cmds,
            method::RUN_DIFF,
            serde_json::to_value(FetchDiff { run_id: 55 }).expect("fetch is valid JSON"),
        )
        .await
        .expect("node answers run.diff");
        let ack: FetchDiffAck = serde_json::from_value(result).expect("fetch-diff ack");
        assert!(ack.diff.contains("hello.txt"), "{}", ack.diff);
        assert!(ack.diff.contains("hi from peer"), "{}", ack.diff);

        // A run the node never executed → RUN_NOT_FOUND.
        let err = call_node(
            &cmds,
            method::RUN_DIFF,
            serde_json::to_value(FetchDiff { run_id: 999 }).expect("fetch is valid JSON"),
        )
        .await
        .expect_err("unknown run must error");
        assert_eq!(err.code, error_code::RUN_NOT_FOUND, "{err}");

        // Malformed params → INVALID_PARAMS.
        let err = call_node(&cmds, method::RUN_DIFF, json!({"run_id": "nope"}))
            .await
            .expect_err("malformed params must error");
        assert_eq!(err.code, error_code::INVALID_PARAMS, "{err}");

        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), node).await;
    }

    #[tokio::test]
    async fn controls_reach_live_runs_and_bad_requests_error() {
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let workspaces = tempfile::tempdir().unwrap();

        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let identity = NodeIdentity::generate();
        let (mut events, cmds, controller) = spawn_controller(listener, identity.clone(), false);
        let (gate, gate_release) = GatedProvider::gated();
        let node = start_node(url, identity, workspaces.path(), Arc::new(gate));

        // The control is registered before the ack, so pause lands cleanly.
        let _ack = assign(&cmds, repo_dir.path(), 77).await;
        let control_params = serde_json::to_value(WireRunControl { run_id: 77 }).unwrap();
        for method in [method::PAUSE, method::RESUME, method::KILL] {
            let result = call_node(&cmds, method, control_params.clone()).await;
            let ack = result.unwrap_or_else(|e| panic!("{method} acked, got {e}"));
            let ack: ControlAck = serde_json::from_value(ack).expect("control ack");
            assert_eq!(ack.run_id, 77);
        }

        // Unknown run → RUN_NOT_FOUND.
        let err = call_node(
            &cmds,
            method::KILL,
            serde_json::to_value(WireRunControl { run_id: 999 }).unwrap(),
        )
        .await
        .expect_err("unknown run must error");
        assert_eq!(err.code, error_code::RUN_NOT_FOUND, "{err}");

        // Unknown method → METHOD_NOT_FOUND.
        let err = call_node(&cmds, "no.such.method", json!({}))
            .await
            .expect_err("unknown method must error");
        assert_eq!(err.code, error_code::METHOD_NOT_FOUND, "{err}");

        // The kill ended the gated run; it reports a terminal event.
        let collected = collect_until_finished(&mut events).await;
        assert_ordered_seq(&collected);
        match &collected.last().expect("RunFinished last").event {
            RunEventKind::RunFinished {
                outcome: WireOutcome::Cancelled,
            } => {}
            other => panic!("expected Cancelled after kill, got {other:?}"),
        }
        let _ = gate_release.send(true);

        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), node).await;
    }

    #[tokio::test]
    async fn a_lapsed_lease_cancels_the_run() {
        let repo_dir = tempfile::tempdir().unwrap();
        test_repo(repo_dir.path()).await;
        let workspaces = tempfile::tempdir().unwrap();

        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let identity = NodeIdentity::generate();
        let (mut events, cmds, controller) = spawn_controller(listener, identity.clone(), true);
        let (gate, gate_release) = GatedProvider::gated();
        let node = start_node(url, identity, workspaces.path(), Arc::new(gate));

        // A 2-second lease: the node renews at half-TTL and the controller
        // refuses, which must cancel the run without operator intervention.
        let mut short = assignment(repo_dir.path(), 88);
        short.lease_ttl_secs = 2;
        short.assignment_id = "assign-88".into();
        let _ack = call_node(&cmds, method::ASSIGN, serde_json::to_value(&short).unwrap())
            .await
            .expect("node accepts the short-lease assignment");

        let collected = collect_until_finished(&mut events).await;
        match &collected.last().expect("RunFinished last").event {
            RunEventKind::RunFinished {
                outcome: WireOutcome::Cancelled,
            } => {}
            other => panic!("expected Cancelled after lease lapse, got {other:?}"),
        }
        let _ = gate_release.send(true);

        drop(cmds);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), controller).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), node).await;
    }

    // ------------------------------------------------- ADR 0024 git sync

    /// Run a git command in a test.
    async fn g(args: &[&str], cwd: Option<&Path>) {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(cwd.unwrap_or(Path::new(".")))
            .output()
            .await
            .expect("git spawn");
        assert!(
            out.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A bare origin plus a worker clone — the ADR 0024 fleet shape in a
    /// tempdir. The worker starts on `main` with one commit.
    async fn worker_clone(dir: &Path) -> PathBuf {
        let origin = dir.join("origin.git");
        g(
            &["init", "--bare", "-b", "main", origin.to_str().unwrap()],
            None,
        )
        .await;
        let seed = dir.join("seed");
        g(
            &["clone", origin.to_str().unwrap(), seed.to_str().unwrap()],
            None,
        )
        .await;
        g(&["config", "user.email", "seed@crosstrees"], Some(&seed)).await;
        g(&["config", "user.name", "Seed"], Some(&seed)).await;
        tokio::fs::write(seed.join("README.md"), "# seed\n")
            .await
            .unwrap();
        g(&["add", "-A"], Some(&seed)).await;
        g(&["commit", "-m", "init"], Some(&seed)).await;
        g(&["push", "origin", "main"], Some(&seed)).await;
        let worker = dir.join("worker");
        g(
            &["clone", origin.to_str().unwrap(), worker.to_str().unwrap()],
            None,
        )
        .await;
        g(
            &["config", "user.email", "worker@crosstrees"],
            Some(&worker),
        )
        .await;
        g(&["config", "user.name", "Worker"], Some(&worker)).await;
        worker
    }

    #[tokio::test]
    async fn sync_base_ref_prefers_the_fetched_feature_branch() {
        let dir = tempfile::tempdir().unwrap();
        let worker = worker_clone(dir.path()).await;
        // The coordinator's feature branch exists on the remote.
        g(
            &["branch", "crosstrees/feature-4", "main"],
            Some(&dir.path().join("seed")),
        )
        .await;
        g(
            &["push", "origin", "crosstrees/feature-4"],
            Some(&dir.path().join("seed")),
        )
        .await;

        let base = sync_base_ref(&worker, Some("crosstrees/feature-4"))
            .await
            .unwrap();
        assert_eq!(base, "origin/crosstrees/feature-4");
    }

    #[tokio::test]
    async fn sync_base_ref_falls_back_to_head_without_origin() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        g(&["init", "-b", "main", plain.to_str().unwrap()], None).await;
        let base = sync_base_ref(&plain, Some("crosstrees/feature-4"))
            .await
            .unwrap();
        assert_eq!(base, "HEAD");
    }

    #[tokio::test]
    async fn sync_base_ref_fails_when_the_remote_is_unreachable() {
        let dir = tempfile::tempdir().unwrap();
        let worker = worker_clone(dir.path()).await;
        // The coordinator's repo "goes away": sync must fail the assignment
        // rather than let the worker run from a stale base.
        tokio::fs::remove_dir_all(dir.path().join("origin.git"))
            .await
            .unwrap();
        let err = sync_base_ref(&worker, Some("crosstrees/feature-4"))
            .await
            .unwrap_err();
        assert!(err.contains("pre-work sync failed"), "err: {err}");
    }

    #[tokio::test]
    async fn sync_and_push_back_pushes_a_synced_branch() {
        let dir = tempfile::tempdir().unwrap();
        let worker = worker_clone(dir.path()).await;
        let seed = dir.path().join("seed");
        // Feature branch on the remote with one upstream commit.
        g(&["branch", "crosstrees/feature-4", "main"], Some(&seed)).await;
        tokio::fs::write(seed.join("upstream.txt"), "upstream\n")
            .await
            .unwrap();
        g(&["add", "-A"], Some(&seed)).await;
        g(&["commit", "-m", "upstream"], Some(&seed)).await;
        g(
            &["push", "origin", "main", "crosstrees/feature-4"],
            Some(&seed),
        )
        .await;

        // The worker does its run on the working branch.
        g(&["checkout", "-b", "crosstrees/run-77"], Some(&worker)).await;
        tokio::fs::write(worker.join("worker.txt"), "worker work\n")
            .await
            .unwrap();
        g(&["add", "-A"], Some(&worker)).await;
        g(&["commit", "-m", "run work"], Some(&worker)).await;

        sync_and_push_back(&worker, &worker, Some("crosstrees/feature-4"), 77)
            .await
            .unwrap();

        // The branch arrived on the coordinator's remote, carrying both the
        // worker's commit and the synced feature-branch update.
        let origin = dir.path().join("origin.git");
        g(&["rev-parse", "crosstrees/run-77"], Some(&origin)).await;
        let tip = tokio::process::Command::new("git")
            .args(["rev-parse", "crosstrees/run-77"])
            .current_dir(&origin)
            .output()
            .await
            .unwrap();
        let tip = String::from_utf8_lossy(&tip.stdout).trim().to_string();
        let upstream = tokio::process::Command::new("git")
            .args([
                "merge-base",
                "--is-ancestor",
                "crosstrees/feature-4",
                "crosstrees/run-77",
            ])
            .current_dir(&origin)
            .output()
            .await
            .unwrap();
        assert!(upstream.status.success(), "feature work not carried in");
        let _ = tip;
    }

    #[tokio::test]
    async fn sync_and_push_back_conflict_still_pushes_the_work() {
        let dir = tempfile::tempdir().unwrap();
        let worker = worker_clone(dir.path()).await;
        let seed = dir.path().join("seed");
        g(&["branch", "crosstrees/feature-4", "main"], Some(&seed)).await;
        // Both sides edit the same file differently.
        tokio::fs::write(seed.join("shared.txt"), "upstream version\n")
            .await
            .unwrap();
        g(&["add", "-A"], Some(&seed)).await;
        g(&["commit", "-m", "upstream"], Some(&seed)).await;
        g(
            &["push", "origin", "main", "crosstrees/feature-4"],
            Some(&seed),
        )
        .await;
        g(&["checkout", "-b", "crosstrees/run-78"], Some(&worker)).await;
        tokio::fs::write(worker.join("shared.txt"), "worker version\n")
            .await
            .unwrap();
        g(&["add", "-A"], Some(&worker)).await;
        g(&["commit", "-m", "run work"], Some(&worker)).await;

        // The sync conflicts — but the push still happens: work is never lost.
        sync_and_push_back(&worker, &worker, Some("crosstrees/feature-4"), 78)
            .await
            .unwrap();
        let origin = dir.path().join("origin.git");
        g(&["rev-parse", "crosstrees/run-78"], Some(&origin)).await;
        // The worktree is clean (the conflicted merge was aborted).
        let status = tokio::process::Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(&worker)
            .output()
            .await
            .unwrap();
        assert!(String::from_utf8_lossy(&status.stdout).trim().is_empty());
    }

    #[tokio::test]
    async fn sync_and_push_back_is_a_noop_without_origin() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain");
        g(&["init", "-b", "main", plain.to_str().unwrap()], None).await;
        sync_and_push_back(&plain, &plain, Some("crosstrees/feature-1"), 1)
            .await
            .unwrap();
    }
}
