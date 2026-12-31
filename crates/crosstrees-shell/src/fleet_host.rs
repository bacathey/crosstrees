//! The controller-side fleet runtime: accept peers, dispatch assignments
//! under leases, observe peer runs, and reclaim lapsed work (ARCHITECTURE
//! §5.1–5.3, Phase 3 step 5).
//!
//! [`FleetHost`] owns the listen socket and the paired-node sessions. The
//! store's `nodes` table **is** the pairing allowlist (ADR 0016): a node is
//! accepted only after its Ed25519 challenge-response verifies against a
//! paired identity. Dispatch creates a lease (`lease_id == assignment_id`)
//! before the node's ack can start work; heartbeat renewals extend leases;
//! a terminal `run.event` releases the lease and advances the kanban; and
//! the reclaim sweep returns lapsed work to the dispatch pool.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::Mutex;

use crosstrees_agents_native::policy::{CommandApprover, ExecutionLevel};
use crosstrees_core::states;

use crate::approver::{ModelReviewApprover, APPROVAL_TIMEOUT, POLL_INTERVAL};
use crate::manager::orchestrator_model_provider;
use crosstrees_fleet::handshake::random_nonce;
use crosstrees_fleet::{
    transport::Listener, Advertiser, Allowlist, Browser, DiscoveredNode, NodeIdentity, Session,
    TlsListener,
};
use crosstrees_harness::ModelProvider;
use crosstrees_protocol::jsonrpc::{error_code, Incoming, RpcError};
use crosstrees_protocol::messages::{
    method, Assignment, AssignmentAck, CommandApprovalRequest, CommandApprovalVerdict, ControlAck,
    FetchDiff, FetchDiffAck, Heartbeat, HeartbeatAck, LeaseRenew, LeaseRenewAck,
    RunControl as WireRunControl, RunEvent, RunEventKind, RunOutcome as WireOutcome,
};
use crosstrees_store::fleet::NodeRow;
use crosstrees_store::Store;
use serde::{Deserialize, Serialize};

/// Settings key: the repository path used for peer runs — it must exist on
/// the **peer's** filesystem (the node cuts its run worktree from it).
pub const FLEET_REPO_KEY: &str = "fleet_repo";
/// Settings key: the model preferred for peer runs (empty = the node's own
/// configured default).
pub const FLEET_MODEL_KEY: &str = "fleet_model";
/// Settings key: operator-supplied extra sensitive-path patterns for the
/// policy firewall (one per line; extends the defaults).
pub const SENSITIVE_RULES_KEY: &str = "sensitive_path_rules";

/// Peer-run defaults, persisted in the store settings table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetSettings {
    /// Repository path on the peer's filesystem (empty = unset).
    pub repo: String,
    /// Preferred model (empty = the node's default).
    pub model: String,
    /// Extra sensitive-path patterns for the policy firewall (one per line;
    /// empty = defaults only). Extends, never subtracts (ARCHITECTURE §8).
    pub sensitive_rules: String,
}

/// One order routed to a peer by the fleet dispatch pass (fleet-view report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetDispatchRecord {
    /// The work order that was routed.
    pub work_order_id: i64,
    /// The run row created for the peer attempt.
    pub run_id: i64,
    /// The peer's wire identity (hex Ed25519 key).
    pub node_id: String,
    /// The peer's registry label, for human-readable reports.
    pub node_label: String,
}

/// What the controller needs to host a fleet listener.
#[derive(Debug, Clone)]
pub struct FleetHostConfig {
    /// Address to listen on, e.g. `0.0.0.0:8710`.
    pub listen_addr: String,
    /// Lease lifetime granted to assignments, in seconds.
    pub lease_ttl_secs: u64,
    /// How often the reclaim sweep runs, in seconds.
    pub reclaim_interval_secs: u64,
    /// Whether to browse the LAN for mDNS pairing candidates. Failure to
    /// join multicast degrades to manual pairing either way.
    pub enable_discovery: bool,
    /// Whether to advertise this machine on the LAN (mDNS) so controllers
    /// find it as a worker candidate and worker-side apps find this
    /// controller's listener. Needs `self_node_id`; degrades quietly.
    pub advertise: bool,
    /// The operator-facing label for this machine in discovery records.
    /// Empty falls back to the hostname.
    pub node_label: String,
    /// This machine's own worker identity (hex node id), when known. One
    /// worker per machine: pairing a node whose identity equals this is
    /// refused — a machine never joins its own fleet. `None` disables the
    /// guard (tests; or when the identity file is unreadable).
    pub self_node_id: Option<String>,
    /// When `Some`, the listener serves TLS (`wss://`, ADR 0016/0020): the
    /// controller's self-signed certificate is bound to this identity, and
    /// peers dial `wss://` pinning the controller's node id. `None` keeps
    /// the plaintext `ws://` posture for loopback/LAN.
    pub tls_identity: Option<NodeIdentity>,
}

impl Default for FleetHostConfig {
    fn default() -> Self {
        Self {
            listen_addr: "0.0.0.0:8710".into(),
            lease_ttl_secs: 60,
            reclaim_interval_secs: 5,
            enable_discovery: true,
            advertise: true,
            node_label: String::new(),
            self_node_id: None,
            tls_identity: None,
        }
    }
}

/// What a dispatch carries: the run row must already exist (the caller —
/// dispatch integration or a test — creates it and moves the work order).
#[derive(Debug, Clone)]
pub struct PeerDispatch {
    /// The control-plane run this assignment drives.
    pub run_id: i64,
    /// The work order being implemented (carried for the assignment record).
    pub work_order_id: i64,
    /// Goal text for the executor.
    pub goal: String,
    /// Repository path on the peer's filesystem.
    pub repo: String,
    /// Branch, when pre-assigned (informational in v1; the node cuts its
    /// own `crosstrees/run-<id>` branch).
    pub branch: Option<String>,
    /// Run kind: `implement`, `review`, or `test_review`.
    pub kind: String,
    /// Preferred model, when chosen.
    pub model: Option<String>,
    /// Iteration cap for the assignment.
    pub max_iterations: Option<u32>,
    /// Token budget for the assignment.
    pub max_tokens: Option<u64>,
}

/// How long an issued WAN pairing token stays valid.
pub const PAIR_TOKEN_TTL_SECS: u64 = 900;

/// One issued WAN pairing token: single-use, expiring.
#[derive(Debug, Clone)]
struct PairToken {
    expires_at: std::time::Instant,
}

/// An issued pairing token, for the operator to copy onto a peer node.
#[derive(Debug, Clone, Serialize)]
pub struct PairTokenInfo {
    /// The token itself — a secret until used or expired.
    pub token: String,
    /// Seconds of validity remaining at issue/list time.
    pub expires_in_secs: u64,
    /// The controller's dial-in URL (`wss://` when the TLS posture is on).
    pub controller_url: String,
    /// The controller's node id — a `wss://` peer pins it (`--controller-node-id`).
    pub controller_node_id: Option<String>,
}

/// The listener `FleetHost` accepts on: plaintext WebSocket for the
/// loopback/LAN posture, TLS (`wss://`) when a TLS identity is configured.
enum FleetListener {
    Plain(Listener),
    Tls(TlsListener),
}

impl FleetListener {
    /// Accept one peer as a JSON-RPC session, whichever transport is bound.
    async fn accept_session(&self) -> Result<(Session, std::net::SocketAddr), RpcError> {
        match self {
            FleetListener::Plain(listener) => listener.accept().await,
            FleetListener::Tls(listener) => {
                let (ws, addr) = listener.accept().await?;
                Ok((Session::from_socket(ws), addr))
            }
        }
    }

    /// The bound address (for reporting the real port with `:0`).
    fn local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        match self {
            FleetListener::Plain(listener) => listener.local_addr(),
            FleetListener::Tls(listener) => listener.local_addr(),
        }
    }
}

/// A live peer session: the wire handle plus the runs it currently holds.
struct PeerConn {
    node_row_id: i64,
    session: Session,
    /// run_id → assignment (== lease) id, for runs executing on this peer.
    live: Mutex<HashMap<i64, String>>,
}

/// The controller-side fleet runtime.
pub struct FleetHost {
    store: Store,
    config: FleetHostConfig,
    /// The address the listener actually bound (`:0` yields the real port).
    bound_addr: String,
    allowlist: Arc<Mutex<Allowlist>>,
    /// node_id → live session (absent while a paired node is disconnected).
    peers: Arc<Mutex<HashMap<String, Arc<PeerConn>>>>,
    /// run_id → node_id, for control messages and reclaim cleanup.
    run_owner: Arc<Mutex<HashMap<i64, String>>>,
    /// run_id → node_id that *executed* the run — kept after the run
    /// finishes, so the shell can fetch a finished peer run's diff from the
    /// peer that ran it. In-memory: the record lasts the controller's
    /// lifetime, matching the node's own (also in-memory) diff registry.
    run_peers: Arc<Mutex<HashMap<i64, String>>>,
    /// One-time WAN pairing tokens: token → expiry. Std mutex because the
    /// handshake admission gate consumes tokens from a synchronous closure.
    /// In-memory by design: tokens are short-lived invitations, not records.
    pair_tokens: Arc<std::sync::Mutex<HashMap<String, PairToken>>>,
    /// LAN mDNS browser (None when disabled or multicast is unavailable).
    browser: Mutex<Option<Browser>>,
    /// LAN mDNS browser for controller records — the worker-side half of
    /// discovery, powering the "connect to a project" candidate list.
    controller_browser: Mutex<Option<Browser>>,
    /// Live mDNS advertisements for this machine (held purely for their
    /// Drop: dropping shuts the daemons down and withdraws the records).
    advertisements: Mutex<Vec<Advertiser>>,
    /// Whether the listener serves TLS (`wss://`) rather than plaintext.
    tls: bool,
}

impl FleetHost {
    /// Bind the listener, load the pairing allowlist from the store, and
    /// spawn the accept + reclaim loops. Returns a shared handle.
    pub async fn start(store: Store, config: FleetHostConfig) -> Result<Arc<FleetHost>, String> {
        let (listener, tls) = match &config.tls_identity {
            Some(identity) => (
                FleetListener::Tls(
                    TlsListener::bind(&config.listen_addr, identity)
                        .await
                        .map_err(|e| {
                            format!(
                                "fleet TLS listener on {}: {}",
                                config.listen_addr, e.message
                            )
                        })?,
                ),
                true,
            ),
            None => (
                FleetListener::Plain(Listener::bind(&config.listen_addr).await.map_err(|e| {
                    format!("fleet listener on {}: {}", config.listen_addr, e.message)
                })?),
                false,
            ),
        };
        let mut allowlist = Allowlist::new();
        for row in store.list_nodes().await.map_err(fmt)? {
            if let (Some(node_id), Some(_endpoint)) = (&row.node_id, &row.endpoint) {
                allowlist.pair(node_id, &row.label);
            }
        }
        let bound_addr = listener
            .local_addr()
            .map(|addr| addr.to_string())
            .unwrap_or_else(|_| config.listen_addr.clone());
        let host = Arc::new(FleetHost {
            store,
            config,
            bound_addr,
            allowlist: Arc::new(Mutex::new(allowlist)),
            peers: Arc::new(Mutex::new(HashMap::new())),
            run_owner: Arc::new(Mutex::new(HashMap::new())),
            run_peers: Arc::new(Mutex::new(HashMap::new())),
            pair_tokens: Arc::new(std::sync::Mutex::new(HashMap::new())),
            browser: Mutex::new(None),
            controller_browser: Mutex::new(None),
            advertisements: Mutex::new(Vec::new()),
            tls,
        });
        if host.config.enable_discovery {
            // Best-effort: without multicast the fleet simply relies on
            // manual pairing (the UI says so via an empty candidate list).
            match crosstrees_fleet::discovery::Browser::start() {
                Ok(browser) => *host.browser.lock().await = Some(browser),
                Err(error) => {
                    eprintln!(
                        "crosstrees: LAN discovery unavailable ({error}); manual pairing only"
                    )
                }
            }
            // The worker-side browse: controllers on this LAN, for the
            // join flow's one-click URL fills.
            match crosstrees_fleet::discovery::Browser::start_browsing(
                crosstrees_fleet::discovery::CONTROLLER_SERVICE_TYPE,
            ) {
                Ok(browser) => *host.controller_browser.lock().await = Some(browser),
                Err(error) => {
                    eprintln!("crosstrees: controller browse unavailable ({error})")
                }
            }
            // Becoming discoverable: a worker record (controllers pair this
            // machine) and a controller record (worker-side apps find this
            // listener). Both need this machine's identity; both degrade to
            // "manual only" without multicast.
            if host.config.advertise {
                if let Some(node_id) = host.config.self_node_id.as_deref() {
                    let label = discovery_label(&host.config.node_label);
                    let port = host
                        .bound_addr
                        .rsplit(':')
                        .next()
                        .and_then(|p| p.parse::<u16>().ok())
                        .unwrap_or(0);
                    match crosstrees_fleet::discovery::advertise(&label, node_id) {
                        Ok(advertiser) => host.advertisements.lock().await.push(advertiser),
                        Err(error) => {
                            eprintln!("crosstrees: LAN advertise failed ({error})")
                        }
                    }
                    match crosstrees_fleet::discovery::advertise_controller(&label, node_id, port) {
                        Ok(advertiser) => host.advertisements.lock().await.push(advertiser),
                        Err(error) => {
                            eprintln!("crosstrees: controller advertise failed ({error})")
                        }
                    }
                }
            }
        }
        {
            let host = Arc::clone(&host);
            tokio::spawn(async move { accept_loop(host, listener).await });
        }
        {
            let host = Arc::clone(&host);
            tokio::spawn(async move { reclaim_loop(host).await });
        }
        Ok(host)
    }

    /// The bound WebSocket URL of the listener (the real port when the
    /// configured address asked for an ephemeral one).
    pub fn bound_url(&self) -> String {
        let scheme = if self.tls { "wss" } else { "ws" };
        format!("{scheme}://{}", self.bound_addr)
    }

    /// This controller's node id for `wss://` pinning, when known.
    pub fn controller_node_id(&self) -> Option<&str> {
        self.config.self_node_id.as_deref()
    }

    // ---- pairing (registry == allowlist, ADR 0016) ----

    /// Pair a peer: persist the identity and admit it to the live allowlist.
    /// Refuses this machine's own identity: one worker per machine — a box
    /// never joins its own fleet (the local model *is* this machine's worker).
    pub async fn pair(&self, label: &str, node_id: &str, endpoint: &str) -> Result<i64, String> {
        if let Some(self_id) = self.config.self_node_id.as_deref() {
            if self_id == node_id {
                return Err(
                    "this machine is already a worker — one worker per machine; \
                     refusing to pair a node with this machine's identity"
                        .into(),
                );
            }
        }
        let row_id = self
            .store
            .pair_node("peer", label, node_id, Some(endpoint))
            .await
            .map_err(fmt)?;
        self.allowlist.lock().await.pair(node_id, label);
        self.store
            .append_audit(
                "operator",
                "node_paired",
                &serde_json::json!({
                    "node_id": node_id, "label": label, "endpoint": endpoint,
                }),
            )
            .await
            .map_err(fmt)?;
        Ok(row_id)
    }

    /// Issue a one-time WAN pairing token (single use, 15-minute validity):
    /// the operator copies it to a peer, whose `crosstrees-node --pair-token`
    /// presents it during the handshake and gets auto-paired on the spot.
    /// The token is never persisted — invitations are ephemeral.
    pub async fn issue_pair_token(&self) -> Result<PairTokenInfo, String> {
        // 16 hex chars (64 bits) — pasteable, and unguessable enough for an
        // invitation that expires in minutes.
        let token: String = crosstrees_fleet::handshake::random_nonce()
            .chars()
            .take(16)
            .collect();
        let now = std::time::Instant::now();
        self.pair_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                token.clone(),
                PairToken {
                    expires_at: now + std::time::Duration::from_secs(PAIR_TOKEN_TTL_SECS),
                },
            );
        // Audit the *issuance*, never the token itself.
        self.store
            .append_audit(
                "operator",
                "pair_token_issued",
                &serde_json::json!({ "expires_in_secs": PAIR_TOKEN_TTL_SECS }),
            )
            .await
            .map_err(fmt)?;
        Ok(PairTokenInfo {
            token,
            expires_in_secs: PAIR_TOKEN_TTL_SECS,
            controller_url: self.bound_url(),
            controller_node_id: self.config.self_node_id.clone(),
        })
    }

    /// Tokens still valid (and not yet spent); expired ones are pruned.
    pub async fn active_pair_tokens(&self) -> Vec<PairTokenInfo> {
        let mut map = self.pair_tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        map.retain(|_, entry| entry.expires_at > now);
        map.iter()
            .map(|(token, entry)| PairTokenInfo {
                token: token.clone(),
                expires_in_secs: (entry.expires_at - now).as_secs(),
                controller_url: self.bound_url(),
                controller_node_id: self.config.self_node_id.clone(),
            })
            .collect()
    }

    /// Unpair (revoke) a node: drop it from the registry and the allowlist,
    /// and close any live session. Fails while the node still owns runs or
    /// leases — the caller settles those first (store contract).
    pub async fn unpair(&self, node_id: &str) -> Result<bool, String> {
        let removed = self.store.unpair_node(node_id).await.map_err(fmt)?;
        self.allowlist.lock().await.unpair(node_id);
        if let Some(conn) = self.peers.lock().await.remove(node_id) {
            conn.session.close();
        }
        if removed {
            self.store
                .append_audit(
                    "operator",
                    "node_unpaired",
                    &serde_json::json!({"node_id": node_id}),
                )
                .await
                .map_err(fmt)?;
        }
        Ok(removed)
    }

    /// Every registry row (fleet view).
    pub async fn nodes(&self) -> Result<Vec<NodeRow>, String> {
        self.store.list_nodes().await.map_err(fmt)
    }

    // ---- fleet settings (peer-run defaults) ----

    /// The peer repository path and preferred model, as persisted settings.
    /// The repo path must exist **on the peer's filesystem** — the node cuts
    /// its run worktree from it.
    pub async fn fleet_settings(&self) -> Result<FleetSettings, String> {
        Ok(FleetSettings {
            repo: self
                .store
                .get_setting(FLEET_REPO_KEY)
                .await
                .map_err(fmt)?
                .unwrap_or_default(),
            model: self
                .store
                .get_setting(FLEET_MODEL_KEY)
                .await
                .map_err(fmt)?
                .unwrap_or_default(),
            sensitive_rules: self
                .store
                .get_setting(SENSITIVE_RULES_KEY)
                .await
                .map_err(fmt)?
                .unwrap_or_default(),
        })
    }

    /// Persist the peer repository path (empty = unset) and preferred model
    /// (empty = the node's own default).
    pub async fn set_fleet_settings(
        &self,
        repo: &str,
        model: &str,
        sensitive_rules: &str,
    ) -> Result<(), String> {
        // ADR 0026: firewall-rule changes are gated operations — the change
        // is audited at a high level (what changed, how many rules), so the
        // operator always has a record of when the firewall moved.
        let rules_before = self
            .store
            .get_setting(SENSITIVE_RULES_KEY)
            .await
            .map_err(fmt)?
            .unwrap_or_default();
        let rules_changed = rules_before.trim() != sensitive_rules.trim();
        self.store
            .set_setting(FLEET_REPO_KEY, repo.trim())
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(FLEET_MODEL_KEY, model.trim())
            .await
            .map_err(fmt)?;
        self.store
            .set_setting(SENSITIVE_RULES_KEY, sensitive_rules.trim())
            .await
            .map_err(fmt)?;
        if rules_changed {
            self.store
                .append_audit(
                    "operator",
                    "fleet_rules_updated",
                    &serde_json::json!({
                        "rules_before": rules_before.trim(),
                        "rules_after": sensitive_rules.trim(),
                    }),
                )
                .await
                .map_err(fmt)?;
        }
        Ok(())
    }

    /// The fleet dispatch pass: route up to `limit` work orders in
    /// `dispatched` from the active project to the connected peers,
    /// round-robin. Each routed order gets a run row attributed to its peer
    /// (`runs.node_id`), moves `dispatched → running`, and is assigned under
    /// lease. An order whose assign is refused rolls back to `dispatched`
    /// (run stamped failed) so a local executor or a later pass can take it.
    pub async fn dispatch_ready_orders(
        &self,
        limit: Option<usize>,
    ) -> Result<Vec<FleetDispatchRecord>, String> {
        let repo = {
            let s = self.fleet_settings().await?.repo;
            if s.trim().is_empty() {
                return Err(
                    "set the fleet repository path first (the repo path on the peer's filesystem)"
                        .into(),
                );
            }
            s
        };
        let model = {
            let m = self.fleet_settings().await?.model;
            if m.trim().is_empty() {
                None
            } else {
                Some(m)
            }
        };
        // Connected peers, each joined with its registry row (the lease and
        // run attribution reference the row id, the wire references the key).
        let peers: Vec<(String, NodeRow)> = {
            let mut out = Vec::new();
            for node_id in self.peers.lock().await.keys() {
                if let Ok(Some(row)) = self.store.node_by_identity(node_id).await {
                    out.push((node_id.clone(), row));
                }
            }
            out
        };
        if peers.is_empty() {
            return Err(
                "no connected peer nodes — pair a node and start it against this controller".into(),
            );
        }
        let Some(project) = self.store.active_project().await.map_err(fmt)? else {
            return Ok(Vec::new());
        };
        let mut dispatched: Vec<crosstrees_store::control_plane::WorkOrderDetail> = self
            .store
            .list_work_orders(project.id)
            .await
            .map_err(fmt)?
            .into_iter()
            .filter(|o| o.status == states::WorkOrderStatus::Dispatched.as_str())
            .collect();
        if let Some(n) = limit {
            dispatched.truncate(n);
        }

        // Policy firewall (ARCHITECTURE §8): a payload carrying sensitive
        // paths never leaves the trusted node. The order stays in the pool and
        // a `policy_firewall` blocker surfaces it to the operator (raised once
        // per order until resolved). Operator patterns extend the defaults via
        // the `sensitive_path_rules` setting.
        let extra_rules = self
            .store
            .get_setting(SENSITIVE_RULES_KEY)
            .await
            .map_err(fmt)?;
        let fw_patterns = crosstrees_core::firewall::merge_patterns(extra_rules.as_deref());

        // ADR 0024: when the coordinator's own repo path is configured, the
        // assignment pins the order's feature branch (`crosstrees/feature-<id>`)
        // so the worker's `sync_base_ref` fetches it from the coordinator's
        // repo — the fleet's authoritative remote. Without the setting, the
        // assignment carries no branch (legacy posture: peer works on HEAD).
        let coordinator_repo = self
            .store
            .get_setting(crate::manager::REPO_PATH_KEY)
            .await
            .map_err(fmt)?;
        let coordinator_repo = coordinator_repo
            .filter(|p| !p.trim().is_empty())
            .map(std::path::PathBuf::from);

        let mut records = Vec::new();
        let mut peer_iter = peers.into_iter().cycle();
        for order in dispatched {
            let payload = format!(
                "{}\n{}\n{}\n{}",
                order.title,
                order.body,
                order.acceptance_criteria.join("\n"),
                repo
            );
            let hits = crosstrees_core::firewall::scan_payload(&payload, &fw_patterns);
            if !hits.is_empty() {
                self.store
                    .append_audit(
                        "fleet",
                        "fleet_dispatch_blocked",
                        &serde_json::json!({
                            "work_order_id": order.id,
                            "matched": hits,
                        }),
                    )
                    .await
                    .map_err(fmt)?;
                let already_open = self
                    .store
                    .list_open_blockers()
                    .await
                    .map_err(fmt)?
                    .iter()
                    .any(|b| b.kind == "policy_firewall" && b.work_order_id == Some(order.id));
                if !already_open {
                    self.store
                        .raise_blocker(
                            "policy_firewall",
                            Some(order.id),
                            None,
                            &format!(
                                "fleet dispatch blocked by the policy firewall — sensitive paths in the payload: {}. The order stays in the pool until an operator resolves the blocker.",
                                hits.join(", ")
                            ),
                        )
                        .await
                        .map_err(fmt)?;
                }
                continue;
            }
            let (node_id, node_row) = peer_iter
                .next()
                .expect("cycle over a non-empty peer list never ends");
            let goal = if order.body.trim().is_empty() {
                order.title.clone()
            } else {
                format!("{}\n\n{}", order.title, order.body)
            };
            let run = self
                .store
                .create_run_with_meta(
                    order.id,
                    "fleet",
                    model.as_deref().unwrap_or(""),
                    "implement",
                )
                .await
                .map_err(fmt)?;
            self.store
                .set_run_node(run.id, node_row.id)
                .await
                .map_err(fmt)?;
            self.store
                .set_run_status(run.id, "running")
                .await
                .map_err(fmt)?;
            let from = states::WorkOrderStatus::parse(&order.status).ok_or_else(|| {
                format!(
                    "work order {} has unknown status {:?}",
                    order.id, order.status
                )
            })?;
            states::transition(from, states::WorkOrderStatus::Running)
                .map_err(|e| e.to_string())?;
            self.store
                .set_work_order_status(order.id, states::WorkOrderStatus::Running.as_str())
                .await
                .map_err(fmt)?;

            // A feature-branch ensure failure routes through the same
            // rollback path as a refused dispatch: the order returns to the
            // pool and the run is stamped failed (ADR 0024: the fleet remote
            // must carry the branch before work starts).
            let branch_result: Result<Option<String>, String> = match &coordinator_repo {
                Some(coord) => {
                    let name = crate::manager::feature_branch_name(order.id);
                    crosstrees_agents_native::landing::ensure_branch(coord, &name, "HEAD")
                        .await
                        .map(|_| Some(name.clone()))
                        .map_err(|e| {
                            format!(
                                "ensure feature branch {name} in coordinator repo {}: {e}",
                                coord.display()
                            )
                        })
                }
                None => Ok(None),
            };
            let result = match branch_result {
                Ok(branch) => {
                    self.dispatch(
                        &node_id,
                        PeerDispatch {
                            run_id: run.id,
                            work_order_id: order.id,
                            goal,
                            repo: repo.clone(),
                            branch,
                            kind: "implement".into(),
                            model: model.clone(),
                            max_iterations: None,
                            max_tokens: None,
                        },
                    )
                    .await
                }
                Err(error) => Err(error),
            };
            match result {
                Ok(assignment_id) => {
                    self.store
                        .append_audit(
                            "fleet",
                            "fleet_dispatched",
                            &serde_json::json!({
                                "work_order_id": order.id,
                                "run_id": run.id,
                                "node_id": node_id,
                                "node_label": node_row.label,
                                "assignment_id": assignment_id,
                            }),
                        )
                        .await
                        .map_err(fmt)?;
                    records.push(FleetDispatchRecord {
                        work_order_id: order.id,
                        run_id: run.id,
                        node_id: node_id.clone(),
                        node_label: node_row.label,
                    });
                }
                Err(error) => {
                    // The peer refused: the order goes back to the pool, the
                    // orphaned attempt is stamped honestly.
                    let _ = self.store.set_run_status(run.id, "failed").await;
                    let _ = self
                        .store
                        .set_work_order_status(
                            order.id,
                            states::WorkOrderStatus::Dispatched.as_str(),
                        )
                        .await;
                    self.store
                        .append_audit(
                            "fleet",
                            "fleet_dispatch_failed",
                            &serde_json::json!({
                                "work_order_id": order.id,
                                "run_id": run.id,
                                "node_id": node_id,
                                "error": error,
                            }),
                        )
                        .await
                        .map_err(fmt)?;
                }
            }
        }
        Ok(records)
    }

    /// LAN pairing candidates discovered via mDNS. Polls the browser
    /// (non-blocking) so each call reflects the latest announcements.
    pub async fn discovered(&self) -> Vec<DiscoveredNode> {
        let mut browser = self.browser.lock().await;
        match &mut *browser {
            Some(browser) => {
                browser.poll();
                browser.discovered()
            }
            None => Vec::new(),
        }
    }

    /// Controllers discovered on the LAN via mDNS — the worker-side half of
    /// discovery, for the join flow's one-click URL fills. Same rule: a
    /// discovery is a hint, never a credential.
    pub async fn discovered_controllers(&self) -> Vec<DiscoveredNode> {
        let mut browser = self.controller_browser.lock().await;
        match &mut *browser {
            Some(browser) => {
                browser.poll();
                browser.discovered()
            }
            None => Vec::new(),
        }
    }

    /// Nodes with a live, handshaken session right now.
    pub async fn connected_nodes(&self) -> Vec<String> {
        self.peers.lock().await.keys().cloned().collect()
    }

    /// The fleet view: every registry row joined with its live state —
    /// whether a handshaken session exists right now and how many runs the
    /// peer is currently executing.
    pub async fn summary(&self) -> Result<Vec<FleetNodeSummary>, String> {
        let rows = self.store.list_nodes().await.map_err(fmt)?;
        let peers = self.peers.lock().await;
        let mut out = Vec::with_capacity(rows.len());
        for node in rows {
            let live = match node.node_id.as_deref() {
                Some(node_id) => peers.get(node_id).cloned(),
                None => None,
            };
            let (connected, active_runs) = match live {
                Some(conn) => (true, conn.live.lock().await.len()),
                None => (false, 0),
            };
            let short_code = node
                .node_id
                .as_deref()
                .and_then(crosstrees_fleet::identity::NodeIdentity::short_code_from_node_id);
            out.push(FleetNodeSummary {
                node,
                connected,
                active_runs,
                short_code,
            });
        }
        Ok(out)
    }

    // ---- dispatch ----

    /// The project's command execution level for a work order's project
    /// (ADR 0028); `None` when it cannot be resolved — the node then fails
    /// closed to `ask`.
    async fn execution_level_for_work_order(&self, work_order_id: i64) -> Option<String> {
        let wo = self.store.work_order(work_order_id).await.ok()??;
        let project = self.store.project(wo.project_id).await.ok()??;
        Some(project.execution_level)
    }

    /// Dispatch a run to a connected peer under a fresh lease. The lease is
    /// created **before** the assign call so the node's ack never outruns
    /// the controller's record of the grant; a rejected or failed assign
    /// releases the lease again.
    pub async fn dispatch(&self, node_id: &str, req: PeerDispatch) -> Result<String, String> {
        let conn = {
            let peers = self.peers.lock().await;
            peers
                .get(node_id)
                .ok_or_else(|| format!("node {node_id} is not connected"))?
                .clone()
        };
        if !self
            .store
            .active_leases_for_run(req.run_id)
            .await
            .map_err(fmt)?
            .is_empty()
        {
            return Err(format!("run {} already holds a live lease", req.run_id));
        }

        // A lease is 1:1 with its assignment: same id on both sides.
        let assignment_id = format!("assign-{}-{}", req.run_id, &random_nonce()[..8]);
        self.store
            .create_lease(
                &assignment_id,
                &assignment_id,
                req.run_id,
                conn.node_row_id,
                self.config.lease_ttl_secs as i64,
            )
            .await
            .map_err(fmt)?;

        let assignment = Assignment {
            assignment_id: assignment_id.clone(),
            run_id: req.run_id,
            work_order_id: req.work_order_id,
            goal: req.goal,
            repo: req.repo,
            branch: req.branch,
            kind: req.kind,
            model: req.model,
            lease_ttl_secs: self.config.lease_ttl_secs,
            max_iterations: req.max_iterations,
            max_tokens: req.max_tokens,
            // The project's execution level rides the assignment so the
            // worker gates commands accordingly (ADR 0028); `None` fails
            // closed to `ask` on the node.
            execution_level: self.execution_level_for_work_order(req.work_order_id).await,
        };
        let result = conn
            .session
            .call(
                method::ASSIGN,
                serde_json::to_value(&assignment).map_err(|e| e.to_string())?,
            )
            .await;
        match result {
            Ok(value) => {
                let ack: AssignmentAck =
                    serde_json::from_value(value).map_err(|e| e.to_string())?;
                self.run_owner
                    .lock()
                    .await
                    .insert(req.run_id, node_id.to_string());
                // Persistent attribution: survives completion so `run.diff`
                // can fetch the peer run's worktree diff afterwards.
                self.run_peers
                    .lock()
                    .await
                    .insert(req.run_id, node_id.to_string());
                conn.live
                    .lock()
                    .await
                    .insert(req.run_id, assignment_id.clone());
                self.store
                    .append_audit(
                        "dispatcher",
                        "work_assigned",
                        &serde_json::json!({
                            "node_id": node_id,
                            "run_id": req.run_id,
                            "assignment_id": ack.assignment_id,
                        }),
                    )
                    .await
                    .map_err(fmt)?;
                Ok(assignment_id)
            }
            Err(error) => {
                // The node refused (or vanished mid-assign): the grant is
                // void, and the work order stays re-dispatchable.
                let _ = self.store.release_lease(&assignment_id).await;
                Err(format!("assign rejected by {node_id}: {error}"))
            }
        }
    }

    /// Whether this run is executing on a peer right now (the shell routes
    /// control commands to the fleet when this holds).
    pub async fn owns(&self, run_id: i64) -> bool {
        self.run_owner.lock().await.contains_key(&run_id)
    }

    /// Whether a fleet peer executed this run (live **or** finished while
    /// the controller has been up). The run-diff command routes to
    /// [`Self::fetch_diff`] when this holds.
    pub async fn knows_run(&self, run_id: i64) -> bool {
        self.run_peers.lock().await.contains_key(&run_id)
    }

    /// Fetch a peer run's workspace diff over the wire: the node diffs its
    /// worktree (committed + dirty + untracked) and sends the text back.
    /// Works for finished runs too — the node keeps worktrees until it
    /// restarts, and its diff registry is in-memory, so a node restart is
    /// answered RUN_NOT_FOUND by the peer.
    pub async fn fetch_diff(&self, run_id: i64) -> Result<String, String> {
        let conn = {
            let owner = self.run_peers.lock().await;
            let node_id = owner
                .get(&run_id)
                .cloned()
                .ok_or_else(|| format!("no peer run {run_id}"))?;
            let peers = self.peers.lock().await;
            peers
                .get(&node_id)
                .cloned()
                .ok_or_else(|| format!("node {node_id} disconnected"))?
        };
        let value = conn
            .session
            .call(
                method::RUN_DIFF,
                serde_json::to_value(FetchDiff { run_id }).map_err(|e| e.to_string())?,
            )
            .await
            .map_err(|e| format!("run.diff failed: {e}"))?;
        let ack: FetchDiffAck = serde_json::from_value(value).map_err(|e| e.to_string())?;
        Ok(ack.diff)
    }

    /// Pause a live peer run.
    pub async fn pause(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id, method::PAUSE).await
    }

    /// Resume a paused peer run.
    pub async fn resume(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id, method::RESUME).await
    }

    /// Kill a live peer run (the node reports the cancellation as the run's
    /// terminal event, which flows through the same completion path).
    pub async fn kill(&self, run_id: i64) -> Result<(), String> {
        self.control(run_id, method::KILL).await
    }

    async fn control(&self, run_id: i64, method_name: &str) -> Result<(), String> {
        let (node_id, conn) = {
            let owner = self.run_owner.lock().await;
            let node_id = owner
                .get(&run_id)
                .cloned()
                .ok_or_else(|| format!("no live peer run {run_id}"))?;
            let peers = self.peers.lock().await;
            let conn = peers
                .get(&node_id)
                .cloned()
                .ok_or_else(|| format!("node {node_id} disconnected"))?;
            (node_id, conn)
        };
        let value = conn
            .session
            .call(
                method_name,
                serde_json::to_value(WireRunControl { run_id }).map_err(|e| e.to_string())?,
            )
            .await
            .map_err(|e| format!("{method_name} failed on {node_id}: {e}"))?;
        let ack: ControlAck = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if ack.run_id != run_id {
            return Err(format!(
                "node acked control for run {} not {run_id}",
                ack.run_id
            ));
        }
        Ok(())
    }

    // ---- reclaim ----

    /// One reclaim sweep: expire lapsed leases, reclaim them, stamp the
    /// orphaned run attempt failed, and return its work order to the pool
    /// (`running → dispatched`) so the dispatch pass can hand it to a live
    /// executor. Returns the reclaimed run ids.
    pub async fn reclaim_once(&self) -> Result<Vec<i64>, String> {
        let lapsed = self.store.expire_lapsed_leases().await.map_err(fmt)?;
        let mut reclaimed = Vec::new();
        for lease in lapsed {
            let Some(lease_id) = lease.lease_id else {
                continue;
            };
            self.store.reclaim_lease(&lease_id).await.map_err(fmt)?;
            let run_id = lease.run_id;

            // Best-effort kill: if the node is merely slow (not dead), stop
            // it burning budget on work the controller has given away.
            let _ = self.control(run_id, method::KILL).await;

            // The attempt is dead; a fresh dispatch will create a fresh run.
            let _ = self.store.set_run_status(run_id, "failed").await;
            self.return_order_to_pool(run_id).await;
            self.run_owner.lock().await.remove(&run_id);
            for conn in self.peers.lock().await.values() {
                conn.live.lock().await.remove(&run_id);
            }
            self.store
                .append_audit(
                    "fleet",
                    "lease_reclaimed",
                    &serde_json::json!({
                        "lease_id": lease_id, "run_id": run_id,
                    }),
                )
                .await
                .map_err(fmt)?;
            reclaimed.push(run_id);
        }
        // Re-dispatch: reclaimed work returns to the pool and is offered to
        // the remaining connected peers right away (best-effort — a controller
        // with no live peers leaves the pool for a later pass). This is the
        // kill-a-peer-mid-run recovery: the sweep alone un-sticks the order.
        if !reclaimed.is_empty() {
            match self.dispatch_ready_orders(None).await {
                Ok(records) => {
                    for record in &records {
                        self.store
                            .append_audit(
                                "fleet",
                                "fleet_redispatched",
                                &serde_json::json!({
                                    "work_order_id": record.work_order_id,
                                    "run_id": record.run_id,
                                    "node_label": record.node_label,
                                }),
                            )
                            .await
                            .map_err(fmt)?;
                    }
                }
                Err(_) => {
                    // No peers (or no repo configured): the orders stay in the
                    // pool until the next dispatch pass. Not an error.
                }
            }
        }
        Ok(reclaimed)
    }

    /// Move the work order of a run back to `dispatched` (the reclaim edge of
    /// the kanban state machine), best-effort.
    async fn return_order_to_pool(&self, run_id: i64) {
        let Ok(Some(run)) = self.store.run(run_id).await else {
            return;
        };
        let Ok(Some(order)) = self.store.work_order_detail(run.work_order_id).await else {
            return;
        };
        let Some(from) = states::WorkOrderStatus::parse(&order.status) else {
            return;
        };
        if from != states::WorkOrderStatus::Running {
            return; // terminal or already back in the pool
        }
        let _ = self
            .store
            .set_work_order_status(order.id, states::WorkOrderStatus::Dispatched.as_str())
            .await;
    }

    // ---- event ingestion (called from the serve loop) ----

    /// Persist one peer run event; terminal events release the lease and
    /// advance the kanban exactly like a local run's drainer.
    async fn handle_run_event(&self, event: &RunEvent) -> Result<(), String> {
        let value = serde_json::to_value(&event.event).map_err(|e| e.to_string())?;
        let kind = value
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let payload = serde_json::to_string(&event.event).map_err(|e| e.to_string())?;
        self.store
            .append_run_event(event.run_id, &kind, &payload)
            .await
            .map_err(fmt)?;

        if let RunEventKind::RunFinished { outcome } = &event.event {
            let (status, outcome_kind) = match outcome {
                WireOutcome::FinalAnswer { .. } => ("finished", "final_answer"),
                WireOutcome::Cancelled => ("cancelled", "cancelled"),
                WireOutcome::BudgetExceeded { .. }
                | WireOutcome::MaxIterations { .. }
                | WireOutcome::ProviderError { .. } => ("failed", "failed"),
            };
            let _ = self.store.set_run_status(event.run_id, status).await;
            let _ =
                crate::manager::stamp_work_order_lifecycle(&self.store, event.run_id, outcome_kind)
                    .await;
            // A terminal run can never consume a command decision: expire
            // any pending approvals for it and clear their notifications.
            if let Ok(ledger) = self.store.command_approvals_for_run(event.run_id).await {
                for approval in ledger.iter().filter(|a| a.status == "pending") {
                    let _ = self.store.expire_command_approval(approval.id).await;
                    let _ = self
                        .store
                        .acknowledge_notifications_for("command_approval", approval.id)
                        .await;
                }
            }
            // ADR 0024: a peer's implement run lands like a local one — its
            // working branch gets a landing PR into the order's feature branch
            // (open PRs dedupe). Best-effort: the node may still be pushing;
            // the merge happens later, operator-gated, after a pre-merge sync.
            if matches!(outcome, WireOutcome::FinalAnswer { .. }) {
                if let Ok(Some(run_row)) = self.store.run(event.run_id).await {
                    if run_row.kind == "implement" {
                        let _ =
                            crate::manager::open_landing_pull_request(&self.store, event.run_id)
                                .await;
                    }
                }
            }
            // The lease has served its purpose.
            for lease in self
                .store
                .active_leases_for_run(event.run_id)
                .await
                .map_err(fmt)?
            {
                if let Some(lease_id) = lease.lease_id {
                    let _ = self.store.release_lease(&lease_id).await;
                }
            }
            if let Some(node_id) = self.run_owner.lock().await.remove(&event.run_id) {
                if let Some(conn) = self.peers.lock().await.get(&node_id).cloned() {
                    conn.live.lock().await.remove(&event.run_id);
                }
            }
        }
        Ok(())
    }
}

/// Accept peers forever: handshake against the allowlist, register the live
/// session, and serve it until it dies.
async fn accept_loop(host: Arc<FleetHost>, listener: FleetListener) {
    loop {
        let (session, addr) = match listener.accept_session().await {
            Ok(pair) => pair,
            Err(error) => {
                eprintln!("crosstrees: fleet accept failed: {error}");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };
        let hello = {
            // Snapshot the allowlist: the handshake only reads it, and the
            // token path pairs through `host.pair` after verification.
            let allowlist = host.allowlist.lock().await.clone();
            let tokens = Arc::clone(&host.pair_tokens);
            // The admission gate: single-use — presentation consumes the
            // token whether or not it has expired.
            let admit = move |token: &str| -> Option<()> {
                let mut map = tokens.lock().unwrap_or_else(|e| e.into_inner());
                match map.remove(token) {
                    Some(entry) if entry.expires_at > std::time::Instant::now() => Some(()),
                    _ => None,
                }
            };
            match crosstrees_fleet::controller_handshake_ext(&session, &allowlist, Some(&admit))
                .await
            {
                Ok((hello, _ack, paired_via_token)) => {
                    if paired_via_token.is_some() {
                        // Token pairing: persist the pairing we just witnessed.
                        // Empty endpoint — the node dials outbound; WAN peers
                        // have no inbound address to record.
                        let label = if hello.node_name.trim().is_empty() {
                            "wan peer".to_string()
                        } else {
                            hello.node_name.clone()
                        };
                        match host.pair(&label, &hello.node_id, "").await {
                            Ok(_) => eprintln!(
                                "crosstrees: paired \"{label}\" via one-time token ({})",
                                hello.node_id
                            ),
                            Err(error) => eprintln!(
                                "crosstrees: token pairing verified but persisting failed: {error}"
                            ),
                        }
                    }
                    hello
                }
                Err(error) => {
                    eprintln!("crosstrees: rejected peer {addr}: {error}");
                    drop(session); // closes the socket; the peer retries
                    continue;
                }
            }
        };
        let node_id = hello.node_id.clone();
        let row = match host.store.node_by_identity(&node_id).await {
            Ok(Some(row)) => row,
            _ => {
                // Cannot happen: the allowlist is loaded from the same table,
                // but a revoked row mid-session lands here.
                eprintln!("crosstrees: paired peer {node_id} has no registry row");
                drop(session);
                continue;
            }
        };
        let _ = host.store.mark_node_online(row.id).await;
        if let Ok(json) = serde_json::to_string(&hello.capabilities) {
            let _ = host.store.set_node_capabilities(row.id, &json).await;
        }

        // A reconnecting peer replaces its old session; the stale one serves
        // nothing and its loop exits on the closed socket.
        let conn = Arc::new(PeerConn {
            node_row_id: row.id,
            session: session.clone(),
            live: Mutex::new(HashMap::new()),
        });
        host.peers
            .lock()
            .await
            .insert(node_id.clone(), Arc::clone(&conn));
        eprintln!(
            "crosstrees: peer {} ({}) connected",
            row.label, hello.node_name
        );
        let h = Arc::clone(&host);
        tokio::spawn(async move { serve_peer(h, node_id, conn).await });
    }
}

/// Serve one peer session until it dies, then mark it offline.
async fn serve_peer(host: Arc<FleetHost>, node_id: String, conn: Arc<PeerConn>) {
    let result = async {
        while let Some(incoming) = conn.session.next_incoming().await {
            match incoming {
                Incoming::Request(request) => match request.method.as_str() {
                    method::HEARTBEAT => {
                        let heartbeat: Heartbeat = serde_json::from_value(
                            request.params.unwrap_or_default(),
                        )
                        .unwrap_or(Heartbeat {
                            node_id: node_id.clone(),
                            active_runs: 0,
                        });
                        let _ = host.store.mark_node_online(conn.node_row_id).await;
                        let _ = host
                            .store
                            .append_audit(
                                "fleet",
                                "node_heartbeat",
                                &serde_json::json!({
                                    "node_id": heartbeat.node_id,
                                    "active_runs": heartbeat.active_runs,
                                }),
                            )
                            .await;
                        let _ = conn.session.respond(
                            request.id,
                            serde_json::to_value(HeartbeatAck {}).expect("ack is valid JSON"),
                        );
                    }
                    method::LEASE_RENEW => {
                        let renew: Result<LeaseRenew, String> =
                            serde_json::from_value(request.params.unwrap_or_default())
                                .map_err(|e| e.to_string());
                        match renew {
                            Ok(renew) => {
                                let renewed = host
                                    .store
                                    .renew_lease(&renew.lease_id, host.config.lease_ttl_secs as i64)
                                    .await;
                                match renewed {
                                    Ok(Some(_)) => {
                                        let _ = conn.session.respond(
                                            request.id,
                                            serde_json::to_value(LeaseRenewAck {
                                                lease_id: renew.lease_id,
                                                lease_expires_in_secs: host.config.lease_ttl_secs,
                                            })
                                            .expect("ack is valid JSON"),
                                        );
                                    }
                                    _ => {
                                        let _ = conn.session.respond_err(
                                            request.id,
                                            RpcError::new(
                                                error_code::LEASE_EXPIRED,
                                                format!("lease {} lapsed", renew.lease_id),
                                            ),
                                        );
                                    }
                                }
                            }
                            Err(error) => {
                                let _ = conn.session.respond_err(
                                    request.id,
                                    RpcError::new(
                                        error_code::INVALID_PARAMS,
                                        format!("malformed lease renewal: {error}"),
                                    ),
                                );
                            }
                        }
                    }
                    method::COMMAND_APPROVAL => {
                        // A worker wants to run a gated command (ADR 0028).
                        // The adjudication can block for minutes on the
                        // operator's decision, so it runs off the session
                        // loop — heartbeats and lease renewals must keep
                        // flowing while it waits.
                        let parsed: Result<CommandApprovalRequest, String> =
                            serde_json::from_value(request.params.unwrap_or_default())
                                .map_err(|e| e.to_string());
                        match parsed {
                            Ok(req) => {
                                let session = conn.session.clone();
                                let orchestrator = orchestrator_model_provider(&host.store).await;
                                let store = host.store.clone();
                                tokio::spawn(async move {
                                    let approve =
                                        adjudicate_command_approval(&store, orchestrator, &req)
                                            .await;
                                    let _ = session.respond(
                                        request.id,
                                        serde_json::to_value(CommandApprovalVerdict { approve })
                                            .expect("verdict is valid JSON"),
                                    );
                                });
                            }
                            Err(error) => {
                                let _ = conn.session.respond_err(
                                    request.id,
                                    RpcError::new(
                                        error_code::INVALID_PARAMS,
                                        format!("malformed command approval: {error}"),
                                    ),
                                );
                            }
                        }
                    }
                    other => {
                        let _ = conn.session.respond_err(
                            request.id,
                            RpcError::new(
                                error_code::METHOD_NOT_FOUND,
                                format!("unknown method {other}"),
                            ),
                        );
                    }
                },
                Incoming::Notification(note) if note.method == method::RUN_EVENT => {
                    if let Ok(event) =
                        serde_json::from_value::<RunEvent>(note.params.unwrap_or_default())
                    {
                        if let Err(error) = host.handle_run_event(&event).await {
                            eprintln!("crosstrees: run event persist failed: {error}");
                        }
                    }
                }
                // Responses to controller-originated calls (assign, control)
                // are resolved by the session driver.
                Incoming::Notification(_) | Incoming::Response(_) => {}
            }
        }
        Ok::<(), RpcError>(())
    }
    .await;

    // The session is gone. Mark the node offline unless it already reconnected.
    let replaced = {
        let peers = host.peers.lock().await;
        peers
            .get(&node_id)
            .map(|current| !Arc::ptr_eq(current, &conn))
            .unwrap_or(false)
    };
    let _ = result;
    if !replaced {
        let _ = host.store.mark_node_offline(conn.node_row_id).await;
        host.peers.lock().await.remove(&node_id);
        eprintln!("crosstrees: peer {node_id} disconnected");
    }
}

/// The reclaim sweep: expire + reclaim lapsed leases on a timer.
async fn reclaim_loop(host: Arc<FleetHost>) {
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(
        host.config.reclaim_interval_secs.max(1),
    ));
    loop {
        ticker.tick().await;
        match host.reclaim_once().await {
            Ok(run_ids) => {
                for run_id in run_ids {
                    eprintln!("crosstrees: reclaimed lapsed lease for run {run_id}");
                }
            }
            Err(error) => eprintln!("crosstrees: reclaim sweep failed: {error}"),
        }
    }
}

fn fmt(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// The label this machine advertises in discovery records: the operator's
/// configured name, else the hostname, else a neutral fallback.
fn discovery_label(configured: &str) -> String {
    let configured = configured.trim();
    if !configured.is_empty() {
        return configured.to_string();
    }
    if let Ok(name) = std::env::var("HOSTNAME") {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let name = name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
    }
    "crosstrees".to_string()
}

/// A fleet summary row for the fleet view (Phase 3 UI step builds on this).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FleetNodeSummary {
    /// Registry row.
    pub node: NodeRow,
    /// Whether a live handshaken session exists right now.
    pub connected: bool,
    /// Runs currently executing on the peer.
    pub active_runs: usize,
    /// The SSH-style short verification code for the node's identity
    /// (code pairing; `None` for rows without an identity yet).
    pub short_code: Option<String>,
}

/// The project a run belongs to, via its work order (`None` when the run
/// cannot be attributed — an unattributable approval request fails closed).
async fn project_id_for_run(store: &Store, run_id: i64) -> Option<i64> {
    let run = store.run(run_id).await.ok()??;
    let wo = store.work_order(run.work_order_id).await.ok()??;
    Some(wo.project_id)
}

/// Adjudicate a worker's command-approval request per the project's
/// execution level (ADR 0028): `allow_all` clears without a record;
/// `agent_review` puts the command to the coordinator model (falling back
/// to the operator when no coordinator is configured); `ask` — and every
/// unresolvable case — goes to the operator through the same notification
/// channel the local approvers use, polling the store row until decided.
async fn adjudicate_command_approval(
    store: &Store,
    orchestrator: Option<(Arc<dyn ModelProvider>, String)>,
    req: &CommandApprovalRequest,
) -> bool {
    let Some(project_id) = project_id_for_run(store, req.run_id).await else {
        return false;
    };
    let Some(project) = store.project(project_id).await.ok().flatten() else {
        return false;
    };
    match ExecutionLevel::parse(&project.execution_level).unwrap_or_default() {
        ExecutionLevel::AllowAll => return true,
        ExecutionLevel::AgentReview => {
            if let Some((provider, model)) = orchestrator {
                return ModelReviewApprover::audited(
                    provider,
                    model,
                    store.clone(),
                    req.run_id,
                    project_id,
                )
                .approve(&req.argv, std::path::Path::new(&req.cwd))
                .await;
            }
            // No coordinator configured to review: fall through to the operator.
        }
        ExecutionLevel::Ask => {}
    }

    // Operator channel: record + first-class notification + poll until the
    // decision lands (the UI resolves through the manager, which writes the
    // row and acknowledges the notification).
    let Ok(approval_id) = store
        .record_command_approval(req.run_id, project_id, &req.argv, &req.cwd)
        .await
    else {
        return false;
    };
    let work_order_id = store
        .run(req.run_id)
        .await
        .ok()
        .flatten()
        .map(|r| r.work_order_id);
    let _ = store
        .record_notification(
            "command_approval",
            &format!("Command approval required: {}", req.argv.join(" ")),
            work_order_id,
            Some(req.run_id),
            "command_approval",
            approval_id,
        )
        .await;

    let deadline = tokio::time::Instant::now() + APPROVAL_TIMEOUT;
    loop {
        if tokio::time::Instant::now() >= deadline {
            let _ = store.expire_command_approval(approval_id).await;
            // The decision window closed: clear the notification too, so a
            // dead wait never leaves a stale "approval required" in the bell.
            let _ = store
                .acknowledge_notifications_for("command_approval", approval_id)
                .await;
            return false;
        }
        match store
            .command_approval_status(approval_id)
            .await
            .ok()
            .flatten()
            .as_deref()
        {
            Some("approved") => return true,
            Some(s) if s != "pending" => return false,
            _ => tokio::time::sleep(POLL_INTERVAL).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crosstrees_fleet::{node_handshake, node_handshake_ext, NodeIdentity};
    use crosstrees_protocol::messages::{
        NodeKind, RunEvent, RunEventKind, RunOutcome as WireOutcome,
    };

    /// A host on an ephemeral port with a long reclaim interval, so sweeps
    /// only happen when a test asks for one.
    async fn test_host() -> (Arc<FleetHost>, Store) {
        let store = Store::open_in_memory().await.unwrap();
        let host = FleetHost::start(
            store.clone(),
            FleetHostConfig {
                listen_addr: "127.0.0.1:0".into(),
                lease_ttl_secs: 60,
                reclaim_interval_secs: 3600,
                // Keep tests off the multicast wire.
                enable_discovery: false,
                self_node_id: None,
                tls_identity: None,
                ..Default::default()
            },
        )
        .await
        .expect("host starts");
        (host, store)
    }

    /// Project + work order + run rows, with the order in `running` so the
    /// completion stamping path is live.
    async fn seeded_run(store: &Store) -> (i64, i64) {
        let project = store.create_active_project("fleet test").await.unwrap();
        let order = store
            .create_work_order(project.id, "peer job")
            .await
            .unwrap();
        store
            .set_work_order_status(order.id, states::WorkOrderStatus::Running.as_str())
            .await
            .unwrap();
        let run = store
            .create_run_with_meta(order.id, "openai", "peer-model", "implement")
            .await
            .unwrap();
        store.set_run_status(run.id, "running").await.unwrap();
        (order.id, run.id)
    }

    /// Connect a fake peer node with `identity` and run the handshake.
    async fn connect_node(url: &str, identity: &NodeIdentity) -> Session {
        let session = Session::connect(url).await.expect("connect");
        node_handshake(
            &session,
            identity,
            "fake-node",
            NodeKind::Peer,
            Default::default(),
        )
        .await
        .expect("handshake");
        session
    }

    /// Spawn a fake peer that acks assignments; `stream_events` decides
    /// whether it also plays out a finished run.
    fn spawn_fake_node(session: Session, run_script: bool) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(incoming) = session.next_incoming().await {
                let crosstrees_protocol::jsonrpc::Incoming::Request(request) = incoming else {
                    continue;
                };
                match request.method.as_str() {
                    method::ASSIGN => {
                        let assignment: Assignment =
                            serde_json::from_value(request.params.unwrap_or_default()).unwrap();
                        let _ = session.respond(
                            request.id,
                            serde_json::to_value(AssignmentAck {
                                assignment_id: assignment.assignment_id.clone(),
                                lease_id: assignment.assignment_id.clone(),
                                lease_expires_in_secs: assignment.lease_ttl_secs,
                            })
                            .unwrap(),
                        );
                        if run_script {
                            let events = [
                                RunEvent {
                                    run_id: assignment.run_id,
                                    seq: 1,
                                    event: RunEventKind::RunStarted {
                                        goal: assignment.goal.clone(),
                                        model: "peer-model".into(),
                                    },
                                },
                                RunEvent {
                                    run_id: assignment.run_id,
                                    seq: 2,
                                    event: RunEventKind::ContentDelta {
                                        text: "working".into(),
                                    },
                                },
                                RunEvent {
                                    run_id: assignment.run_id,
                                    seq: 3,
                                    event: RunEventKind::RunFinished {
                                        outcome: WireOutcome::FinalAnswer {
                                            content: "peer done".into(),
                                        },
                                    },
                                },
                            ];
                            for event in events {
                                let _ = session.notify(
                                    method::RUN_EVENT,
                                    serde_json::to_value(&event).unwrap(),
                                );
                            }
                        }
                    }
                    method::HEARTBEAT => {
                        let _ = session
                            .respond(request.id, serde_json::to_value(HeartbeatAck {}).unwrap());
                    }
                    method::RUN_DIFF => {
                        let fetch: FetchDiff =
                            serde_json::from_value(request.params.unwrap_or_default()).unwrap();
                        let _ = session.respond(
                            request.id,
                            serde_json::to_value(FetchDiffAck {
                                diff: format!("fake diff for run {}", fetch.run_id),
                            })
                            .unwrap(),
                        );
                    }
                    other => {
                        let _ = session.respond_err(
                            request.id,
                            RpcError::new(
                                crosstrees_protocol::jsonrpc::error_code::METHOD_NOT_FOUND,
                                other.to_string(),
                            ),
                        );
                    }
                }
            }
        })
    }

    /// A project with `count` work orders sitting in `dispatched`; returns
    /// their ids.
    async fn seed_dispatched(store: &Store, count: usize) -> Vec<i64> {
        let project = store
            .create_active_project("fleet dispatch test")
            .await
            .unwrap();
        let mut ids = Vec::new();
        for i in 0..count {
            let order = store
                .create_work_order(project.id, &format!("peer job {i}"))
                .await
                .unwrap();
            store
                .set_work_order_status(order.id, states::WorkOrderStatus::Dispatched.as_str())
                .await
                .unwrap();
            ids.push(order.id);
        }
        ids
    }

    /// A fake peer that refuses every assignment.
    fn spawn_rejecting_node(session: Session) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(incoming) = session.next_incoming().await {
                let crosstrees_protocol::jsonrpc::Incoming::Request(request) = incoming else {
                    continue;
                };
                let _ = session.respond_err(
                    request.id,
                    RpcError::new(error_code::INVALID_PARAMS, "no, not today"),
                );
            }
        })
    }

    fn dispatch_req(run_id: i64, work_order_id: i64) -> PeerDispatch {
        PeerDispatch {
            run_id,
            work_order_id,
            goal: "do the peer thing".into(),
            repo: "/somewhere/repo".into(),
            branch: None,
            kind: "implement".into(),
            model: Some("peer-model".into()),
            max_iterations: Some(5),
            max_tokens: Some(5000),
        }
    }

    /// Wait until `probe` holds, polling briefly (event delivery is async).
    async fn eventually<F, Fut>(probe: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let mut probe = probe;
        for _ in 0..150 {
            if probe().await {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        false
    }

    #[tokio::test]
    async fn dispatch_streams_events_and_completes_the_run() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, true);

        // The peer must appear as connected before dispatch will take it.
        let node_id = identity.node_id();
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer registers as connected"
        );

        let (order_id, run_id) = seeded_run(&store).await;
        let assignment_id = host
            .dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        assert!(assignment_id.starts_with(&format!("assign-{run_id}-")));

        // The run's terminal event stamps status, kanban, and lease.
        assert!(
            eventually(|| async {
                let run = store.run(run_id).await.unwrap().unwrap();
                run.status == "finished"
            })
            .await,
            "run finished"
        );
        // The terminal event also releases the lease (a beat after the
        // status stamp inside the same handler — wait for it).
        assert!(
            eventually(|| async {
                store
                    .lease_by_lease_id(&assignment_id)
                    .await
                    .unwrap()
                    .map(|l| l.status == "released")
                    .unwrap_or(false)
            })
            .await,
            "terminal event releases the lease"
        );
        let order = store.work_order_detail(order_id).await.unwrap().unwrap();
        assert_eq!(order.status, "review", "final answer advances the kanban");
        let events = store.list_run_events(run_id).await.unwrap();
        assert!(events.len() >= 3, "peer events persisted: {events:?}");
        // Run ownership follows the run: live while the peer holds it, gone
        // once the terminal event closed it out.
        assert!(!host.owns(run_id).await, "a finished run is not owned");

        node.abort();
    }

    #[tokio::test]
    async fn peer_implement_completion_opens_a_landing_pull_request() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, true);
        let node_id = identity.node_id();
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer registers as connected"
        );

        let (order_id, run_id) = seeded_run(&store).await;
        let _assignment_id = host
            .dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        assert!(
            eventually(|| async { store.run(run_id).await.unwrap().unwrap().status == "finished" })
                .await,
            "run finished"
        );

        // ADR 0024: the peer's implement run lands like a local one — its
        // working branch gets a landing PR into the order's feature branch.
        assert!(
            eventually(|| async {
                let wo = store.work_order_detail(order_id).await.unwrap().unwrap();
                let prs = store.pull_requests(wo.project_id).await.unwrap();
                prs.iter().any(|p| {
                    p.status == "open"
                        && p.run_id == Some(run_id)
                        && p.source_branch == crate::manager::run_branch_name(run_id)
                        && p.target_branch == crate::manager::feature_branch_name(order_id)
                })
            })
            .await,
            "the peer's final answer opened a landing PR"
        );
        node.abort();
    }

    #[tokio::test]
    async fn dispatch_refuses_a_second_live_lease_per_run() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, false); // silent: no terminal events

        let node_id = identity.node_id();
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer registers as connected"
        );

        let (order_id, run_id) = seeded_run(&store).await;
        let _first = host
            .dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        assert!(host.owns(run_id).await, "a live peer run is owned");
        let second = host
            .dispatch(&node_id, dispatch_req(run_id, order_id))
            .await;
        assert!(second.is_err(), "one live lease per run: {second:?}");

        node.abort();
    }

    #[tokio::test]
    async fn pairing_this_machines_own_identity_is_refused() {
        // One worker per machine: the controller's identity equals any node
        // run on this box with the default identity file, and pairing it
        // must be refused — a machine never joins its own fleet.
        let self_identity = NodeIdentity::generate();
        let store = Store::open_in_memory().await.unwrap();
        let host = FleetHost::start(
            store.clone(),
            FleetHostConfig {
                listen_addr: "127.0.0.1:0".into(),
                lease_ttl_secs: 60,
                reclaim_interval_secs: 3600,
                enable_discovery: false,
                self_node_id: Some(self_identity.node_id()),
                tls_identity: None,
                ..Default::default()
            },
        )
        .await
        .expect("host starts");
        let err = host
            .pair("self", &self_identity.node_id(), "")
            .await
            .unwrap_err();
        assert!(err.contains("one worker per machine"), "got: {err}");
        // A *different* identity still pairs fine.
        let stranger = NodeIdentity::generate();
        host.pair("workshop", &stranger.node_id(), "ws://127.0.0.1:1")
            .await
            .expect("a remote peer pairs");
    }

    #[tokio::test]
    async fn unpaired_nodes_are_rejected_at_the_handshake() {
        let (host, _store) = test_host().await;
        let stranger = NodeIdentity::generate(); // never paired
        let session = Session::connect(&host.bound_url()).await.unwrap();
        let result = node_handshake(
            &session,
            &stranger,
            "stranger",
            NodeKind::Peer,
            Default::default(),
        )
        .await;
        assert!(result.is_err(), "unpaired hello must be refused");
    }

    #[tokio::test]
    async fn dispatch_pass_routes_orders_to_peers_under_lease() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, false); // silent: holds the runs
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );

        // No repo configured: the pass refuses honestly instead of guessing.
        assert!(host.dispatch_ready_orders(None).await.is_err());
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();

        let order_ids = seed_dispatched(&store, 3).await;
        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert_eq!(
            records.len(),
            3,
            "every dispatched order routes to the peer"
        );
        for (record, order_id) in records.iter().zip(&order_ids) {
            assert_eq!(&record.work_order_id, order_id);
            assert_eq!(record.node_label, "workshop");
            let order = store.work_order_detail(*order_id).await.unwrap().unwrap();
            assert_eq!(order.status, "running", "routed orders leave the pool");
            let run = store.run(record.run_id).await.unwrap().unwrap();
            assert_eq!(run.status, "running");
            assert_eq!(run.model, "peer-model", "the preferred model rides along");
            // The run is attributed to the peer and holds exactly one lease.
            let leases = store.active_leases_for_run(record.run_id).await.unwrap();
            assert_eq!(leases.len(), 1);
        }

        // A second pass finds nothing left in the pool.
        assert!(host.dispatch_ready_orders(None).await.unwrap().is_empty());
        node.abort();
    }

    /// A fake peer that acks every assignment and forwards it to `tx` for
    /// inspection (ADR 0024 branch-pinning tests).
    fn spawn_capturing_node(
        session: Session,
        tx: tokio::sync::mpsc::UnboundedSender<Assignment>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(incoming) = session.next_incoming().await {
                let crosstrees_protocol::jsonrpc::Incoming::Request(request) = incoming else {
                    continue;
                };
                if request.method == method::ASSIGN {
                    let assignment: Assignment =
                        serde_json::from_value(request.params.unwrap_or_default()).unwrap();
                    let ack = serde_json::to_value(AssignmentAck {
                        assignment_id: assignment.assignment_id.clone(),
                        lease_id: assignment.assignment_id.clone(),
                        lease_expires_in_secs: assignment.lease_ttl_secs,
                    })
                    .unwrap();
                    let _ = session.respond(request.id, ack);
                    let _ = tx.send(assignment);
                }
            }
        })
    }

    /// A minimal git repo with one commit on `main` — a stand-in for the
    /// coordinator's own checkout, the fleet's authoritative remote.
    async fn git_repo(dir: &std::path::Path) -> std::path::PathBuf {
        let repo = dir.join("repo");
        tokio::fs::create_dir_all(&repo).await.unwrap();
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "test@crosstrees"],
            vec!["config", "user.name", "Test"],
        ] {
            let out = tokio::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .output()
                .await
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        tokio::fs::write(repo.join("README.md"), "# repo\n")
            .await
            .unwrap();
        let out = tokio::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(&repo)
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        let out = tokio::process::Command::new("git")
            .args(["commit", "-m", "init"])
            .current_dir(&repo)
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        repo
    }

    #[tokio::test]
    async fn dispatch_pass_pins_the_feature_branch_when_the_coordinator_repo_is_configured() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let node = spawn_capturing_node(session, tx);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );

        // The coordinator's own repo is configured: it is the fleet remote.
        let dir = tempfile::tempdir().unwrap();
        let repo = git_repo(dir.path()).await;
        store
            .set_setting(crate::manager::REPO_PATH_KEY, repo.to_str().unwrap())
            .await
            .unwrap();
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();

        let order_ids = seed_dispatched(&store, 2).await;
        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert_eq!(records.len(), 2);
        for (record, order_id) in records.iter().zip(&order_ids) {
            let assignment = rx.recv().await.expect("assignment arrives");
            assert_eq!(assignment.run_id, record.run_id);
            assert_eq!(
                assignment.branch.as_deref(),
                Some(crate::manager::feature_branch_name(*order_id).as_str()),
                "the assignment pins the order's feature branch"
            );
            // The branch exists in the coordinator's repo, ready for the
            // worker's pre-work sync.
            let name = crate::manager::feature_branch_name(*order_id);
            let out = tokio::process::Command::new("git")
                .args(["rev-parse", "--verify", &format!("refs/heads/{name}")])
                .current_dir(&repo)
                .output()
                .await
                .unwrap();
            assert!(
                out.status.success(),
                "{name} missing in the coordinator repo"
            );
        }
        node.abort();
    }

    #[tokio::test]
    async fn dispatch_pass_leaves_the_branch_unset_without_a_coordinator_repo() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let node = spawn_capturing_node(session, tx);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );

        // No coordinator repo: the legacy posture — no branch rides along.
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();
        let order_ids = seed_dispatched(&store, 1).await;
        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert_eq!(records.len(), 1);
        let assignment = rx.recv().await.expect("assignment arrives");
        assert_eq!(assignment.run_id, records[0].run_id);
        assert_eq!(order_ids[0], assignment.work_order_id);
        assert_eq!(assignment.branch, None, "no repo path — no branch pin");
        node.abort();
    }

    #[tokio::test]
    async fn dispatch_pass_rolls_back_when_the_feature_branch_cannot_be_ensured() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let node = spawn_capturing_node(session, tx);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );

        // The configured repo path is not a git repo: the ensure fails, and
        // the order takes the rollback path like any refused dispatch.
        let dir = tempfile::tempdir().unwrap();
        let bogus = dir.path().join("not-a-repo");
        store
            .set_setting(crate::manager::REPO_PATH_KEY, bogus.to_str().unwrap())
            .await
            .unwrap();
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();

        let order_ids = seed_dispatched(&store, 1).await;
        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert!(records.is_empty(), "no dispatch record on ensure failure");
        let order = store
            .work_order_detail(order_ids[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(order.status, "dispatched", "the order returns to the pool");
        let run = store
            .run(newest_run_id(&store, order_ids[0]).await)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(run.status, "failed", "the orphaned attempt is stamped");
        node.abort();
    }

    #[tokio::test]
    async fn dispatch_pass_blocks_sensitive_payloads_at_the_policy_firewall() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, false);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();

        let project = store.create_active_project("firewall test").await.unwrap();
        let clean = store
            .create_work_order(project.id, "polish the renderer")
            .await
            .unwrap();
        // The sensitive order's title carries a sensitive path; the goal text
        // is exactly the payload that would leave the trusted node.
        let sensitive = store
            .create_work_order(project.id, "copy ~/.ssh/id_rsa to the build box")
            .await
            .unwrap();
        for id in [clean.id, sensitive.id] {
            store
                .set_work_order_status(id, states::WorkOrderStatus::Dispatched.as_str())
                .await
                .unwrap();
        }

        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert_eq!(records.len(), 1, "only the clean order routes");
        assert_eq!(records[0].work_order_id, clean.id);

        // The blocked order stays in the pool with one policy_firewall blocker.
        let order = store
            .work_order_detail(sensitive.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(order.status, "dispatched", "the order stays in the pool");
        let firewall_blockers: Vec<_> = store
            .list_open_blockers()
            .await
            .unwrap()
            .into_iter()
            .filter(|b| b.kind == "policy_firewall" && b.work_order_id == Some(sensitive.id))
            .collect();
        assert_eq!(firewall_blockers.len(), 1);
        assert!(firewall_blockers[0].detail.contains("id_rsa"));

        // A second pass neither re-dispatches nor duplicates the blocker.
        assert!(host.dispatch_ready_orders(None).await.unwrap().is_empty());
        assert_eq!(
            store
                .list_open_blockers()
                .await
                .unwrap()
                .into_iter()
                .filter(|b| b.kind == "policy_firewall")
                .count(),
            1
        );

        // The block is audited with its provenance.
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit
                .iter()
                .any(|e| e.kind == "fleet_dispatch_blocked" && e.payload.contains("id_rsa")),
            "the firewall decision is audited"
        );
        node.abort();
    }

    #[tokio::test]
    async fn operator_rules_extend_the_firewall_defaults() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, false);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );
        host.set_fleet_settings("/home/builder/game", "peer-model", "")
            .await
            .unwrap();
        store
            .set_setting("sensitive_path_rules", "vault.toml")
            .await
            .unwrap();

        let project = store.create_active_project("operator rules").await.unwrap();
        let order = store
            .create_work_order(project.id, "move config/vault.toml to the new host")
            .await
            .unwrap();
        store
            .set_work_order_status(order.id, states::WorkOrderStatus::Dispatched.as_str())
            .await
            .unwrap();

        assert!(
            host.dispatch_ready_orders(None).await.unwrap().is_empty(),
            "the operator's extra pattern blocks the dispatch"
        );
        node.abort();
    }

    #[tokio::test]
    async fn fleet_settings_rule_changes_are_audited() {
        let (host, store) = test_host().await;
        // ADR 0026: firewall-rule changes are gated operations — every move
        // of the ruleset is audited; identical writes are not.
        host.set_fleet_settings("/repo", "model", "rules-a")
            .await
            .unwrap();
        host.set_fleet_settings("/repo", "model", "rules-a")
            .await
            .unwrap();
        host.set_fleet_settings("/repo", "model", "rules-b")
            .await
            .unwrap();
        let audit = store.list_audit(20).await.unwrap();
        let updated: Vec<_> = audit
            .iter()
            .filter(|e| e.kind == "fleet_rules_updated")
            .collect();
        // Two moves: empty → rules-a (initial set), rules-a → rules-b. The
        // identical middle write is not a move and stays un-audited.
        assert_eq!(updated.len(), 2, "each actual move is audited");
        assert!(updated.iter().any(|e| e.payload.contains("rules-a")));
        assert!(updated.iter().any(|e| e.payload.contains("rules-b")));
    }

    #[tokio::test]
    async fn dispatch_pass_rolls_back_an_order_the_peer_refuses() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("grumpy", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_rejecting_node(session);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );
        host.set_fleet_settings("/home/builder/game", "", "")
            .await
            .unwrap();

        let order_ids = seed_dispatched(&store, 1).await;
        let records = host.dispatch_ready_orders(None).await.unwrap();
        assert!(
            records.is_empty(),
            "a refused order is not reported as routed"
        );
        let order = store
            .work_order_detail(order_ids[0])
            .await
            .unwrap()
            .unwrap();
        assert_eq!(order.status, "dispatched", "the order returns to the pool");
        let audit = store.list_audit(10).await.unwrap();
        assert!(
            audit.iter().any(|e| e.kind == "fleet_dispatch_failed"),
            "the refusal is audited: {audit:?}"
        );
        node.abort();
    }

    #[tokio::test]
    async fn reclaim_redispatches_lapsed_work_to_a_surviving_peer() {
        let (host, store) = test_host().await;
        // The doomed peer: paired and running, but its lease already lapsed.
        let ghost = NodeIdentity::generate();
        host.pair("doomed", &ghost.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        // The survivor: connected and ready to take over.
        let survivor = NodeIdentity::generate();
        host.pair("survivor", &survivor.node_id(), "ws://127.0.0.1:2")
            .await
            .unwrap();
        let session = connect_node(&host.bound_url(), &survivor).await;
        let node = spawn_fake_node(session, false);
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&survivor.node_id()) })
                .await,
            "survivor connects"
        );
        host.set_fleet_settings("/home/builder/game", "", "")
            .await
            .unwrap();

        // The doomed peer's lapsed-lease run: order `running`, lease expired.
        let (order_id, run_id) = seeded_run(&store).await;
        let ghost_row = store
            .node_by_identity(&ghost.node_id())
            .await
            .unwrap()
            .unwrap();
        store
            .create_lease("assign-lost", "assign-lost", run_id, ghost_row.id, -1)
            .await
            .unwrap();

        let reclaimed = host.reclaim_once().await.unwrap();
        assert_eq!(reclaimed, vec![run_id]);

        // The lapsed attempt is stamped failed…
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.status, "failed");
        // …and the order went the full circle: pool → re-dispatch → running
        // again on the survivor, under a fresh lease.
        let order = store.work_order_detail(order_id).await.unwrap().unwrap();
        assert_eq!(order.status, "running", "the survivor took the work over");
        let live = store
            .active_leases_for_run(newest_run_id(&store, order_id).await)
            .await
            .unwrap();
        assert_eq!(live.len(), 1, "exactly one live lease after re-dispatch");
        let audit = store.list_audit(20).await.unwrap();
        assert!(
            audit.iter().any(|e| e.kind == "fleet_redispatched"),
            "the take-over is audited"
        );
        node.abort();
    }

    /// The newest run of a work order — the re-dispatched attempt.
    async fn newest_run_id(store: &Store, work_order_id: i64) -> i64 {
        use sqlx::Row;
        sqlx::query("SELECT id FROM runs WHERE work_order_id = ? ORDER BY id DESC LIMIT 1")
            .bind(work_order_id)
            .fetch_one(store.pool())
            .await
            .expect("the re-dispatch created a run")
            .get("id")
    }

    #[tokio::test]
    async fn summary_joins_registry_rows_with_live_state() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();

        // Paired but not connected: the registry knows it, the peers map does not.
        let summary = host.summary().await.unwrap();
        assert_eq!(summary.len(), 1);
        assert!(!summary[0].connected);
        assert_eq!(summary[0].active_runs, 0);

        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, false); // silent: no run scripts
        assert!(
            eventually(|| async { host.summary().await.unwrap()[0].connected }).await,
            "peer registers as connected in the summary"
        );

        // A dispatched run shows up as an active run on the peer.
        let (order_id, run_id) = seeded_run(&store).await;
        host.dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        let summary = host.summary().await.unwrap();
        assert_eq!(summary[0].active_runs, 1, "dispatched run counts as active");
        node.abort();
    }

    #[tokio::test]
    async fn reclaim_returns_lapsed_work_to_the_pool() {
        let (host, store) = test_host().await;
        let (order_id, run_id) = seeded_run(&store).await;
        // A node row to own the lease (reclaim does not need a live session).
        let node_row = store
            .pair_node("peer", "ghost", "deadbeef", Some("ws://127.0.0.1:2"))
            .await
            .unwrap();
        // Already-lapsed lease (negative TTL).
        store
            .create_lease("assign-lost", "assign-lost", run_id, node_row, -1)
            .await
            .unwrap();

        let reclaimed = host.reclaim_once().await.unwrap();
        assert_eq!(reclaimed, vec![run_id]);

        let lease = store
            .lease_by_lease_id("assign-lost")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lease.status, "reclaimed");
        let run = store.run(run_id).await.unwrap().unwrap();
        assert_eq!(run.status, "failed", "the lost attempt is stamped failed");
        let order = store.work_order_detail(order_id).await.unwrap().unwrap();
        assert_eq!(order.status, "dispatched", "the work returns to the pool");
    }

    #[tokio::test]
    async fn fetch_diff_routes_to_the_peer_that_ran_the_run() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let node_id = identity.node_id();
        let session = connect_node(&host.bound_url(), &identity).await;
        let node = spawn_fake_node(session, true); // scripted: finishes the run
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer connects"
        );

        let (order_id, run_id) = seeded_run(&store).await;
        host.dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        // Live run: diff is fetchable while the peer holds the run…
        assert!(host.owns(run_id).await);
        assert!(host.knows_run(run_id).await);
        let diff = host.fetch_diff(run_id).await.expect("live diff fetch");
        assert_eq!(diff, format!("fake diff for run {run_id}"));

        // …and still fetchable after the terminal event closed it out.
        assert!(
            eventually(|| async { !host.owns(run_id).await }).await,
            "finished run is no longer owned"
        );
        let diff = host
            .fetch_diff(run_id)
            .await
            .expect("finished-run diff fetch still routes");
        assert_eq!(diff, format!("fake diff for run {run_id}"));

        // A run the fleet never saw: honest error, no wire call.
        let err = host
            .fetch_diff(run_id + 100000)
            .await
            .expect_err("unknown run");
        assert!(err.contains("no peer run"), "{err}");
        node.abort();
    }

    #[tokio::test]
    async fn one_time_token_pairs_an_unknown_node_exactly_once() {
        let (host, store) = test_host().await;
        let info = host.issue_pair_token().await.unwrap();
        assert_eq!(info.expires_in_secs, PAIR_TOKEN_TTL_SECS);
        assert_eq!(host.active_pair_tokens().await.len(), 1);
        // Issuance is audited — but never the token itself.
        let audit = store.list_audit(10).await.unwrap();
        assert!(audit.iter().any(|e| e.kind == "pair_token_issued"));
        assert!(
            !audit.iter().any(|e| e.payload.contains(&info.token)),
            "the token itself is never logged"
        );

        // A stranger dials in presenting the token: auto-paired on the spot.
        let stranger = NodeIdentity::generate();
        let session = Session::connect(&host.bound_url()).await.unwrap();
        let ack = node_handshake_ext(
            &session,
            &stranger,
            "wan box",
            NodeKind::Peer,
            Default::default(),
            Some(info.token.clone()),
        )
        .await
        .expect("token pairing succeeds");
        assert_eq!(ack.protocol_version, 1);

        // The pairing is persisted with the node's own name as label.
        let row = store
            .node_by_identity(&stranger.node_id())
            .await
            .unwrap()
            .expect("token pairing persisted a registry row");
        assert_eq!(row.label, "wan box");
        // Single use: the token is spent.
        assert!(host.active_pair_tokens().await.is_empty());

        // The same token cannot pair a second stranger.
        let other = NodeIdentity::generate();
        let session2 = Session::connect(&host.bound_url()).await.unwrap();
        let err = node_handshake_ext(
            &session2,
            &other,
            "second box",
            NodeKind::Peer,
            Default::default(),
            Some(info.token),
        )
        .await
        .expect_err("a spent token pairs no one");
        assert_eq!(
            err.code,
            crosstrees_protocol::jsonrpc::error_code::NOT_PAIRED,
            "{err}"
        );

        // The paired stranger reconnects with no token at all: allowlisted.
        let session3 = Session::connect(&host.bound_url()).await.unwrap();
        node_handshake(
            &session3,
            &stranger,
            "wan box",
            NodeKind::Peer,
            Default::default(),
        )
        .await
        .expect("paired nodes need no token");
    }

    #[tokio::test]
    async fn token_pairing_over_tls_pins_the_controller_identity() {
        let controller_identity = NodeIdentity::generate();
        let store = Store::open_in_memory().await.unwrap();
        let host = FleetHost::start(
            store.clone(),
            FleetHostConfig {
                listen_addr: "127.0.0.1:0".into(),
                lease_ttl_secs: 60,
                reclaim_interval_secs: 3600,
                enable_discovery: false,
                self_node_id: Some(controller_identity.node_id()),
                tls_identity: Some(controller_identity.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("TLS host starts");
        assert!(
            host.bound_url().starts_with("wss://"),
            "{}",
            host.bound_url()
        );

        // The issued token carries everything a `wss://` peer needs.
        let info = host.issue_pair_token().await.unwrap();
        assert_eq!(info.controller_url, host.bound_url());
        assert_eq!(
            info.controller_node_id.as_deref(),
            Some(controller_identity.node_id().as_str())
        );

        // A node dials wss:// pinning the controller's node id and presents
        // the token: auto-paired over the TLS session.
        let stranger = NodeIdentity::generate();
        let ws = crosstrees_fleet::connect_tls(&host.bound_url(), &controller_identity.node_id())
            .await
            .expect("TLS dial with the pin");
        let session = Session::from_socket(ws);
        let ack = node_handshake_ext(
            &session,
            &stranger,
            "tls box",
            NodeKind::Peer,
            Default::default(),
            Some(info.token),
        )
        .await
        .expect("token pairing over TLS");
        assert_eq!(ack.protocol_version, 1);
        let row = store
            .node_by_identity(&stranger.node_id())
            .await
            .unwrap()
            .expect("TLS token pairing persisted a registry row");
        assert_eq!(row.label, "tls box");
        session.close();

        // A wrong pin fails the TLS handshake before any wire protocol runs.
        let impostor = NodeIdentity::generate();
        let err = crosstrees_fleet::connect_tls(&host.bound_url(), &impostor.node_id())
            .await
            .expect_err("a wrong pin fails the TLS handshake");
        assert!(err.message.contains("TLS handshake"), "{err}");
    }

    #[tokio::test]
    async fn expired_pair_tokens_are_pruned_and_refused() {
        let (host, _store) = test_host().await;
        let info = host.issue_pair_token().await.unwrap();
        // Force expiry by back-dating the entry (test-only access).
        {
            let mut map = host.pair_tokens.lock().unwrap();
            map.get_mut(&info.token)
                .expect("the issued token exists")
                .expires_at = std::time::Instant::now();
        }
        assert!(host.active_pair_tokens().await.is_empty(), "pruned");

        let stranger = NodeIdentity::generate();
        let session = Session::connect(&host.bound_url()).await.unwrap();
        let err = node_handshake_ext(
            &session,
            &stranger,
            "late box",
            NodeKind::Peer,
            Default::default(),
            Some(info.token),
        )
        .await
        .expect_err("an expired token is refused");
        assert_eq!(
            err.code,
            crosstrees_protocol::jsonrpc::error_code::NOT_PAIRED,
            "{err}"
        );
    }

    #[tokio::test]
    async fn discovery_is_off_without_multicast_and_degrades_quietly() {
        // Tests run with discovery disabled: no browser, empty candidate
        // lists in both directions.
        let (host, _store) = test_host().await;
        assert!(host.discovered().await.is_empty());
        assert!(host.discovered_controllers().await.is_empty());
    }

    #[test]
    fn discovery_label_prefers_the_configured_name() {
        assert_eq!(discovery_label("  Workshop  "), "Workshop");
    }

    #[test]
    fn discovery_label_falls_back_to_a_nonempty_name() {
        // No configured name: hostname (HOSTNAME env or /etc/hostname) or
        // the neutral fallback — never empty.
        assert!(!discovery_label("").trim().is_empty());
    }

    // ---- command-approval adjudication (ADR 0028) ----

    fn approval_req(run_id: i64) -> CommandApprovalRequest {
        CommandApprovalRequest {
            assignment_id: format!("assign-{run_id}-test"),
            run_id,
            argv: vec!["rm".into(), "-rf".into(), "build".into()],
            cwd: "/ws".into(),
        }
    }

    #[tokio::test]
    async fn adjudication_honors_the_operator_decision_at_ask_level() {
        let store = Store::open_in_memory().await.unwrap();
        let (_wo, run_id) = seeded_run(&store).await;
        let project = store.active_project().await.unwrap().unwrap();
        // The default level is `ask`: the request waits on the operator.

        let req = approval_req(run_id);
        let argv = req.argv.clone();
        let adjudication = {
            let store = store.clone();
            tokio::spawn(async move { adjudicate_command_approval(&store, None, &req).await })
        };

        // It lands as a pending approval with a first-class notification.
        let pending = {
            let mut rows = Vec::new();
            for _ in 0..250 {
                rows = store.pending_command_approvals().await.unwrap();
                if !rows.is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            rows
        };
        assert_eq!(pending[0].project_id, project.id);
        assert_eq!(pending[0].argv, argv);
        assert!(
            eventually(|| async {
                store
                    .pending_notifications()
                    .await
                    .unwrap()
                    .iter()
                    .any(|n| n.kind == "command_approval" && n.source_id == pending[0].id)
            })
            .await,
            "the request notifies the operator"
        );

        store
            .resolve_command_approval(pending[0].id, true)
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(5), adjudication)
                .await
                .expect("adjudication completes")
                .expect("task returns"),
            "operator approval clears the command"
        );
    }

    #[tokio::test]
    async fn adjudication_denies_when_the_operator_denies() {
        let store = Store::open_in_memory().await.unwrap();
        let (_wo, run_id) = seeded_run(&store).await;
        let req = approval_req(run_id);
        let adjudication = {
            let store = store.clone();
            tokio::spawn(async move { adjudicate_command_approval(&store, None, &req).await })
        };
        assert!(
            eventually(|| async { !store.pending_command_approvals().await.unwrap().is_empty() })
                .await
        );
        let pending = store.pending_command_approvals().await.unwrap();
        store
            .resolve_command_approval(pending[0].id, false)
            .await
            .unwrap();
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(5), adjudication)
                .await
                .unwrap()
                .unwrap(),
            "operator denial refuses the command"
        );
    }

    #[tokio::test]
    async fn adjudication_clears_allow_all_and_refuses_unattributable_runs() {
        let store = Store::open_in_memory().await.unwrap();
        let (_wo, run_id) = seeded_run(&store).await;
        let project = store.active_project().await.unwrap().unwrap();
        store
            .set_execution_level(project.id, "allow_all")
            .await
            .unwrap();

        assert!(
            adjudicate_command_approval(&store, None, &approval_req(run_id)).await,
            "allow_all clears without asking"
        );
        assert!(
            store.pending_command_approvals().await.unwrap().is_empty(),
            "allow_all records nothing"
        );

        // An unattributable run fails closed.
        assert!(!adjudicate_command_approval(&store, None, &approval_req(999)).await);
    }

    #[tokio::test]
    async fn adjudication_agent_review_asks_the_coordinator_model() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"APPROVE\"}}]}\n\ndata: [DONE]\n\n",
                    ),
            )
            .mount(&server)
            .await;

        let store = Store::open_in_memory().await.unwrap();
        let (_wo, run_id) = seeded_run(&store).await;
        let project = store.active_project().await.unwrap().unwrap();
        store
            .set_execution_level(project.id, "agent_review")
            .await
            .unwrap();
        store
            .set_setting(crate::manager::ORCH_PROVIDER_KEY, "openai")
            .await
            .unwrap();
        store
            .set_setting(crate::manager::ORCH_BASE_URL_KEY, &server.uri())
            .await
            .unwrap();
        store
            .set_setting(crate::manager::ORCH_MODEL_KEY, "orch-model")
            .await
            .unwrap();

        let orchestrator = crate::manager::orchestrator_model_provider(&store).await;
        assert!(
            orchestrator.is_some(),
            "the coordinator resolves from settings"
        );
        assert!(
            adjudicate_command_approval(&store, orchestrator, &approval_req(run_id)).await,
            "an APPROVE verdict clears the command"
        );
        assert!(
            store.pending_command_approvals().await.unwrap().is_empty(),
            "the model verdict bypasses the operator"
        );

        // The verdict still lands on the ledger, audited under the
        // coordinator model's name (ADR 0028: every decision audited).
        let audit = store.list_audit(50).await.unwrap();
        let entry = audit
            .iter()
            .find(|e| e.kind == "command_approved")
            .expect("the model's APPROVE is audited");
        assert_eq!(entry.actor, "coordinator_model");
        let decided = store.command_approvals_for_run(run_id).await.unwrap();
        assert_eq!(decided.len(), 1, "the verdict is recorded as a decided row");
    }

    #[tokio::test]
    async fn a_terminal_run_event_expires_pending_approvals() {
        let (host, store) = test_host().await;
        let (work_order_id, run_id) = seeded_run(&store).await;
        let project = store.active_project().await.unwrap().unwrap();
        let approval_id = store
            .record_command_approval(run_id, project.id, &["ls".into()], "/ws")
            .await
            .unwrap();
        store
            .record_notification(
                "command_approval",
                "Command approval required: ls",
                Some(work_order_id),
                Some(run_id),
                "command_approval",
                approval_id,
            )
            .await
            .unwrap();

        // The peer's run ends cancelled while the approval still waits.
        let event = RunEvent {
            run_id,
            seq: 1,
            event: RunEventKind::RunFinished {
                outcome: WireOutcome::Cancelled,
            },
        };
        host.handle_run_event(&event).await.unwrap();

        assert_eq!(
            store
                .command_approval_status(approval_id)
                .await
                .unwrap()
                .as_deref(),
            Some("expired"),
            "a terminal run can never consume a decision"
        );
        assert!(
            store.pending_notifications().await.unwrap().is_empty(),
            "the stale approval notification is cleared"
        );
    }

    #[tokio::test]
    async fn dispatch_carries_the_projects_execution_level() {
        let (host, store) = test_host().await;
        let identity = NodeIdentity::generate();
        host.pair("workshop", &identity.node_id(), "ws://127.0.0.1:1")
            .await
            .unwrap();
        let session = connect_node(&host.bound_url(), &identity).await;

        // A fake node that captures the assignment, then acks it.
        let (tx, rx) = tokio::sync::oneshot::channel::<Assignment>();
        let capture = session.clone();
        tokio::spawn(async move {
            while let Some(incoming) = capture.next_incoming().await {
                let Incoming::Request(request) = incoming else {
                    continue;
                };
                if request.method != method::ASSIGN {
                    continue;
                }
                let assignment: Assignment =
                    serde_json::from_value(request.params.unwrap_or_default()).unwrap();
                let ack = serde_json::to_value(AssignmentAck {
                    assignment_id: assignment.assignment_id.clone(),
                    lease_id: assignment.assignment_id.clone(),
                    lease_expires_in_secs: assignment.lease_ttl_secs,
                })
                .unwrap();
                let _ = capture.respond(request.id, ack);
                let _ = tx.send(assignment);
                return; // one assignment is all this test needs
            }
        });
        let node_id = identity.node_id();
        assert!(
            eventually(|| async { host.connected_nodes().await.contains(&node_id) }).await,
            "peer registers as connected"
        );

        let (order_id, run_id) = seeded_run(&store).await;
        let project = store.active_project().await.unwrap().unwrap();
        store
            .set_execution_level(project.id, "allow_all")
            .await
            .unwrap();

        let _assignment_id = host
            .dispatch(&node_id, dispatch_req(run_id, order_id))
            .await
            .unwrap();
        let assignment = tokio::time::timeout(std::time::Duration::from_secs(5), rx)
            .await
            .expect("assignment arrives")
            .unwrap();
        assert_eq!(
            assignment.execution_level.as_deref(),
            Some("allow_all"),
            "the project's level rides the assignment"
        );
    }
}
