//! Blockers (ARCHITECTURE §4.2): every stall produces a structured blocker —
//! dependency wait, clarification request, resource wait, budget halt, or a
//! failed check — surfaced on the bird's-eye view until resolved. Pure data;
//! the store persists (the `checkpoints` table backs these).

use serde::{Deserialize, Serialize};

/// What is blocking work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockerKind {
    /// Waiting on dependency work orders.
    DependencyWait,
    /// A question for the operator; the run blocks safely until answered.
    Clarification,
    /// Waiting on hardware/local/shared resources or network (ADR 0010).
    ResourceWait,
    /// A budget halt: run or provider token cap reached.
    BudgetHalt,
    /// A check failed (test, review, merge gate).
    FailedCheck,
}

impl BlockerKind {
    /// Parse a persisted kind string.
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }

    /// The persisted string form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DependencyWait => "dependency_wait",
            Self::Clarification => "clarification",
            Self::ResourceWait => "resource_wait",
            Self::BudgetHalt => "budget_halt",
            Self::FailedCheck => "failed_check",
        }
    }
}

/// One structured blocker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blocker {
    /// Row id.
    pub id: i64,
    /// What kind of stall this is.
    pub kind: BlockerKind,
    /// The blocked work order, when known.
    pub work_order_id: Option<i64>,
    /// The blocked run, when known.
    pub run_id: Option<i64>,
    /// The blocker detail — for [`BlockerKind::Clarification`], the question.
    pub detail: String,
    /// Whether the blocker has been resolved.
    pub resolved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_round_trip() {
        for k in [
            BlockerKind::DependencyWait,
            BlockerKind::Clarification,
            BlockerKind::ResourceWait,
            BlockerKind::BudgetHalt,
            BlockerKind::FailedCheck,
        ] {
            assert_eq!(BlockerKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(BlockerKind::parse("nonsense"), None);
    }

    #[test]
    fn clarification_carries_the_question() {
        let b = Blocker {
            id: 1,
            kind: BlockerKind::Clarification,
            work_order_id: Some(7),
            run_id: None,
            detail: "Which license should the header use?".into(),
            resolved: false,
        };
        assert!(!b.resolved);
        assert!(b.detail.contains("license"));
    }
}
