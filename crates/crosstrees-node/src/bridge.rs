//! Local agent events → wire run events.
//!
//! The local [`AgentEvent`] stream and the wire [`RunEventKind`] deliberately
//! mirror each other (ADR 0020 §2), so this bridge is a faithful narrowing:
//! `usize` iteration counts become fixed-width `u32`, and the harness's
//! nested `Usage` flattens into the protocol's own token fields (the protocol
//! is a leaf crate and defines its own shapes).

use crosstrees_agents_native::{AgentEvent, RunOutcome};
use crosstrees_protocol::messages::{RunEventKind, RunOutcome as WireOutcome};

/// Translate one local agent event into its wire counterpart.
pub fn to_run_event_kind(event: AgentEvent) -> RunEventKind {
    match event {
        AgentEvent::RunStarted { goal, model } => RunEventKind::RunStarted { goal, model },
        AgentEvent::TurnStarted { iteration } => RunEventKind::TurnStarted {
            iteration: iteration as u32,
        },
        AgentEvent::ContentDelta { text } => RunEventKind::ContentDelta { text },
        AgentEvent::ReasoningDelta { text } => RunEventKind::ReasoningDelta { text },
        AgentEvent::ToolCallRequested {
            call_id,
            name,
            arguments,
        } => RunEventKind::ToolCallRequested {
            call_id,
            name,
            arguments,
        },
        AgentEvent::ToolResult {
            call_id,
            name,
            ok,
            output,
        } => RunEventKind::ToolResult {
            call_id,
            name,
            ok,
            output,
        },
        AgentEvent::TurnUsage {
            iteration,
            usage,
            total_tokens,
        } => RunEventKind::TurnUsage {
            iteration: iteration as u32,
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            total_tokens,
        },
        AgentEvent::RunFinished { outcome } => RunEventKind::RunFinished {
            outcome: to_wire_outcome(outcome),
        },
    }
}

/// Translate a local run outcome into its wire counterpart.
pub fn to_wire_outcome(outcome: RunOutcome) -> WireOutcome {
    match outcome {
        RunOutcome::FinalAnswer { content } => WireOutcome::FinalAnswer { content },
        RunOutcome::Cancelled => WireOutcome::Cancelled,
        RunOutcome::BudgetExceeded { used } => WireOutcome::BudgetExceeded { used },
        RunOutcome::MaxIterations { iterations } => WireOutcome::MaxIterations {
            iterations: iterations as u32,
        },
        RunOutcome::ProviderError { message } => WireOutcome::ProviderError { message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crosstrees_harness::Usage;
    use serde_json::json;

    #[test]
    fn every_event_variant_crosses_the_bridge() {
        let events = vec![
            AgentEvent::RunStarted {
                goal: "g".into(),
                model: "m".into(),
            },
            AgentEvent::TurnStarted { iteration: 3 },
            AgentEvent::ContentDelta { text: "hi".into() },
            AgentEvent::ReasoningDelta { text: "hm".into() },
            AgentEvent::ToolCallRequested {
                call_id: "c1".into(),
                name: "read_file".into(),
                arguments: json!({"path": "x"}),
            },
            AgentEvent::ToolResult {
                call_id: "c1".into(),
                name: "read_file".into(),
                ok: true,
                output: "contents".into(),
            },
            AgentEvent::TurnUsage {
                iteration: 1,
                usage: Usage {
                    prompt_tokens: 10,
                    completion_tokens: 5,
                },
                total_tokens: 15,
            },
            AgentEvent::RunFinished {
                outcome: RunOutcome::FinalAnswer {
                    content: "done".into(),
                },
            },
        ];
        for event in events {
            // The bridge is total; every variant must cross without panic and
            // survive JSON serialization on the wire shape.
            let wire = to_run_event_kind(event);
            let text = serde_json::to_string(&wire).unwrap();
            assert!(text.contains("\"kind\""), "{text}");
        }
    }

    #[test]
    fn usage_flattens_and_outcomes_narrow() {
        let wire = to_run_event_kind(AgentEvent::TurnUsage {
            iteration: 2,
            usage: Usage {
                prompt_tokens: 100,
                completion_tokens: 40,
            },
            total_tokens: 140,
        });
        match wire {
            RunEventKind::TurnUsage {
                iteration,
                prompt_tokens,
                completion_tokens,
                total_tokens,
            } => {
                assert_eq!(iteration, 2);
                assert_eq!(prompt_tokens, 100);
                assert_eq!(completion_tokens, 40);
                assert_eq!(total_tokens, 140);
            }
            other => panic!("expected turn usage, got {other:?}"),
        }

        assert_eq!(
            to_wire_outcome(RunOutcome::MaxIterations { iterations: 7 }),
            WireOutcome::MaxIterations { iterations: 7 }
        );
        assert_eq!(
            to_wire_outcome(RunOutcome::Cancelled),
            WireOutcome::Cancelled
        );
    }
}
