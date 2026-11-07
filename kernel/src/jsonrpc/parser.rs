use serde::de::Error as _;
use serde_json::Value;

use super::types::{Message, Notification, Request, Response};

/// Errors from parsing a raw JSON string into a JSON-RPC 2.0 message.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("invalid JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),

    #[error("missing required field 'jsonrpc'")]
    MissingVersion,

    #[error("jsonrpc version must be \"2.0\", got {0:?}")]
    WrongVersion(String),

    #[error("message has neither 'method' nor 'id'")]
    Unclassifiable,
}

/// Parse a JSON string into a classified JSON-RPC 2.0 [`Message`].
///
/// Classification rules (per JSON-RPC 2.0 spec):
/// - Has `id` + `method` → Request
/// - Has `id` + (`result` or `error`), no `method` → Response
/// - Has `method`, no `id` → Notification
pub fn parse(input: &str) -> Result<Message, ParseError> {
    let val: Value = serde_json::from_str(input)?;

    let obj = val
        .as_object()
        .ok_or_else(|| ParseError::InvalidJson(serde_json::Error::custom("expected object")))?;

    // Validate jsonrpc field.
    match obj.get("jsonrpc").and_then(|v| v.as_str()) {
        Some("2.0") => {}
        Some(other) => return Err(ParseError::WrongVersion(other.into())),
        None => return Err(ParseError::MissingVersion),
    }

    let has_method = obj.contains_key("method");
    let has_id = obj.contains_key("id");
    let has_result = obj.contains_key("result");
    let has_error = obj.contains_key("error");

    if has_id && has_method {
        // Request
        let req: Request = serde_json::from_value(val)?;
        Ok(Message::Request(req))
    } else if has_id && (has_result || has_error) {
        // Response
        let resp: Response = serde_json::from_value(val)?;
        Ok(Message::Response(resp))
    } else if has_method && !has_id {
        // Notification
        let notif: Notification = serde_json::from_value(val)?;
        Ok(Message::Notification(notif))
    } else {
        Err(ParseError::Unclassifiable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(matches!(msg, Message::Response(r) if r.result.is_some()));
    }

    #[test]
    fn parse_response_error() {
        let input =
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"Method not found"}}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Response(r) if r.error.is_some()));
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
    fn parse_rejects_missing_version() {
        let input = r#"{"id":1,"method":"foo"}"#;
        assert!(parse(input).is_err());
    }

    #[test]
    fn parse_rejects_wrong_version() {
        let input = r#"{"jsonrpc":"1.0","id":1,"method":"foo"}"#;
        assert!(matches!(parse(input), Err(ParseError::WrongVersion(_))));
    }

    #[test]
    fn parse_string_id() {
        let input = r#"{"jsonrpc":"2.0","id":"abc-123","method":"initialize"}"#;
        let msg = parse(input).unwrap();
        assert!(matches!(msg, Message::Request(_)));
    }
}
