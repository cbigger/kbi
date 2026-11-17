//! Rendering (ADR-0008 d6 to d9, d15; ADR-0020; ADR-0028).
//!
//! [`Renderer`] turns a stored or newly received request into the files it
//! produces. It checks the request completely first, against its grammar,
//! the compiled-in ring floor, the server's current approval record and the
//! host, so a request re-rendered by `rerender` is checked again exactly as
//! a new one is (ADR-0008 d15).
//!
//! - [`encode`]: per-directive encoders, the only way a value reaches a unit;
//! - [`unit`]: the compiled-in templates;
//! - [`profile`]: sampling and elicitation profiles.

pub mod encode;
pub mod profile;
pub mod unit;

use kbi_apply_protocol::RequestType;
use serde_json::Value;

use crate::approval::{self, Approval};
use crate::checks::{check_profile, check_unit};
use crate::layout::Layout;
use crate::outputs::FileSpec;
use crate::requests::{parse, ProfileRequest, UnitRequest};

/// What kbi-apply needs from the request types' renderers: the files a
/// request produces once it passes every check, or every reason it does
/// not.
pub trait Render: Send {
    fn render(&self, kind: &str, request: &Value) -> Result<Vec<FileSpec>, Vec<String>>;
}

/// The built-in renderers.
pub struct Renderer {
    layout: Layout,
}

impl Renderer {
    pub fn new(layout: Layout) -> Self {
        Renderer { layout }
    }

    /// The approval record of the server a request names, once the name is
    /// known to be valid, so the record's path cannot leave its directory.
    fn approval_for(&self, request: &Value) -> Result<Approval, Vec<String>> {
        let server = request
            .get("server")
            .and_then(Value::as_str)
            .unwrap_or_default();
        kbi_names::validate_package_server_name(server)
            .map_err(|e| vec![format!("server {server:?}: {e}")])?;
        approval::load(&self.layout.approvals_dir, server).map_err(|e| vec![e])
    }
}

impl Render for Renderer {
    fn render(&self, kind: &str, request: &Value) -> Result<Vec<FileSpec>, Vec<String>> {
        match RequestType::parse(kind) {
            Some(kind @ (RequestType::Unit | RequestType::PerAgentUnit)) => {
                let req = parse::<UnitRequest>(request)?;
                let approval = self.approval_for(request)?;
                check_unit(&req, kind, &approval, &self.layout)?;
                unit::render(&req, kind, &self.layout)
            }
            Some(RequestType::Profile) => {
                let req = parse::<ProfileRequest>(request)?;
                let approval = self.approval_for(request)?;
                check_profile(&req, &approval)?;
                profile::render(&req.server, request, &self.layout)
            }
            _ => Err(vec![format!("no renderer for {kind} requests")]),
        }
    }
}

/// No renderers: every request is refused. For tests of the request loop.
pub struct NoRenderers;

impl Render for NoRenderers {
    fn render(&self, kind: &str, _request: &Value) -> Result<Vec<FileSpec>, Vec<String>> {
        Err(vec![format!(
            "no renderer for {kind} requests in this build"
        )])
    }
}
