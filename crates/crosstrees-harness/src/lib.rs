//! crosstrees-harness — Model/agent harness: provider abstraction, local
//! engine management, budgets. Must not depend on Tauri (ADR 0002/0018).
//!
//! The harness exposes model completion/tool-calling behind one
//! provider-agnostic interface ([`ModelProvider`]) and enforces budgets in
//! code (ADR 0014's deterministic layer).

pub mod budgets;
pub mod error;
pub mod openai;
pub mod provider;
pub mod supervise;
pub mod types;

pub use budgets::{ProviderBudget, RunBudget};
pub use error::HarnessError;
pub use openai::{OpenAiConfig, OpenAiProvider};
pub use provider::ModelProvider;
pub use supervise::{
    HealthCheck, ManagedHandle, ProcessSpec, ProcessState, SupervisionEvent, Supervisor,
};
pub use types::{
    CompletionRequest, Health, Message, ModelInfo, ProviderId, StreamEvent, ToolCall, ToolSpec,
    Usage,
};
