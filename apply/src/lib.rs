//! kbi-apply: the only writer of derived host state (architecture.md 3.4;
//! ADR-0008, ADR-0010).
//!
//! It runs as root, takes typed requests on two sockets, checks them against
//! the ring floor and root's records, and writes units, packages, profiles,
//! generated configuration and accounts. Its functions take their target
//! directories as parameters, so the test suite runs the real code against
//! temporary directories; the installed binary always uses the fixed paths
//! (ADR-0026 d4; Phase 4 plan, design decision 8).

pub mod approval;
pub mod audit;
pub mod checks;
pub mod layout;
pub mod outputs;
pub mod package;
pub mod peer;
pub mod render;
pub mod requests;
pub mod server;
pub mod verify;

pub use layout::Layout;
pub use render::{NoRenderers, Render, Renderer};
pub use server::{serve, serve_with, ApplyConfig};
pub use verify::{SystemdAnalyze, Verify};
