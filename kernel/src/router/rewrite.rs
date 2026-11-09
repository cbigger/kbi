//! Resource URI rewriting inside results (ADR-0013 d15 to d19).
//!
//! Outbound, server URIs in content become `kbi://<server>/<original>`, and
//! each rewritten `resource_link` and embedded resource carries the original
//! in `_meta["dev.kbi/originalUri"]` for passing to tools. Only content
//! blocks of known types are touched. Tool arguments and `structuredContent`
//! are opaque and never rewritten.

use serde_json::{json, Value};

use crate::mcp::protocol;

const ORIGINAL_URI: &str = "dev.kbi/originalUri";

fn to_wire(scheme: &str, server: &str, uri: &str) -> String {
    kbi_names::uri::to_wire(scheme, server, uri)
}

fn set_meta(object: &mut Value, key: &str, value: &str) {
    if !object.get("_meta").is_some_and(Value::is_object) {
        object["_meta"] = json!({});
    }
    object["_meta"][key] = json!(value);
}

/// Rewrite the URI-bearing field of one object, recording the original.
fn rewrite_uri_field(scheme: &str, server: &str, object: &mut Value) {
    let Some(uri) = object
        .get("uri")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return;
    };
    object["uri"] = json!(to_wire(scheme, server, &uri));
    set_meta(object, ORIGINAL_URI, &uri);
}

/// Rewrite one content block: `resource_link` and embedded `resource`.
pub fn content_block(scheme: &str, server: &str, block: &mut Value) {
    match block.get("type").and_then(Value::as_str) {
        Some("resource_link") => rewrite_uri_field(scheme, server, block),
        Some("resource") => {
            if let Some(resource) = block.get_mut("resource") {
                rewrite_uri_field(scheme, server, resource);
            }
        }
        _ => {}
    }
}

/// Rewrite every block in a `content` array.
fn content_array(scheme: &str, server: &str, content: Option<&mut Value>) {
    if let Some(Value::Array(blocks)) = content {
        for block in blocks {
            content_block(scheme, server, block);
        }
    }
}

/// Rewrite the result of a request forwarded to `server`, by method.
pub fn result(scheme: &str, server: &str, method: &str, result: &mut Value) {
    match method {
        protocol::METHOD_TOOLS_CALL => content_array(scheme, server, result.get_mut("content")),
        protocol::METHOD_PROMPTS_GET => {
            if let Some(Value::Array(messages)) = result.get_mut("messages") {
                for message in messages {
                    if let Some(block) = message.get_mut("content") {
                        content_block(scheme, server, block);
                    }
                }
            }
        }
        protocol::METHOD_RESOURCES_READ => {
            if let Some(Value::Array(contents)) = result.get_mut("contents") {
                for item in contents {
                    if let Some(uri) = item.get("uri").and_then(Value::as_str).map(str::to_string) {
                        item["uri"] = json!(to_wire(scheme, server, &uri));
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_results_rewrite_links_and_embedded_resources_only() {
        let mut r = json!({
            "content": [
                {"type":"text","text":"file:///x stays"},
                {"type":"resource_link","uri":"file:///home/u/a.md","name":"a"},
                {"type":"resource","resource":{"uri":"file:///home/u/b.md","text":"b","_meta":{"k":1}}},
                {"type":"image","data":"…","mimeType":"image/png"},
                {"type":"future_type","uri":"file:///z"}
            ],
            "structuredContent": {"uri":"file:///home/u/a.md"}
        });
        result("kbi", "notes", "tools/call", &mut r);
        let c = &r["content"];
        assert_eq!(c[0]["text"], "file:///x stays");
        assert_eq!(c[1]["uri"], "kbi://notes/file:///home/u/a.md");
        assert_eq!(c[1]["_meta"]["dev.kbi/originalUri"], "file:///home/u/a.md");
        assert_eq!(c[2]["resource"]["uri"], "kbi://notes/file:///home/u/b.md");
        assert_eq!(
            c[2]["resource"]["_meta"]["dev.kbi/originalUri"],
            "file:///home/u/b.md"
        );
        assert_eq!(c[2]["resource"]["_meta"]["k"], 1);
        assert!(c[3].get("_meta").is_none());
        assert_eq!(c[4]["uri"], "file:///z");
        // structuredContent is opaque (ADR-0013 d17).
        assert_eq!(r["structuredContent"]["uri"], "file:///home/u/a.md");
    }

    #[test]
    fn prompt_messages_and_read_contents() {
        let mut r = json!({"messages":[
            {"role":"user","content":{"type":"resource","resource":{"uri":"db://t","text":"rows"}}},
            {"role":"user","content":{"type":"text","text":"hi"}}
        ]});
        result("kbi", "postgres", "prompts/get", &mut r);
        assert_eq!(
            r["messages"][0]["content"]["resource"]["uri"],
            "kbi://postgres/db://t"
        );
        assert_eq!(
            r["messages"][1]["content"],
            json!({"type":"text","text":"hi"})
        );

        let mut r = json!({"contents":[{"uri":"file:///a","text":"x"}]});
        result("kbi", "notes", "resources/read", &mut r);
        assert_eq!(
            r["contents"][0],
            json!({"uri":"kbi://notes/file:///a","text":"x"})
        );
    }

    #[test]
    fn other_methods_are_untouched() {
        let mut r = json!({"completion":{"values":["file:///a"]}});
        let before = r.clone();
        result("kbi", "notes", "completion/complete", &mut r);
        assert_eq!(r, before);
    }
}
