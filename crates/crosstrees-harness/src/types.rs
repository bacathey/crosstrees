//! Provider-agnostic harness types. The single vocabulary every provider
//! adapter translates to and from.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Identifies a configured provider installation.
pub type ProviderId = String;

/// Which provider dialect an endpoint speaks.
///
/// One trait, many adapters (ARCHITECTURE §3): the run manager picks the
/// adapter by kind, and everything downstream is dialect-agnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderKind {
    /// OpenAI-compatible `chat/completions` (OpenAI, Ollama, llama.cpp,
    /// LM Studio, …).
    #[default]
    OpenAi,
    /// Anthropic Messages API (Claude).
    Anthropic,
}

impl ProviderKind {
    /// Parse a UI/operator-supplied string; empty means the default
    /// ([`ProviderKind::OpenAi`]). Unknown values are `None`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "openai" | "openai-compat" | "openai_compat" => Some(Self::OpenAi),
            "anthropic" | "claude" => Some(Self::Anthropic),
            _ => None,
        }
    }

    /// Short label used in provider ids and budget keys.
    pub fn key(self) -> &'static str {
        match self {
            Self::OpenAi => "openai-compat",
            Self::Anthropic => "anthropic",
        }
    }
}

impl std::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

/// A model offered by a provider.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Provider-native model identifier (used in requests).
    pub id: String,
    /// Human-facing name, when the provider supplies one.
    pub display_name: Option<String>,
}

/// One message in a conversation. Tool-calling shape mirrors the
/// OpenAI-compatible convention (assistant `tool_calls`, `tool` replies).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    /// Operator/system-injected instruction.
    System(String),
    /// Human or orchestrator text.
    User(String),
    /// Model output; may carry requested tool calls.
    Assistant {
        /// Text content (may be empty when the turn is tool-call-only).
        content: String,
        /// Tool calls requested by the model.
        tool_calls: Vec<ToolCall>,
    },
    /// Result of executing a tool call, keyed by call id.
    Tool {
        /// The `ToolCall.id` this result answers.
        call_id: String,
        /// Tool name (for models that require it on tool messages).
        name: String,
        /// Tool output, as text.
        content: String,
    },
}

/// A tool the model may invoke.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    /// Tool name as the model sees it.
    pub name: String,
    /// What the tool does (shown to the model).
    pub description: String,
    /// JSON Schema for the arguments object.
    pub parameters: Value,
}

/// A tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Provider-assigned (or synthesized) call id.
    pub id: String,
    /// Tool name.
    pub name: String,
    /// Parsed arguments object.
    pub arguments: Value,
}

/// A completion request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionRequest {
    /// Model to run.
    pub model: String,
    /// Conversation so far (system messages allowed inline).
    pub messages: Vec<Message>,
    /// Tools available this turn.
    pub tools: Vec<ToolSpec>,
    /// Cap on generated tokens, when set.
    pub max_tokens: Option<u32>,
    /// Sampling temperature, when set.
    pub temperature: Option<f32>,
}

/// Token accounting for one completion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Prompt-side tokens.
    pub prompt_tokens: u64,
    /// Generated tokens.
    pub completion_tokens: u64,
}

impl Usage {
    /// Total tokens charged against budgets.
    pub fn total(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// Provider health, as reported by [`crate::ModelProvider::health`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Health {
    /// The endpoint answered as expected.
    Healthy {
        /// Human-readable detail (model count, version, …).
        detail: String,
    },
    /// The endpoint is present but not serving.
    Unhealthy {
        /// Why it is considered unhealthy.
        reason: String,
    },
}

/// Streaming events emitted by a completion.
///
/// Tool-call deltas are index-addressed: consumers aggregate by `index`
/// until the stream ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StreamEvent {
    /// Increment of visible assistant text.
    ContentDelta(String),
    /// Increment of the model's reasoning/thinking stream (when exposed).
    ReasoningDelta(String),
    /// A new tool call began at the given delta index.
    ToolCallStart {
        /// Delta index (aggregation key).
        index: u32,
        /// Call id, when the provider sends it up front.
        call_id: Option<String>,
        /// Tool name, when the provider sends it up front.
        name: Option<String>,
    },
    /// Increment of a tool call's serialized arguments JSON.
    ToolCallArgumentsDelta {
        /// Delta index (aggregation key).
        index: u32,
        /// JSON text fragment.
        arguments: String,
    },
    /// Token usage, when the provider reports it mid- or post-stream.
    Usage(Usage),
    /// The stream completed normally.
    Done,
}
