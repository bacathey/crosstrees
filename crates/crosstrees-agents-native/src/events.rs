//! Run events: the stream the loop emits for spectate views and persistence.
//!
//! Every operator-visible moment in a run becomes an [`AgentEvent`]; the UI
//! renders them live and the store persists them as `run_events` rows.

use serde::Serialize;
use serde_json::Value;

use crosstrees_harness::Usage;

/// Why a run stopped.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunOutcome {
    /// The model stopped calling tools and produced a final answer.
    FinalAnswer {
        /// The model's last text output.
        content: String,
    },
    /// The operator killed the run.
    Cancelled,
    /// A token budget was exceeded (ADR 0014 — deterministic stop).
    BudgetExceeded {
        /// Tokens charged before the stop.
        used: u64,
    },
    /// The iteration cap was reached without a final answer.
    MaxIterations {
        /// Iterations performed.
        iterations: usize,
    },
    /// The provider failed in a way that ended the run.
    ProviderError {
        /// Rendered error detail.
        message: String,
    },
}

/// Events emitted by a live run, in order.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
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
        iteration: usize,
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
    /// Token accounting for one turn.
    TurnUsage {
        /// 1-based iteration number.
        iteration: usize,
        /// This turn's usage.
        usage: Usage,
        /// Run total after charging this turn.
        total_tokens: u64,
    },
    /// The run ended.
    RunFinished {
        /// Why it stopped.
        outcome: RunOutcome,
    },
}
