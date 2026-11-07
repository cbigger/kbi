use super::types::{Message, Notification, Request, Response};

/// Serialize a [`Message`] to a JSON string.
pub fn serialize(msg: &Message) -> serde_json::Result<String> {
    match msg {
        Message::Request(r) => serde_json::to_string(r),
        Message::Response(r) => serde_json::to_string(r),
        Message::Notification(n) => serde_json::to_string(n),
    }
}

/// Serialize a [`Request`] to a JSON string.
pub fn serialize_request(req: &Request) -> serde_json::Result<String> {
    serde_json::to_string(req)
}

/// Serialize a [`Response`] to a JSON string.
pub fn serialize_response(resp: &Response) -> serde_json::Result<String> {
    serde_json::to_string(resp)
}

/// Serialize a [`Notification`] to a JSON string.
pub fn serialize_notification(notif: &Notification) -> serde_json::Result<String> {
    serde_json::to_string(notif)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonrpc::types::RequestId;
    use serde_json::json;

    #[test]
    fn round_trip_request() {
        let req = Request::new(
            RequestId::Number(42),
            "tools/call",
            Some(json!({"name": "foo"})),
        );
        let json = serialize_request(&req).unwrap();
        let parsed = crate::jsonrpc::parser::parse(&json).unwrap();
        assert!(matches!(parsed, Message::Request(r) if r.id == RequestId::Number(42)));
    }

    #[test]
    fn round_trip_response() {
        let resp = Response::success(RequestId::String("x".into()), json!({"tools": []}));
        let json = serialize_response(&resp).unwrap();
        let parsed = crate::jsonrpc::parser::parse(&json).unwrap();
        assert!(matches!(parsed, Message::Response(r) if r.result.is_some()));
    }

    #[test]
    fn round_trip_notification() {
        let notif = Notification::new("notifications/tools/list_changed", None);
        let json = serialize_notification(&notif).unwrap();
        let parsed = crate::jsonrpc::parser::parse(&json).unwrap();
        assert!(matches!(parsed, Message::Notification(_)));
    }
}
