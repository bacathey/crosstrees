//! crosstrees-fleet — Node registry, discovery (LAN mDNS + manual pairing),
//! and peer connections. Must not depend on Tauri (ADR 0002/0018).
//!
//! [`transport`] is the WebSocket session layer over the JSON-RPC 2.0
//! envelope from [`crosstrees-protocol`] (ADR 0020).

pub mod transport;

pub use transport::{Listener, Session};
