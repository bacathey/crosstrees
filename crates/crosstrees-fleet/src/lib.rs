//! crosstrees-fleet — Node registry, discovery (LAN mDNS + manual pairing),
//! and peer connections. Must not depend on Tauri (ADR 0002/0018).
//!
//! [`transport`] is the WebSocket session layer over the JSON-RPC 2.0
//! envelope from [`crosstrees-protocol`] (ADR 0020); [`identity`] holds the
//! Ed25519 node identity keys and [`handshake`] the authenticated session
//! handshake on top (ADR 0016).

pub mod discovery;
pub mod handshake;
pub mod identity;
pub mod tls;
pub mod transport;

pub use discovery::{Advertiser, Browser, DiscoveredNode};
pub use handshake::{
    controller_handshake, controller_handshake_ext, node_handshake, node_handshake_ext, Allowlist,
};
pub use identity::{load_or_create_identity, NodeIdentity};
pub use tls::{connect_tls, NodeTlsMaterial, TlsListener};
pub use transport::{Listener, Session};
