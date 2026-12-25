//! OpenAI-compatible provider adapter.
//!
//! Speaks the OpenAI `chat/completions` streaming dialect, which is also
//! what Ollama's `/v1` endpoint, llama.cpp server, and LM Studio emulate —
//! one adapter covers cloud OpenAI and local engines by `base_url`.

use futures::stream::BoxStream;
use futures::{Stream, StreamExt};
use serde_json::{json, Value};

use crate::error::HarnessError;
use crate::provider::ModelProvider;
use crate::types::{CompletionRequest, Health, Message, ModelInfo, StreamEvent, ToolCall, Usage};

/// Configuration for an OpenAI-compatible endpoint.
#[derive(Debug, Clone)]
pub struct OpenAiConfig {
    /// Stable identifier for this installation.
    pub id: String,
    /// Base URL without trailing slash, e.g. `http://localhost:11434/v1`.
    pub base_url: String,
    /// Bearer token; `None` for local engines that need no auth.
    pub api_key: Option<String>,
}

/// An OpenAI-compatible [`ModelProvider`].
#[derive(Clone)]
pub struct OpenAiProvider {
    config: OpenAiConfig,
    client: reqwest::Client,
}

impl OpenAiProvider {
    /// Build a provider from config.
    pub fn new(config: OpenAiConfig) -> Self {
        crate::tls::ensure_ring_provider();
        Self {
            config,
            client: reqwest::Client::new(),
        }
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}{}", self.config.base_url.trim_end_matches('/'), path)
    }

    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.config.api_key {
            Some(key) => builder.bearer_auth(key),
            None => builder,
        }
    }
}

#[async_trait::async_trait]
impl ModelProvider for OpenAiProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
        let resp = self
            .authorize(self.client.get(self.endpoint("/models")))
            .send()
            .await?;
        let status = resp.status();
        let body: Value = resp.json().await?;
        if !status.is_success() {
            return Err(HarnessError::provider(status.as_u16(), body));
        }
        let models = body
            .get("data")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| {
                        m.get("id").and_then(Value::as_str).map(|id| ModelInfo {
                            id: id.to_string(),
                            display_name: m
                                .get("display_name")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(models)
    }

    async fn health(&self) -> Health {
        match self.list_models().await {
            Ok(models) => Health::Healthy {
                detail: format!("{} models", models.len()),
            },
            Err(e) => Health::Unhealthy {
                reason: e.to_string(),
            },
        }
    }

    fn complete(
        &self,
        req: CompletionRequest,
    ) -> BoxStream<'static, Result<StreamEvent, HarnessError>> {
        let body = completion_request_body(&req);
        let send = self
            .authorize(self.client.post(self.endpoint("/chat/completions")))
            .json(&body)
            .send();

        use futures::TryStreamExt;
        let opened = futures::stream::once(async move {
            let resp = send.await?;
            let status = resp.status();
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(HarnessError::Provider {
                    status: status.as_u16(),
                    body: text,
                });
            }
            Ok::<_, HarnessError>(resp.bytes_stream().map_err(HarnessError::from))
        });

        sse_to_events(opened.try_flatten().into_stream().boxed())
    }
}

/// Convert an OpenAI `CompletionRequest` into the wire JSON body.
fn completion_request_body(req: &CompletionRequest) -> Value {
    let messages: Vec<Value> = req.messages.iter().map(message_to_json).collect();
    let mut body = json!({
        "model": req.model,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters,
                        }
                    })
                })
                .collect(),
        );
    }
    if let Some(max) = req.max_tokens {
        body["max_tokens"] = json!(max);
    }
    if let Some(temp) = req.temperature {
        body["temperature"] = json!(temp);
    }
    body
}

fn message_to_json(m: &Message) -> Value {
    match m {
        Message::System(s) => json!({"role": "system", "content": s}),
        Message::User(s) => json!({"role": "user", "content": s}),
        Message::Assistant {
            content,
            tool_calls,
        } => {
            let mut msg = json!({"role": "assistant", "content": content});
            if !tool_calls.is_empty() {
                msg["tool_calls"] = Value::Array(
                    tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments.to_string(),
                                }
                            })
                        })
                        .collect(),
                );
            }
            msg
        }
        Message::Tool {
            call_id,
            name,
            content,
        } => json!({"role": "tool", "tool_call_id": call_id, "name": name, "content": content}),
    }
}

/// Map one parsed SSE `data:` payload (a chat.completion.chunk, or the
/// `[DONE]` sentinel) into zero or more [`StreamEvent`]s.
fn map_chunk(payload: &str) -> Vec<Result<StreamEvent, HarnessError>> {
    if payload.trim() == "[DONE]" {
        return vec![Ok(StreamEvent::Done)];
    }
    let value: Value = match serde_json::from_str(payload) {
        Ok(v) => v,
        Err(e) => return vec![Err(HarnessError::parse(e))],
    };
    let mut events = Vec::new();

    // usage (final chunk when include_usage is set)
    if let Some(usage) = value.get("usage").filter(|u| !u.is_null()) {
        if let Some(u) = parse_usage(usage) {
            events.push(Ok(StreamEvent::Usage(u)));
        }
    }

    if let Some(choices) = value.get("choices").and_then(Value::as_array) {
        if let Some(choice) = choices.first() {
            if let Some(delta) = choice.get("delta") {
                if let Some(text) = delta.get("content").and_then(Value::as_str) {
                    if !text.is_empty() {
                        events.push(Ok(StreamEvent::ContentDelta(text.to_string())));
                    }
                }
                for field in ["reasoning_content", "reasoning"] {
                    if let Some(text) = delta.get(field).and_then(Value::as_str) {
                        if !text.is_empty() {
                            events.push(Ok(StreamEvent::ReasoningDelta(text.to_string())));
                        }
                    }
                }
                if let Some(tool_calls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tool_calls {
                        let index = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                        let id = tc.get("id").and_then(Value::as_str).map(str::to_string);
                        let name = tc
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let args = tc
                            .get("function")
                            .and_then(|f| f.get("arguments"))
                            .and_then(Value::as_str);
                        if id.is_some() || name.is_some() {
                            events.push(Ok(StreamEvent::ToolCallStart {
                                index,
                                call_id: id,
                                name,
                            }));
                        }
                        if let Some(args) = args {
                            if !args.is_empty() {
                                events.push(Ok(StreamEvent::ToolCallArgumentsDelta {
                                    index,
                                    arguments: args.to_string(),
                                }));
                            }
                        }
                    }
                }
            }
        }
    }
    events
}

fn parse_usage(usage: &Value) -> Option<Usage> {
    Some(Usage {
        prompt_tokens: usage.get("prompt_tokens").and_then(Value::as_u64)?,
        completion_tokens: usage.get("completion_tokens").and_then(Value::as_u64)?,
    })
}

/// Incremental Server-Sent-Events parser: feed bytes, get `data:` payloads.
#[derive(Default)]
pub struct SseParser {
    buf: String,
}

impl SseParser {
    /// Feed a byte chunk; returns the complete `data:` payloads found.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.push_str(&String::from_utf8_lossy(chunk));
        let mut done = Vec::new();
        // SSE events are separated by a blank line.
        while let Some(pos) = self.buf.find("\n\n") {
            let raw = self.buf[..pos].to_string();
            self.buf.drain(..pos + 2);
            for line in raw.lines() {
                if let Some(data) = line.strip_prefix("data:") {
                    done.push(data.trim_start().to_string());
                }
            }
        }
        done
    }
}

/// Drain a byte stream through the SSE parser, mapping payloads to events.
struct SseState<S> {
    bytes: S,
    parser: SseParser,
    finished: bool,
}

fn sse_to_events<B, S>(bytes: S) -> BoxStream<'static, Result<StreamEvent, HarnessError>>
where
    B: AsRef<[u8]> + Send + 'static,
    S: Stream<Item = Result<B, HarnessError>> + Send + Unpin + 'static,
{
    futures::stream::unfold(
        SseState {
            bytes,
            parser: SseParser::default(),
            finished: false,
        },
        |mut state| async move {
            if state.finished {
                return None;
            }
            match state.bytes.next().await {
                Some(Ok(chunk)) => {
                    let payloads = state.parser.push_bytes(chunk.as_ref());
                    let mut events = Vec::new();
                    for p in &payloads {
                        let mapped = map_chunk(p);
                        if mapped.iter().any(|e| matches!(e, Ok(StreamEvent::Done))) {
                            // [DONE] seen: the completion is over; stop reading.
                            state.finished = true;
                        }
                        events.extend(mapped);
                    }
                    Some((futures::stream::iter(events), state))
                }
                Some(Err(e)) => {
                    state.finished = true;
                    Some((futures::stream::iter(vec![Err(e)]), state))
                }
                None => {
                    // Byte stream exhausted without [DONE]: the connection
                    // ended unexpectedly.
                    state.finished = true;
                    Some((
                        futures::stream::iter(vec![Err(HarnessError::Stream)]),
                        state,
                    ))
                }
            }
        },
    )
    .flatten()
    .boxed()
}

/// Aggregate streamed tool-call deltas into complete [`ToolCall`]s.
pub fn aggregate_tool_calls(events: &[StreamEvent]) -> Vec<ToolCall> {
    use std::collections::BTreeMap;
    let mut acc: BTreeMap<u32, (Option<String>, Option<String>, String)> = BTreeMap::new();
    for ev in events {
        match ev {
            StreamEvent::ToolCallStart {
                index,
                call_id,
                name,
            } => {
                let entry = acc.entry(*index).or_default();
                if call_id.is_some() {
                    entry.0 = call_id.clone();
                }
                if name.is_some() {
                    entry.1 = name.clone();
                }
            }
            StreamEvent::ToolCallArgumentsDelta { index, arguments } => {
                acc.entry(*index).or_default().2.push_str(arguments);
            }
            _ => {}
        }
    }
    acc.into_iter()
        .map(|(_, (id, name, args))| ToolCall {
            id: id.unwrap_or_default(),
            name: name.unwrap_or_default(),
            arguments: serde_json::from_str(&args).unwrap_or_else(|_| json!({})),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ToolSpec;

    #[test]
    fn sse_parser_splits_events_across_chunk_boundaries() {
        let mut p = SseParser::default();
        // First chunk completes one event and leaves the second partial.
        let out1 = p.push_bytes(b"data: {\"a\":1}\n\ndata: {\"b\":");
        assert_eq!(out1, vec![r#"{"a":1}"#.to_string()]);
        let out2 = p.push_bytes(b"2}\n\n");
        assert_eq!(out2, vec![r#"{"b":2}"#.to_string()]);
    }

    #[test]
    fn sse_parser_handles_done_sentinel() {
        let mut p = SseParser::default();
        let out = p.push_bytes(b"data: [DONE]\n\n");
        assert_eq!(out, vec!["[DONE]".to_string()]);
    }

    #[test]
    fn maps_content_and_usage() {
        let evs = map_chunk(r#"{"choices":[{"delta":{"content":"hi"}}]}"#);
        assert_eq!(evs, vec![Ok(StreamEvent::ContentDelta("hi".into()))]);
        let evs = map_chunk(r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":4}}"#);
        assert_eq!(
            evs,
            vec![Ok(StreamEvent::Usage(Usage {
                prompt_tokens: 3,
                completion_tokens: 4
            }))]
        );
    }

    #[test]
    fn maps_reasoning_fields() {
        let evs = map_chunk(r#"{"choices":[{"delta":{"reasoning_content":"think"}}]}"#);
        assert_eq!(evs, vec![Ok(StreamEvent::ReasoningDelta("think".into()))]);
    }

    #[test]
    fn maps_and_aggregates_streamed_tool_calls() {
        let mut events = vec![];
        for payload in [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"pat"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"h\": \"x\"}"}}]}}]}"#,
        ] {
            events.extend(map_chunk(payload).into_iter().map(|r| r.unwrap()));
        }
        let calls = aggregate_tool_calls(&events);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].id, "call_1");
        assert_eq!(calls[0].arguments, json!({"path": "x"}));
    }

    #[test]
    fn done_sentinel_maps_to_done_event() {
        assert_eq!(map_chunk("[DONE]"), vec![Ok(StreamEvent::Done)]);
    }

    #[test]
    fn request_body_shape() {
        let req = CompletionRequest {
            model: "m".into(),
            messages: vec![
                Message::System("s".into()),
                Message::User("u".into()),
                Message::Assistant {
                    content: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        name: "t".into(),
                        arguments: json!({"x": 1}),
                    }],
                },
                Message::Tool {
                    call_id: "c1".into(),
                    name: "t".into(),
                    content: "ok".into(),
                },
            ],
            tools: vec![ToolSpec {
                name: "t".into(),
                description: "d".into(),
                parameters: json!({"type": "object"}),
            }],
            max_tokens: Some(64),
            temperature: Some(0.2),
        };
        let body = completion_request_body(&req);
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["stream_options"]["include_usage"], json!(true));
        assert_eq!(body["messages"][3]["role"], json!("tool"));
        assert_eq!(body["messages"][3]["tool_call_id"], json!("c1"));
        assert_eq!(body["tools"][0]["function"]["name"], json!("t"));
        assert_eq!(body["max_tokens"], json!(64));
    }
}
