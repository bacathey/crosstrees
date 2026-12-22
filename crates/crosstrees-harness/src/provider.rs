//! The provider abstraction (ARCHITECTURE §3): one trait, many adapters.

use async_trait::async_trait;
use futures::stream::BoxStream;

use crate::error::HarnessError;
use crate::types::{CompletionRequest, Health, ModelInfo, StreamEvent};

/// A model source behind one interface: cloud API or local engine.
///
/// Implementations translate their native protocol into [`StreamEvent`]s;
/// everything above this line speaks only in provider-agnostic types.
#[async_trait]
pub trait ModelProvider: Send + Sync {
    /// Stable identifier of this provider installation.
    fn id(&self) -> &str;

    /// Models this provider can serve.
    async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError>;

    /// Liveness/readiness probe. Never errors for an unreachable endpoint —
    /// unreachability is reported as [`Health::Unhealthy`].
    async fn health(&self) -> Health;

    /// Run a completion, streaming events as they arrive.
    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxStream<'static, Result<StreamEvent, HarnessError>>;
}
