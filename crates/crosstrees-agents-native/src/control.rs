//! Operator controls for a live run: pause/resume and cancel.
//!
//! Pause and kill are direct operator powers (ADR 0007); this is the
//! mechanism they ride on. The agent loop consults [`RunControl`] between
//! iterations and during tool execution.

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

/// Shared control handle for one run. Clone freely.
#[derive(Clone, Debug)]
pub struct RunControl {
    cancel: CancellationToken,
    paused: Arc<tokio::sync::watch::Sender<bool>>,
    paused_rx: tokio::sync::watch::Receiver<bool>,
}

impl RunControl {
    /// A fresh, running control.
    pub fn new() -> Self {
        let (tx, rx) = tokio::sync::watch::channel(false);
        Self {
            cancel: CancellationToken::new(),
            paused: Arc::new(tx),
            paused_rx: rx,
        }
    }

    /// Signal the run to stop as soon as possible.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// A clone of the cancellation token (for `tokio::select!`).
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Whether cancellation has been signalled.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Pause the run between cooperative checkpoints.
    pub fn pause(&self) {
        let _ = self.paused.send(true);
    }

    /// Resume a paused run.
    pub fn resume(&self) {
        let _ = self.paused.send(false);
    }

    /// Whether the run is currently paused.
    pub fn is_paused(&self) -> bool {
        *self.paused_rx.borrow()
    }

    /// Await until the run is unpaused (or cancelled, which also unblocks).
    pub async fn wait_if_paused(&self) {
        loop {
            if self.is_cancelled() || !self.is_paused() {
                return;
            }
            // Wait for the paused flag to change.
            let mut rx = self.paused_rx.clone();
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Default for RunControl {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pause_blocks_and_resume_unblocks() {
        let c = RunControl::new();
        c.pause();
        assert!(c.is_paused());

        let waiter = {
            let c = c.clone();
            tokio::spawn(async move {
                c.wait_if_paused().await;
            })
        };
        // Still blocked while paused.
        assert!(!waiter.is_finished());

        c.resume();
        tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
            .await
            .expect("resume unblocks the waiter")
            .expect("task joins cleanly");
        assert!(!c.is_paused());
    }

    #[tokio::test]
    async fn cancel_unblocks_waiters() {
        let c = RunControl::new();
        c.pause();
        let waiter = {
            let c = c.clone();
            tokio::spawn(async move {
                c.wait_if_paused().await;
            })
        };
        c.cancel();
        assert!(c.is_cancelled());
        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), waiter)
            .await
            .expect("cancel unblocks the waiter");
    }
}
