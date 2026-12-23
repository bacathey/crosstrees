//! JSON-RPC 2.0 envelope types (ADR 0020 §1).
//!
//! The fleet speaks JSON-RPC 2.0 over WebSocket: requests, responses, and
//! notifications. These types are pure data — framing on the wire is
//! `crosstrees-fleet`'s job; this module owns the message shapes and the
//! parse/dispatch discrimination.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The one legal `jsonrpc` field value.
pub const JSONRPC: &str = "2.0";

/// JSON-RPC 2.0 standard error codes plus the fleet's application codes
/// (the -32000 server-error block).
pub mod error_code {
    /// Invalid JSON was received.
    pub const PARSE_ERROR: i32 = -32700;
    /// The JSON sent is not a valid Request object.
    pub const INVALID_REQUEST: i32 = -32600;
    /// The method does not exist / is not available.
    pub const METHOD_NOT_FOUND: i32 = -32601;
    /// Invalid method parameter(s).
    pub const INVALID_PARAMS: i32 = -32602;
    /// Internal JSON-RPC error.
    pub const INTERNAL_ERROR: i32 = -32603;

    /// The node's identity is not on the controller's pairing allowlist
    /// (ADR 0016: the allowlist *is* the revocation mechanism).
    pub const NOT_PAIRED: i32 = -32001;
    /// The challenge-response identity proof failed.
    pub const AUTH_FAILED: i32 = -32002;
    /// The hello negotiated a protocol version the peer does not understand.
    pub const UNSUPPORTED_VERSION: i32 = -32003;
    /// A lease lapsed; the assignment was reclaimed for re-dispatch.
    pub const LEASE_EXPIRED: i32 = -32004;
    /// A control message targets an unknown run.
    pub const RUN_NOT_FOUND: i32 = -32005;
}

/// JSON-RPC 2.0 admits numbers or strings as request ids.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// Numeric id.
    Num(u64),
    /// String id.
    Text(String),
}

impl From<u64> for RequestId {
    fn from(v: u64) -> Self {
        Self::Num(v)
    }
}

impl From<String> for RequestId {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

impl From<&str> for RequestId {
    fn from(v: &str) -> Self {
        Self::Text(v.to_string())
    }
}

/// A JSON-RPC error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// Standard or application error code.
    pub code: i32,
    /// Human-readable detail.
    pub message: String,
    /// Optional structured detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    /// A bare error with no structured data.
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "rpc error {}", self.code)?;
        if let Some(data) = &self.data {
            write!(f, " {}: {} ({data})", self.code, self.message)
        } else {
            write!(f, " {}", self.message)
        }
    }
}

impl std::error::Error for RpcError {}

/// A JSON-RPC request: expects a response keyed by `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// Correlation id echoed in the response.
    pub id: RequestId,
    /// The method name (see `messages::method`).
    pub method: String,
    /// Method parameters, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Request {
    /// A new request with params.
    pub fn new(id: impl Into<RequestId>, method: &str, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC.to_string(),
            id: id.into(),
            method: method.to_string(),
            params: Some(params),
        }
    }
}

/// A JSON-RPC notification: fire-and-forget, expects no response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// The method name (see `messages::method`).
    pub method: String,
    /// Method parameters, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl Notification {
    /// A new notification with params.
    pub fn new(method: &str, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC.to_string(),
            method: method.to_string(),
            params: Some(params),
        }
    }
}

/// A JSON-RPC response: exactly one of `result` or `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    /// Always `"2.0"`.
    pub jsonrpc: String,
    /// The id of the request this answers.
    pub id: RequestId,
    /// The result, on success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// The error, on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    /// A successful response.
    pub fn ok(id: impl Into<RequestId>, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC.to_string(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    /// An error response.
    pub fn err(id: impl Into<RequestId>, error: RpcError) -> Self {
        Self {
            jsonrpc: JSONRPC.to_string(),
            id: id.into(),
            result: None,
            error: Some(error),
        }
    }
}

/// One decoded wire frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// A request: answer it with a [`Response`] carrying the same id.
    Request(Request),
    /// A notification: observe it, answer nothing.
    Notification(Notification),
    /// A response to an outgoing request.
    Response(Response),
}

impl Incoming {
    /// Parse one wire text frame.
    ///
    /// Discrimination follows JSON-RPC 2.0: a `method` field makes it a
    /// request (with `id`) or a notification (without); `result`/`error`
    /// makes it a response. Anything else is an invalid request.
    pub fn parse(text: &str) -> Result<Self, RpcError> {
        let value: Value = serde_json::from_str(text)
            .map_err(|e| RpcError::new(error_code::PARSE_ERROR, format!("parse error: {e}")))?;
        Self::from_value(value)
    }

    /// Classify an already-decoded JSON value.
    pub fn from_value(value: Value) -> Result<Self, RpcError> {
        fn invalid(message: impl Into<String>) -> RpcError {
            RpcError::new(error_code::INVALID_REQUEST, message)
        }
        let obj = value
            .as_object()
            .ok_or_else(|| invalid("message is not a JSON object"))?;
        match obj.get("jsonrpc").and_then(Value::as_str) {
            Some(v) if v == JSONRPC => {}
            _ => return Err(invalid("missing or wrong jsonrpc version")),
        }
        if obj.contains_key("method") {
            if obj.contains_key("id") {
                let req: Request = serde_json::from_value(value)
                    .map_err(|e| invalid(format!("malformed request: {e}")))?;
                Ok(Incoming::Request(req))
            } else {
                let note: Notification = serde_json::from_value(value)
                    .map_err(|e| invalid(format!("malformed notification: {e}")))?;
                Ok(Incoming::Notification(note))
            }
        } else if obj.contains_key("result") || obj.contains_key("error") {
            let res: Response = serde_json::from_value(value)
                .map_err(|e| invalid(format!("malformed response: {e}")))?;
            if res.result.is_some() == res.error.is_some() {
                return Err(invalid("response must carry exactly one of result/error"));
            }
            Ok(Incoming::Response(res))
        } else {
            Err(invalid("message has neither method nor result/error"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_round_trips_with_params() {
        let req = Request::new(7u64, "assign", json!({"goal": "ship it"}));
        let text = serde_json::to_string(&req).unwrap();
        assert!(text.contains("\"jsonrpc\":\"2.0\""));
        match Incoming::parse(&text).unwrap() {
            Incoming::Request(parsed) => {
                assert_eq!(parsed, req);
                assert_eq!(parsed.method, "assign");
            }
            other => panic!("expected a request, got {other:?}"),
        }
    }

    #[test]
    fn notification_has_no_id_and_parses_as_such() {
        let note = Notification::new("run.event", json!({"run_id": 3, "seq": 1}));
        let text = serde_json::to_string(&note).unwrap();
        assert!(!text.contains("\"id\""));
        match Incoming::parse(&text).unwrap() {
            Incoming::Notification(parsed) => assert_eq!(parsed, note),
            other => panic!("expected a notification, got {other:?}"),
        }
    }

    #[test]
    fn response_carries_exactly_one_of_result_or_error() {
        let ok = Response::ok(1u64, json!({"ok": true}));
        let text = serde_json::to_string(&ok).unwrap();
        assert!(!text.contains("error"));
        let bad =
            json!({"jsonrpc": "2.0", "id": 1, "result": 1, "error": {"code": -1, "message": "x"}});
        let err = Incoming::from_value(bad).unwrap_err();
        assert_eq!(err.code, error_code::INVALID_REQUEST);

        let failed = Response::err("abc", RpcError::new(error_code::NOT_PAIRED, "unpaired"));
        let text = serde_json::to_string(&failed).unwrap();
        match Incoming::parse(&text).unwrap() {
            Incoming::Response(res) => {
                assert_eq!(res.id, RequestId::Text("abc".into()));
                assert_eq!(res.error.unwrap().code, error_code::NOT_PAIRED);
            }
            other => panic!("expected a response, got {other:?}"),
        }
    }

    #[test]
    fn parse_rejects_garbage_with_the_right_codes() {
        let err = Incoming::parse("not json{").unwrap_err();
        assert_eq!(err.code, error_code::PARSE_ERROR);

        let err = Incoming::parse("{\"hello\": 1}").unwrap_err();
        assert_eq!(err.code, error_code::INVALID_REQUEST);

        let err =
            Incoming::parse("{\"jsonrpc\": \"1.0\", \"method\": \"x\", \"id\": 1}").unwrap_err();
        assert_eq!(err.code, error_code::INVALID_REQUEST);
    }

    #[test]
    fn string_ids_survive_the_round_trip() {
        let req = Request::new("sess-9", "heartbeat", json!({}));
        let text = serde_json::to_string(&req).unwrap();
        match Incoming::parse(&text).unwrap() {
            Incoming::Request(parsed) => assert_eq!(parsed.id, RequestId::Text("sess-9".into())),
            other => panic!("expected a request, got {other:?}"),
        }
    }
}
