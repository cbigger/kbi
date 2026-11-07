use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use tracing::info;

use crate::package::{self, PackageInfo};

/// Install a package from a local source directory into the registry.
///
/// Validates the source, copies it to `{registry_dir}/packages/{name}/`,
/// and returns the package info with the final installed path.
pub fn install_package(source: &str, registry_dir: &str) -> Result<PackageInfo> {
    let source_path = Path::new(source);
    if !source_path.exists() {
        bail!("source path '{}' does not exist", source);
    }

    if !source_path.is_dir() {
        bail!(
            "source '{}' is not a directory (tar.gz support is planned for a future release)",
            source
        );
    }

    // Validate the source package structure.
    let info = package::validate_package_structure(source_path)?;
    let name = &info.manifest.name;

    let packages_dir = Path::new(registry_dir).join("packages");
    let dest = packages_dir.join(name);

    // Create packages dir if needed.
    std::fs::create_dir_all(&packages_dir).with_context(|| {
        format!(
            "failed to create packages directory {}",
            packages_dir.display()
        )
    })?;

    // If already installed, remove old version.
    if dest.exists() {
        info!(server = %name, "replacing existing package");
        std::fs::remove_dir_all(&dest)
            .with_context(|| format!("failed to remove existing package at {}", dest.display()))?;
    }

    // Copy source directory to destination.
    copy_dir_recursive(source_path, &dest)
        .with_context(|| format!("failed to copy package to {}", dest.display()))?;

    info!(server = %name, dest = %dest.display(), "package installed");

    // Re-validate from the installed location to get correct paths.
    package::validate_package_structure(&dest)
}

/// Path of an installed package. The name is validated first, so it can
/// never step outside the packages directory.
fn package_path(name: &str, registry_dir: &str) -> Result<PathBuf> {
    if let Err(e) = kbi_names::validate_server_name(name) {
        bail!("invalid server name {name:?}: {e}");
    }
    Ok(Path::new(registry_dir).join("packages").join(name))
}

/// Remove an installed package from the registry.
pub fn remove_package(name: &str, registry_dir: &str) -> Result<()> {
    let dest = package_path(name, registry_dir)?;

    if !dest.exists() {
        bail!("package '{}' is not installed", name);
    }

    std::fs::remove_dir_all(&dest)
        .with_context(|| format!("failed to remove package at {}", dest.display()))?;

    info!(server = %name, "package removed");
    Ok(())
}

/// List all installed packages.
pub fn list_packages(registry_dir: &str) -> Result<Vec<PackageInfo>> {
    let packages_dir = Path::new(registry_dir).join("packages");

    if !packages_dir.exists() {
        return Ok(Vec::new());
    }

    let mut packages = Vec::new();

    for entry in std::fs::read_dir(&packages_dir)
        .with_context(|| format!("failed to read {}", packages_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();

        if !path.is_dir() {
            continue;
        }

        match package::validate_package_structure(&path) {
            Ok(info) => packages.push(info),
            Err(e) => {
                tracing::warn!(
                    dir = %path.display(),
                    error = %e,
                    "skipping invalid package directory"
                );
            }
        }
    }

    // Sort by name for deterministic output.
    packages.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    Ok(packages)
}

/// Get a specific installed package by name.
pub fn get_package(name: &str, registry_dir: &str) -> Result<PackageInfo> {
    let dest = package_path(name, registry_dir)?;

    if !dest.exists() {
        bail!("package '{}' is not installed", name);
    }

    package::validate_package_structure(&dest)
}

/// Recursively copy a directory.
fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;

    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());

        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const MANIFEST: &str = r#"
name: test-server
version: 1.0.0
description: "A test server."
runtime:
  type: binary
  entry: bin/server
  transport: socket
trust:
  minimum_ring: 1
  network:
    mode: none
tools:
  - name: hello
    description: "Say hello."
resources:
  - uri: "skill://test-server/SKILL.md"
"#;

    fn create_test_package(dir: &Path) {
        fs::write(dir.join("kbi-manifest.yaml"), MANIFEST).unwrap();
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/server"), "#!/bin/sh\necho hello").unwrap();
    }

    #[test]
    fn names_cannot_escape_the_packages_directory() {
        let registry = tempfile::tempdir().unwrap();
        let outside = registry.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        let dir = registry.path().to_str().unwrap();
        for bad in ["../outside", "/etc", "a/../../x", "", "..", "Policy"] {
            assert!(remove_package(bad, dir).is_err(), "{bad}");
            assert!(get_package(bad, dir).is_err(), "{bad}");
        }
        assert!(outside.exists());
    }

    #[test]
    fn install_and_list() {
        let src = tempfile::tempdir().unwrap();
        let registry = tempfile::tempdir().unwrap();

        create_test_package(src.path());

        let info = install_package(
            src.path().to_str().unwrap(),
            registry.path().to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(info.manifest.name, "test-server");
        assert!(info.package_dir.starts_with(registry.path()));

        let packages = list_packages(registry.path().to_str().unwrap()).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].manifest.name, "test-server");
    }

    #[test]
    fn install_replaces_existing() {
        let src = tempfile::tempdir().unwrap();
        let registry = tempfile::tempdir().unwrap();

        create_test_package(src.path());

        install_package(
            src.path().to_str().unwrap(),
            registry.path().to_str().unwrap(),
        )
        .unwrap();

        // Install again — should replace.
        let info = install_package(
            src.path().to_str().unwrap(),
            registry.path().to_str().unwrap(),
        )
        .unwrap();

        assert_eq!(info.manifest.name, "test-server");
    }

    #[test]
    fn get_package_found() {
        let src = tempfile::tempdir().unwrap();
        let registry = tempfile::tempdir().unwrap();

        create_test_package(src.path());
        install_package(
            src.path().to_str().unwrap(),
            registry.path().to_str().unwrap(),
        )
        .unwrap();

        let info = get_package("test-server", registry.path().to_str().unwrap()).unwrap();
        assert_eq!(info.manifest.name, "test-server");
    }

    #[test]
    fn get_package_not_found() {
        let registry = tempfile::tempdir().unwrap();
        let err = get_package("nonexistent", registry.path().to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("not installed"));
    }

    #[test]
    fn remove_package_ok() {
        let src = tempfile::tempdir().unwrap();
        let registry = tempfile::tempdir().unwrap();

        create_test_package(src.path());
        install_package(
            src.path().to_str().unwrap(),
            registry.path().to_str().unwrap(),
        )
        .unwrap();

        remove_package("test-server", registry.path().to_str().unwrap()).unwrap();

        let packages = list_packages(registry.path().to_str().unwrap()).unwrap();
        assert!(packages.is_empty());
    }

    #[test]
    fn remove_package_not_found() {
        let registry = tempfile::tempdir().unwrap();
        let err = remove_package("nonexistent", registry.path().to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("not installed"));
    }

    #[test]
    fn list_empty_registry() {
        let registry = tempfile::tempdir().unwrap();
        let packages = list_packages(registry.path().to_str().unwrap()).unwrap();
        assert!(packages.is_empty());
    }

    #[test]
    fn install_nonexistent_source() {
        let registry = tempfile::tempdir().unwrap();
        let err =
            install_package("/nonexistent/path", registry.path().to_str().unwrap()).unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }
}
