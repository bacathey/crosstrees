//! crosstrees-core — Control plane: state machines, blockers, scheduler and
//! dispatch policies, re-evaluation verdicts. Pure logic, no IO, no Tauri
//! (ADR 0002/0018); the store persists what these modules validate, and the
//! orchestrator agent (agents-native) drives them with model judgment.

pub mod blockers;
pub mod coverage;
pub mod firewall;
pub mod policy;
pub mod reevaluation;
pub mod sizing;
pub mod states;

pub use blockers::{Blocker, BlockerKind};
pub use coverage::{valid_coverage_dimension, CoverageStatus, COVERAGE_DIMENSIONS};
pub use firewall::{merge_patterns, path_is_sensitive, scan_payload, DEFAULT_SENSITIVE_PATTERNS};
pub use policy::{
    decide, is_major_module, model_family, models_are_dissimilar, parse_resource_map,
    resources_satisfied, validate_estimate, DispatchDecision, DispatchPolicyKind, ReadyOrder,
    WorkerPick, WorkerProfile, ESTIMATE_CONFIDENCES,
};
pub use reevaluation::{baseline_verdict, ReevaluationVerdict};
pub use sizing::{
    consensus, spread_steps, valid_vote, Consensus, SizingVote, POKER_SCALE, TSHIRT_SCALE,
    VOTER_ROLES,
};
pub use states::{
    require_closeout_evidence, require_closeout_for, require_design_review,
    require_review_gate_cleared, require_spike_closeout, require_test_evidence, transition,
    transition_defect, transition_plan, DefectStatus, PlanStatus, TransitionError, WorkOrderStatus,
};
