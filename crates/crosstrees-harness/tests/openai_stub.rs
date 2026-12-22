//! Adapter tests against a stubbed OpenAI-compatible server.

use std::time::Duration;

use crosstrees_harness::{
    CompletionRequest, Health, Message, ModelProvider, OpenAiConfig, OpenAiProvider, StreamEvent,
};
use futures::StreamExt;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn sse_body(chunks: &[&str]) -> String {
    let mut s = String::new();
    for c in chunks {
        s.push_str(&format!("data: {c}\n\n"));
    }
    s.push_str("data: [DONE]\n\n");
    s
}

fn provider(server: &MockServer) -> OpenAiProvider {
    OpenAiProvider::new(OpenAiConfig {
        id: "stub".into(),
        base_url: format!("{}/v1", server.uri()),
        api_key: Some("test-key".into()),
    })
}

fn request() -> CompletionRequest {
    CompletionRequest {
        model: "test-model".into(),
        messages: vec![Message::User("hello".into())],
        tools: vec![],
        max_tokens: None,
        temperature: None,
    }
}

#[tokio::test]
async fn streams_content_usage_and_done() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(header("authorization", "Bearer test-key"))
        .and(body_string_contains("\"stream\":true"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body(&[
                    r#"{"choices":[{"delta":{"content":"Hello"}}]}"#,
                    r#"{"choices":[{"delta":{"content":" world"}}]}"#,
                    r#"{"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":2}}"#,
                ])),
        )
        .mount(&server)
        .await;

    let events: Vec<_> = provider(&server)
        .complete(request())
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|r| r.unwrap())
        .collect();

    assert!(events.contains(&StreamEvent::ContentDelta("Hello".into())));
    assert!(events.contains(&StreamEvent::ContentDelta(" world".into())));
    assert!(
        events.contains(&StreamEvent::Usage(crosstrees_harness::Usage {
            prompt_tokens: 5,
            completion_tokens: 2
        }))
    );
    assert_eq!(events.last(), Some(&StreamEvent::Done));
}

#[tokio::test]
async fn health_and_list_models() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [{"id": "llama3"}, {"id": "qwen2"}]
        })))
        .mount(&server)
        .await;

    let p = provider(&server);
    assert!(matches!(p.health().await, Health::Healthy { .. }));
    let models = p.list_models().await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "llama3");
}

#[tokio::test]
async fn health_reports_unhealthy_when_endpoint_down() {
    // No mock mounted: connection refused => Unhealthy, never an error.
    let p = OpenAiProvider::new(OpenAiConfig {
        id: "down".into(),
        base_url: "http://127.0.0.1:1/v1".into(),
        api_key: None,
    });
    let h = tokio::time::timeout(Duration::from_secs(5), p.health())
        .await
        .expect("health must not hang");
    assert!(matches!(h, Health::Unhealthy { .. }), "{h:?}");
}

#[tokio::test]
async fn provider_errors_surface_with_status() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(429).set_body_string(r#"{"error":"rate limited"}"#))
        .mount(&server)
        .await;

    let result: Vec<_> = provider(&server).complete(request()).collect().await;
    assert_eq!(result.len(), 1);
    let err = result[0].as_ref().unwrap_err();
    assert!(
        err.to_string().contains("429"),
        "error should mention status: {err}"
    );
}

#[tokio::test]
async fn tool_call_stream_end_to_end() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse_body(&[
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_file","arguments":""}}]}}]}"#,
                    r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\": \"a.txt\"}"}}]}}]}"#,
                    r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":9,"completion_tokens":3}}"#,
                ])),
        )
        .mount(&server)
        .await;

    let events: Vec<_> = provider(&server)
        .complete(request())
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .map(|r| r.unwrap())
        .collect();

    let calls = crosstrees_harness::openai::aggregate_tool_calls(&events);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].name, "read_file");
    assert_eq!(calls[0].arguments, serde_json::json!({"path": "a.txt"}));
}
