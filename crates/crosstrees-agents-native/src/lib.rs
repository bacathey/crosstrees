//! crosstrees-agents-native — the Crosstrees-native agent: goal → tool-calling
//! loop → termination, with budgets, operator controls, and sandboxed tools.
//!
//! Agents run in a managed git worktree on a dedicated feature branch
//! (ADR 0006); landing (push/PR) stays orchestrator-owned. Must not depend
//! on Tauri (ADR 0018).

pub mod agent_loop;
pub mod control;
pub mod events;
pub mod landing;
pub mod orchestrator;
pub mod planning;
pub mod policy;
pub mod safety;
pub mod tools;
pub mod workspace;

pub use agent_loop::{run_agent, AgentConfig, Budgets, RunSpec, DEFAULT_SYSTEM_PROMPT};
pub use control::RunControl;
pub use events::{AgentEvent, RunOutcome};
pub use orchestrator::{Orchestrator, OrchestratorConfig, SetupPhase};
pub use planning::{parse_sizing_verdicts, settle_sizing, SizingOutcome, SizingVerdict};
pub use safety::BLOCK_MARKER;
pub use tools::{default_tools, Tool, ToolContext, ToolError};
pub use workspace::{RunWorkspace, WorkspaceError};
