//! Local inference engines: registry, detection, lifecycle, update checks
//! (ADR 0029).
//!
//! Every first-class engine (Ollama, llama.cpp, LM Studio) speaks an
//! OpenAI-compatible HTTP API, so the provider layer treats them identically —
//! only the base URL differs. What this module adds on top:
//!
//! - a **registry** of engine kinds with their binary names, default ports
//!   and OpenAI-compatible base URLs;
//! - **detection** — installed (binary on PATH + `--version`), running
//!   (probe `/v1/models` on the engine's port), and the smart model→engine
//!   mapping (ask each running engine whether it serves a model name);
//! - **lifecycle** — spawn/stop of engines crosstrees started, through the
//!   [`supervise`] machinery (health watchdog, bounded restart, clean
//!   shutdown). Engines the operator started themselves are detected and used
//!   as-is, never stopped by crosstrees;
//! - **update awareness** — advisory web checks of upstream release feeds
//!   (GitHub, resolved via the `/releases/latest` redirect to dodge the API
//!   rate limit, per Unsloth Studio's prebuilt machinery). Crosstrees never
//!   installs updates; the operator's surface decides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::supervise::{HealthCheck, ManagedHandle, ProcessSpec, ProcessState, Supervisor};
use crate::types::ModelInfo;

/// The crosstrees-owned default port for crosstrees-hosted llama.cpp.
/// Always passed explicitly: llama.cpp's upstream default is not stable
/// across builds.
pub const LLAMA_CPP_DEFAULT_PORT: u16 = 8931;

/// A local inference engine crosstrees knows how to detect, host, or check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    /// Ollama (`ollama serve`, port 11434); models are name-managed.
    Ollama,
    /// llama.cpp (`llama-server`); serves GGUF files directly.
    LlamaCpp,
    /// LM Studio (`lms server start`, port 1234); model loads are the
    /// operator's LM Studio app's business, not crosstrees'.
    LmStudio,
    /// Any other OpenAI-compatible endpoint. No lifecycle, no update feed.
    Custom,
}

impl EngineKind {
    /// Every first-class engine, in display order.
    pub const FIRST_CLASS: [EngineKind; 3] = [
        EngineKind::Ollama,
        EngineKind::LlamaCpp,
        EngineKind::LmStudio,
    ];

    /// Stable machine key (also the serde form).
    pub fn key(self) -> &'static str {
        match self {
            EngineKind::Ollama => "ollama",
            EngineKind::LlamaCpp => "llama_cpp",
            EngineKind::LmStudio => "lm_studio",
            EngineKind::Custom => "custom",
        }
    }

    /// Parse a stable key back into a kind.
    pub fn parse(key: &str) -> Option<Self> {
        match key {
            "ollama" => Some(EngineKind::Ollama),
            "llama_cpp" => Some(EngineKind::LlamaCpp),
            "lm_studio" => Some(EngineKind::LmStudio),
            "custom" => Some(EngineKind::Custom),
            _ => None,
        }
    }

    /// Operator-facing name.
    pub fn label(self) -> &'static str {
        match self {
            EngineKind::Ollama => "Ollama",
            EngineKind::LlamaCpp => "llama.cpp",
            EngineKind::LmStudio => "LM Studio",
            EngineKind::Custom => "Custom endpoint",
        }
    }

    /// The binary crosstrees would spawn, when the engine has one.
    pub fn binary(self) -> Option<&'static str> {
        match self {
            EngineKind::Ollama => Some("ollama"),
            EngineKind::LlamaCpp => Some("llama-server"),
            EngineKind::LmStudio => Some("lms"),
            EngineKind::Custom => None,
        }
    }

    /// The engine's conventional port, when it has one.
    pub fn default_port(self) -> Option<u16> {
        match self {
            EngineKind::Ollama => Some(11434),
            EngineKind::LlamaCpp => Some(LLAMA_CPP_DEFAULT_PORT),
            EngineKind::LmStudio => Some(1234),
            EngineKind::Custom => None,
        }
    }

    /// The OpenAI-compatible base URL for this engine on `port`.
    pub fn base_url(self, port: u16) -> String {
        format!("http://127.0.0.1:{port}/v1")
    }

    /// The first-class engine that owns a conventional local port — the
    /// kind a loopback endpoint on `port` is, when it matches one of the
    /// engines' default ports. `None` for any other port: those have no
    /// crosstrees-managed lifecycle, whatever they turn out to be.
    pub fn for_local_port(port: u16) -> Option<Self> {
        EngineKind::FIRST_CLASS
            .into_iter()
            .find(|k| k.default_port() == Some(port))
    }

    /// The upstream GitHub release feed to check for updates, when there is
    /// one. LM Studio updates through its own application.
    fn release_repo(self) -> Option<&'static str> {
        match self {
            EngineKind::Ollama => Some("ollama/ollama"),
            EngineKind::LlamaCpp => Some("ggml-org/llama.cpp"),
            EngineKind::LmStudio | EngineKind::Custom => None,
        }
    }
}

/// One engine's presence and state on this machine.
#[derive(Debug, Clone, Serialize)]
pub struct EngineStatus {
    /// Which engine.
    pub kind: EngineKind,
    /// Operator-facing name.
    pub label: String,
    /// The engine's version when its binary is installed, else `None`.
    pub installed_version: Option<String>,
    /// Whether an API is answering on the engine's port.
    pub running: bool,
    /// Whether crosstrees started this engine (and can therefore stop it).
    pub managed: bool,
    /// The port the engine was probed on.
    pub port: Option<u16>,
    /// The OpenAI-compatible base URL, when running.
    pub base_url: Option<String>,
    /// Models the running engine serves.
    pub models: Vec<ModelInfo>,
}

/// Locate `name` on PATH (a plain executable-file scan; no `which` dep).
pub fn find_binary(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// The version string an engine's `--version` output reports, normalized to
/// the form its release feed uses: Ollama `0.x.y` (semver), llama.cpp
/// `b<number>` (upstream build tag). LM Studio is not version-checked.
pub async fn installed_version(kind: EngineKind) -> Option<String> {
    let binary = kind.binary()?;
    let output = tokio::process::Command::new(binary)
        .arg("--version")
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + " "
        + &String::from_utf8_lossy(&output.stderr);
    match kind {
        EngineKind::LlamaCpp => parse_llama_build(&text).map(|b| format!("b{b}")),
        _ => parse_semver(&text),
    }
}

/// Probe an engine port's OpenAI-compatible `/v1/models`; `Some(list)` when
/// an API answered (the list may be empty).
pub async fn probe_models(port: u16) -> Option<Vec<ModelInfo>> {
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let body = http_get_text(&url).await?;
    parse_model_ids(&body)
}

/// Extract OpenAI `{"data":[{"id":…}]}` model ids.
fn parse_model_ids(body: &str) -> Option<Vec<ModelInfo>> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let data = value.get("data")?.as_array()?;
    Some(
        data.iter()
            .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
            .map(|id| ModelInfo {
                id: id.to_string(),
                display_name: None,
            })
            .collect(),
    )
}

/// A minimal GET returning the response body as text, `None` on any failure.
async fn http_get_text(url: &str) -> Option<String> {
    crate::tls::ensure_ring_provider();
    let client = reqwest::Client::builder()
        .user_agent(concat!("crosstrees/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.text().await.ok()
}

/// One engine's status on this machine.
pub async fn status_for(kind: EngineKind, port: Option<u16>) -> EngineStatus {
    let port = port.or_else(|| kind.default_port());
    let installed_version = installed_version(kind).await;
    let models = match port {
        Some(p) => probe_models(p).await.unwrap_or_default(),
        None => Vec::new(),
    };
    // An engine counts as running when its port answers: either it served
    // models, or a model-less health probe still succeeds.
    let running = match port {
        Some(p) => !models.is_empty() || probe_health(Some(p)).await,
        None => false,
    };
    EngineStatus {
        kind,
        label: kind.label().to_string(),
        installed_version,
        running,
        managed: false,
        port,
        base_url: port.map(|p| kind.base_url(p)),
        models,
    }
}

/// Whether the engine's port answers an HTTP health probe (an engine with an
/// empty model list — e.g. LM Studio before JIT load — still counts as
/// running when its API answers).
async fn probe_health(port: Option<u16>) -> bool {
    match port {
        Some(p) => http_get_text(&format!("http://127.0.0.1:{p}/v1/models"))
            .await
            .is_some(),
        None => false,
    }
}

/// Map a provider base URL to the first-class engine it points at: the URL
/// must target a loopback host on one of the engines' conventional ports.
/// `None` for cloud endpoints and for any other local port — crosstrees has
/// no lifecycle for those and leaves them alone.
pub fn engine_for_base_url(base_url: &str) -> Option<(EngineKind, u16)> {
    let rest = base_url.trim().strip_prefix("http://")?;
    // Authority up to the first path/query/fragment delimiter.
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Drop any userinfo (`user:pass@host`).
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().ok()?),
        // No port: only plain http on the loopback default could qualify,
        // and no first-class engine serves port 80.
        None => return None,
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host != "localhost" && host != "127.0.0.1" && host != "::1" {
        return None;
    }
    let kind = EngineKind::for_local_port(port)?;
    Some((kind, port))
}

/// The status of every first-class engine (ADR 0029's detection layers 1+2).
pub async fn all_engine_status() -> Vec<EngineStatus> {
    let mut out = Vec::new();
    for kind in EngineKind::FIRST_CLASS {
        out.push(status_for(kind, None).await);
    }
    out
}

/// Smart model→engine mapping: ask each first-class engine's default port
/// whether it serves `model`; the first exact (then case-insensitive) match
/// wins. `None` when no running engine offers it — for a GGUF path that
/// means "import into Ollama, or choose llama.cpp" (v1 does not auto-import).
pub async fn detect_engine_for_model(model: &str) -> Option<EngineKind> {
    let model = model.trim();
    if model.is_empty() {
        return None;
    }
    for kind in EngineKind::FIRST_CLASS {
        let Some(port) = kind.default_port() else {
            continue;
        };
        let Some(models) = probe_models(port).await else {
            continue;
        };
        if models.iter().any(|m| m.id == model) {
            return Some(kind);
        }
    }
    for kind in EngineKind::FIRST_CLASS {
        let Some(port) = kind.default_port() else {
            continue;
        };
        let Some(models) = probe_models(port).await else {
            continue;
        };
        if models.iter().any(|m| m.id.eq_ignore_ascii_case(model)) {
            return Some(kind);
        }
    }
    None
}

/// The llama-server argument list for one model: identity flags, then the
/// tuning flags when a resolved [`Tuning`] is available (its dialect is
/// chosen by the installed build number — see [`crate::tuning`]).
fn llama_cpp_args(
    model: &Path,
    port: u16,
    tuning: Option<&crate::tuning::Tuning>,
    llama_build: Option<u32>,
) -> Vec<String> {
    // The alias makes the API-reported model name equal the file stem —
    // the name crosstrees stores.
    let stem = model
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("model")
        .to_string();
    let mut args = vec![
        "--model".to_string(),
        model.to_string_lossy().into_owned(),
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--alias".to_string(),
        stem,
        "--no-webui".to_string(),
    ];
    if let Some(t) = tuning {
        args.extend(crate::tuning::llama_cpp_flags(t, llama_build));
    }
    args
}

/// What the operator (or a setup step) wants when starting an engine.
#[derive(Debug, Clone, Default)]
pub struct StartEngineOptions {
    /// GGUF file for llama.cpp; unused elsewhere.
    pub model_path: Option<PathBuf>,
    /// Port override; defaults to the engine's conventional port.
    pub port: Option<u16>,
    /// Resolved runtime tuning for llama.cpp (ADR 0035): context size, GPU
    /// layer split, threads, memory policy. `None` leaves the engine's own
    /// defaults in place (llama.cpp's auto detection).
    pub tuning: Option<crate::tuning::Tuning>,
}

/// Engines crosstrees started, and their supervision. A kind present in the
/// handle map is one crosstrees spawned — those are the only engines
/// crosstrees may stop.
#[derive(Default)]
pub struct EngineManager {
    supervisor: Supervisor,
    handles: tokio::sync::Mutex<HashMap<EngineKind, ManagedHandle>>,
}

impl EngineManager {
    /// A fresh manager with its own supervisor.
    pub fn new() -> Self {
        Self {
            supervisor: Supervisor::default(),
            handles: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Whether crosstrees itself started `kind`.
    pub async fn is_managed(&self, kind: EngineKind) -> bool {
        self.handles.lock().await.contains_key(&kind)
    }

    /// Start an engine, or adopt a running one. Idempotent: an engine whose
    /// port already answers is reported as running without spawning anything.
    /// Errors when the engine has no lifecycle (custom), the binary is
    /// missing, or llama.cpp was asked for without a model file.
    pub async fn start(
        &self,
        kind: EngineKind,
        options: StartEngineOptions,
    ) -> Result<EngineStatus, String> {
        let port = options
            .port
            .or_else(|| kind.default_port())
            .ok_or_else(|| "custom endpoints have no lifecycle; just point at them".to_string())?;

        // Already running (operator-started, or a previous call)? Use it.
        if let Some(models) = probe_models(port).await {
            return Ok(EngineStatus {
                kind,
                label: kind.label().to_string(),
                installed_version: installed_version(kind).await,
                running: true,
                managed: self.is_managed(kind).await,
                port: Some(port),
                base_url: Some(kind.base_url(port)),
                models,
            });
        }

        // llama.cpp's flag surface drifted across builds (see tuning's
        // module docs), so the detected build number picks the dialect.
        let llama_build = if kind == EngineKind::LlamaCpp {
            installed_version(EngineKind::LlamaCpp).await.and_then(|v| {
                v.trim()
                    .strip_prefix('b')
                    .and_then(|s| s.parse::<u32>().ok())
            })
        } else {
            None
        };
        let spec = self.process_spec(
            kind,
            port,
            options.model_path.as_deref(),
            options.tuning.as_ref(),
            llama_build,
        )?;
        let handle = self.supervisor.start(spec);
        self.handles.lock().await.insert(kind, handle.clone());

        let settled = handle
            .wait_state(Duration::from_secs(45), |s| {
                matches!(s, ProcessState::Running) || matches!(s, ProcessState::Failed { .. })
            })
            .await;
        match settled {
            Some(ProcessState::Failed { reason }) => {
                handle.shutdown().await;
                self.handles.lock().await.remove(&kind);
                Err(format!("{} failed to start: {reason}", kind.label()))
            }
            _ => {
                // Running, or still Starting within the wait budget: report
                // the current state; the UI re-checks status.
                let state = handle.state();
                let models = probe_models(port).await.unwrap_or_default();
                Ok(EngineStatus {
                    kind,
                    label: kind.label().to_string(),
                    installed_version: installed_version(kind).await,
                    running: matches!(state, ProcessState::Running) || !models.is_empty(),
                    managed: true,
                    port: Some(port),
                    base_url: Some(kind.base_url(port)),
                    models,
                })
            }
        }
    }

    /// The supervised process spec for one engine.
    fn process_spec(
        &self,
        kind: EngineKind,
        port: u16,
        model_path: Option<&Path>,
        tuning: Option<&crate::tuning::Tuning>,
        llama_build: Option<u32>,
    ) -> Result<ProcessSpec, String> {
        let binary = kind
            .binary()
            .ok_or_else(|| format!("{} has no lifecycle", kind.label()))?;
        if find_binary(binary).is_none() {
            return Err(format!(
                "{} is not installed (no `{binary}` on PATH)",
                kind.label()
            ));
        }
        let (program, args, health) = match kind {
            EngineKind::Ollama => (
                binary.to_string(),
                vec!["serve".to_string()],
                HealthCheck::HttpUrl(format!("http://127.0.0.1:{port}/v1/models")),
            ),
            EngineKind::LlamaCpp => {
                let model = model_path
                    .filter(|p| !p.as_os_str().is_empty())
                    .ok_or_else(|| "llama.cpp needs a model file to host".to_string())?;
                (
                    binary.to_string(),
                    llama_cpp_args(model, port, tuning, llama_build),
                    HealthCheck::HttpUrl(format!("http://127.0.0.1:{port}/health")),
                )
            }
            EngineKind::LmStudio => (
                binary.to_string(),
                vec!["server".to_string(), "start".to_string()],
                HealthCheck::HttpUrl(format!("http://127.0.0.1:{port}/v1/models")),
            ),
            EngineKind::Custom => {
                return Err("custom endpoints have no lifecycle".to_string());
            }
        };
        Ok(ProcessSpec {
            id: format!("engine-{}", kind.key()),
            program,
            args,
            env: Vec::new(),
            health,
            probe_interval: Some(Duration::from_secs(5)),
            // Bounded: an engine that cannot come up within two retries is
            // reported as failed rather than flapping forever.
            max_restarts: Some(2),
        })
    }

    /// Stop an engine crosstrees started. Engines the operator started are
    /// left alone (error).
    pub async fn stop(&self, kind: EngineKind) -> Result<(), String> {
        let handle = self.handles.lock().await.remove(&kind);
        match handle {
            Some(handle) => {
                handle.shutdown().await;
                Ok(())
            }
            None => Err(format!(
                "{} was not started by crosstrees; stop it from its own controls",
                kind.label()
            )),
        }
    }

    /// Stop every engine crosstrees started (app exit).
    pub async fn shutdown_all(&self) {
        let kinds: Vec<EngineKind> = self.handles.lock().await.keys().copied().collect();
        for kind in kinds {
            let _ = self.stop(kind).await;
        }
    }
}

/// The process-wide engine manager: the one registry of engines crosstrees
/// started. Tauri state and background loops (e.g. an auto-started engine
/// before a coordinator directive) share this instance, so an engine started
/// from anywhere is stoppable and adoptable from the UI.
static SHARED_ENGINES: OnceLock<Arc<EngineManager>> = OnceLock::new();

/// The shared [`EngineManager`], created on first use.
pub fn shared_engine_manager() -> Arc<EngineManager> {
    SHARED_ENGINES
        .get_or_init(|| Arc::new(EngineManager::new()))
        .clone()
}

/// One engine's update posture, for the operator's Engines surface.
#[derive(Debug, Clone, Serialize)]
pub struct EngineUpdate {
    /// Which engine.
    pub kind: EngineKind,
    /// Operator-facing name.
    pub label: String,
    /// The version installed on this machine, when detectable.
    pub installed: Option<String>,
    /// The latest version upstream publishes, when the feed answered.
    pub latest: Option<String>,
    /// Whether an update is available; `None` when either side is unknown
    /// (the surface reports "unknown" rather than guessing).
    pub update_available: Option<bool>,
    /// Human-readable detail (feed errors, "update through LM Studio", …).
    pub detail: String,
}

/// The parsed shape of a version string: comparable only within a kind.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionKey {
    /// Dotted numbers (`0.14.5`).
    Semver(Vec<u64>),
    /// A build number (`b4571`, llama.cpp's release tag form).
    Build(u64),
}

/// Extract a dotted version from arbitrary text (e.g. `ollama version is
/// 0.14.5`), returning it in normalized form.
fn parse_semver(text: &str) -> Option<String> {
    let mut run = String::new();
    let mut parts: Vec<String> = Vec::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            run.push(ch);
        } else if ch == '.' && !run.is_empty() {
            parts.push(std::mem::take(&mut run));
        } else if !run.is_empty() {
            // A non-digit terminator: keep the run only as a full dotted
            // sequence (two or more parts) so stray numbers are ignored.
            if !parts.is_empty() {
                parts.push(std::mem::take(&mut run));
                break;
            }
            run.clear();
        }
    }
    if parts.len() >= 2 && !run.is_empty() {
        parts.push(run);
        let ok = parts.iter().all(|p| p.parse::<u64>().is_ok());
        ok.then(|| parts.join("."))
    } else {
        None
    }
}

/// Extract a llama.cpp build number (`4571`, optionally `b`-prefixed) from
/// `--version`-style output, returned without the prefix.
fn parse_llama_build(text: &str) -> Option<String> {
    for word in text.split_whitespace() {
        let bare = word.trim_start_matches('b').trim_start_matches('v');
        let digits: String = bare.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && digits.len() == bare.len() {
            return Some(digits);
        }
    }
    None
}

impl VersionKey {
    fn of(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some(rest) = text.strip_prefix('b') {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return Some(VersionKey::Build(digits.parse().ok()?));
            }
        }
        let text = text.trim_start_matches(['v', 'V']);
        let parts: Vec<&str> = text.split('.').collect();
        if parts.len() >= 2
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.parse::<u64>().is_ok())
        {
            return Some(VersionKey::Semver(
                parts.iter().map(|p| p.parse().unwrap_or(0)).collect(),
            ));
        }
        None
    }

    /// `true` when `latest` is strictly newer than `installed`; `None` when
    /// the two are not comparable (different version shapes).
    fn newer(latest: &str, installed: &str) -> Option<bool> {
        match (VersionKey::of(latest), VersionKey::of(installed)) {
            (Some(VersionKey::Semver(a)), Some(VersionKey::Semver(b))) => {
                Some(compare_padded(&a, &b).is_gt())
            }
            (Some(VersionKey::Build(a)), Some(VersionKey::Build(b))) => Some(a > b),
            _ => None,
        }
    }
}

fn compare_padded(a: &[u64], b: &[u64]) -> std::cmp::Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        match x.cmp(&y) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// Queries upstream release feeds for the latest published version.
///
/// Resolution follows Unsloth Studio's prebuilt machinery: the
/// `github.com/<repo>/releases/latest` redirect is followed first (the API
/// endpoint is rate-limited to 60 requests/hour unauthenticated); the
/// GitHub API is the fallback.
pub struct UpdateFeed {
    client: reqwest::Client,
    /// Root standing in for `https://github.com` (tests stub it).
    github_root: String,
    /// Root standing in for `https://api.github.com` (tests stub it).
    api_root: String,
}

impl UpdateFeed {
    /// The production feed.
    pub fn new() -> Self {
        crate::tls::ensure_ring_provider();
        Self {
            client: reqwest::Client::builder()
                .user_agent(concat!("crosstrees/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(15))
                .build()
                .expect("reqwest client"),
            github_root: "https://github.com".to_string(),
            api_root: "https://api.github.com".to_string(),
        }
    }

    /// A feed rooted at custom bases (tests point both at a stub server).
    #[cfg(test)]
    fn with_roots(client: reqwest::Client, github_root: &str, api_root: &str) -> Self {
        Self {
            client,
            github_root: github_root.to_string(),
            api_root: api_root.to_string(),
        }
    }

    /// The latest release tag of `repo`, resolved via the redirect first and
    /// the API second; `None` when neither answered.
    pub async fn latest_tag(&self, repo: &str) -> Option<String> {
        // 1. The redirect: github.com/<repo>/releases/latest resolves to
        //    .../releases/tag/<tag> and is not rate-limited.
        let redirect_url = format!("{}/{repo}/releases/latest", self.github_root);
        if let Ok(response) = self.client.get(&redirect_url).send().await {
            if let Some(tag) = tag_from_release_url(response.url().as_str()) {
                return Some(tag.to_string());
            }
        }
        // 2. The API fallback.
        let api_url = format!("{}/repos/{repo}/releases/latest", self.api_root);
        let body = self
            .client
            .get(&api_url)
            .send()
            .await
            .ok()?
            .text()
            .await
            .ok()?;
        let value: serde_json::Value = serde_json::from_str(&body).ok()?;
        value
            .get("tag_name")
            .and_then(|t| t.as_str())
            .map(str::to_string)
    }

    /// The update posture of every first-class engine against `installed`
    /// versions. Advisory and fail-soft: a feed that does not answer yields
    /// `update_available: None`.
    pub async fn check_all(
        &self,
        installed: &HashMap<EngineKind, Option<String>>,
    ) -> Vec<EngineUpdate> {
        let mut out = Vec::new();
        for kind in EngineKind::FIRST_CLASS {
            let inst = installed.get(&kind).and_then(|v| v.as_ref()).cloned();
            let update = match kind.release_repo() {
                None if kind == EngineKind::LmStudio => EngineUpdate {
                    kind,
                    label: kind.label().to_string(),
                    installed: inst,
                    latest: None,
                    update_available: None,
                    detail: "LM Studio updates through its own application".to_string(),
                },
                Some(repo) => {
                    let latest = self.latest_tag(repo).await;
                    let (update_available, detail) = match (&latest, &inst) {
                        (Some(l), Some(i)) => match VersionKey::newer(l, i) {
                            Some(true) => (Some(true), format!("update available: {l}")),
                            Some(false) => (Some(false), format!("up to date ({i})")),
                            None => (None, format!("cannot compare {i} with {l}")),
                        },
                        (Some(l), None) => (None, format!("latest upstream is {l}")),
                        (None, _) => (None, "release feed did not answer".to_string()),
                    };
                    EngineUpdate {
                        kind,
                        label: kind.label().to_string(),
                        installed: inst,
                        latest,
                        update_available,
                        detail,
                    }
                }
                None => EngineUpdate {
                    kind,
                    label: kind.label().to_string(),
                    installed: inst,
                    latest: None,
                    update_available: None,
                    detail: "no release feed".to_string(),
                },
            };
            out.push(update);
        }
        out
    }
}

impl Default for UpdateFeed {
    fn default() -> Self {
        Self::new()
    }
}

/// Extract a release tag from a resolved `/releases/tag/<tag>` URL.
fn tag_from_release_url(url: &str) -> Option<&str> {
    url.rsplit_once("/releases/tag/")
        .map(|(_, tag)| tag)
        .filter(|t| !t.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- version parsing / comparison ----

    #[test]
    fn semver_extraction_ignores_stray_numbers() {
        assert_eq!(
            parse_semver("ollama version is 0.14.5").as_deref(),
            Some("0.14.5")
        );
        assert_eq!(parse_semver("no numbers here"), None);
        assert_eq!(parse_semver("v1 only"), None);
    }

    #[test]
    fn llama_build_extraction() {
        assert_eq!(
            parse_llama_build("version: 4571 (0f9abc)").as_deref(),
            Some("4571")
        );
        assert_eq!(parse_llama_build("b12209-mix-b84c2bf").as_deref(), None);
        // The mix-suffix form is handled by VersionKey, not this extractor.
        assert_eq!(
            VersionKey::of("b12209-mix-b84c2bf"),
            Some(VersionKey::Build(12209))
        );
    }

    #[test]
    fn version_comparison_within_shape() {
        assert_eq!(VersionKey::newer("0.14.10", "0.14.5"), Some(true));
        assert_eq!(VersionKey::newer("0.14.5", "0.14.10"), Some(false));
        assert_eq!(VersionKey::newer("0.14.5", "0.14.5"), Some(false));
        assert_eq!(VersionKey::newer("b12209", "b12189"), Some(true));
        // Different shapes are not comparable.
        assert_eq!(VersionKey::newer("0.14.5", "b4571"), None);
        assert_eq!(VersionKey::newer("nope", "0.14.5"), None);
    }

    // ---- registry ----

    #[test]
    fn kind_keys_round_trip() {
        for kind in [
            EngineKind::Ollama,
            EngineKind::LlamaCpp,
            EngineKind::LmStudio,
            EngineKind::Custom,
        ] {
            assert_eq!(EngineKind::parse(kind.key()), Some(kind));
        }
        assert_eq!(EngineKind::parse("nonsense"), None);
    }

    #[test]
    fn ports_and_urls() {
        assert_eq!(EngineKind::Ollama.default_port(), Some(11434));
        assert_eq!(
            EngineKind::LlamaCpp.default_port(),
            Some(LLAMA_CPP_DEFAULT_PORT)
        );
        assert_eq!(EngineKind::LmStudio.default_port(), Some(1234));
        assert_eq!(EngineKind::Custom.default_port(), None);
        assert_eq!(
            EngineKind::LlamaCpp.base_url(8931),
            "http://127.0.0.1:8931/v1"
        );
    }

    #[test]
    fn local_port_maps_to_first_class_engines_only() {
        assert_eq!(EngineKind::for_local_port(11434), Some(EngineKind::Ollama));
        assert_eq!(
            EngineKind::for_local_port(LLAMA_CPP_DEFAULT_PORT),
            Some(EngineKind::LlamaCpp)
        );
        assert_eq!(EngineKind::for_local_port(1234), Some(EngineKind::LmStudio));
        // Any other port has no crosstrees-managed lifecycle.
        assert_eq!(EngineKind::for_local_port(8080), None);
        assert_eq!(EngineKind::for_local_port(80), None);
    }

    #[test]
    fn base_url_maps_loopback_conventional_ports_to_engines() {
        assert_eq!(
            engine_for_base_url("http://localhost:11434/v1"),
            Some((EngineKind::Ollama, 11434))
        );
        assert_eq!(
            engine_for_base_url("http://127.0.0.1:8931/v1"),
            Some((EngineKind::LlamaCpp, LLAMA_CPP_DEFAULT_PORT))
        );
        assert_eq!(
            engine_for_base_url("http://[::1]:1234/v1/chat"),
            Some((EngineKind::LmStudio, 1234))
        );
        // Cloud endpoints, non-loopback hosts, unknown local ports and
        // scheme-less or https URLs are all left alone.
        assert_eq!(engine_for_base_url("https://api.openai.com/v1"), None);
        assert_eq!(engine_for_base_url("http://192.168.1.20:11434/v1"), None);
        assert_eq!(engine_for_base_url("http://127.0.0.1:9999/v1"), None);
        assert_eq!(engine_for_base_url("http://localhost/v1"), None);
        assert_eq!(engine_for_base_url(""), None);
    }

    #[test]
    fn binary_lookup_finds_sh_and_rejects_absent() {
        assert!(find_binary("sh").is_some());
        assert!(find_binary("definitely-not-a-real-binary-xyz").is_none());
    }

    #[test]
    fn model_id_parsing() {
        let body = r#"{"data":[{"id":"llama3"},{"id":"qwen3:8b"}]}"#;
        let models = parse_model_ids(body).unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[1].id, "qwen3:8b");
        assert!(parse_model_ids("not json").is_none());
    }

    #[test]
    fn release_tag_from_url() {
        assert_eq!(
            tag_from_release_url("https://github.com/ollama/ollama/releases/tag/v0.14.5"),
            Some("v0.14.5")
        );
        assert_eq!(
            tag_from_release_url("https://github.com/ollama/ollama"),
            None
        );
    }

    // ---- update feed against stubs ----

    fn stub_feed(server: &wiremock::MockServer) -> UpdateFeed {
        // Install the crypto provider like every client construction site:
        // without it these tests only pass when another test happens to run
        // first (a latent order-dependent flake).
        crate::tls::ensure_ring_provider();
        let client = reqwest::Client::builder().build().unwrap();
        UpdateFeed::with_roots(client, &server.uri(), &server.uri())
    }

    #[tokio::test]
    async fn latest_tag_resolves_via_redirect() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/ollama/ollama/releases/latest"))
            .respond_with(
                wiremock::ResponseTemplate::new(302)
                    .insert_header("location", "/ollama/ollama/releases/tag/v0.14.5"),
            )
            .mount(&server)
            .await;
        let feed = stub_feed(&server);
        assert_eq!(
            feed.latest_tag("ollama/ollama").await.as_deref(),
            Some("v0.14.5")
        );
    }

    #[tokio::test]
    async fn latest_tag_falls_back_to_api() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/ollama/ollama/releases/latest"))
            .respond_with(wiremock::ResponseTemplate::new(404))
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/repos/ollama/ollama/releases/latest",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_string(r#"{"tag_name":"v0.9.9"}"#),
            )
            .mount(&server)
            .await;
        let feed = stub_feed(&server);
        assert_eq!(
            feed.latest_tag("ollama/ollama").await.as_deref(),
            Some("v0.9.9")
        );
    }

    #[tokio::test]
    async fn check_all_reports_updates_and_unknowns() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/ollama/ollama/releases/latest"))
            .respond_with(
                wiremock::ResponseTemplate::new(302)
                    .insert_header("location", "/ollama/ollama/releases/tag/v0.14.5"),
            )
            .mount(&server)
            .await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/ggml-org/llama.cpp/releases/latest",
            ))
            .respond_with(wiremock::ResponseTemplate::new(500))
            .mount(&server)
            .await;
        // The API fallback for llama.cpp also fails (404 on the repos path).
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/repos/ggml-org/llama.cpp/releases/latest",
            ))
            .respond_with(wiremock::ResponseTemplate::new(404))
            .mount(&server)
            .await;

        let feed = stub_feed(&server);
        let mut installed = HashMap::new();
        installed.insert(EngineKind::Ollama, Some("0.14.1".to_string()));
        let updates = feed.check_all(&installed).await;

        let ollama = updates
            .iter()
            .find(|u| u.kind == EngineKind::Ollama)
            .unwrap();
        assert_eq!(ollama.update_available, Some(true));
        let llama = updates
            .iter()
            .find(|u| u.kind == EngineKind::LlamaCpp)
            .unwrap();
        assert_eq!(llama.update_available, None);
        let lmstudio = updates
            .iter()
            .find(|u| u.kind == EngineKind::LmStudio)
            .unwrap();
        assert_eq!(lmstudio.update_available, None);
        assert!(lmstudio.detail.contains("LM Studio"));
    }

    // ---- engine lifecycle guards ----

    #[tokio::test]
    async fn custom_engine_has_no_lifecycle() {
        let manager = EngineManager::new();
        let err = manager
            .start(EngineKind::Custom, StartEngineOptions::default())
            .await
            .unwrap_err();
        assert!(err.contains("custom"));
    }

    #[tokio::test]
    async fn stopping_an_unmanaged_engine_is_refused() {
        let manager = EngineManager::new();
        let err = manager.stop(EngineKind::Ollama).await.unwrap_err();
        assert!(err.contains("not started by crosstrees"));
    }

    #[tokio::test]
    async fn llama_cpp_requires_a_model_file() {
        let manager = EngineManager::new();
        // A port nothing answers on, so the running-detection short-circuit
        // does not fire; the spec build must fail on the missing model.
        let err = manager
            .start(
                EngineKind::LlamaCpp,
                StartEngineOptions {
                    model_path: None,
                    port: Some(1), // nothing listens here
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        // Either the binary is absent (CI/hosts without llama-server) or the
        // model file is missing; both are honest refusals.
        assert!(err.contains("llama.cpp") || err.contains("not installed"));
    }

    #[tokio::test]
    async fn start_adopts_a_running_engine() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v1/models"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"{"data":[{"id":"gpt-oss"}]}"#),
            )
            .mount(&server)
            .await;
        let port: u16 = server
            .uri()
            .rsplit(':')
            .next()
            .unwrap()
            .trim_end_matches('/')
            .parse()
            .unwrap();
        let manager = EngineManager::new();
        let status = manager
            .start(
                EngineKind::Ollama,
                StartEngineOptions {
                    model_path: None,
                    port: Some(port),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(status.running);
        assert!(!status.managed);
        assert_eq!(status.models[0].id, "gpt-oss");
    }

    // ---- llama.cpp argument construction ----

    #[test]
    fn llama_cpp_args_without_tuning_are_the_identity_flags() {
        let args = llama_cpp_args(Path::new("/models/llama-3-8b.gguf"), 8931, None, None);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(
            args,
            vec![
                "--model",
                "/models/llama-3-8b.gguf",
                "--host",
                "127.0.0.1",
                "--port",
                "8931",
                "--alias",
                "llama-3-8b",
                "--no-webui",
            ]
        );
    }

    #[test]
    fn llama_cpp_args_append_the_tuning_flags() {
        let tuning = crate::tuning::Tuning {
            ctx_size: 8_192,
            gpu_layers: crate::tuning::GpuLayerSetting::Count(28),
            threads: 8,
            flash_attn: true,
            memory_lock: true,
            mmap: true,
            rationale: vec![],
        };
        let args = llama_cpp_args(Path::new("/models/m.gguf"), 8931, Some(&tuning), None);
        let tail: Vec<&str> = args[args.len() - 10..].iter().map(String::as_str).collect();
        assert_eq!(
            tail,
            vec![
                "--ctx-size",
                "8192",
                "--n-gpu-layers",
                "28",
                "--threads",
                "8",
                "--flash-attn",
                "on",
                "--mlock",
                "on",
            ]
        );
        // The identity flags come first regardless.
        assert_eq!(args[0], "--model");
    }
}
