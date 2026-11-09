//! The KBI kernel: the MCP message router (architecture.md section 13).
//!
//! [`router`] holds all routing logic as an I/O-free state machine
//! (ADR-0017). [`driver`] does all of the I/O around it. The binary in
//! `main.rs` loads the configuration, takes its sockets from systemd and runs
//! the driver.

pub mod config;
pub mod driver;
pub mod jsonrpc;
pub mod mcp;
pub mod permissions;
pub mod router;
pub mod systemd;

// Parked until their phases: sampling relay (Phase 11), tasks (Phase 13),
// elicitation relay (Phase 11).
mod elicitation;
mod sampling;
mod tasks;
