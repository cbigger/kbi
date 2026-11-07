//! Helper for native KBI MCP servers.
//!
//! - Takes the listening socket named `mcp` from systemd (sd_listen_fds; ADR-0001 d2).
//! - Accepts any number of connections and runs each as an independent MCP
//!   session (ADR-0007 d2).
//! - Frames newline-delimited JSON-RPC with a message size limit; malformed
//!   input gets an error and the session stays open.
//! - Lets a request handler send requests to the client. Sampling and
//!   elicitation requests carry `_meta["dev.kbi/relatedRequestId"]` naming the
//!   request being handled, so the kernel can attribute them (ADR-0007 d11).
//!
//! The helper is transport and correlation only. MCP semantics (initialize,
//! tools, resources) belong to the server's [`Handler`].

pub mod listen_fds;
mod rpc;
mod serve;
mod session;

pub use rpc::RpcError;
pub use serve::{serve, serve_connection, serve_stdio, ServeOptions};
pub use session::{Handler, RequestContext, SessionHandle};

/// `_meta` key carrying the ID of the request a server-to-client request relates to.
pub const RELATED_REQUEST_ID_KEY: &str = "dev.kbi/relatedRequestId";

/// Methods for which the related request ID is attached automatically.
pub const CORRELATED_METHODS: &[&str] = &["sampling/createMessage", "elicitation/create"];

/// Default maximum message size, matching the kernel's default (ADR-0017 d2).
pub const DEFAULT_MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
