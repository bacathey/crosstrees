//! crosstrees-agents-cli — wrap an external CLI agent (Claude Code, Codex,
//! …) as a run executor (ARCHITECTURE §4: executors sit beside the control
//! plane; an external CLI agent brings its own model and its own telemetry).
//!
//! The CLI runs as a child process **in the run's worktree**, with the goal
//! appended as the final argument (`claude -p "<goal>"`, `codex exec
//! "<goal>"`, …). Its stdout is teed into the event stream as content and
//! its stderr as the reasoning/diagnostics lane; the captured stdout becomes
//! the run's final answer.
//!
//! **Telemetry fidelity is honest and lower than the native loop**: there is
//! no token accounting, no structured tool calls, and no cooperative pause —
//! the transcript is whatever the CLI prints. Runs started through this
//! executor record provider `cli` and a `cli:<command>` model label so the UI
//! can say so. Kill works (the child is signalled and reaped).

use std::path::PathBuf;
use std::process::Stdio;

use crosstrees_agents_native::{AgentEvent, RunControl, RunOutcome};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

/// How a CLI agent is invoked. The goal is appended as the last argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliAgentSpec {
    /// The CLI executable, e.g. `claude` or `codex`.
    pub command: String,
    /// Arguments before the goal, e.g. `["-p"]` or `["exec"]`.
    pub args: Vec<String>,
}

impl CliAgentSpec {
    /// A label for the event stream and run record: `cli:<command>`.
    pub fn model_label(&self) -> String {
        format!("cli:{}", self.command)
    }
}

/// Lines of stderr kept for the failure message (the tail is what explains
/// a non-zero exit).
const DIAG_TAIL_LINES: usize = 20;

/// Run the CLI agent to completion, teeing its output into the event stream.
///
/// Returns the terminal [`RunOutcome`] (also the last event emitted):
/// - exit 0 → [`RunOutcome::FinalAnswer`] carrying the captured stdout;
/// - non-zero exit / unspawnable command → [`RunOutcome::ProviderError`];
/// - [`RunControl::cancel`] → the child is killed → [`RunOutcome::Cancelled`].
pub async fn run_cli_agent(
    spec: &CliAgentSpec,
    goal: &str,
    workspace: PathBuf,
    control: RunControl,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
) -> RunOutcome {
    let emit = |event: AgentEvent| {
        // A dropped receiver means the spectate side is gone; the run still
        // completes and persists through the manager's drainer.
        let _ = event_tx.send(event);
    };
    emit(AgentEvent::RunStarted {
        goal: goal.to_string(),
        model: spec.model_label(),
    });

    let mut command = Command::new(&spec.command);
    command
        .args(&spec.args)
        .arg(goal)
        .current_dir(&workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child: Child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return finish(
                &emit,
                RunOutcome::ProviderError {
                    message: format!(
                        "cannot start CLI agent `{}`: {error} — is it installed and on PATH?",
                        spec.command
                    ),
                },
            );
        }
    };

    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let mut out_lines = BufReader::new(stdout).lines();
    let mut err_lines = BufReader::new(stderr).lines();
    let mut captured = String::new();
    let mut diag_tail: Vec<String> = Vec::new();
    let mut stdout_done = false;
    let mut stderr_done = false;

    let status = loop {
        if stdout_done && stderr_done {
            break child.wait().await;
        }
        // Owned token clone so the cancelled() future outlives the borrow.
        let cancel_token = control.cancel_token();
        tokio::select! {
            _ = cancel_token.cancelled(), if !cancel_token.is_cancelled() => {
                // Kill is the one control an external CLI always honors.
                let _ = child.start_kill();
                let _ = child.wait().await;
                return finish(&emit, RunOutcome::Cancelled);
            }
            line = next_line(&mut out_lines, stdout_done) => {
                match line {
                    Ok(Some(text)) => {
                        captured.push_str(&text);
                        captured.push('\n');
                        emit(AgentEvent::ContentDelta {
                            text: format!("{text}\n"),
                        });
                    }
                    Ok(None) => stdout_done = true,
                    Err(error) => {
                        stdout_done = true;
                        let _ = error;
                    }
                }
            }
            line = next_line(&mut err_lines, stderr_done) => {
                match line {
                    Ok(Some(text)) => {
                        // The CLI's diagnostics ride the reasoning lane —
                        // they are progress noise, not the model's answer.
                        if diag_tail.len() == DIAG_TAIL_LINES {
                            diag_tail.remove(0);
                        }
                        diag_tail.push(text.clone());
                        emit(AgentEvent::ReasoningDelta {
                            text: format!("{text}\n"),
                        });
                    }
                    Ok(None) => stderr_done = true,
                    Err(error) => {
                        stderr_done = true;
                        let _ = error;
                    }
                }
            }
        }
    };

    match status {
        Ok(status) if status.success() => {
            finish(&emit, RunOutcome::FinalAnswer { content: captured })
        }
        Ok(status) => {
            let mut message = format!("CLI agent `{}` exited with {status}", spec.command);
            if !diag_tail.is_empty() {
                message.push_str("\n--- last stderr ---\n");
                message.push_str(&diag_tail.join("\n"));
            }
            finish(&emit, RunOutcome::ProviderError { message })
        }
        Err(error) => finish(
            &emit,
            RunOutcome::ProviderError {
                message: format!(
                    "CLI agent `{}` could not be waited on: {error}",
                    spec.command
                ),
            },
        ),
    }
}

/// Emit + hand back the terminal outcome (the drainer stamps the rest).
fn finish(emit: &impl Fn(AgentEvent), outcome: RunOutcome) -> RunOutcome {
    emit(AgentEvent::RunFinished {
        outcome: outcome.clone(),
    });
    outcome
}

/// Read the next line, or park forever once the stream is done — so the
/// select! only ever polls the streams that still have content.
async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut tokio::io::Lines<R>,
    done: bool,
) -> std::io::Result<Option<String>> {
    if done {
        std::future::pending::<()>().await;
    }
    reader.next_line().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crosstrees_agents_native::AgentEvent;

    fn collect(
        mut rx: mpsc::UnboundedReceiver<AgentEvent>,
    ) -> tokio::task::JoinHandle<Vec<AgentEvent>> {
        tokio::spawn(async move {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                let done = matches!(event, AgentEvent::RunFinished { .. });
                events.push(event);
                if done {
                    return events;
                }
            }
            events
        })
    }

    fn delta_text(event: &AgentEvent) -> Option<&str> {
        match event {
            AgentEvent::ContentDelta { text } | AgentEvent::ReasoningDelta { text } => Some(text),
            _ => None,
        }
    }

    #[tokio::test]
    async fn stdout_becomes_content_and_the_final_answer() {
        let workdir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let events = collect(rx);
        let spec = CliAgentSpec {
            command: "sh".into(),
            args: vec!["-c".into(), "echo line-one; echo line-two".into()],
        };
        let outcome = run_cli_agent(
            &spec,
            "the goal",
            workdir.path().to_path_buf(),
            RunControl::new(),
            tx,
        )
        .await;
        match outcome {
            RunOutcome::FinalAnswer { content } => {
                assert!(content.contains("line-one"), "{content}");
                assert!(content.contains("line-two"), "{content}");
            }
            other => panic!("expected FinalAnswer, got {other:?}"),
        }
        let seen = events.await.unwrap();
        assert!(
            matches!(seen.first(), Some(AgentEvent::RunStarted { model, .. }) if model == "cli:sh")
        );
        assert!(seen.iter().any(|e| delta_text(e) == Some("line-one\n")));
        assert!(matches!(seen.last(), Some(AgentEvent::RunFinished { .. })));
    }

    #[tokio::test]
    async fn the_cli_runs_in_the_workspace() {
        let workdir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let spec = CliAgentSpec {
            command: "sh".into(),
            args: vec!["-c".into(), "pwd > where.txt".into()],
        };
        run_cli_agent(
            &spec,
            "goal",
            workdir.path().to_path_buf(),
            RunControl::new(),
            tx,
        )
        .await;
        assert!(
            workdir.path().join("where.txt").exists(),
            "the CLI must run inside the run worktree"
        );
    }

    #[tokio::test]
    async fn a_nonzero_exit_is_an_honest_failure_with_the_stderr_tail() {
        let workdir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let spec = CliAgentSpec {
            command: "sh".into(),
            args: vec!["-c".into(), "echo oops >&2; exit 3".into()],
        };
        let outcome = run_cli_agent(
            &spec,
            "goal",
            workdir.path().to_path_buf(),
            RunControl::new(),
            tx,
        )
        .await;
        match outcome {
            RunOutcome::ProviderError { message } => {
                assert!(message.contains("exited with"), "{message}");
                assert!(message.contains("oops"), "{message}");
            }
            other => panic!("expected ProviderError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_missing_command_fails_with_an_actionable_message() {
        let workdir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let spec = CliAgentSpec {
            command: "crosstrees-no-such-agent".into(),
            args: vec![],
        };
        let outcome = run_cli_agent(
            &spec,
            "goal",
            workdir.path().to_path_buf(),
            RunControl::new(),
            tx,
        )
        .await;
        match outcome {
            RunOutcome::ProviderError { message } => {
                assert!(message.contains("cannot start"), "{message}");
            }
            other => panic!("expected ProviderError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn cancel_kills_the_child_and_ends_the_run() {
        let workdir = tempfile::tempdir().unwrap();
        let (tx, _rx) = mpsc::unbounded_channel();
        let spec = CliAgentSpec {
            command: "sh".into(),
            args: vec!["-c".into(), "sleep 60".into()],
        };
        let control = RunControl::new();
        let cancelling = {
            let control = control.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                control.cancel();
            })
        };
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            run_cli_agent(&spec, "goal", workdir.path().to_path_buf(), control, tx),
        )
        .await
        .expect("cancel ends the run promptly");
        cancelling.await.unwrap();
        assert_eq!(outcome, RunOutcome::Cancelled);
    }
}
