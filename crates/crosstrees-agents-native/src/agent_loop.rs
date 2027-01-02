//! The native agent loop: goal → tool-calling iterations → termination.
//!
//! One iteration is one model turn plus execution of the tool calls it
//! requested. The loop consults [`RunControl`] at every cooperative
//! checkpoint, charges token usage against a [`RunBudget`] after each turn
//! (ADR 0014 — budgets are code-enforced), and emits [`AgentEvent`]s for
//! the spectate view and the store.

use std::path::PathBuf;
use std::sync::Arc;

use futures::StreamExt;
use tokio::sync::mpsc;

use crosstrees_harness::{
    CompletionRequest, HarnessError, Message, ModelProvider, ProviderBudget, RunBudget,
    StreamEvent, ToolCall, ToolSpec, Usage,
};

use crate::control::RunControl;
use crate::events::{AgentEvent, RunOutcome};
use crate::tools::{Tool, ToolContext};

/// How to run the loop.
#[derive(Debug, Clone)]
pub struct AgentConfig {
    /// Model identifier the provider should serve.
    pub model: String,
    /// System prompt establishing the agent's role and constraints.
    pub system_prompt: String,
    /// Hard cap on model turns (termination condition).
    pub max_iterations: usize,
    /// Per-turn token cap, when set.
    pub max_tokens: Option<u32>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: "default".into(),
            system_prompt: DEFAULT_SYSTEM_PROMPT.into(),
            max_iterations: 25,
            max_tokens: None,
        }
    }
}

/// The default operator-facing system prompt.
pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a Crosstrees-native coding agent \
working autonomously inside a git worktree on a dedicated feature branch. \
Use the provided tools to accomplish the goal. Work step by step; verify your \
work with the tools (read files, run commands, check git status). When the goal \
is complete, reply with a concise summary and stop calling tools. Never attempt \
to push or touch branches outside this worktree.";

/// Budgets charged against a run (ADR 0014 — both are code-enforced).
#[derive(Debug)]
pub struct Budgets {
    /// Per-run cap; always present (use `None` cap for unlimited).
    pub run: RunBudget,
    /// Shared per-provider cap across runs; `None` disables the level.
    pub provider: Option<Arc<ProviderBudget>>,
}

impl Budgets {
    /// A budgets bundle with only a run budget.
    pub fn run_only(run: RunBudget) -> Self {
        Self {
            run,
            provider: None,
        }
    }
}

/// Everything the loop needs for one run.
pub struct RunSpec {
    /// The goal, as the user stated it.
    pub goal: String,
    /// Loop configuration.
    pub config: AgentConfig,
    /// Prior conversation turns seeded ahead of the goal — operator turns
    /// as `User`, coordinator turns as `Assistant`. The agent loop is
    /// stateless between runs; this is how a multi-turn conversation (the
    /// setup grilling, plan steering) reaches a model that would otherwise
    /// see only the latest directive. Empty for single-shot runs.
    pub history: Vec<Message>,
}

/// Aggregated view of one streamed turn.
struct TurnResult {
    content: String,
    tool_calls: Vec<ToolCall>,
    usage: Usage,
}

/// Run the agent loop to completion, emitting events as it goes.
///
/// Returns the terminal [`RunOutcome`] (also the last event emitted).
#[allow(clippy::too_many_arguments)]
pub async fn run_agent(
    provider: Arc<dyn ModelProvider>,
    tools: Vec<Arc<dyn Tool>>,
    workspace: PathBuf,
    spec: RunSpec,
    control: RunControl,
    budgets: Budgets,
    policy: crate::policy::ExecutionPolicy,
    events: mpsc::UnboundedSender<AgentEvent>,
) -> RunOutcome {
    let emit = |ev: AgentEvent| {
        // A dead receiver means the UI went away; the run's outcome is
        // unobservable, so treat emission as best-effort.
        let _ = events.send(ev);
    };

    emit(AgentEvent::RunStarted {
        goal: spec.goal.clone(),
        model: spec.config.model.clone(),
    });

    let ctx = ToolContext {
        workspace,
        control: control.clone(),
        policy,
    };
    let tool_specs: Vec<ToolSpec> = tools.iter().map(|t| t.spec()).collect();
    let mut messages = vec![Message::System(spec.config.system_prompt.clone())];
    // Seeded conversation history (if any) rides between the system prompt
    // and the goal, so the model sees the thread it is continuing.
    messages.extend(spec.history.clone());
    messages.push(Message::User(spec.goal.clone()));

    for iteration in 1..=spec.config.max_iterations {
        control.wait_if_paused().await;
        if control.is_cancelled() {
            return finish(&emit, RunOutcome::Cancelled);
        }
        emit(AgentEvent::TurnStarted { iteration });

        let req = CompletionRequest {
            model: spec.config.model.clone(),
            messages: messages.clone(),
            tools: tool_specs.clone(),
            max_tokens: spec.config.max_tokens,
            temperature: None,
        };

        // One turn: stream from the provider until Done or error.
        let stream = provider.complete(req);
        let turn = drive_turn(stream, &control, &emit).await;
        let turn = match turn {
            Ok(t) => t,
            // A kill mid-stream is a cancellation, not a provider failure.
            Err(HarnessError::Cancelled) => return finish(&emit, RunOutcome::Cancelled),
            Err(e) => {
                return finish(
                    &emit,
                    RunOutcome::ProviderError {
                        message: e.to_string(),
                    },
                )
            }
        };

        if turn.usage.total() > 0 {
            // Charge the run level first, then the shared provider level;
            // either cap stopping the run (ADR 0014).
            let charged = budgets
                .run
                .record(turn.usage)
                .and_then(|()| match &budgets.provider {
                    Some(pb) => pb.record(turn.usage),
                    None => Ok(()),
                });
            match charged {
                Ok(()) => emit(AgentEvent::TurnUsage {
                    iteration,
                    usage: turn.usage,
                    total_tokens: budgets.run.used(),
                }),
                Err(HarnessError::Budget(_)) => {
                    return finish(
                        &emit,
                        RunOutcome::BudgetExceeded {
                            used: budgets.run.used(),
                        },
                    )
                }
                Err(e) => {
                    return finish(
                        &emit,
                        RunOutcome::ProviderError {
                            message: e.to_string(),
                        },
                    )
                }
            }
        }

        let has_tools = !turn.tool_calls.is_empty();
        messages.push(Message::Assistant {
            content: turn.content.clone(),
            tool_calls: turn.tool_calls.clone(),
        });

        if !has_tools {
            return finish(
                &emit,
                RunOutcome::FinalAnswer {
                    content: turn.content,
                },
            );
        }

        // Execute requested tools in order, answering each call id.
        for call in &turn.tool_calls {
            control.wait_if_paused().await;
            if control.is_cancelled() {
                return finish(&emit, RunOutcome::Cancelled);
            }
            emit(AgentEvent::ToolCallRequested {
                call_id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            });

            let (ok, output) = match execute_tool(&tools, call, &ctx).await {
                Ok(out) => (true, out),
                Err(e) => (false, format!("tool error: {e}")),
            };
            emit(AgentEvent::ToolResult {
                call_id: call.id.clone(),
                name: call.name.clone(),
                ok,
                output: output.clone(),
            });
            messages.push(Message::Tool {
                call_id: call.id.clone(),
                name: call.name.clone(),
                content: output,
            });
        }
    }

    finish(
        &emit,
        RunOutcome::MaxIterations {
            iterations: spec.config.max_iterations,
        },
    )
}

/// Emit the terminal event and return the outcome.
fn finish(emit: &impl Fn(AgentEvent), outcome: RunOutcome) -> RunOutcome {
    emit(AgentEvent::RunFinished {
        outcome: outcome.clone(),
    });
    outcome
}

/// Execute one tool call against the registered tool set.
async fn execute_tool(
    tools: &[Arc<dyn Tool>],
    call: &ToolCall,
    ctx: &ToolContext,
) -> Result<String, crate::tools::ToolError> {
    let tool = tools
        .iter()
        .find(|t| t.spec().name == call.name)
        .ok_or_else(|| crate::tools::ToolError::Invalid(format!("unknown tool '{}'", call.name)))?;
    tool.execute(&call.arguments, ctx).await
}

/// Consume a provider stream into one aggregated turn, forwarding deltas.
async fn drive_turn(
    mut stream: futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>>,
    control: &RunControl,
    emit: &impl Fn(AgentEvent),
) -> Result<TurnResult, HarnessError> {
    use std::collections::BTreeMap;

    let mut content = String::new();
    let mut usage = Usage::default();
    // Delta index -> (id, name, args buffer).
    let mut calls: BTreeMap<u32, (Option<String>, Option<String>, String)> = BTreeMap::new();

    let cancel = control.cancel_token();
    loop {
        let next = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(HarnessError::Cancelled),
            next = stream.next() => next,
        };
        let Some(event) = next else {
            // Stream ended without Done: treat as transport failure.
            return Err(HarnessError::Stream);
        };
        match event? {
            StreamEvent::ContentDelta(text) => {
                content.push_str(&text);
                emit(AgentEvent::ContentDelta { text });
            }
            StreamEvent::ReasoningDelta(text) => {
                emit(AgentEvent::ReasoningDelta { text });
            }
            StreamEvent::ToolCallStart {
                index,
                call_id,
                name,
            } => {
                calls.entry(index).or_default();
                let slot = calls.get_mut(&index).expect("just inserted");
                if call_id.is_some() {
                    slot.0 = call_id;
                }
                if name.is_some() {
                    slot.1 = name;
                }
            }
            StreamEvent::ToolCallArgumentsDelta { index, arguments } => {
                calls.entry(index).or_default().2.push_str(&arguments);
            }
            StreamEvent::Usage(u) => usage = u,
            StreamEvent::Done => break,
        }
    }

    let tool_calls = calls
        .into_iter()
        .map(|(index, (id, name, args))| {
            let arguments: serde_json::Value = if args.trim().is_empty() {
                serde_json::Value::Object(Default::default())
            } else {
                serde_json::from_str(&args).unwrap_or(serde_json::Value::String(args.clone()))
            };
            ToolCall {
                id: id.unwrap_or_else(|| format!("call_{index}")),
                name: name.unwrap_or_default(),
                arguments,
            }
        })
        .filter(|c| !c.name.is_empty())
        .collect();

    Ok(TurnResult {
        content,
        tool_calls,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{default_tools, ToolError};
    use async_trait::async_trait;
    use crosstrees_harness::{Health, ModelInfo};
    use futures::stream;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// A provider scripted with a queue of turn event-sequences; the last
    /// entry repeats once the queue runs dry.
    struct ScriptedProvider {
        scripts: Mutex<VecDeque<Vec<Result<StreamEvent, HarnessError>>>>,
    }

    impl ScriptedProvider {
        fn new(scripts: Vec<Vec<Result<StreamEvent, HarnessError>>>) -> Self {
            Self {
                scripts: Mutex::new(scripts.into()),
            }
        }
    }

    #[async_trait]
    impl ModelProvider for ScriptedProvider {
        fn id(&self) -> &str {
            "scripted"
        }
        async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
            Ok(vec![])
        }
        async fn health(&self) -> Health {
            Health::Healthy {
                detail: "scripted".into(),
            }
        }
        fn complete(
            &self,
            _req: CompletionRequest,
        ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>> {
            let script = self.scripts.lock().unwrap().pop_front().unwrap_or_else(|| {
                // Repeat last script: read it back out of the queue is
                // impossible; tests supply an explicit infinite tail.
                vec![Ok(StreamEvent::Done)]
            });
            stream::iter(script).boxed()
        }
    }

    fn delta(text: &str) -> Result<StreamEvent, HarnessError> {
        Ok(StreamEvent::ContentDelta(text.to_string()))
    }

    fn tool_call_events(
        id: &str,
        name: &str,
        args: serde_json::Value,
    ) -> Vec<Result<StreamEvent, HarnessError>> {
        vec![
            Ok(StreamEvent::ToolCallStart {
                index: 0,
                call_id: Some(id.into()),
                name: Some(name.into()),
            }),
            Ok(StreamEvent::ToolCallArgumentsDelta {
                index: 0,
                arguments: args.to_string(),
            }),
            Ok(StreamEvent::Done),
        ]
    }

    fn usage_event(prompt: u64, completion: u64) -> Result<StreamEvent, HarnessError> {
        Ok(StreamEvent::Usage(Usage {
            prompt_tokens: prompt,
            completion_tokens: completion,
        }))
    }

    fn collect_events(
        mut rx: mpsc::UnboundedReceiver<AgentEvent>,
    ) -> tokio::sync::oneshot::Receiver<Vec<AgentEvent>> {
        let (tx, out) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut all = Vec::new();
            while let Some(ev) = rx.recv().await {
                let done = matches!(ev, AgentEvent::RunFinished { .. });
                all.push(ev);
                if done {
                    break;
                }
            }
            let _ = tx.send(all);
        });
        out
    }

    async fn run(
        provider: Arc<dyn ModelProvider>,
        tools: Vec<Arc<dyn Tool>>,
        spec: RunSpec,
        control: RunControl,
        budgets: Budgets,
    ) -> (RunOutcome, Vec<AgentEvent>) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let collector = collect_events(rx);
        let outcome = run_agent(
            provider,
            tools,
            dir.path().to_path_buf(),
            spec,
            control,
            budgets,
            crate::policy::ExecutionPolicy::allow_all(),
            tx,
        )
        .await;
        let events = collector.await.unwrap();
        (outcome, events)
    }

    fn spec(goal: &str, max_iterations: usize) -> RunSpec {
        RunSpec {
            goal: goal.into(),
            config: AgentConfig {
                model: "test-model".into(),
                ..Default::default()
            }
            .with_iterations(max_iterations),
            history: vec![],
        }
    }

    impl AgentConfig {
        fn with_iterations(mut self, n: usize) -> Self {
            self.max_iterations = n;
            self
        }
    }

    #[tokio::test]
    async fn tool_call_then_final_answer() {
        let provider = Arc::new(ScriptedProvider::new(vec![
            // Turn 1: ask for a write_file, then a read_file.
            tool_call_events(
                "c1",
                "write_file",
                json!({"path": "a.txt", "content": "hello"}),
            ),
            tool_call_events("c2", "read_file", json!({"path": "a.txt"})),
            // Turn 2: final answer.
            vec![
                delta("done: "),
                delta("file contains hello"),
                Ok(StreamEvent::Done),
            ],
        ]));
        let (outcome, events) = run(
            provider,
            default_tools(),
            spec("write and read a.txt", 5),
            RunControl::new(),
            Budgets::run_only(RunBudget::new(None)),
        )
        .await;

        assert!(
            matches!(&outcome, RunOutcome::FinalAnswer { content } if content == "done: file contains hello"),
            "{outcome:?}"
        );
        // Tool result for the read shows the written content.
        let read_result = events.iter().find_map(|e| match e {
            AgentEvent::ToolResult {
                call_id, output, ..
            } if call_id == "c2" => Some(output),
            _ => None,
        });
        assert_eq!(read_result.map(String::as_str), Some("hello"));
        assert!(events
            .iter()
            .any(|e| matches!(e, AgentEvent::RunStarted { .. })));
        assert!(
            events
                .iter()
                .filter(|e| matches!(e, AgentEvent::TurnStarted { .. }))
                .count()
                == 3
        );
    }

    #[tokio::test]
    async fn budget_exceeded_stops_the_run() {
        let provider = Arc::new(ScriptedProvider::new(vec![vec![
            usage_event(60, 20),
            delta("work"),
            Ok(StreamEvent::Done),
        ]]));
        let (outcome, events) = run(
            provider,
            default_tools(),
            spec("anything", 5),
            RunControl::new(),
            Budgets::run_only(RunBudget::new(Some(50))),
        )
        .await;
        assert!(
            matches!(outcome, RunOutcome::BudgetExceeded { used } if used == 80),
            "{outcome:?}"
        );
        assert!(matches!(
            events.last(),
            Some(AgentEvent::RunFinished { .. })
        ));
    }

    #[tokio::test]
    async fn provider_budget_stops_run_even_when_run_budget_unlimited() {
        let provider = Arc::new(ScriptedProvider::new(vec![vec![
            usage_event(60, 20),
            delta("work"),
            Ok(StreamEvent::Done),
        ]]));
        let budgets = Budgets {
            run: RunBudget::new(None),
            provider: Some(Arc::new(ProviderBudget::new(Some(50)))),
        };
        let (outcome, _) = run(
            provider,
            default_tools(),
            spec("anything", 5),
            RunControl::new(),
            budgets,
        )
        .await;
        assert!(
            matches!(outcome, RunOutcome::BudgetExceeded { used } if used == 80),
            "{outcome:?}"
        );
    }

    /// A tool that cancels the run mid-flight: subsequent tool calls must
    /// not execute.
    struct CancelTool {
        control: RunControl,
    }
    #[async_trait]
    impl Tool for CancelTool {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                name: "cancel_now".into(),
                description: "Cancels the run".into(),
                parameters: json!({"type": "object", "properties": {}}),
            }
        }
        async fn execute(
            &self,
            _args: &serde_json::Value,
            _ctx: &ToolContext,
        ) -> Result<String, ToolError> {
            self.control.cancel();
            Ok("cancelled".into())
        }
    }

    #[tokio::test]
    async fn cancellation_stops_before_later_tool_calls() {
        let control = RunControl::new();
        let tool = Arc::new(CancelTool {
            control: control.clone(),
        });
        let provider = Arc::new(ScriptedProvider::new(vec![
            // Two tool calls in one turn; second must not run.
            vec![
                Ok(StreamEvent::ToolCallStart {
                    index: 0,
                    call_id: Some("c1".into()),
                    name: Some("cancel_now".into()),
                }),
                Ok(StreamEvent::ToolCallStart {
                    index: 1,
                    call_id: Some("c2".into()),
                    name: Some("write_file".into()),
                }),
                Ok(StreamEvent::ToolCallArgumentsDelta {
                    index: 0,
                    arguments: "{}".into(),
                }),
                Ok(StreamEvent::ToolCallArgumentsDelta {
                    index: 1,
                    arguments: r#"{"path":"x","content":"y"}"#.into(),
                }),
                Ok(StreamEvent::Done),
            ],
        ]));
        let (outcome, events) = run(
            provider,
            vec![tool],
            spec("stop me", 5),
            control,
            Budgets::run_only(RunBudget::new(None)),
        )
        .await;
        assert!(matches!(outcome, RunOutcome::Cancelled), "{outcome:?}");
        // write_file was never executed (unknown tool would error, but the
        // loop cancelled before dispatching it at all).
        assert!(!events.iter().any(|e| matches!(
            e,
            AgentEvent::ToolCallRequested { call_id, .. } if call_id == "c2"
        )));
    }

    #[tokio::test]
    async fn max_iterations_terminates_runaway_tool_loops() {
        // Infinite tail: always asks for read_file. repeat_last keeps the
        // script alive past queue exhaustion.
        struct RepeatProvider;
        #[async_trait]
        impl ModelProvider for RepeatProvider {
            fn id(&self) -> &str {
                "repeat"
            }
            async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
                Ok(vec![])
            }
            async fn health(&self) -> Health {
                Health::Healthy {
                    detail: "repeat".into(),
                }
            }
            fn complete(
                &self,
                _req: CompletionRequest,
            ) -> futures::stream::BoxStream<'static, Result<StreamEvent, HarnessError>>
            {
                let mut evs = tool_call_events("c", "read_file", json!({"path": "a.txt"}));
                // Prepend a usage event so budget accounting is exercised.
                evs.insert(0, usage_event(1, 1));
                stream::iter(evs).boxed()
            }
        }
        let (outcome, _) = run(
            Arc::new(RepeatProvider),
            default_tools(),
            spec("loop forever", 3),
            RunControl::new(),
            Budgets::run_only(RunBudget::new(None)),
        )
        .await;
        assert!(
            matches!(outcome, RunOutcome::MaxIterations { iterations: 3 }),
            "{outcome:?}"
        );
    }

    #[tokio::test]
    async fn provider_error_ends_run() {
        let provider = Arc::new(ScriptedProvider::new(vec![vec![Err(
            HarnessError::Provider {
                status: 500,
                body: "boom".into(),
            },
        )]]));
        let (outcome, _) = run(
            provider,
            default_tools(),
            spec("trigger error", 5),
            RunControl::new(),
            Budgets::run_only(RunBudget::new(None)),
        )
        .await;
        assert!(
            matches!(outcome, RunOutcome::ProviderError { ref message } if message.contains("500")),
            "{outcome:?}"
        );
    }

    #[tokio::test]
    async fn pause_holds_the_loop_until_resume() {
        let control = RunControl::new();
        control.pause();
        let provider = Arc::new(ScriptedProvider::new(vec![vec![
            delta("ok"),
            Ok(StreamEvent::Done),
        ]]));
        let (tx, rx) = mpsc::unbounded_channel();
        let dir = tempfile::tempdir().unwrap();
        let handle = {
            let control = control.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                run_agent(
                    provider,
                    default_tools(),
                    dir.path().to_path_buf(),
                    spec("paused run", 5),
                    control,
                    Budgets::run_only(RunBudget::new(None)),
                    crate::policy::ExecutionPolicy::allow_all(),
                    tx,
                )
                .await
            })
        };
        // Still paused: no RunFinished yet.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!handle.is_finished());
        control.resume();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(2), handle)
            .await
            .expect("resume lets the run finish")
            .unwrap();
        assert!(
            matches!(outcome, RunOutcome::FinalAnswer { .. }),
            "{outcome:?}"
        );
        drop(rx);
    }
}
