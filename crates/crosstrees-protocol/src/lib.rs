//! crosstrees-protocol — Wire types and the versioned wire protocol shared
//! by orchestrator, nodes, and cloud adapters. Must not depend on Tauri
//! (ADR 0002/0018) and is a leaf crate: external dependencies only, no
//! imports from harness/agents-native/store (ADR 0020).
//!
//! [`jsonrpc`] owns the JSON-RPC 2.0 envelope (requests, responses,
//! notifications, error codes); [`messages`] owns every fleet payload and
//! the method names on the wire. Pure data — framing, transport, and TLS
//! live in `crosstrees-fleet`.

pub mod jsonrpc;
pub mod messages;

pub use jsonrpc::{Incoming, Notification, Request, RequestId, Response, RpcError, JSONRPC};
pub use messages::{
    is_version_supported, method, Assignment, AssignmentAck, AuthChallenge, CapabilitiesUpdate,
    ControlAck, Heartbeat, HeartbeatAck, Hello, HelloAck, LeaseRenew, LeaseRenewAck,
    NodeCapabilities, NodeKind, RunControl, RunEvent, RunEventKind, RunOutcome, PROTOCOL_VERSION,
};
