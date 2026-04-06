/// MCP protocol version supported by this kernel.
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

// ── Request methods (client → server) ─────────────────────

pub const METHOD_INITIALIZE: &str = "initialize";
pub const METHOD_PING: &str = "ping";

pub const METHOD_TOOLS_LIST: &str = "tools/list";
pub const METHOD_TOOLS_CALL: &str = "tools/call";

pub const METHOD_RESOURCES_LIST: &str = "resources/list";
pub const METHOD_RESOURCES_READ: &str = "resources/read";
pub const METHOD_RESOURCES_SUBSCRIBE: &str = "resources/subscribe";
pub const METHOD_RESOURCES_UNSUBSCRIBE: &str = "resources/unsubscribe";
pub const METHOD_RESOURCES_TEMPLATES_LIST: &str = "resources/templates/list";

pub const METHOD_PROMPTS_LIST: &str = "prompts/list";
pub const METHOD_PROMPTS_GET: &str = "prompts/get";

pub const METHOD_LOGGING_SET_LEVEL: &str = "logging/setLevel";

pub const METHOD_COMPLETION_COMPLETE: &str = "completion/complete";

// ── Request methods (server → client) ─────────────────────

pub const METHOD_SAMPLING_CREATE_MESSAGE: &str = "sampling/createMessage";
pub const METHOD_ELICITATION_CREATE: &str = "elicitation/create";
pub const METHOD_ROOTS_LIST: &str = "roots/list";

// ── Notification methods ──────────────────────────────────

pub const NOTIF_INITIALIZED: &str = "notifications/initialized";
pub const NOTIF_CANCELLED: &str = "notifications/cancelled";
pub const NOTIF_PROGRESS: &str = "notifications/progress";

pub const NOTIF_TOOLS_LIST_CHANGED: &str = "notifications/tools/list_changed";
pub const NOTIF_RESOURCES_LIST_CHANGED: &str = "notifications/resources/list_changed";
pub const NOTIF_RESOURCES_UPDATED: &str = "notifications/resources/updated";
pub const NOTIF_PROMPTS_LIST_CHANGED: &str = "notifications/prompts/list_changed";

pub const NOTIF_LOGGING_MESSAGE: &str = "notifications/message";
pub const NOTIF_ROOTS_LIST_CHANGED: &str = "notifications/roots/list_changed";

/// Classify whether a method is a request that goes client→server (upstream).
pub fn is_client_to_server_request(method: &str) -> bool {
    matches!(
        method,
        METHOD_INITIALIZE
            | METHOD_PING
            | METHOD_TOOLS_LIST
            | METHOD_TOOLS_CALL
            | METHOD_RESOURCES_LIST
            | METHOD_RESOURCES_READ
            | METHOD_RESOURCES_SUBSCRIBE
            | METHOD_RESOURCES_UNSUBSCRIBE
            | METHOD_RESOURCES_TEMPLATES_LIST
            | METHOD_PROMPTS_LIST
            | METHOD_PROMPTS_GET
            | METHOD_LOGGING_SET_LEVEL
            | METHOD_COMPLETION_COMPLETE
    )
}

/// Classify whether a method is a request that goes server→client (downstream).
pub fn is_server_to_client_request(method: &str) -> bool {
    matches!(
        method,
        METHOD_SAMPLING_CREATE_MESSAGE | METHOD_ELICITATION_CREATE | METHOD_ROOTS_LIST
    )
}

/// Does this method target a specific server namespace (tool call, resource read, etc.)?
pub fn is_routable_to_server(method: &str) -> bool {
    matches!(
        method,
        METHOD_TOOLS_CALL
            | METHOD_RESOURCES_READ
            | METHOD_RESOURCES_SUBSCRIBE
            | METHOD_RESOURCES_UNSUBSCRIBE
            | METHOD_PROMPTS_GET
            | METHOD_COMPLETION_COMPLETE
    )
}
