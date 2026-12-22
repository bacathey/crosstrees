//! Budgets: token caps that actually stop runs (ROADMAP Phase 1).
//!
//! Two levels, both deterministic (ADR 0014 — budgets are code-enforced,
//! never model-overridable):
//!
//! - [`RunBudget`]: a per-run cap, checked by the agent loop.
//! - [`ProviderBudget`]: a per-provider shared counter across runs.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::HarnessError;
use crate::types::Usage;

/// A per-run token budget.
#[derive(Debug)]
pub struct RunBudget {
    cap: Option<u64>,
    used: AtomicU64,
}

impl RunBudget {
    /// A budget with the given cap (`None` = unlimited).
    pub fn new(cap: Option<u64>) -> Self {
        Self {
            cap,
            used: AtomicU64::new(0),
        }
    }

    /// Total tokens charged so far.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// The cap, if any.
    pub fn cap(&self) -> Option<u64> {
        self.cap
    }

    /// Record usage; errors if the cap would be exceeded.
    pub fn record(&self, usage: Usage) -> Result<(), HarnessError> {
        let now = self.used.fetch_add(usage.total(), Ordering::Relaxed) + usage.total();
        self.check(now)
    }

    /// Check a prospective total against the cap without recording.
    pub fn check(&self, prospective_total: u64) -> Result<(), HarnessError> {
        match self.cap {
            Some(cap) if prospective_total > cap => Err(HarnessError::Budget(format!(
                "run budget exceeded: {prospective_total} > {cap} tokens"
            ))),
            _ => Ok(()),
        }
    }
}

/// A shared per-provider token budget across all runs on that provider.
#[derive(Debug)]
pub struct ProviderBudget {
    cap: Option<u64>,
    used: AtomicU64,
}

impl ProviderBudget {
    /// A provider budget with the given cap (`None` = unlimited).
    pub fn new(cap: Option<u64>) -> Self {
        Self {
            cap,
            used: AtomicU64::new(0),
        }
    }

    /// Total tokens charged so far.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// Record usage; errors if the cap would be exceeded.
    pub fn record(&self, usage: Usage) -> Result<(), HarnessError> {
        let now = self.used.fetch_add(usage.total(), Ordering::Relaxed) + usage.total();
        match self.cap {
            Some(cap) if now > cap => Err(HarnessError::Budget(format!(
                "provider budget exceeded: {now} > {cap} tokens"
            ))),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_budget_stops_when_exceeded() {
        let b = RunBudget::new(Some(100));
        assert!(b
            .record(Usage {
                prompt_tokens: 40,
                completion_tokens: 10
            })
            .is_ok());
        assert_eq!(b.used(), 50);
        let err = b.record(Usage {
            prompt_tokens: 30,
            completion_tokens: 25,
        });
        assert!(matches!(err, Err(HarnessError::Budget(_))), "{err:?}");
    }

    #[test]
    fn unlimited_budget_never_stops() {
        let b = RunBudget::new(None);
        for _ in 0..1000 {
            assert!(b
                .record(Usage {
                    prompt_tokens: 1_000_000,
                    completion_tokens: 0
                })
                .is_ok());
        }
    }

    #[test]
    fn provider_budget_is_shared_and_caps() {
        let b = ProviderBudget::new(Some(10));
        assert!(b
            .record(Usage {
                prompt_tokens: 5,
                completion_tokens: 5
            })
            .is_ok());
        assert!(matches!(
            b.record(Usage {
                prompt_tokens: 1,
                completion_tokens: 0
            }),
            Err(HarnessError::Budget(_))
        ));
        assert_eq!(b.used(), 11);
    }
}
