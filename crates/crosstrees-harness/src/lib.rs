//! crosstrees-harness — Model/agent harness: provider abstraction, local
//! engine management, budgets. Must not depend on Tauri (ADR 0002/0018).
//!
//! The harness exposes model completion/tool-calling behind one
//! provider-agnostic interface ([`ModelProvider`]) and enforces budgets in
//! code (ADR 0014's deterministic layer).

pub mod anthropic;
pub mod budgets;
pub mod engine;
pub mod error;
pub mod gguf;
pub mod hardware;
pub mod hf;
pub mod openai;
pub mod provider;
pub mod supervise;
pub mod tls;
pub mod tuning;
pub mod types;

pub use anthropic::{AnthropicConfig, AnthropicProvider, DEFAULT_BASE_URL as ANTHROPIC_BASE_URL};
pub use budgets::{ProviderBudget, RunBudget};
pub use engine::{
    all_engine_status, detect_engine_for_model, engine_for_base_url, probe_models,
    shared_engine_manager, EngineKind, EngineManager, EngineStatus, EngineUpdate,
    StartEngineOptions, UpdateFeed, LLAMA_CPP_DEFAULT_PORT,
};
pub use error::HarnessError;
pub use gguf::{
    inspect as gguf_inspect, parse_header as gguf_parse_header, GgufError, ModelFingerprint,
};
pub use hardware::{collect as hardware_snapshot, GpuInfo, HardwareSnapshot};
pub use hf::{HfClient, HfModel, HfModelFile, HfModelMetadata};
pub use openai::{OpenAiConfig, OpenAiProvider};
pub use provider::ModelProvider;
pub use supervise::{
    HealthCheck, ManagedHandle, ProcessSpec, ProcessState, SupervisionEvent, Supervisor,
};
pub use tls::ensure_ring_provider;
pub use tuning::{
    llama_cpp_flags, recommend, GpuLayerSetting, Tuning, LLAMA_CPP_FA_VALUE_BUILD,
    LLAMA_CPP_LM_BUILD,
};
pub use types::{
    CompletionRequest, Health, Message, ModelInfo, ProviderId, ProviderKind, StreamEvent, ToolCall,
    ToolSpec, Usage,
};
