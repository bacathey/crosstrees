//! crosstrees-node — run a Crosstrees instance headless as a peer executor
//! (ARCHITECTURE §5.1): authenticate to a controller, accept assignments,
//! execute them with the native agent loop, and stream run events back.
//!
//! [`bridge`] translates local [`crosstrees_agents_native`] events into the
//! wire event stream; [`node`] is the peer runtime; `main.rs` is the CLI
//! entrypoint. Must not depend on Tauri (ADR 0002/0018).

pub mod bridge;
pub mod node;

pub use bridge::{to_run_event_kind, to_wire_outcome};
pub use node::{PeerNode, PeerNodeConfig};
