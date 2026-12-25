//! Anthropic-native provider adapter (Claude).
//!
//! Speaks the Anthropic Messages API streaming dialect: `x-api-key` +
//! `anthropic-version` headers, the system prompt as a top-level request
//! field, tool results as `tool_result` blocks inside user messages, and
//! SSE events `message_start` / `content_block_*` / `message_delta` /
//! `message_stop`. Sits beside [`crate::openai`] behind the same
//! [`ModelProvider`] trait (ARCHITECTURE §3: one trait, many adapters).

use futures::stream::BoxStream;
use futures::{Stream, StreamExt};
use serde_json::{json, Value};

use crate::error::HarnessError;
use crate::openai::SseParser;
use crate::provider::ModelProvider;
use crate::types::{CompletionRequest, Health, Message, ModelInfo, StreamEvent, Usage};

/// Default Anthropic API base URL.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";
/// The Messages API version this adapter speaks.
const API_VERSION: &str = "2023-06-01";
/// Anthropic requires `max_tokens` on every request; a sane default when
/// the caller leaves it unset.
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Configuration for an Anthropic endpoint.
#[derive(Debug, Clone)]
pub struct AnthropicConfig {
    /// Stable identifier for this installation.
    pub id: String,
    /// Base URL without trailing slash; empty means [`DEFAULT_BASE_URL`].
    pub base_url: String,
    /// Anthropic API key sent as `x-api-key`.
    pub api_key: Option<String>,
}

/// An Anthropic Messages API [`ModelProvider`].
#[derive(Clone)]
pub struct AnthropicProvider {
    config: AnthropicConfig,
    client: reqwest::Client,
}

impl AnthropicProvider {
    /// Build a provider from config.
    pub fn new(config: AnthropicConfig) -> Self {
        crate::tls::ensure_ring_provider();
        Self {
            config,
            client: reqwest::Client::new(),
        }
    }

    fn endpoint(&self, path: &str) -> String {
        let base = if self.config.base_url.trim().is_empty() {
            DEFAULT_BASE_URL
        } else {
            &self.config.base_url
        };
        format!("{}{}", base.trim_end_matches('/'), path)
    }

    fn authorize(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let builder = builder.header("anthropic-version", API_VERSION);
        match &self.config.api_key {
            Some(key) => builder.header("x-api-key", key),
            None => builder,
        }
    }
}

#[async_trait::async_trait]
impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, HarnessError> {
        let resp = self
            .authorize(self.client.get(self.endpoint("/v1/models")))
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
            .authorize(self.client.post(self.endpoint("/v1/messages")))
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

        anthropic_sse_to_events(opened.try_flatten().into_stream().boxed())
    }
}

/// Convert a provider-agnostic [`CompletionRequest`] into the Anthropic
/// Messages API wire body.
///
/// Differences from the OpenAI dialect handled here:
/// - `system` messages become a top-level `system` field (concatenated).
/// - Assistant tool calls become `tool_use` content blocks.
/// - Tool results become `tool_result` blocks in user messages; consecutive
///   tool results merge into a single user message.
/// - `max_tokens` is required by the API; a default is substituted.
fn completion_request_body(req: &CompletionRequest) -> Value {
    let mut system_parts: Vec<&str> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    for m in &req.messages {
        match m {
            Message::System(s) => system_parts.push(s),
            Message::User(s) => messages.push(json!({"role": "user", "content": s})),
            Message::Assistant {
                content,
                tool_calls,
            } => {
                let mut blocks: Vec<Value> = Vec::new();
                if !content.is_empty() {
                    blocks.push(json!({"type": "text", "text": content}));
                }
                for tc in tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.id,
                        "name": tc.name,
                        "input": tc.arguments,
                    }));
                }
                messages.push(json!({"role": "assistant", "content": blocks}));
            }
            Message::Tool {
                call_id, content, ..
            } => {
                let block =
                    json!({"type": "tool_result", "tool_use_id": call_id, "content": content});
                // Consecutive tool results merge into one user message.
                let can_merge = messages
                    .last()
                    .map(|last| {
                        last.get("role").and_then(Value::as_str) == Some("user")
                            && last
                                .get("content")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| {
                                    !arr.is_empty()
                                        && arr.iter().all(|b| {
                                            b.get("type").and_then(Value::as_str)
                                                == Some("tool_result")
                                        })
                                })
                    })
                    .unwrap_or(false);
                if can_merge {
                    messages.last_mut().unwrap()["content"]
                        .as_array_mut()
                        .unwrap()
                        .push(block);
                } else {
                    messages.push(json!({"role": "user", "content": [block]}));
                }
            }
        }
    }

    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        "messages": messages,
        "stream": true,
    });
    if !system_parts.is_empty() {
        body["system"] = json!(system_parts.join("\n\n"));
    }
    if !req.tools.is_empty() {
        body["tools"] = Value::Array(
            req.tools
                .iter()
                .map(|t| {
                    json!({
                        "name": t.name,
                        "description": t.description,
                        "input_schema": t.parameters,
                    })
                })
                .collect(),
        );
    }
    if let Some(temp) = req.temperature {
        body["temperature"] = json!(temp);
    }
    body
}

/// Per-stream mapping state: Anthropic splits usage across
/// `message_start` (input) and `message_delta` (output), and the stream
/// ends with `message_stop` (no `[DONE]` sentinel).
#[derive(Default)]
struct MapState {
    input_tokens: Option<u64>,
    finished: bool,
}

/// Map one parsed SSE `data:` payload into zero or more [`StreamEvent`]s.
fn map_event(payload: &str, state: &mut MapState) -> Vec<Result<StreamEvent, HarnessError>> {
    let value: Value = match serde_json::from_str(payload) {
        Ok(v) => v,
        Err(e) => return vec![Err(HarnessError::parse(e))],
    };
    let mut out = Vec::new();
    match value.get("type").and_then(Value::as_str) {
        Some("message_start") => {
            if let Some(n) = value
                .pointer("/message/usage/input_tokens")
                .and_then(Value::as_u64)
            {
                state.input_tokens = Some(n);
            }
        }
        Some("content_block_start") => {
            let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
            if let Some(block) = value.get("content_block") {
                if block.get("type").and_then(Value::as_str) == Some("tool_use") {
                    out.push(Ok(StreamEvent::ToolCallStart {
                        index,
                        call_id: block.get("id").and_then(Value::as_str).map(str::to_string),
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    }));
                }
            }
        }
        Some("content_block_delta") => {
            let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
            match value.pointer("/delta/type").and_then(Value::as_str) {
                Some("text_delta") => {
                    if let Some(text) = value.pointer("/delta/text").and_then(Value::as_str) {
                        if !text.is_empty() {
                            out.push(Ok(StreamEvent::ContentDelta(text.to_string())));
                        }
                    }
                }
                Some("thinking_delta") => {
                    if let Some(text) = value.pointer("/delta/thinking").and_then(Value::as_str) {
                        if !text.is_empty() {
                            out.push(Ok(StreamEvent::ReasoningDelta(text.to_string())));
                        }
                    }
                }
                Some("input_json_delta") => {
                    if let Some(frag) = value.pointer("/delta/partial_json").and_then(Value::as_str)
                    {
                        if !frag.is_empty() {
                            out.push(Ok(StreamEvent::ToolCallArgumentsDelta {
                                index,
                                arguments: frag.to_string(),
                            }));
                        }
                    }
                }
                _ => {}
            }
        }
        Some("message_delta") => {
            if let Some(completion) = value
                .pointer("/usage/output_tokens")
                .and_then(Value::as_u64)
            {
                out.push(Ok(StreamEvent::Usage(Usage {
                    prompt_tokens: state.input_tokens.unwrap_or(0),
                    completion_tokens: completion,
                })));
            }
        }
        Some("message_stop") => {
            state.finished = true;
            out.push(Ok(StreamEvent::Done));
        }
        Some("error") => {
            let msg = value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("unknown stream error");
            state.finished = true;
            out.push(Err(HarnessError::Provider {
                status: 0,
                body: format!("anthropic stream error: {msg}"),
            }));
        }
        // `ping`, `content_block_stop`, and anything unknown: ignore.
        _ => {}
    }
    out
}

/// Drain a byte stream through the SSE parser with Anthropic's event
/// vocabulary, ending the stream at `message_stop` or an `error` event.
struct AnthStreamState<S> {
    bytes: S,
    parser: SseParser,
    map_state: MapState,
    finished: bool,
}

fn anthropic_sse_to_events<B, S>(bytes: S) -> BoxStream<'static, Result<StreamEvent, HarnessError>>
where
    B: AsRef<[u8]> + Send + 'static,
    S: Stream<Item = Result<B, HarnessError>> + Send + Unpin + 'static,
{
    futures::stream::unfold(
        AnthStreamState {
            bytes,
            parser: SseParser::default(),
            map_state: MapState::default(),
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
                        events.extend(map_event(p, &mut state.map_state));
                    }
                    if state.map_state.finished {
                        state.finished = true;
                    }
                    Some((futures::stream::iter(events), state))
                }
                Some(Err(e)) => {
                    state.finished = true;
                    Some((futures::stream::iter(vec![Err(e)]), state))
                }
                None => {
                    // Byte stream exhausted without `message_stop`.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::ToolSpec;

    fn req() -> CompletionRequest {
        CompletionRequest {
            model: "claude-test".into(),
            messages: vec![
                Message::System("be brief".into()),
                Message::System("and kind".into()),
                Message::User("do a thing".into()),
                Message::Assistant {
                    content: String::new(),
                    tool_calls: vec![crate::types::ToolCall {
                        id: "toolu_1".into(),
                        name: "read_file".into(),
                        arguments: json!({"path": "x"}),
                    }],
                },
                Message::Tool {
                    call_id: "toolu_1".into(),
                    name: "read_file".into(),
                    content: "file contents".into(),
                },
                Message::Tool {
                    call_id: "toolu_2".into(),
                    name: "read_file".into(),
                    content: "more contents".into(),
                },
            ],
            tools: vec![ToolSpec {
                name: "read_file".into(),
                description: "read a file".into(),
                parameters: json!({"type": "object"}),
            }],
            max_tokens: None,
            temperature: Some(0.5),
        }
    }

    #[test]
    fn request_body_shape() {
        let body = completion_request_body(&req());
        assert_eq!(body["model"], json!("claude-test"));
        // max_tokens is required by the API; default substituted.
        assert_eq!(body["max_tokens"], json!(4096));
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["temperature"], json!(0.5));
        // System messages concatenate into the top-level field.
        assert_eq!(body["system"], json!("be brief\n\nand kind"));
        // tools use input_schema, not function/parameters.
        assert_eq!(body["tools"][0]["name"], json!("read_file"));
        assert_eq!(body["tools"][0]["input_schema"], json!({"type": "object"}));
        // messages: user, assistant-with-tool_use, one merged tool_result user.
        assert_eq!(body["messages"][0]["role"], json!("user"));
        assert_eq!(body["messages"][0]["content"], json!("do a thing"));
        assert_eq!(body["messages"][1]["role"], json!("assistant"));
        assert_eq!(body["messages"][1]["content"][0]["type"], json!("tool_use"));
        assert_eq!(body["messages"][1]["content"][0]["id"], json!("toolu_1"));
        assert_eq!(
            body["messages"][1]["content"][0]["input"],
            json!({"path": "x"})
        );
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        let results = body["messages"][2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2, "consecutive tool results merge");
        assert_eq!(results[0]["tool_use_id"], json!("toolu_1"));
        assert_eq!(results[1]["tool_use_id"], json!("toolu_2"));
    }

    #[test]
    fn max_tokens_respected_when_set() {
        let mut r = req();
        r.max_tokens = Some(128);
        assert_eq!(completion_request_body(&r)["max_tokens"], json!(128));
    }

    /// A realistic Anthropic streaming session: text, then a tool call with
    /// streamed input JSON, then usage + stop.
    fn sample_stream() -> Vec<String> {
        vec![
            r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":0}}}"#.into(),
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#.into(),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"let me "}}"#.into(),
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"read that"}}"#.into(),
            r#"{"type":"content_block_stop","index":0}"#.into(),
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_9","name":"read_file","input":{}}}"#.into(),
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"pat"}}"#.into(),
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"h\": \"a.txt\"}"}}"#.into(),
            r#"{"type":"content_block_stop","index":1}"#.into(),
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}"#.into(),
            r#"{"type":"message_stop"}"#.into(),
        ]
    }

    #[test]
    fn maps_stream_events_with_usage_and_done() {
        let mut state = MapState::default();
        let mut events = Vec::new();
        for payload in sample_stream() {
            events.extend(map_event(&payload, &mut state));
        }
        assert!(state.finished, "message_stop should end the stream");
        assert_eq!(
            events,
            vec![
                Ok(StreamEvent::ContentDelta("let me ".into())),
                Ok(StreamEvent::ContentDelta("read that".into())),
                Ok(StreamEvent::ToolCallStart {
                    index: 1,
                    call_id: Some("toolu_9".into()),
                    name: Some("read_file".into()),
                }),
                Ok(StreamEvent::ToolCallArgumentsDelta {
                    index: 1,
                    arguments: "{\"pat".into(),
                }),
                Ok(StreamEvent::ToolCallArgumentsDelta {
                    index: 1,
                    arguments: "h\": \"a.txt\"}".into(),
                }),
                Ok(StreamEvent::Usage(Usage {
                    prompt_tokens: 10,
                    completion_tokens: 7,
                })),
                Ok(StreamEvent::Done),
            ]
        );
        // Aggregation over the mapped events yields one complete tool call.
        let calls = crate::openai::aggregate_tool_calls(
            &events.into_iter().map(|r| r.unwrap()).collect::<Vec<_>>(),
        );
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].id, "toolu_9");
        assert_eq!(calls[0].arguments, json!({"path": "a.txt"}));
    }

    #[test]
    fn maps_thinking_deltas() {
        let mut state = MapState::default();
        let evs = map_event(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#,
            &mut state,
        );
        assert_eq!(evs, vec![Ok(StreamEvent::ReasoningDelta("hmm".into()))]);
    }

    #[test]
    fn stream_error_event_maps_to_err_and_stops() {
        let mut state = MapState::default();
        let evs = map_event(
            r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            &mut state,
        );
        assert!(state.finished);
        assert_eq!(evs.len(), 1);
        let err = evs[0].as_ref().unwrap_err();
        assert!(err.to_string().contains("Overloaded"), "{err}");
    }

    #[tokio::test]
    async fn complete_streams_against_stub_server() {
        let server = wiremock::MockServer::start().await;
        let body = sample_stream()
            .iter()
            .map(|p| format!("data: {p}\n\n"))
            .collect::<String>();
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;

        let provider = AnthropicProvider::new(AnthropicConfig {
            id: "test".into(),
            base_url: server.uri(),
            api_key: Some("sk-test".into()),
        });
        let events: Vec<_> = provider
            .complete(CompletionRequest {
                model: "claude-test".into(),
                messages: vec![Message::User("hi".into())],
                tools: vec![],
                max_tokens: Some(64),
                temperature: None,
            })
            .collect()
            .await;
        let events: Vec<StreamEvent> = events.into_iter().map(|r| r.unwrap()).collect();
        assert!(events.contains(&StreamEvent::ContentDelta("let me ".into())));
        assert!(matches!(events.last(), Some(StreamEvent::Done)));
    }

    #[tokio::test]
    async fn auth_error_becomes_provider_error() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .respond_with(
                wiremock::ResponseTemplate::new(401).set_body_json(serde_json::json!({
                    "type": "error",
                    "error": {"type": "authentication_error", "message": "invalid x-api-key"}
                })),
            )
            .mount(&server)
            .await;
        let provider = AnthropicProvider::new(AnthropicConfig {
            id: "test".into(),
            base_url: server.uri(),
            api_key: Some("bad".into()),
        });
        let err = provider
            .complete(CompletionRequest {
                model: "m".into(),
                messages: vec![],
                tools: vec![],
                max_tokens: None,
                temperature: None,
            })
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .next()
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(err, HarnessError::Provider { status: 401, .. }),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn list_models_and_health() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/v1/models"))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": [{"type": "model", "id": "claude-x", "display_name": "Claude X"}]
                })),
            )
            .mount(&server)
            .await;
        let provider = AnthropicProvider::new(AnthropicConfig {
            id: "test".into(),
            base_url: server.uri(),
            api_key: None,
        });
        let models = provider.list_models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "claude-x");
        assert!(matches!(provider.health().await, Health::Healthy { .. }));
    }

    #[test]
    fn empty_base_url_defaults_to_anthropic() {
        let p = AnthropicProvider::new(AnthropicConfig {
            id: "t".into(),
            base_url: String::new(),
            api_key: None,
        });
        assert_eq!(
            p.endpoint("/v1/models"),
            "https://api.anthropic.com/v1/models"
        );
    }
}
