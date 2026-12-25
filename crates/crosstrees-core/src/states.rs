//! Control-plane state machines (ARCHITECTURE §4). Pure logic: no IO, no
//! dependencies. The store persists status strings; every status change
//! passes through [`transition`] so the graphs below are the single source
//! of truth for what is legal.

use serde::{Deserialize, Serialize};

/// A transition that the state machine forbids.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("illegal transition {from} -> {to}: {reason}")]
pub struct TransitionError {
    /// The state we are leaving.
    pub from: String,
    /// The state we tried to enter.
    pub to: String,
    /// Why it is illegal.
    pub reason: String,
}

/// Work order lifecycle: `draft → planned → approved → dispatched → running
/// → review → done | failed | cancelled`. Cancellation is available from any
/// non-terminal state; `review → running` is the rework loop; `running →
/// dispatched` is a retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrderStatus {
    /// Authoring; not yet decomposed into an executable shape.
    Draft,
    /// Decomposed and attached to a plan, awaiting approval.
    Planned,
    /// Approved by the operator; sits in the ready-queue.
    Approved,
    /// Assigned to a worker, not yet executing.
    Dispatched,
    /// A run is executing it.
    Running,
    /// Work produced; awaiting review/closeout with evidence.
    Review,
    /// Closed: acceptance criteria met, evidence attached.
    Done,
    /// Closed: failed beyond retry.
    Failed,
    /// Closed by operator or orchestrator.
    Cancelled,
}

impl WorkOrderStatus {
    /// Terminal states admit no further transitions.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }

    /// Whether this order can be picked up by the scheduler.
    pub fn is_dispatchable(self) -> bool {
        matches!(self, Self::Approved | Self::Dispatched)
    }

    /// Parse a persisted status string.
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }

    /// The persisted string form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Planned => "planned",
            Self::Approved => "approved",
            Self::Dispatched => "dispatched",
            Self::Running => "running",
            Self::Review => "review",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Legal work-order transitions: `from` → list of `to`.
fn wo_edges() -> &'static [(WorkOrderStatus, &'static [WorkOrderStatus])] {
    use WorkOrderStatus::*;
    &[
        (Draft, &[Planned, Cancelled]),
        (Planned, &[Approved, Draft, Cancelled]),
        (Approved, &[Dispatched, Planned, Cancelled]),
        (Dispatched, &[Running, Approved, Cancelled]),
        (Running, &[Review, Dispatched, Failed, Cancelled]),
        (Review, &[Done, Running, Failed, Cancelled]),
        (Done, &[]),
        (Failed, &[]),
        (Cancelled, &[]),
    ]
}

/// Plan lifecycle: `draft → in-review → approved → executing → completed |
/// amended`; an amendment re-enters review.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    /// Being authored.
    Draft,
    /// Awaiting operator approval.
    InReview,
    /// Approved; releases its work orders to the ready-queue.
    Approved,
    /// Its work orders are executing.
    Executing,
    /// All work orders closed.
    Completed,
    /// An amendment was proposed; goes back to review.
    Amended,
}

impl PlanStatus {
    /// Parse a persisted status string.
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }

    /// The persisted string form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::InReview => "in_review",
            Self::Approved => "approved",
            Self::Executing => "executing",
            Self::Completed => "completed",
            Self::Amended => "amended",
        }
    }

    /// Whether the plan's approval gates dispatch of its work orders.
    pub fn is_approved_enough(self) -> bool {
        matches!(self, Self::Approved | Self::Executing)
    }
}

fn plan_edges() -> &'static [(PlanStatus, &'static [PlanStatus])] {
    use PlanStatus::*;
    &[
        (Draft, &[InReview]),
        (InReview, &[Approved, Draft]),
        (Approved, &[Executing]),
        (Executing, &[Completed, Amended]),
        (Completed, &[]),
        (Amended, &[InReview]),
    ]
}

/// Defect lifecycle: `open → triaged → scheduled → resolved | wont-fix`.
/// A defect that escapes the merge gate is a Bug (ADR 0017) and drives rework
/// work orders through re-evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefectStatus {
    /// Reported, not yet assessed.
    Open,
    /// Assessed: real, and severity assigned.
    Triaged,
    /// A rework work order exists for it.
    Scheduled,
    /// Fixed and verified.
    Resolved,
    /// Accepted, not fixing.
    WontFix,
}

impl DefectStatus {
    /// Parse a persisted status string.
    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }

    /// The persisted string form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Triaged => "triaged",
            Self::Scheduled => "scheduled",
            Self::Resolved => "resolved",
            Self::WontFix => "wont_fix",
        }
    }
}

fn defect_edges() -> &'static [(DefectStatus, &'static [DefectStatus])] {
    use DefectStatus::*;
    &[
        (Open, &[Triaged, WontFix]),
        (Triaged, &[Scheduled, WontFix]),
        (Scheduled, &[Resolved]),
        (Resolved, &[]),
        (WontFix, &[]),
    ]
}

/// Validate a work-order transition against the state machine.
pub fn transition(
    from: WorkOrderStatus,
    to: WorkOrderStatus,
) -> Result<WorkOrderStatus, TransitionError> {
    if from.is_terminal() {
        return Err(TransitionError {
            from: from.as_str().into(),
            to: to.as_str().into(),
            reason: "terminal states admit no transitions".into(),
        });
    }
    let edges = wo_edges();
    let ok = edges
        .iter()
        .find(|(s, _)| *s == from)
        .map(|(_, targets)| targets.contains(&to))
        .unwrap_or(false);
    if ok {
        Ok(to)
    } else {
        Err(TransitionError {
            from: from.as_str().into(),
            to: to.as_str().into(),
            reason: "not an edge in the work-order state machine".into(),
        })
    }
}

/// Validate a plan transition.
pub fn transition_plan(from: PlanStatus, to: PlanStatus) -> Result<PlanStatus, TransitionError> {
    let edges = plan_edges();
    let ok = edges
        .iter()
        .find(|(s, _)| *s == from)
        .map(|(_, targets)| targets.contains(&to))
        .unwrap_or(false);
    if ok {
        Ok(to)
    } else {
        Err(TransitionError {
            from: from.as_str().into(),
            to: to.as_str().into(),
            reason: "not an edge in the plan state machine".into(),
        })
    }
}

/// Validate a defect transition.
pub fn transition_defect(
    from: DefectStatus,
    to: DefectStatus,
) -> Result<DefectStatus, TransitionError> {
    let edges = defect_edges();
    let ok = edges
        .iter()
        .find(|(s, _)| *s == from)
        .map(|(_, targets)| targets.contains(&to))
        .unwrap_or(false);
    if ok {
        Ok(to)
    } else {
        Err(TransitionError {
            from: from.as_str().into(),
            to: to.as_str().into(),
            reason: "not an edge in the defect state machine".into(),
        })
    }
}

/// The closeout gate (ARCHITECTURE §4): a work order closes as `done` only
/// with evidence attached. `Done` is only reachable from `Review` in the
/// state machine, so every close passes through here.
pub fn require_closeout_evidence(has_evidence: bool) -> Result<(), String> {
    if has_evidence {
        Ok(())
    } else {
        Err("closeout gate: attach evidence before closing".into())
    }
}

/// The pre-PR review gate (roadmap: checkpoints): a work order in `review`
/// may only close as `done` once its review gate has been decided (approved).
/// The gate itself is a `review_gate` checkpoint; this is the pure check the
/// closeout paths (manager + orchestrator) apply before closing.
pub fn require_review_gate_cleared(open_review_gates: usize) -> Result<(), String> {
    if open_review_gates == 0 {
        Ok(())
    } else {
        Err("review gate: approve the pre-PR review checkpoint before closing".into())
    }
}

/// The design-review gate (ADR 0027): a work order that declares itself a
/// major module may not start implementation work until a `design_review`
/// gate for it has been decided **approved**. The gate itself is a
/// `design_review` checkpoint; this is the pure check the dispatch pass and
/// the implement-run start apply before letting work begin.
pub fn require_design_review(
    major_module: bool,
    approved_design_reviews: usize,
) -> Result<(), String> {
    if !major_module || approved_design_reviews > 0 {
        Ok(())
    } else {
        Err("design review gate (ADR 0027): major modules require a decided design review before work starts".into())
    }
}

/// The mandatory-tests gate (ADR 0017): a work order closes only with test
/// evidence — either recorded `test_output` (tests ran) or a passed
/// `test_review` (a dissimilar model reviewed coverage/efficacy/gaps). Any
/// other evidence (PR links, screenshots) does not substitute.
pub fn require_test_evidence(kinds: &[String]) -> Result<(), String> {
    if kinds
        .iter()
        .any(|k| k == "test_output" || k == "test_review")
    {
        Ok(())
    } else {
        Err("test gate (ADR 0017): attach test evidence (test_output) or pass a test review before closing".into())
    }
}

/// The spike closeout gate (ADR 0008 §1): a spike is time-boxed exploration
/// producing findings/decisions, not merged code — it closes with `findings`
/// evidence recording what the exploration decided.
pub fn require_spike_closeout(kinds: &[String]) -> Result<(), String> {
    if kinds.iter().any(|k| k == "findings") {
        Ok(())
    } else {
        Err("spike gate (ADR 0008): a spike closes with findings evidence — record the findings/decision it produced".into())
    }
}

/// The full closeout check for a work order of the given kind, in gate order
/// (ADR 0008 pipeline + ADR 0017 mandatory tests): any close needs evidence;
/// tasks need test evidence, spikes need findings evidence; and the pre-PR
/// review gate must be cleared. The closeout paths (manager + orchestrator)
/// apply exactly this sequence.
pub fn require_closeout_for(
    work_order_kind: &str,
    evidence_kinds: &[String],
    open_review_gates: usize,
) -> Result<(), String> {
    require_closeout_evidence(!evidence_kinds.is_empty())?;
    if work_order_kind == "spike" {
        require_spike_closeout(evidence_kinds)?;
    } else {
        require_test_evidence(evidence_kinds)?;
    }
    require_review_gate_cleared(open_review_gates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closeout_gate_requires_evidence() {
        assert!(require_closeout_evidence(true).is_ok());
        let err = require_closeout_evidence(false).unwrap_err();
        assert!(err.contains("closeout gate"), "{err}");
    }

    #[test]
    fn review_gate_must_be_cleared_before_close() {
        assert!(require_review_gate_cleared(0).is_ok());
        let err = require_review_gate_cleared(1).unwrap_err();
        assert!(err.contains("review gate"), "{err}");
    }

    #[test]
    fn design_review_gates_major_modules_only() {
        // ADR 0027: ordinary work is never gated.
        assert!(require_design_review(false, 0).is_ok());
        // A major module without a decided approved design review is refused.
        let err = require_design_review(true, 0).unwrap_err();
        assert!(err.contains("design review gate"), "{err}");
        // One approved decision clears it.
        assert!(require_design_review(true, 1).is_ok());
    }

    #[test]
    fn spike_closeout_requires_findings() {
        let s = |v: &str| v.to_string();
        let err = require_spike_closeout(&[s("test_output")]).unwrap_err();
        assert!(err.contains("spike gate"), "{err}");
        assert!(require_spike_closeout(&[s("findings")]).is_ok());
    }

    #[test]
    fn closeout_for_applies_kind_specific_gates_in_order() {
        let s = |v: &str| v.to_string();
        // No evidence at all: the closeout gate speaks first.
        let err = require_closeout_for("task", &[], 0).unwrap_err();
        assert!(err.contains("closeout gate"), "{err}");
        // Task: non-test evidence does not pass the test gate.
        let err = require_closeout_for("task", &[s("pr_link")], 0).unwrap_err();
        assert!(err.contains("test gate"), "{err}");
        // Spike: findings pass; test evidence does not substitute.
        assert!(require_closeout_for("spike", &[s("findings")], 0).is_ok());
        let err = require_closeout_for("spike", &[s("test_output")], 0).unwrap_err();
        assert!(err.contains("spike gate"), "{err}");
        // Review gate still applies to both kinds.
        let err = require_closeout_for("task", &[s("test_output")], 1).unwrap_err();
        assert!(err.contains("review gate"), "{err}");
    }

    #[test]
    fn test_gate_requires_test_evidence() {
        let s = |v: &str| v.to_string();
        assert!(require_test_evidence(&[s("pr_link")]).is_err());
        assert!(require_test_evidence(&[]).is_err());
        assert!(require_test_evidence(&[s("test_output")]).is_ok());
        assert!(require_test_evidence(&[s("pr_link"), s("test_review")]).is_ok());
    }

    #[test]
    fn happy_path_work_order() {
        let path = [
            WorkOrderStatus::Draft,
            WorkOrderStatus::Planned,
            WorkOrderStatus::Approved,
            WorkOrderStatus::Dispatched,
            WorkOrderStatus::Running,
            WorkOrderStatus::Review,
            WorkOrderStatus::Done,
        ];
        for w in path.windows(2) {
            assert_eq!(transition(w[0], w[1]).unwrap(), w[1]);
        }
    }

    #[test]
    fn cancel_is_available_until_terminal() {
        for s in [
            WorkOrderStatus::Draft,
            WorkOrderStatus::Planned,
            WorkOrderStatus::Approved,
            WorkOrderStatus::Dispatched,
            WorkOrderStatus::Running,
            WorkOrderStatus::Review,
        ] {
            assert!(transition(s, WorkOrderStatus::Cancelled).is_ok(), "{s:?}");
        }
        for s in [
            WorkOrderStatus::Done,
            WorkOrderStatus::Failed,
            WorkOrderStatus::Cancelled,
        ] {
            assert!(transition(s, WorkOrderStatus::Draft).is_err(), "{s:?}");
        }
    }

    #[test]
    fn rework_and_retry_loops() {
        // review → running: changes requested (rework).
        assert!(transition(WorkOrderStatus::Review, WorkOrderStatus::Running).is_ok());
        // running → dispatched: retry.
        assert!(transition(WorkOrderStatus::Running, WorkOrderStatus::Dispatched).is_ok());
        // Skipping ahead is illegal: draft cannot jump to running.
        assert!(transition(WorkOrderStatus::Draft, WorkOrderStatus::Running).is_err());
    }

    #[test]
    fn status_round_trips_through_strings() {
        assert_eq!(WorkOrderStatus::parse("in_review"), None);
        assert_eq!(
            WorkOrderStatus::parse("review"),
            Some(WorkOrderStatus::Review)
        );
        assert_eq!(PlanStatus::parse("in_review"), Some(PlanStatus::InReview));
        assert_eq!(DefectStatus::parse("wont_fix"), Some(DefectStatus::WontFix));
        assert_eq!(WorkOrderStatus::Cancelled.as_str(), "cancelled");
    }

    #[test]
    fn plan_lifecycle_with_amendment_loop() {
        assert!(transition_plan(PlanStatus::Draft, PlanStatus::InReview).is_ok());
        assert!(transition_plan(PlanStatus::InReview, PlanStatus::Approved).is_ok());
        assert!(transition_plan(PlanStatus::Approved, PlanStatus::Executing).is_ok());
        assert!(transition_plan(PlanStatus::Executing, PlanStatus::Amended).is_ok());
        // Amendments re-enter review rather than approving themselves.
        assert!(transition_plan(PlanStatus::Amended, PlanStatus::InReview).is_ok());
        assert!(transition_plan(PlanStatus::Amended, PlanStatus::Executing).is_err());
        assert!(transition_plan(PlanStatus::Completed, PlanStatus::Amended).is_err());
        assert!(PlanStatus::Approved.is_approved_enough());
        assert!(PlanStatus::Executing.is_approved_enough());
        assert!(!PlanStatus::InReview.is_approved_enough());
    }

    #[test]
    fn defect_lifecycle() {
        assert!(transition_defect(DefectStatus::Open, DefectStatus::Triaged).is_ok());
        assert!(transition_defect(DefectStatus::Triaged, DefectStatus::Scheduled).is_ok());
        assert!(transition_defect(DefectStatus::Scheduled, DefectStatus::Resolved).is_ok());
        assert!(transition_defect(DefectStatus::Open, DefectStatus::WontFix).is_ok());
        // A scheduled defect must be resolved, not dismissed.
        assert!(transition_defect(DefectStatus::Scheduled, DefectStatus::WontFix).is_err());
    }

    #[test]
    fn dispatchability() {
        assert!(WorkOrderStatus::Approved.is_dispatchable());
        assert!(WorkOrderStatus::Dispatched.is_dispatchable());
        assert!(!WorkOrderStatus::Running.is_dispatchable());
        assert!(!WorkOrderStatus::Done.is_dispatchable());
    }
}
