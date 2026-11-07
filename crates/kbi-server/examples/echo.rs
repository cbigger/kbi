//! Minimal socket-activated server for trying the helper by hand:
//!
//!     systemd-socket-activate -l /tmp/echo.sock --fdname=mcp target/debug/examples/echo
//!
//! Each connection is its own session; `echo` returns its params, `whoami`
//! returns the session number. The process exits when the last session closes.

use std::sync::Arc;

use kbi_server::{listen_fds, serve, Handler, RequestContext, RpcError, ServeOptions};
use serde_json::{json, Value};

struct Echo;

impl Handler for Echo {
    async fn handle_request(
        &self,
        ctx: RequestContext,
        method: String,
        params: Value,
    ) -> Result<Value, RpcError> {
        match method.as_str() {
            "echo" => Ok(params),
            "whoami" => Ok(json!(ctx.session().session_id())),
            other => Err(RpcError::method_not_found(other)),
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let listener = listen_fds::listener(listen_fds::MCP_FD_NAME)?;
    serve(listener, Arc::new(Echo), ServeOptions::default()).await
}
