//! `crosstrees-node` — headless peer executor CLI.
//!
//! Usage:
//! ```text
//! crosstrees-node --controller ws://10.0.0.2:8710 \
//!                 --name workshop \
//!                 --base-url http://localhost:11434/v1 \
//!                 [--api-key KEY] [--identity FILE] [--workspaces DIR] [--heartbeat SECS]
//!                 [--model ID]... [--locality HINT] [--no-mdns]
//! ```
//!
//! A `wss://` controller URL switches the link to TLS: the controller's
//! certificate is bound to its node identity, so `--controller-node-id`
//! (the controller's hex node id, e.g. from its pairing-token output) is
//! required to pin it.
//!
//! The identity file holds the 32-byte Ed25519 signing key as 64 hex
//! characters; it is generated on first run so pairing a node is
//! copy-the-fingerprint, one-time.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crosstrees_fleet::load_or_create_identity;
use crosstrees_node::{PeerNode, PeerNodeConfig};
use crosstrees_protocol::messages::NodeCapabilities;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Options {
        controller_url,
        node_name,
        base_url,
        api_key,
        identity_path,
        workspaces_dir,
        heartbeat_secs,
        models,
        locality,
        no_mdns,
        pair_token,
        controller_node_id,
    } = match parse_args(&args) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("crosstrees-node: {message}");
            eprintln!("usage: crosstrees-node --controller ws://HOST:PORT --name NAME --base-url URL [--api-key KEY] [--identity FILE] [--workspaces DIR] [--heartbeat SECS] [--model ID]... [--locality HINT] [--pair-token TOKEN] [--controller-node-id HEX]");
            return ExitCode::FAILURE;
        }
    };

    if controller_url.starts_with("wss://") && controller_node_id.is_none() {
        eprintln!(
            "crosstrees-node: --controller-node-id is required for a wss:// controller \
             (the controller's hex node id, for TLS pinning — see its pairing-token output)"
        );
        return ExitCode::FAILURE;
    }

    let identity = match load_or_create_identity(&identity_path) {
        Ok(identity) => identity,
        Err(message) => {
            eprintln!("crosstrees-node: {message}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "crosstrees-node: identity {} (share this fingerprint with the controller to pair)",
        identity.node_id()
    );
    eprintln!(
        "crosstrees-node: pairing code {} — confirm it matches the code the controller shows",
        identity.short_code()
    );

    // LAN discovery: advertise so controllers can surface this node as a
    // pairing candidate. Best-effort — manual pairing still works without it.
    let advertiser = if no_mdns {
        None
    } else {
        match crosstrees_fleet::discovery::advertise(&node_name, &identity.node_id()) {
            Ok(advertiser) => {
                eprintln!("crosstrees-node: advertising \"{node_name}\" on the LAN (mDNS)");
                Some(advertiser)
            }
            Err(error) => {
                eprintln!("crosstrees-node: mDNS advertising unavailable ({error}); pair manually");
                None
            }
        }
    };

    if let Err(error) = std::fs::create_dir_all(&workspaces_dir) {
        eprintln!(
            "crosstrees-node: cannot create workspaces dir {}: {error}",
            workspaces_dir.display()
        );
        return ExitCode::FAILURE;
    }

    let config = PeerNodeConfig {
        controller_url,
        node_name,
        identity,
        capabilities: NodeCapabilities {
            models,
            locality,
            ..NodeCapabilities::default()
        },
        openai_base_url: base_url,
        openai_api_key: api_key,
        workspaces_dir,
        heartbeat_secs,
        pair_token,
        controller_node_id,
    };

    // PeerNode::run never returns: it reconnects with backoff forever.
    let _advertiser = advertiser; // keep the mDNS advertisement alive
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime must build");
    runtime.block_on(PeerNode::new(config).run())
}

struct Options {
    controller_url: String,
    node_name: String,
    base_url: String,
    api_key: Option<String>,
    identity_path: PathBuf,
    workspaces_dir: PathBuf,
    heartbeat_secs: u64,
    /// Models this node serves, advertised to the controller (repeatable).
    models: Vec<String>,
    /// Locality hint (e.g. "same LAN"), advertised as-is.
    locality: Option<String>,
    /// Skip LAN mDNS advertising (manual pairing only).
    no_mdns: bool,
    /// One-time WAN pairing token issued by the controller.
    pair_token: Option<String>,
    /// The controller's node id — required to pin a `wss://` controller.
    controller_node_id: Option<String>,
}

/// Minimal hand-rolled flag parser (the CLI surface is small and fixed).
fn parse_args(args: &[String]) -> Result<Options, String> {
    let mut controller_url = None;
    let mut node_name = None;
    let mut base_url = None;
    let mut api_key = None;
    let mut identity_path = None;
    let mut workspaces_dir = None;
    let mut heartbeat_secs = 5u64;
    let mut models = Vec::new();
    let mut locality = None;
    let mut no_mdns = false;
    let mut pair_token = None;
    let mut controller_node_id = None;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match flag {
            "--controller" => controller_url = Some(value(flag)?),
            "--name" => node_name = Some(value(flag)?),
            "--base-url" => base_url = Some(value(flag)?),
            "--api-key" => api_key = Some(value(flag)?),
            "--identity" => identity_path = Some(PathBuf::from(value(flag)?)),
            "--workspaces" => workspaces_dir = Some(PathBuf::from(value(flag)?)),
            "--model" => models.push(value(flag)?),
            "--locality" => locality = Some(value(flag)?),
            "--no-mdns" => no_mdns = true,
            "--pair-token" => pair_token = Some(value(flag)?),
            "--controller-node-id" => controller_node_id = Some(value(flag)?),
            "--heartbeat" => {
                heartbeat_secs = value(flag)?
                    .parse()
                    .map_err(|e| format!("--heartbeat expects whole seconds: {e}"))?;
            }
            "--help" | "-h" => {
                return Err("--controller ws://HOST:PORT --name NAME --base-url URL \
                     [--api-key KEY] [--identity FILE] [--workspaces DIR] [--heartbeat SECS] \
                     [--model ID]... [--locality HINT] [--no-mdns] [--pair-token TOKEN] \
                     [--controller-node-id HEX (required for wss:// controllers)]"
                    .to_string())
            }
            other => return Err(format!("unknown flag {other}")),
        }
        index += 1;
    }

    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    Ok(Options {
        controller_url: controller_url.ok_or("--controller is required")?,
        node_name: node_name.ok_or("--name is required")?,
        base_url: base_url.ok_or("--base-url is required")?,
        api_key,
        identity_path: identity_path.unwrap_or_else(|| {
            Path::new(&home)
                .join(".crosstrees")
                .join("node-identity.hex")
        }),
        workspaces_dir: workspaces_dir
            .unwrap_or_else(|| Path::new(&home).join(".crosstrees").join("node-workspaces")),
        heartbeat_secs: heartbeat_secs.max(1),
        models,
        locality,
        no_mdns,
        pair_token,
        controller_node_id,
    })
}
