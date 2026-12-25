//! Managed child processes: spawn, health watchdog, restart, clean shutdown.
//!
//! The pattern borrowed from Unsloth Studio's Python-backend supervision,
//! re-implemented natively (ARCHITECTURE §3): a supervised process is spawned
//! as a managed child, probed periodically, and restarted when it dies or
//! fails its health check — with bounded retries and a clean shutdown path.

use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};

/// What "healthy" means for a supervised process.
#[derive(Debug, Clone)]
pub enum HealthCheck {
    /// HTTP GET the URL; any 2xx/3xx response is healthy.
    HttpUrl(String),
    /// A TCP connect to `127.0.0.1:port` must succeed.
    TcpPort(u16),
    /// No probe: the process counts as healthy while it is alive.
    None,
}

/// Configuration for one supervised process.
#[derive(Debug, Clone)]
pub struct ProcessSpec {
    /// Stable identifier used in events.
    pub id: String,
    /// Program to spawn.
    pub program: String,
    /// Arguments.
    pub args: Vec<String>,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
    /// Health probe definition.
    pub health: HealthCheck,
    /// How often to probe (default 5s when unset).
    pub probe_interval: Option<Duration>,
    /// Maximum restarts before giving up (`None` = unlimited).
    pub max_restarts: Option<u32>,
}

/// Lifecycle state of a supervised process.
#[derive(Debug, Clone, PartialEq)]
pub enum ProcessState {
    /// Spawned or restarting; health has not been confirmed yet.
    Starting,
    /// Health checks are passing.
    Running,
    /// The process died or went unhealthy; a restart is beginning.
    Restarting {
        /// 1-based attempt number.
        attempt: u32,
    },
    /// Clean shutdown completed.
    Stopped,
    /// Restart budget exhausted or restart failed; the supervisor gave up.
    Failed {
        /// Why it was abandoned.
        reason: String,
    },
}

/// A lifecycle transition of a supervised process.
#[derive(Debug, Clone)]
pub struct SupervisionEvent {
    /// Which process.
    pub id: String,
    /// The new state.
    pub state: ProcessState,
    /// Human-readable detail (exit status, probe failures, …).
    pub detail: String,
}

/// Handle to a supervised process: current state plus clean shutdown.
#[derive(Clone)]
pub struct ManagedHandle {
    id: String,
    state_rx: watch::Receiver<ProcessState>,
    shutdown_tx: Option<mpsc::Sender<()>>,
}

impl ManagedHandle {
    /// Current known state.
    pub fn state(&self) -> ProcessState {
        self.state_rx.borrow().clone()
    }

    /// Wait until the state satisfies `pred`, or time out.
    pub async fn wait_state(
        &self,
        timeout: Duration,
        pred: impl Fn(&ProcessState) -> bool,
    ) -> Option<ProcessState> {
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let mut rx = self.state_rx.clone();
        loop {
            if pred(&rx.borrow().clone()) {
                return Some(rx.borrow().clone());
            }
            tokio::select! {
                changed = rx.changed() => {
                    if changed.is_err() {
                        return Some(rx.borrow().clone());
                    }
                }
                _ = &mut deadline => return None,
            }
        }
    }

    /// This process's id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Ask the supervisor to stop the process cleanly and return when the
    /// state has settled. Idempotent; times out after 10s.
    pub async fn shutdown(&self) {
        if let Some(tx) = &self.shutdown_tx {
            let _ = tx.send(()).await;
        }
        self.wait_state(Duration::from_secs(10), |s| {
            matches!(s, ProcessState::Stopped | ProcessState::Failed { .. })
        })
        .await;
    }
}

/// Supervises managed child processes.
pub struct Supervisor {
    events_tx: mpsc::UnboundedSender<SupervisionEvent>,
}

impl Supervisor {
    /// A fresh supervisor. Returns the supervisor and the event stream.
    pub fn new() -> (Self, mpsc::UnboundedReceiver<SupervisionEvent>) {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        (Self { events_tx }, events_rx)
    }

    /// Spawn and supervise `spec`. The handle tracks state; the process is
    /// re-spawned automatically per the spec's restart policy.
    pub fn start(&self, spec: ProcessSpec) -> ManagedHandle {
        let (state_tx, state_rx) = watch::channel(ProcessState::Starting);
        let (shutdown_tx, mut shutdown_rx) = mpsc::channel::<()>(1);
        let events_tx = self.events_tx.clone();
        let id = spec.id.clone();
        let id_for_task = id.clone();

        tokio::spawn(async move {
            if let Err(reason) = supervise_loop(spec, &events_tx, &state_tx, &mut shutdown_rx).await
            {
                let _ = events_tx.send(SupervisionEvent {
                    id: id_for_task.clone(),
                    state: ProcessState::Failed {
                        reason: reason.clone(),
                    },
                    detail: reason.clone(),
                });
                let _ = state_tx.send(ProcessState::Failed { reason });
            }
        });

        ManagedHandle {
            id,
            state_rx,
            shutdown_tx: Some(shutdown_tx),
        }
    }
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new().0
    }
}

/// The supervision loop for one process: spawn → probe → restart → stop.
/// Returns Err with the give-up reason (the caller emits `Failed`).
async fn supervise_loop(
    spec: ProcessSpec,
    events_tx: &mpsc::UnboundedSender<SupervisionEvent>,
    state_tx: &watch::Sender<ProcessState>,
    shutdown_rx: &mut mpsc::Receiver<()>,
) -> Result<(), String> {
    let interval = spec.probe_interval.unwrap_or(Duration::from_secs(5));
    let mut restarts: u32 = 0;
    let mut child: Child = spawn_child(&spec)?;

    loop {
        let outcome = watch_cycle(
            &spec,
            interval,
            &mut child,
            events_tx,
            state_tx,
            shutdown_rx,
        )
        .await;

        match outcome {
            CycleOutcome::Shutdown => {
                kill_and_reap(&mut child).await;
                let _ = events_tx.send(SupervisionEvent {
                    id: spec.id.clone(),
                    state: ProcessState::Stopped,
                    detail: "clean shutdown".into(),
                });
                let _ = state_tx.send(ProcessState::Stopped);
                return Ok(());
            }
            CycleOutcome::Ended(detail) => {
                kill_and_reap(&mut child).await;
                if let Some(max) = spec.max_restarts {
                    if restarts >= max {
                        return Err(format!(
                            "restart budget exhausted ({max} restarts): {detail}"
                        ));
                    }
                }
                restarts += 1;
                let state = ProcessState::Restarting { attempt: restarts };
                let _ = events_tx.send(SupervisionEvent {
                    id: spec.id.clone(),
                    state: state.clone(),
                    detail: detail.clone(),
                });
                let _ = state_tx.send(state);
                child = spawn_child(&spec)?;
            }
        }
    }
}

/// What ended one supervise cycle.
enum CycleOutcome {
    /// A clean shutdown was requested.
    Shutdown,
    /// The process died or went unhealthy; detail explains why.
    Ended(String),
}

/// Watch one child until it exits, fails its health probe, or shutdown is
/// requested. Emits `Running` when the first probe passes.
async fn watch_cycle(
    spec: &ProcessSpec,
    interval: Duration,
    child: &mut Child,
    events_tx: &mpsc::UnboundedSender<SupervisionEvent>,
    state_tx: &watch::Sender<ProcessState>,
    shutdown_rx: &mut mpsc::Receiver<()>,
) -> CycleOutcome {
    let exited = child.wait();
    tokio::pin!(exited);
    let mut tick = tokio::time::interval(interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.reset(); // probe immediately once per cycle

    loop {
        tokio::select! {
            biased;
            _ = shutdown_rx.recv() => return CycleOutcome::Shutdown,
            status = &mut exited => {
                return CycleOutcome::Ended(describe_exit(status.ok()));
            }
            _ = tick.tick() => {
                match probe_health(spec).await {
                    Ok(()) => {
                        if !matches!(state_tx.borrow().clone(), ProcessState::Running) {
                            let _ = events_tx.send(SupervisionEvent {
                                id: spec.id.clone(),
                                state: ProcessState::Running,
                                detail: "health checks passing".into(),
                            });
                            let _ = state_tx.send(ProcessState::Running);
                        }
                    }
                    Err(reason) => {
                        return CycleOutcome::Ended(format!("health check failed: {reason}"));
                    }
                }
            }
        }
    }
}

fn describe_exit(status: Option<std::process::ExitStatus>) -> String {
    match status {
        Some(s) => match s.code() {
            Some(code) => format!("process exited with code {code}"),
            None => "process terminated by signal".to_string(),
        },
        None => "failed to wait on process".to_string(),
    }
}

fn spawn_child(spec: &ProcessSpec) -> Result<Child, String> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.spawn()
        .map_err(|e| format!("spawn {}: {e}", spec.program))
}

/// Probe the process health. Err = unhealthy, with a reason.
async fn probe_health(spec: &ProcessSpec) -> Result<(), String> {
    match &spec.health {
        HealthCheck::None => Ok(()),
        HealthCheck::HttpUrl(url) => {
            crate::tls::ensure_ring_provider();
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(2))
                .build()
                .map_err(|e| e.to_string())?;
            match client.get(url).send().await {
                Ok(resp) if resp.status().is_success() || resp.status().is_redirection() => Ok(()),
                Ok(resp) => Err(format!("health HTTP {}", resp.status())),
                Err(e) => Err(format!("health probe failed: {e}")),
            }
        }
        HealthCheck::TcpPort(port) => {
            match tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect(("127.0.0.1", *port)),
            )
            .await
            {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(e)) => Err(format!("health TCP {port}: {e}")),
                Err(_) => Err(format!("health TCP {port}: timeout")),
            }
        }
    }
}

/// Terminate a child and reap it. tokio exposes kill (SIGKILL on unix);
/// SIGTERM escalation lands with the fleet work.
async fn kill_and_reap(child: &mut Child) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Find a port nobody is listening on (bind, then drop the listener).
    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    fn spec(id: &str, program: &str, args: &[&str], health: HealthCheck) -> ProcessSpec {
        ProcessSpec {
            id: id.into(),
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            env: vec![],
            health,
            probe_interval: Some(Duration::from_millis(50)),
            max_restarts: Some(0),
        }
    }

    /// Wait for an event whose state satisfies `pred`.
    async fn await_event(
        events: &mut mpsc::UnboundedReceiver<SupervisionEvent>,
        timeout: Duration,
        pred: impl Fn(&ProcessState) -> bool,
    ) -> SupervisionEvent {
        tokio::time::timeout(timeout, async move {
            while let Some(ev) = events.recv().await {
                if pred(&ev.state) {
                    return ev;
                }
            }
            panic!("event stream closed");
        })
        .await
        .expect("event within timeout")
    }

    #[tokio::test]
    async fn spawn_reaches_running_and_shuts_down_cleanly() {
        let (sup, mut events) = Supervisor::new();
        let handle = sup.start(spec("sleeper", "sleep", &["30"], HealthCheck::None));

        let ev = await_event(&mut events, Duration::from_secs(2), |s| {
            matches!(s, ProcessState::Running)
        })
        .await;
        assert_eq!(ev.id, "sleeper");

        handle.shutdown().await;
        assert_eq!(handle.state(), ProcessState::Stopped);
    }

    #[tokio::test]
    async fn dying_process_exhausts_restart_budget() {
        let (sup, mut events) = Supervisor::new();
        let mut s = spec("flaky", "sh", &["-c", "exit 3"], HealthCheck::None);
        s.max_restarts = Some(1);
        let handle = sup.start(s);

        let ev = await_event(&mut events, Duration::from_secs(5), |s| {
            matches!(s, ProcessState::Failed { .. })
        })
        .await;
        match ev.state {
            ProcessState::Failed { reason } => assert!(reason.contains("code 3"), "{reason}"),
            other => panic!("unexpected: {other:?}"),
        }
        assert!(matches!(handle.state(), ProcessState::Failed { .. }));
    }

    #[tokio::test]
    async fn failing_health_probe_triggers_restart_then_gives_up() {
        let (sup, mut events) = Supervisor::new();
        // Nothing listens on this port, so every probe fails; the process
        // itself would live forever, proving the watchdog (not process exit)
        // drove the restarts.
        let mut s = spec("sick", "sleep", &["60"], HealthCheck::TcpPort(free_port()));
        s.max_restarts = Some(1);
        let _handle = sup.start(s);

        let restarting = await_event(&mut events, Duration::from_secs(5), |s| {
            matches!(s, ProcessState::Restarting { attempt: 1 })
        })
        .await;
        assert!(
            restarting.detail.contains("health check failed"),
            "{}",
            restarting.detail
        );

        let failed = await_event(&mut events, Duration::from_secs(5), |s| {
            matches!(s, ProcessState::Failed { .. })
        })
        .await;
        assert!(
            matches!(failed.state, ProcessState::Failed { ref reason } if reason.contains("budget")),
            "{failed:?}"
        );
    }

    #[tokio::test]
    async fn shutdown_after_reach_running_is_idempotent() {
        let (sup, _events) = Supervisor::new();
        let handle = sup.start(spec("s2", "sleep", &["30"], HealthCheck::None));
        handle
            .wait_state(Duration::from_secs(2), |s| {
                matches!(s, ProcessState::Running)
            })
            .await
            .expect("running");
        handle.shutdown().await;
        handle.shutdown().await; // idempotent
        assert_eq!(handle.state(), ProcessState::Stopped);
    }
}
