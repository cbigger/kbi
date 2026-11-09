// Read-only unit state over D-Bus, for failure reporting (ADR-0017 d10).
// Parked until Phase 2.
#[allow(dead_code)]
pub mod dbus;
#[allow(dead_code)]
pub mod events;
pub mod journal;
pub mod notify;
