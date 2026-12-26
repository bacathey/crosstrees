//! Wire payload types (ADR 0020 §2, ARCHITECTURE §5.3).
//!
//! Every fleet message payload lives here, serialized as the `params` of a
//! JSON-RPC request/notification (see `crate::jsonrpc`). This crate is a
//! leaf: it must not import harness/agents-native/store types, so the run
//! event stream deliberately mirrors the local event shapes (`tag = "kind"`,
//! snake_case) with its own definitions — a peer node and a local run render
//! identically in the UI.
//!
//! Method mapping (ADR 0020 §2): assignments, controls, heartbeats, and
//! leases are RPC *calls* (they get a response); the run-event stream and
//! capability updates are *notifications*.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The highest protocol version this build speaks. Version negotiation is
/// additive: a peer speaking any version `1..=PROTOCOL_VERSION` is understood.
pub const PROTOCOL_VERSION: u32 = 1;

/// Whether a announced protocol version is supported by this build.
pub fn is_version_supported(version: u32) -> bool {
    (1..=PROTOCOL_VERSION).contains(&version)
}

/// Method names on the wire (ADR 0020 §2).
pub mod method {
    /// Controller → node request carrying the auth nonce; the node replies
    /// with a [`Hello`](super::Hello) proving its identity (ADR 0016).
    pub const AUTH_CHALLENGE: &str = "auth.challenge";
    /// Node → controller identity + capability announcement.
    pub const HELLO: &str = "hello";
    /// Controller → node notification: capabilities changed mid-session.
    pub const CAPABILITIES_UPDATE: &str = "capabilities.update";
    /// Controller → node: run this work order under a lease.
    pub const ASSIGN: &str = "assign";
    /// Node → controller notification: one event of a live run.
    pub const RUN_EVENT: &str = "run.event";
    /// Controller → node: pause a run.
    pub const PAUSE: &str = "run.pause";
    /// Controller → node: resume a paused run.
    pub const RESUME: &str = "run.resume";
    /// Controller → node: kill a run.
    pub const KILL: &str = "run.kill";
    /// Controller → node: fetch a run's workspace diff (the work lives on
    /// the peer until a landing path exists).
    pub const RUN_DIFF: &str = "run.diff";
    /// Node → controller: liveness ping (lease renewal piggybacks on it).
    pub const HEARTBEAT: &str = "heartbeat";
    /// Node → controller: renew a lease explicitly.
    pub const LEASE_RENEW: &str = "lease.renew";
    /// Node → controller request: a gated command the worker wants to run.
    /// The controller applies the project's execution-level semantics
    /// (operator decision, coordinator-model review) and replies with the
    /// verdict (ADR 0028).
    pub const COMMAND_APPROVAL: &str = "command.approval";
}

/// Where a node executes work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// Another operator's machine, paired directly.
    Peer,
    /// A hosted execution backend.
    Cloud,
}

/// The auth nonce the controller presents before a node may say hello.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthChallenge {
    /// Single-use nonce the identity key must sign over.
    pub nonce: String,
}

/// A node's identity + capability announcement in reply to a challenge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// Version the node is announcing (see [`is_version_supported`]).
    pub protocol_version: u32,
    /// Stable identity key fingerprint of the node (ADR 0016).
    pub node_id: String,
    /// Operator-chosen display name.
    pub node_name: String,
    /// Peer or cloud executor.
    pub kind: NodeKind,
    /// Signature over the challenge nonce proving identity-key possession.
    pub signature: String,
    /// What this node can run and how well.
    #[serde(default)]
    pub capabilities: NodeCapabilities,
    /// One-time WAN pairing token issued by the controller: lets the
    /// controller auto-pair a node it has never seen. Ignored (and not
    /// required) when the node is already on the allowlist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair_token: Option<String>,
}

/// The controller's answer to a hello: version settled, session opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloAck {
    /// The version the session runs at.
    pub protocol_version: u32,
    /// Controller-assigned session identifier.
    pub session_id: String,
}

/// A node's advertised strengths. Mirrors the worker-profile vocabulary in
/// core/store; every field defaults empty so older peers degrade gracefully.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeCapabilities {
    /// Capability tags (e.g. `"code_review"`, `"refactor"`).
    pub capabilities: Vec<String>,
    /// Free-form strengths ("tight budgets", "long context").
    pub strengths: Vec<String>,
    /// Model identifiers the node can reach.
    pub models: Vec<String>,
    /// Resource hints (cpu, memory, gpu) as string key/values.
    pub resources: BTreeMap<String, String>,
    /// Locality note (e.g. "same LAN", "cloud us-east").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locality: Option<String>,
}

/// Mid-session capability change pushed to the controller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitiesUpdate {
    /// The node whose capabilities changed.
    pub node_id: String,
    /// The new full capability set (replaces, never patches).
    pub capabilities: NodeCapabilities,
}

/// A unit of work dispatched to a node under a lease.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    /// Unique assignment id (controller-generated).
    pub assignment_id: String,
    /// The control-plane run this drives.
    pub run_id: i64,
    /// The work order being implemented/reviewed.
    pub work_order_id: i64,
    /// The goal text the executor should pursue.
    pub goal: String,
    /// Repository to work in.
    pub repo: String,
    /// Branch to work on, when pre-assigned.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Run kind: `"implement"`, `"review"`, or `"test_review"`.
    pub kind: String,
    /// Preferred model, when the dispatcher chose one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Lease lifetime in seconds; unexpired leases survive node restarts,
    /// expired ones are reclaimed and re-dispatched (ARCHITECTURE §5.3).
    pub lease_ttl_secs: u64,
    /// Iteration cap for this assignment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_iterations: Option<u32>,
    /// Token budget for this assignment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// The project's command execution level (`ask`/`agent_review`/
    /// `allow_all`); `None` fails closed to `ask` on the node (ADR 0028).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_level: Option<String>,
}

/// A node's request to run a gated command (ADR 0028).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandApprovalRequest {
    /// The assignment that authorises this request.
    pub assignment_id: String,
    /// The controller-side run row.
    pub run_id: i64,
    /// The requested command, argv as supplied by the model.
    pub argv: Vec<String>,
    /// Working directory the command would run in (sandboxed on the node).
    pub cwd: String,
}

/// The controller's verdict on a [`CommandApprovalRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandApprovalVerdict {
    /// Whether the command is cleared to run.
    pub approve: bool,
}

/// The node's answer to an assignment: lease acquired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignmentAck {
    /// The assignment being accepted.
    pub assignment_id: String,
    /// Controller-granted lease identifier.
    pub lease_id: String,
    /// Seconds until the lease lapses if not renewed.
    pub lease_expires_in_secs: u64,
}

/// An explicit lease renewal request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseRenew {
    /// The lease to extend.
    pub lease_id: String,
}

/// The controller's answer: lease extended (or [`LEASE_EXPIRED`],
/// error_code::LEASE_EXPIRED, if it already lapsed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseRenewAck {
    /// The lease that was extended.
    pub lease_id: String,
    /// Seconds until the lease lapses from now.
    pub lease_expires_in_secs: u64,
}

/// Controller → node request: give me the diff for this run's workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchDiff {
    /// The control-plane run whose worktree diff is requested.
    pub run_id: i64,
}

/// Node → controller answer to [`FetchDiff`]: the run's cumulative diff
/// (committed + dirty + untracked), empty when the worktree is clean.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchDiffAck {
    /// Unified diff text, as `git diff` renders it.
    pub diff: String,
}

/// Payload shared by run.pause / run.resume / run.kill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunControl {
    /// The run to control.
    pub run_id: i64,
}

/// The controller's answer to a control message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlAck {
    /// The run the control applied to.
    pub run_id: i64,
}

/// Node → controller liveness ping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heartbeat {
    /// The sending node.
    pub node_id: String,
    /// Runs currently active on the node.
    pub active_runs: u32,
}

/// The controller's answer to a heartbeat. Empty on success.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatAck {}

/// One event of a live run, streamed as a `run.event` notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    /// The run this event belongs to.
    pub run_id: i64,
    /// Per-run monotonic sequence number; gaps mean events were lost.
    pub seq: u64,
    /// The event itself.
    pub event: RunEventKind,
}

/// Why a run stopped. Mirrors the local `RunOutcome` (agents-native) so a
/// peer run and a local run present the same finish reasons in the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunOutcome {
    /// The model produced a final answer.
    FinalAnswer {
        /// The model's last text output.
        content: String,
    },
    /// The operator killed the run.
    Cancelled,
    /// A token budget was exceeded (ADR 0014).
    BudgetExceeded {
        /// Tokens charged before the stop.
        used: u64,
    },
    /// The iteration cap was reached without a final answer.
    MaxIterations {
        /// Iterations performed.
        iterations: u32,
    },
    /// The provider failed in a way that ended the run.
    ProviderError {
        /// Rendered error detail.
        message: String,
    },
}

/// Run events, deliberately mirroring the local `AgentEvent` shape
/// (`tag = "kind"`, snake_case) so local and peer runs render identically.
/// Iteration counts are `u32` on the wire (local `usize` narrows safely: no
/// plausible run reaches 2^32 iterations, and the field is fixed-width for
/// cross-version stability).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEventKind {
    /// The run began.
    RunStarted {
        /// The goal text.
        goal: String,
        /// The model to run.
        model: String,
    },
    /// One model turn began.
    TurnStarted {
        /// 1-based iteration number.
        iteration: u32,
    },
    /// Increment of the model's visible text.
    ContentDelta {
        /// The text increment.
        text: String,
    },
    /// Increment of the model's reasoning/thinking stream.
    ReasoningDelta {
        /// The text increment.
        text: String,
    },
    /// The model requested a tool invocation.
    ToolCallRequested {
        /// Provider-assigned call id.
        call_id: String,
        /// Tool name.
        name: String,
        /// Parsed arguments.
        arguments: Value,
    },
    /// A tool invocation finished.
    ToolResult {
        /// The call this answers.
        call_id: String,
        /// Tool name.
        name: String,
        /// Whether the tool succeeded.
        ok: bool,
        /// Tool output (or error text).
        output: String,
    },
    /// Token accounting for one turn. The protocol is a leaf crate, so it
    /// defines its own usage shape rather than importing harness `Usage`.
    TurnUsage {
        /// 1-based iteration number.
        iteration: u32,
        /// This turn's prompt tokens.
        prompt_tokens: u64,
        /// This turn's completion tokens.
        completion_tokens: u64,
        /// Run total after charging this turn.
        total_tokens: u64,
    },
    /// The run ended.
    RunFinished {
        /// Why it stopped.
        outcome: RunOutcome,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonrpc::Notification;
    use serde_json::json;

    fn round_trip<T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
        value: &T,
    ) {
        let text = serde_json::to_string(value).unwrap();
        let back: T = serde_json::from_str(&text).unwrap();
        assert_eq!(&back, value);
    }

    #[test]
    fn version_negotiation_accepts_current_and_rejects_future() {
        assert!(is_version_supported(1));
        assert!(is_version_supported(PROTOCOL_VERSION));
        assert!(!is_version_supported(0));
        assert!(!is_version_supported(PROTOCOL_VERSION + 1));
    }

    #[test]
    fn hello_and_ack_round_trip() {
        let hello = Hello {
            protocol_version: PROTOCOL_VERSION,
            node_id: "node-abc".into(),
            node_name: "workshop box".into(),
            kind: NodeKind::Peer,
            signature: "sig==".into(),
            capabilities: NodeCapabilities {
                capabilities: vec!["code_review".into()],
                strengths: vec![],
                models: vec!["ollama/qwen2.5-coder:7b".into()],
                resources: BTreeMap::from([("gpu".to_string(), "1080".to_string())]),
                locality: Some("same LAN".into()),
            },
            pair_token: None,
        };
        round_trip(&hello);
        // An absent pair token stays absent on the wire (no null noise), and
        // a presented one survives the round trip.
        let text = serde_json::to_string(&hello).unwrap();
        assert!(!text.contains("pair_token"), "{text}");
        let mut with_token = hello.clone();
        with_token.pair_token = Some("tok-1".into());
        round_trip(&with_token);
        round_trip(&HelloAck {
            protocol_version: 1,
            session_id: "sess-1".into(),
        });
    }

    #[test]
    fn capabilities_defaults_to_empty_for_minimal_peers() {
        let caps: NodeCapabilities = serde_json::from_str("{}").unwrap();
        assert_eq!(caps, NodeCapabilities::default());
        let caps: NodeCapabilities =
            serde_json::from_str(r#"{"capabilities":["refactor"],"models":["m1"]}"#).unwrap();
        assert_eq!(caps.capabilities, vec!["refactor".to_string()]);
        assert_eq!(caps.models, vec!["m1".to_string()]);
        assert!(caps.locality.is_none());
    }

    #[test]
    fn assignment_and_lease_round_trip() {
        let assignment = Assignment {
            assignment_id: "a-1".into(),
            run_id: 12,
            work_order_id: 7,
            goal: "wire the parser".into(),
            repo: "/repos/game".into(),
            branch: Some("bionic/parse".into()),
            kind: "implement".into(),
            model: Some("anthropic/claude".into()),
            lease_ttl_secs: 300,
            max_iterations: Some(25),
            max_tokens: Some(500_000),
            execution_level: Some("agent_review".into()),
        };
        round_trip(&assignment);
        // A pre-ADR assignment (no execution_level) deserializes as None —
        // the node fails closed to `ask`.
        let wire = serde_json::to_string(&Assignment {
            execution_level: None,
            ..assignment.clone()
        })
        .unwrap();
        assert!(!wire.contains("execution_level"), "{wire}");
        let parsed: Assignment = serde_json::from_str(&wire).unwrap();
        assert_eq!(parsed.execution_level, None);
        // And the approval request/verdict round-trip (ADR 0028).
        round_trip(&CommandApprovalRequest {
            assignment_id: "a-1".into(),
            run_id: 12,
            argv: vec!["cargo".into(), "test".into()],
            cwd: "/ws".into(),
        });
        round_trip(&CommandApprovalVerdict { approve: false });
        round_trip(&AssignmentAck {
            assignment_id: "a-1".into(),
            lease_id: "l-1".into(),
            lease_expires_in_secs: 300,
        });
        round_trip(&LeaseRenew {
            lease_id: "l-1".into(),
        });
        round_trip(&LeaseRenewAck {
            lease_id: "l-1".into(),
            lease_expires_in_secs: 290,
        });
        round_trip(&Heartbeat {
            node_id: "node-abc".into(),
            active_runs: 2,
        });
        round_trip(&HeartbeatAck {});
        round_trip(&RunControl { run_id: 12 });
        round_trip(&ControlAck { run_id: 12 });
        round_trip(&FetchDiff { run_id: 12 });
        round_trip(&FetchDiffAck {
            diff: "diff --git a/a b/a\n+hi\n".into(),
        });
    }

    #[test]
    fn every_run_event_kind_round_trips() {
        let events = [
            RunEventKind::RunStarted {
                goal: "g".into(),
                model: "m".into(),
            },
            RunEventKind::TurnStarted { iteration: 1 },
            RunEventKind::ContentDelta { text: "hi".into() },
            RunEventKind::ReasoningDelta { text: "hm".into() },
            RunEventKind::ToolCallRequested {
                call_id: "c1".into(),
                name: "read_file".into(),
                arguments: json!({"path": "src/main.rs"}),
            },
            RunEventKind::ToolResult {
                call_id: "c1".into(),
                name: "read_file".into(),
                ok: true,
                output: "fn main() {}".into(),
            },
            RunEventKind::TurnUsage {
                iteration: 1,
                prompt_tokens: 100,
                completion_tokens: 42,
                total_tokens: 142,
            },
            RunEventKind::RunFinished {
                outcome: RunOutcome::FinalAnswer {
                    content: "done".into(),
                },
            },
        ];
        for event in &events {
            let run_event = RunEvent {
                run_id: 5,
                seq: 1,
                event: event.clone(),
            };
            let text = serde_json::to_string(&run_event).unwrap();
            let back: RunEvent = serde_json::from_str(&text).unwrap();
            assert_eq!(back, run_event);
        }
    }

    #[test]
    fn run_event_outcomes_carry_their_variants_on_the_wire() {
        let outcomes = [
            RunOutcome::FinalAnswer {
                content: "ok".into(),
            },
            RunOutcome::Cancelled,
            RunOutcome::BudgetExceeded { used: 99 },
            RunOutcome::MaxIterations { iterations: 10 },
            RunOutcome::ProviderError {
                message: "429".into(),
            },
        ];
        for outcome in &outcomes {
            let event = RunEvent {
                run_id: 1,
                seq: 9,
                event: RunEventKind::RunFinished {
                    outcome: outcome.clone(),
                },
            };
            let text = serde_json::to_string(&event).unwrap();
            assert!(text.contains("\"kind\":\"run_finished\""), "{text}");
            let back: RunEvent = serde_json::from_str(&text).unwrap();
            assert_eq!(back, event);
        }
    }

    #[test]
    fn payloads_serialize_as_jsonrpc_notification_params() {
        let event = RunEvent {
            run_id: 3,
            seq: 1,
            event: RunEventKind::TurnStarted { iteration: 1 },
        };
        let note = Notification::new(method::RUN_EVENT, serde_json::to_value(&event).unwrap());
        let text = serde_json::to_string(&note).unwrap();
        assert!(text.contains("\"method\":\"run.event\""));
        assert!(text.contains("\"kind\":\"turn_started\""));
    }
}
