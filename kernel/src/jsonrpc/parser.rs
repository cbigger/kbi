use serde_json::{Map, Value};

use super::types::{Message, Notification, Request, RequestId, Response, RpcError};

/// Why an input could not be parsed into a JSON-RPC 2.0 message.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ParseErrorKind {
    #[error("invalid JSON: {0}")]
    InvalidJson(String),

    #[error("input is not valid UTF-8")]
    NotUtf8,

    #[error("message exceeds the {0}-byte limit")]
    TooLarge(usize),

    #[error("batch requests are not supported")]
    Batch,

    #[error("message is not a JSON object")]
    NotAnObject,

    #[error("missing required field 'jsonrpc'")]
    MissingVersion,

    #[error("jsonrpc version must be \"2.0\", got {0:?}")]
    WrongVersion(String),

    #[error("invalid id: {0}")]
    InvalidId(&'static str),

    #[error("message has neither 'method' nor 'id'")]
    Unclassifiable,

    #[error("invalid {what}: {detail}")]
    InvalidMessage { what: &'static str, detail: String },
}

/// A parse failure, with whatever could be recovered for an error reply.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{kind}")]
pub struct ParseError {
    pub kind: ParseErrorKind,
    /// The request ID, when the input carried a valid one.
    pub id: Option<RequestId>,
    /// The input looked like a response. Responses are never answered.
    pub response_like: bool,
}

impl ParseError {
    fn new(kind: ParseErrorKind, id: Option<RequestId>) -> Self {
        ParseError {
            kind,
            id,
            response_like: false,
        }
    }

    /// For input that is not valid UTF-8, detected by the framing layer.
    pub fn not_utf8() -> Self {
        Self::new(ParseErrorKind::NotUtf8, None)
    }

    /// For a message over the size limit, detected by the framing layer and
    /// drained to the next newline (ADR-0017 d2).
    pub fn too_large(max: usize) -> Self {
        Self::new(ParseErrorKind::TooLarge(max), None)
    }

    /// The JSON-RPC error for this failure: -32700 when the input is not JSON
    /// at all, -32600 when it is JSON but not a valid message.
    pub fn rpc_error(&self) -> RpcError {
        match &self.kind {
            ParseErrorKind::InvalidJson(_) | ParseErrorKind::NotUtf8 => {
                RpcError::parse_error(self.kind.to_string())
            }
            _ => RpcError::invalid_request(self.kind.to_string()),
        }
    }

    /// The error response to send back, with the recovered ID or a null ID
    /// (ADR-0018 d6). `None` when the input looked like a response, because
    /// JSON-RPC never answers responses.
    pub fn error_response(&self) -> Option<Response> {
        if self.response_like {
            None
        } else {
            Some(Response::error_for(self.id.clone(), self.rpc_error()))
        }
    }
}

/// Parse a JSON string into a classified JSON-RPC 2.0 [`Message`].
///
/// Classification (JSON-RPC 2.0, with MCP's restrictions):
/// - `method` and `id` → Request; the ID must be a string or an integer.
/// - `method`, no `id` → Notification.
/// - `result` or `error`, no `method` → Response; the ID may be null.
/// - Arrays (batches) are rejected; MCP removed batching in 2025-06-18.
pub fn parse(input: &str) -> Result<Message, ParseError> {
    let val: Value = serde_json::from_str(input)
        .map_err(|e| ParseError::new(ParseErrorKind::InvalidJson(e.to_string()), None))?;
    parse_value(val)
}

/// Classify an already-parsed JSON value.
pub fn parse_value(val: Value) -> Result<Message, ParseError> {
    let obj = match val {
        Value::Object(o) => o,
        Value::Array(_) => return Err(ParseError::new(ParseErrorKind::Batch, None)),
        _ => return Err(ParseError::new(ParseErrorKind::NotAnObject, None)),
    };

    // Recover a usable ID for error replies before validating anything else.
    let id_field = obj.get("id");
    let id: Option<RequestId> = id_field.and_then(|v| serde_json::from_value(v.clone()).ok());

    match obj.get("jsonrpc") {
        Some(Value::String(v)) if v == "2.0" => {}
        Some(Value::String(v)) => {
            return Err(ParseError::new(ParseErrorKind::WrongVersion(v.clone()), id))
        }
        Some(other) => {
            return Err(ParseError::new(
                ParseErrorKind::WrongVersion(other.to_string()),
                id,
            ))
        }
        None => return Err(ParseError::new(ParseErrorKind::MissingVersion, id)),
    }

    let has_method = obj.contains_key("method");
    let has_result = obj.contains_key("result");
    let has_error = obj.contains_key("error");

    if has_method {
        if has_result || has_error {
            return Err(ParseError::new(
                ParseErrorKind::InvalidMessage {
                    what: "message",
                    detail: "has both 'method' and 'result' or 'error'".into(),
                },
                id,
            ));
        }
        if !matches!(obj.get("method"), Some(Value::String(_))) {
            return Err(ParseError::new(
                ParseErrorKind::InvalidMessage {
                    what: "method",
                    detail: "must be a string".into(),
                },
                id,
            ));
        }
        return match id_field {
            None => {
                from_object::<Notification>(obj, "notification", None).map(Message::Notification)
            }
            Some(Value::Null) => Err(ParseError::new(
                ParseErrorKind::InvalidId("a request id must not be null"),
                None,
            )),
            Some(_) if id.is_none() => Err(ParseError::new(
                ParseErrorKind::InvalidId("must be a string or an integer"),
                None,
            )),
            Some(_) => from_object::<Request>(obj, "request", id).map(Message::Request),
        };
    }

    if has_result || has_error {
        let fail = |kind| ParseError {
            kind,
            id: id.clone(),
            response_like: true,
        };
        if has_result && has_error {
            return Err(fail(ParseErrorKind::InvalidMessage {
                what: "response",
                detail: "has both 'result' and 'error'".into(),
            }));
        }
        match id_field {
            None => {
                return Err(fail(ParseErrorKind::InvalidId(
                    "a response must carry an id",
                )))
            }
            Some(Value::Null) => {}
            Some(_) if id.is_none() => {
                return Err(fail(ParseErrorKind::InvalidId(
                    "must be a string, an integer or null",
                )))
            }
            Some(_) => {}
        }
        return from_object::<Response>(obj, "response", id.clone())
            .map(Message::Response)
            .map_err(|mut e| {
                e.response_like = true;
                e
            });
    }

    Err(ParseError::new(ParseErrorKind::Unclassifiable, id))
}

fn from_object<T: serde::de::DeserializeOwned>(
    obj: Map<String, Value>,
    what: &'static str,
    id: Option<RequestId>,
) -> Result<T, ParseError> {
    serde_json::from_value(Value::Object(obj)).map_err(|e| {
        ParseError::new(
            ParseErrorKind::InvalidMessage {
                what,
                detail: e.to_string(),
            },
            id,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(input: &str) -> ParseError {
        parse(input).unwrap_err()
    }

    #[test]
    fn parse_request() {
        let input = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"foo"}}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Request(r) if r.method == "tools/call"));
    }

    #[test]
    fn parse_response_success() {
        let input = r#"{"jsonrpc":"2.0","id":1,"result":{"content":[]}}"#;
        let msg = parse(input).unwrap();
        assert!(
            matches!(msg, Message::Response(r) if r.result.is_some() && r.id == Some(RequestId::Number(1)))
        );
    }

    #[test]
    fn parse_response_error() {
        let input =
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"Method not found"}}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Response(r) if r.error.is_some()));
    }

    #[test]
    fn parse_null_id_error_response() {
        // Servers send these for input they could not parse (ADR-0018 d6).
        let input =
            r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Response(r) if r.id.is_none() && r.error.is_some()));
    }

    #[test]
    fn parse_notification() {
        let input = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
        let msg = parse(input).unwrap();
        assert!(
            matches!(msg, Message::Notification(n) if n.method == "notifications/tools/list_changed")
        );
    }

    #[test]
    fn parse_string_id() {
        let input = r#"{"jsonrpc":"2.0","id":"abc-123","method":"initialize"}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Request(_)));
    }

    #[test]
    fn invalid_json_is_a_parse_error_with_null_id() {
        let e = err("{not json");
        assert!(matches!(e.kind, ParseErrorKind::InvalidJson(_)));
        let resp = e.error_response().unwrap();
        assert_eq!(resp.id, None);
        assert_eq!(resp.error.unwrap().code, -32700);
        // A null id is serialized explicitly.
        let json = serde_json::to_value(e.error_response().unwrap()).unwrap();
        assert!(json.get("id").unwrap().is_null());
    }

    #[test]
    fn invalid_requests_keep_their_id() {
        let e = err(r#"{"jsonrpc":"1.0","id":7,"method":"foo"}"#);
        assert!(matches!(e.kind, ParseErrorKind::WrongVersion(_)));
        let resp = e.error_response().unwrap();
        assert_eq!(resp.id, Some(RequestId::Number(7)));
        assert_eq!(resp.error.unwrap().code, -32600);

        let e = err(r#"{"id":"a","method":"foo"}"#);
        assert_eq!(e.kind, ParseErrorKind::MissingVersion);
        assert_eq!(e.id, Some(RequestId::String("a".into())));

        let e = err(r#"{"jsonrpc":"2.0","id":3,"method":42}"#);
        assert!(matches!(
            e.kind,
            ParseErrorKind::InvalidMessage { what: "method", .. }
        ));
        assert_eq!(e.id, Some(RequestId::Number(3)));
    }

    #[test]
    fn request_ids_must_be_string_or_integer() {
        for input in [
            r#"{"jsonrpc":"2.0","id":null,"method":"foo"}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"method":"foo"}"#,
            r#"{"jsonrpc":"2.0","id":true,"method":"foo"}"#,
            r#"{"jsonrpc":"2.0","id":{"x":1},"method":"foo"}"#,
        ] {
            let e = err(input);
            assert!(matches!(e.kind, ParseErrorKind::InvalidId(_)), "{input}");
            assert_eq!(e.error_response().unwrap().id, None, "{input}");
        }
    }

    #[test]
    fn batches_and_non_objects_are_rejected() {
        assert_eq!(
            err(r#"[{"jsonrpc":"2.0","method":"a"}]"#).kind,
            ParseErrorKind::Batch
        );
        assert_eq!(err("42").kind, ParseErrorKind::NotAnObject);
        assert_eq!(err("\"x\"").kind, ParseErrorKind::NotAnObject);
    }

    #[test]
    fn malformed_responses_are_never_answered() {
        for input in [
            r#"{"jsonrpc":"2.0","result":{}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{},"error":{"code":1,"message":"x"}}"#,
            r#"{"jsonrpc":"2.0","id":1,"error":"not an object"}"#,
            r#"{"jsonrpc":"2.0","id":1.5,"result":{}}"#,
        ] {
            let e = err(input);
            assert!(e.response_like, "{input}");
            assert!(e.error_response().is_none(), "{input}");
        }
    }

    #[test]
    fn method_with_result_is_invalid() {
        let e = err(r#"{"jsonrpc":"2.0","id":1,"method":"a","result":{}}"#);
        assert!(matches!(
            e.kind,
            ParseErrorKind::InvalidMessage {
                what: "message",
                ..
            }
        ));
        assert!(e.error_response().is_some());
    }

    #[test]
    fn unclassifiable() {
        let e = err(r#"{"jsonrpc":"2.0","id":4}"#);
        assert_eq!(e.kind, ParseErrorKind::Unclassifiable);
        assert_eq!(e.error_response().unwrap().id, Some(RequestId::Number(4)));
    }
}
