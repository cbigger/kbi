//! The manifest definition lives in the shared `kbi-manifest` crate
//! (architecture.md section 4). This module keeps policy's call sites stable.

pub use kbi_manifest::Manifest;

/// Parse and validate a manifest.
pub fn parse(yaml: &str) -> anyhow::Result<Manifest> {
    Ok(kbi_manifest::parse(yaml)?)
}
