//! Command execution policy (ADR 0028): how `run_command` calls are gated
//! before they execute. The policy travels with the tool context; the
//! approver is injected by the caller (the shell wires a store-backed,
//! operator-notifying approver), keeping this crate database-free.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// How commands are gated for a project (ADR 0028).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLevel {
    /// Every command waits for the operator (fail-closed default).
    #[default]
    Ask,
    /// The coordinator model reviews each command and votes approve/deny.
    AgentReview,
    /// Commands execute without a per-command gate (the ADR 0026
    /// destructive-op guard still applies).
    AllowAll,
}

impl ExecutionLevel {
    /// Parse the store's wire form.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ask" => Some(ExecutionLevel::Ask),
            "agent_review" => Some(ExecutionLevel::AgentReview),
            "allow_all" => Some(ExecutionLevel::AllowAll),
            _ => None,
        }
    }

    /// The store's wire form.
    pub fn as_str(&self) -> &'static str {
        match self {
            ExecutionLevel::Ask => "ask",
            ExecutionLevel::AgentReview => "agent_review",
            ExecutionLevel::AllowAll => "allow_all",
        }
    }
}

/// Decides whether a gated command may execute. `false` (or an error at
/// the caller) refuses the command — refusals fail closed.
#[async_trait]
pub trait CommandApprover: Send + Sync {
    /// Approve (`true`) or deny (`false`) the command.
    async fn approve(&self, argv: &[String], cwd: &Path) -> bool;
}

/// The policy a run's tools enforce: a level plus the channel that gates
/// non-`AllowAll` levels.
#[derive(Clone, Default)]
pub struct ExecutionPolicy {
    pub level: ExecutionLevel,
    pub approver: Option<Arc<dyn CommandApprover>>,
}

impl ExecutionPolicy {
    /// Ungated execution. Only for callers with no shell commands to gate
    /// (e.g. control-plane tool sets) or tests; production resolves the
    /// project's level (ADR 0028).
    pub fn allow_all() -> Self {
        ExecutionPolicy {
            level: ExecutionLevel::AllowAll,
            approver: None,
        }
    }

    /// A gated policy at the given level.
    pub fn gated(level: ExecutionLevel, approver: Arc<dyn CommandApprover>) -> Self {
        ExecutionPolicy {
            level,
            approver: Some(approver),
        }
    }

    /// Whether commands require the approver before execution.
    pub fn requires_gate(&self) -> bool {
        !matches!(self.level, ExecutionLevel::AllowAll)
    }
}
