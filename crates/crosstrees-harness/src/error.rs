//! Harness error taxonomy.

use serde_json::Value;

/// Errors surfaced by the harness (providers, budgets, streaming).
#[derive(Debug, thiserror::Error)]
pub enum HarnessError {
    /// Transport failure talking to a provider endpoint.
    #[error("provider transport error: {0}")]
    Transport(#[from] reqwest::Error),

    /// The endpoint answered, but not as a healthy provider should.
    #[error("provider error ({status}): {body}")]
    Provider { status: u16, body: String },

    /// A response body could not be parsed.
    #[error("provider response parsing failed: {0}")]
    Parse(#[source] serde_json::Error),

    /// A stream ended unexpectedly (e.g. connection dropped mid-response).
    #[error("provider stream ended unexpectedly")]
    Stream,

    /// A run or provider exceeded its token budget.
    #[error("budget exceeded: {0}")]
    Budget(String),

    /// The operation was cancelled by the operator or supervisor.
    #[error("cancelled")]
    Cancelled,
}

/// Equality by rendered message: error variants wrap types without `Partial`
/// (reqwest/serde_json errors), and tests compare rendered diagnostics.
impl PartialEq for HarnessError {
    fn eq(&self, other: &Self) -> bool {
        self.to_string() == other.to_string()
    }
}

impl HarnessError {
    /// Convenience constructor for JSON parsing failures.
    pub fn parse(err: serde_json::Error) -> Self {
        HarnessError::Parse(err)
    }

    /// A provider error with a rendered body.
    pub fn provider(status: u16, body: Value) -> Self {
        HarnessError::Provider {
            status,
            body: body.to_string(),
        }
    }
}
