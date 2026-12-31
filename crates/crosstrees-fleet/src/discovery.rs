//! LAN discovery via mDNS (RFC 6762/6763), in both directions:
//!
//! - **Worker records** (`_crosstrees._tcp`): nodes advertise their label
//!   and wire identity; controllers browse and surface the results as
//!   pairing candidates. Port is always 0 — workers are outbound-only
//!   dialers and listen on nothing.
//! - **Controller records** (`_crosstrees-ctl._tcp`): Crosstrees apps that
//!   host a fleet listener advertise it (label, wire identity, real port);
//!   worker-side apps browse the results so "Connect to a project" can
//!   offer LAN controllers as one-click URL fills.
//!
//! **Discovery is a hint, never a credential.** Trust still flows through
//! the Ed25519 challenge-response handshake ([`crate::handshake`], ADR 0016):
//! a discovered fingerprint is what the operator eyeballs before pairing,
//! and an unpaired node — discovered or not — cannot open a session.

use std::collections::HashMap;

use mdns_sd::{Receiver as EventReceiver, ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::{Deserialize, Serialize};

/// The DNS-SD service type Crosstrees nodes advertise and controllers browse.
pub const SERVICE_TYPE: &str = "_crosstrees._tcp.local.";

/// The DNS-SD service type controller listeners advertise and worker-side
/// apps browse (the discovery half of the join flow).
pub const CONTROLLER_SERVICE_TYPE: &str = "_crosstrees-ctl._tcp.local.";

/// TXT-record wire version (bump on breaking TXT layout changes).
pub const TXT_VERSION: &str = "1";

/// A node discovered on the LAN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredNode {
    /// mDNS instance name (the sanitized node label, ≤15 bytes).
    pub instance: String,
    /// The node's full label, from the TXT record.
    pub label: String,
    /// The node's wire identity (64-hex Ed25519 public key), from the TXT
    /// record — a pairing *hint*; the handshake remains the proof.
    pub node_id: String,
    /// The SSH-style short verification code to compare with the node's
    /// own printed code before pairing (code pairing).
    pub short_code: String,
    /// Addresses the node advertised (informational; nodes dial out, so the
    /// controller never connects to these).
    pub addresses: Vec<String>,
    /// Advertised port. Always 0 on worker records (nodes are outbound-only
    /// dialers and listen on nothing); the real listener port on controller
    /// records.
    pub port: u16,
}

/// Sanitize a node label into a valid mDNS instance name (≤15 bytes, no
/// dots or control characters). Non-alphanumeric runs collapse to `-`.
pub fn sanitize_instance(label: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() && out.len() < 15 {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && out.len() < 15 {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("crosstrees");
    }
    out
}

/// Primary LAN IPv4, via the connect-a-UDP-socket trick (no packet leaves
/// the host). `None` when the host has no usable network.
fn primary_lan_ip() -> Option<String> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("224.0.0.251:5353").ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

/// A live mDNS advertisement for one node. Dropped with the node process;
/// the daemon thread exits on drop.
pub struct Advertiser {
    // Held purely for its Drop: dropping shuts the mDNS daemon down.
    _daemon: ServiceDaemon,
}

/// Advertise this node on the LAN so controllers can surface it as a
/// pairing candidate. Best-effort: callers degrade to manual pairing when
/// this fails (no multicast permission, containered network, …).
pub fn advertise(label: &str, node_id: &str) -> Result<Advertiser, String> {
    // Nodes never listen: they dial the controller. Port 0 says so.
    advertise_on(SERVICE_TYPE, label, node_id, 0)
}

/// Advertise a controller listener on the LAN so worker-side apps can find
/// it. The TXT carries the same identity properties; the record's port is
/// the listener's real port (the URL host:port the workers dial).
pub fn advertise_controller(label: &str, node_id: &str, port: u16) -> Result<Advertiser, String> {
    advertise_on(CONTROLLER_SERVICE_TYPE, label, node_id, port)
}

fn advertise_on(
    service_type: &str,
    label: &str,
    node_id: &str,
    port: u16,
) -> Result<Advertiser, String> {
    let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS daemon: {e}"))?;
    let ip = primary_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    let instance = sanitize_instance(label);
    let properties = [("v", TXT_VERSION), ("id", node_id), ("name", label)];
    let info = ServiceInfo::new(
        service_type,
        &instance,
        &format!("{instance}.local."),
        &ip,
        port,
        &properties[..],
    )
    .map_err(|e| format!("mDNS service info: {e}"))?;
    daemon
        .register(info)
        .map_err(|e| format!("mDNS register: {e}"))?;
    Ok(Advertiser { _daemon: daemon })
}

/// Build a [`DiscoveredNode`] from raw parts. The `id` TXT property is
/// required and must be exactly 64 hex characters — anything else is not a
/// Crosstrees node and is silently dropped.
fn node_from_parts(
    instance: &str,
    properties: &[(String, Option<String>)],
    addresses: &[String],
    port: u16,
) -> Option<DiscoveredNode> {
    let mut version = None;
    let mut node_id = None;
    let mut name = None;
    for (key, value) in properties {
        match (key.as_str(), value.as_deref()) {
            ("v", Some(v)) => version = Some(v.to_string()),
            ("id", Some(id)) => node_id = Some(id.to_string()),
            ("name", Some(n)) => name = Some(n.to_string()),
            _ => {}
        }
    }
    if version.as_deref() != Some(TXT_VERSION) {
        return None;
    }
    let node_id = node_id?;
    if node_id.len() != 64 || !node_id.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(DiscoveredNode {
        instance: instance.to_string(),
        label: name.unwrap_or_else(|| instance.to_string()),
        node_id: node_id.to_ascii_lowercase(),
        short_code: crate::identity::NodeIdentity::short_code_from_node_id(&node_id)
            .expect("64 validated hex characters always yield a code"),
        addresses: addresses.to_vec(),
        port,
    })
}

/// Browsing controller side: discover `_crosstrees._tcp` services on the LAN.
/// [`Browser::poll`] is non-blocking (`try_recv`); callers poll on demand
/// (e.g. each fleet-view refresh) and read [`Browser::discovered`].
pub struct Browser {
    // Held purely for its Drop: dropping shuts the mDNS daemon down.
    _daemon: ServiceDaemon,
    receiver: Option<EventReceiver<ServiceEvent>>,
    seen: HashMap<String, DiscoveredNode>,
}

impl Browser {
    /// Start the mDNS daemon and begin browsing worker records. Fails when
    /// the host cannot join multicast groups; callers fall back to manual
    /// pairing.
    pub fn start() -> Result<Browser, String> {
        Browser::start_browsing(SERVICE_TYPE)
    }

    /// Start the mDNS daemon and begin browsing one service type — workers
    /// (`Browser::start`) or controllers (`CONTROLLER_SERVICE_TYPE`).
    pub fn start_browsing(service_type: &str) -> Result<Browser, String> {
        let daemon = ServiceDaemon::new().map_err(|e| format!("mDNS daemon: {e}"))?;
        let receiver = daemon
            .browse(service_type)
            .map_err(|e| format!("mDNS browse: {e}"))?;
        Ok(Browser {
            _daemon: daemon,
            receiver: Some(receiver),
            seen: HashMap::new(),
        })
    }

    /// Drain pending mDNS events into the seen-set. Non-blocking.
    pub fn poll(&mut self) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        while let Ok(event) = receiver.try_recv() {
            if let ServiceEvent::ServiceResolved(resolved) = event {
                let properties: Vec<(String, Option<String>)> = resolved
                    .get_properties()
                    .iter()
                    .map(|p| {
                        (
                            p.key().to_string(),
                            if p.val().is_some() {
                                Some(p.val_str().to_string())
                            } else {
                                None
                            },
                        )
                    })
                    .collect();
                let addresses: Vec<String> = resolved
                    .get_addresses()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                let fullname = resolved.get_fullname().to_string();
                let instance = mdns_sd::instance_name_unescaped(&fullname);
                if let Some(node) =
                    node_from_parts(&instance, &properties, &addresses, resolved.get_port())
                {
                    self.seen.insert(fullname, node);
                }
            }
        }
    }

    /// Everything discovered so far, ordered by label.
    pub fn discovered(&self) -> Vec<DiscoveredNode> {
        let mut nodes: Vec<DiscoveredNode> = self.seen.values().cloned().collect();
        nodes.sort_by(|a, b| a.label.cmp(&b.label).then(a.node_id.cmp(&b.node_id)));
        nodes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_labels_into_valid_instances() {
        assert_eq!(sanitize_instance("workshop"), "workshop");
        assert_eq!(sanitize_instance("Office Node 2"), "office-node-2");
        assert_eq!(sanitize_instance("a.b...c"), "a-b-c");
        assert_eq!(sanitize_instance(""), "crosstrees");
        assert_eq!(sanitize_instance("---"), "crosstrees");
        // 15-byte cap, no trailing dash.
        let long = sanitize_instance("supercalifragilistic-expiali");
        assert!(long.len() <= 15, "{long}");
        assert!(!long.ends_with('-'));
    }

    fn props(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
            .collect()
    }

    #[test]
    fn parses_well_formed_properties() {
        let id = "ab".repeat(32); // 64 hex characters
        let node = node_from_parts(
            "workshop",
            &props(&[
                ("v", Some("1")),
                ("id", Some(&id)),
                ("name", Some("Workshop")),
            ]),
            &["10.0.0.5".to_string()],
            0,
        )
        .expect("valid discovery");
        assert_eq!(node.label, "Workshop");
        assert_eq!(node.node_id, id);
        assert_eq!(node.short_code.len(), 9);
        assert_eq!(node.addresses, vec!["10.0.0.5".to_string()]);
        assert_eq!(node.port, 0);
    }

    #[test]
    fn rejects_missing_id_and_wrong_shape() {
        let id = "cd".repeat(32); // 64 hex characters
                                  // No id.
        assert!(node_from_parts(
            "x",
            &props(&[("v", Some("1")), ("name", Some("x"))]),
            &[],
            0
        )
        .is_none());
        // Wrong version.
        assert!(
            node_from_parts("x", &props(&[("v", Some("2")), ("id", Some(&id))]), &[], 0).is_none()
        );
        // Non-hex / short id.
        assert!(node_from_parts(
            "x",
            &props(&[("v", Some("1")), ("id", Some("nope"))]),
            &[],
            0
        )
        .is_none());
        // Missing name falls back to the instance name.
        let node = node_from_parts(
            "shop",
            &props(&[("v", Some("1")), ("id", Some(&id))]),
            &[],
            0,
        )
        .expect("name is optional");
        assert_eq!(node.label, "shop");
    }

    /// Live roundtrip: advertise + browse. Skipped by default — same-host
    /// discovery depends on the environment's multicast behaviour (some
    /// hosts do not loop LAN-interface multicast back to themselves);
    /// run with `--ignored` on a LAN where multicast works.
    #[test]
    #[ignore = "needs a LAN-capable multicast interface; run with --ignored"]
    fn advertise_browse_roundtrip() {
        let id = "ef".repeat(32); // 64 hex characters
        let advertiser = advertise("roundtrip", &id).expect("advertise");
        let mut browser = Browser::start().expect("browse");
        // mDNS needs a few seconds: interface discovery, probes, and the
        // responder's answer to our query. Be patient before giving up.
        for _ in 0..150 {
            browser.poll();
            if browser.discovered().iter().any(|n| n.node_id == id) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let found = browser.discovered();
        assert!(
            found.iter().any(|n| n.node_id == id),
            "roundtrip found: {found:?}"
        );
        drop(advertiser);
    }

    /// Live roundtrip on the controller service type: advertise a listener
    /// record with its real port, browse it back. Skipped by default for the
    /// same multicast reasons as the worker roundtrip.
    #[test]
    #[ignore = "needs a LAN-capable multicast interface; run with --ignored"]
    fn advertise_browse_controller_roundtrip() {
        let id = "ef".repeat(32); // 64 hex characters
        let advertiser = advertise_controller("ctl-host", &id, 8710).expect("advertise controller");
        let mut browser =
            Browser::start_browsing(CONTROLLER_SERVICE_TYPE).expect("browse controllers");
        for _ in 0..150 {
            browser.poll();
            if browser
                .discovered()
                .iter()
                .any(|n| n.node_id == id && n.port == 8710)
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let found = browser.discovered();
        assert!(
            found.iter().any(|n| n.node_id == id && n.port == 8710),
            "controller roundtrip found: {found:?}"
        );
        drop(advertiser);
    }
}
