//! Re-evaluation (ADR 0005, ARCHITECTURE §4): at every run/work-order
//! completion the orchestrator inspects outcomes and emits a verdict —
//! `continue`, `redecompose`, `rework`, or `amend`. Every verdict is logged
//! with its evidence. The orchestrator's judgment is model-driven, but the
//! verdict vocabulary and the fallback baseline are deterministic code.

use serde::{Deserialize, Serialize};

/// The orchestrator's verdict at a phase/run boundary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum ReevaluationVerdict {
    /// Work continues as planned.
    Continue,
    /// Split the work order further; `guidance` says how.
    Redecompose {
        /// Guidance for the decomposition.
        guidance: String,
    },
    /// Spawn rework work orders; `summary` describes what went wrong.
    Rework {
        /// What needs rework, in the orchestrator's words.
        summary: String,
    },
    /// Propose a plan revision (re-enters review); `guidance` says what to
    /// change.
    Amend {
        /// Guidance for the amendment.
        guidance: String,
    },
}

impl ReevaluationVerdict {
    /// The verdict kind, for the dispatch log.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Redecompose { .. } => "redecompose",
            Self::Rework { .. } => "rework",
            Self::Amend { .. } => "amend",
        }
    }

    /// Parse a verdict from the orchestrator model's JSON output.
    ///
    /// Accepts `{"verdict":"continue"}` or the tagged forms with payloads,
    /// e.g. `{"verdict":"rework","summary":"tests fail on linux"}`.
    pub fn parse_model_json(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
        let verdict = value.get("verdict")?.as_str()?;
        match verdict {
            "continue" => Some(Self::Continue),
            "redecompose" => Some(Self::Redecompose {
                guidance: value
                    .get("guidance")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }),
            "rework" => Some(Self::Rework {
                summary: value
                    .get("summary")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }),
            "amend" => Some(Self::Amend {
                guidance: value
                    .get("guidance")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }),
            _ => None,
        }
    }
}

/// Deterministic fallback baseline when the orchestrator model is unavailable
/// or emits an unusable verdict: the pipeline must never stall on a broken
/// judgment call.
pub fn baseline_verdict(run_outcome: &str) -> ReevaluationVerdict {
    match run_outcome {
        "final_answer" => ReevaluationVerdict::Continue,
        "cancelled" => ReevaluationVerdict::Continue,
        // A failed run drives rework without manual triage (exit criteria).
        _ => ReevaluationVerdict::Rework {
            summary: format!("run ended with outcome `{run_outcome}`; needs rework"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_verdict_json() {
        assert_eq!(
            ReevaluationVerdict::parse_model_json(r#"{"verdict":"continue"}"#),
            Some(ReevaluationVerdict::Continue)
        );
        assert_eq!(
            ReevaluationVerdict::parse_model_json(
                r#"{"verdict":"rework","summary":"broken on linux"}"#
            ),
            Some(ReevaluationVerdict::Rework {
                summary: "broken on linux".into()
            })
        );
        assert_eq!(
            ReevaluationVerdict::parse_model_json(
                r#"{"verdict": "redecompose", "guidance": "split by module"}"#
            ),
            Some(ReevaluationVerdict::Redecompose {
                guidance: "split by module".into()
            })
        );
        // Missing payload defaults to empty, not a parse failure.
        assert_eq!(
            ReevaluationVerdict::parse_model_json(r#"{"verdict":"amend"}"#),
            Some(ReevaluationVerdict::Amend {
                guidance: String::new()
            })
        );
        assert_eq!(
            ReevaluationVerdict::parse_model_json(r#"{"verdict":"explode"}"#),
            None
        );
        assert_eq!(ReevaluationVerdict::parse_model_json("not json"), None);
    }

    #[test]
    fn baseline_maps_outcomes() {
        assert_eq!(
            baseline_verdict("final_answer"),
            ReevaluationVerdict::Continue
        );
        assert!(matches!(
            baseline_verdict("budget_exceeded"),
            ReevaluationVerdict::Rework { .. }
        ));
    }

    #[test]
    fn verdict_kind_labels() {
        assert_eq!(ReevaluationVerdict::Continue.kind(), "continue");
        assert_eq!(
            ReevaluationVerdict::Rework {
                summary: String::new()
            }
            .kind(),
            "rework"
        );
    }
}
