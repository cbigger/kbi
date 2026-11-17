//! Checking rendered units before they are installed (ADR-0008 d16).
//!
//! The rendered units are staged in a private temporary directory and
//! checked with `systemd-analyze verify` against the live system, where the
//! package entry, `kbi-shim` and the shipped units they depend on are in
//! place. A unit that fails to load, names a command that is not executable,
//! or draws any warning blocks the install.
//!
//! `verify` also loads the units the staged ones depend on, so it can report
//! warnings about unrelated units on the host. Those are not ours to judge:
//! only a failing exit status, or output that names a staged unit, counts.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::outputs::FileSpec;

/// How many lines of unrelated output a failure quotes at most.
const QUOTE_LINES: usize = 20;

/// Verification of rendered units. Tests stand in for the real one.
pub trait Verify: Send {
    /// Check `units`, unit files not yet installed.
    fn verify(&self, units: &[FileSpec]) -> Result<(), Vec<String>>;
}

/// The unit files among a request's outputs.
pub fn unit_files(files: &[FileSpec]) -> Vec<FileSpec> {
    files
        .iter()
        .filter(|f| {
            f.path
                .extension()
                .is_some_and(|e| e == "service" || e == "socket")
        })
        .cloned()
        .collect()
}

/// `systemd-analyze verify`, run on the live system.
pub struct SystemdAnalyze;

/// A directory that is removed when dropped.
struct Staging(PathBuf);

impl Staging {
    fn new() -> std::io::Result<Self> {
        let template = std::env::temp_dir().join("kbi-apply-verify.XXXXXX");
        let c = CString::new(template.into_os_string().into_vec())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        let raw = c.into_raw();
        // SAFETY: mkdtemp rewrites the NUL-terminated template in place;
        // the buffer is reclaimed by CString::from_raw below.
        let made = unsafe { libc::mkdtemp(raw) };
        let c = unsafe { CString::from_raw(raw) };
        if made.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Staging(PathBuf::from(std::ffi::OsString::from_vec(
            c.into_bytes(),
        ))))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What identifies a staged unit in `verify`'s output: `kbi-mcp-x.` for a
/// plain unit, `kbi-mcp-x@` for a template and its instances.
fn marker(name: &str) -> String {
    match name.split_once('@') {
        Some((base, _)) => format!("{base}@"),
        None => match name.rsplit_once('.') {
            Some((base, _)) => format!("{base}."),
            None => name.to_string(),
        },
    }
}

/// Decide from `verify`'s exit status and output.
fn judge(success: bool, output: &str, staged: &Path, names: &[String]) -> Result<(), Vec<String>> {
    let markers: Vec<String> = names.iter().map(|n| marker(n)).collect();
    let prefix = format!("{}/", staged.display());
    let ours: Vec<String> = output
        .lines()
        .filter(|l| l.contains(&prefix) || markers.iter().any(|m| l.contains(m.as_str())))
        .map(|l| format!("systemd-analyze verify: {}", l.replace(&prefix, "")))
        .collect();
    if success && ours.is_empty() {
        return Ok(());
    }
    if !ours.is_empty() {
        return Err(ours);
    }
    let mut reasons = vec!["systemd-analyze verify failed".to_string()];
    reasons.extend(
        output
            .lines()
            .take(QUOTE_LINES)
            .map(|l| format!("systemd-analyze verify: {l}")),
    );
    Err(reasons)
}

impl Verify for SystemdAnalyze {
    fn verify(&self, units: &[FileSpec]) -> Result<(), Vec<String>> {
        if units.is_empty() {
            return Ok(());
        }
        let staging = Staging::new()
            .map_err(|e| vec![format!("cannot stage units for verification: {e}")])?;
        let mut paths = Vec::new();
        let mut names = Vec::new();
        for u in units {
            let name = u
                .path
                .file_name()
                .ok_or_else(|| vec![format!("{} has no file name", u.path.display())])?;
            let staged = staging.0.join(name);
            fs::write(&staged, &u.contents)
                .map_err(|e| vec![format!("cannot stage {}: {e}", staged.display())])?;
            names.push(name.to_string_lossy().into_owned());
            paths.push(staged);
        }
        let out = Command::new("systemd-analyze")
            .args(["verify", "--man=no", "--generators=no"])
            .args(&paths)
            .output()
            .map_err(|e| vec![format!("cannot run systemd-analyze: {e}")])?;
        let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&out.stderr));
        judge(out.status.success(), &text, &staging.0, &names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_output_about_the_staged_units_counts() {
        let staged = Path::new("/tmp/kbi-apply-verify.abc");
        let names = vec![
            "kbi-mcp-postgres.service".to_string(),
            "kbi-mcp-notes@.service".to_string(),
        ];
        let host_noise =
            "/usr/lib/systemd/system/other.service:15: Standard output type syslog is obsolete";
        judge(true, host_noise, staged, &names).unwrap();
        let ours = format!("{host_noise}\n/tmp/kbi-apply-verify.abc/kbi-mcp-postgres.service:8: Unknown key 'X' in section [Service], ignoring.");
        assert_eq!(
            judge(true, &ours, staged, &names).unwrap_err(),
            ["systemd-analyze verify: kbi-mcp-postgres.service:8: Unknown key 'X' in section [Service], ignoring."]
        );
        let instance =
            "kbi-mcp-notes@test_instance.service: Command /x is not executable: Permission denied";
        assert_eq!(judge(false, instance, staged, &names).unwrap_err().len(), 1);
        assert!(
            judge(true, "kbi-mcp-postgres2.service: whatever", staged, &names).is_ok(),
            "another server's unit is not ours"
        );
        let failed = judge(false, host_noise, staged, &names).unwrap_err();
        assert_eq!(
            failed[0], "systemd-analyze verify failed",
            "a failure always blocks"
        );
    }

    fn analyze_available() -> bool {
        if Command::new("systemd-analyze")
            .arg("--version")
            .output()
            .is_ok()
        {
            return true;
        }
        // The same switch as scripts/verify-units.sh.
        assert_eq!(
            std::env::var("KBI_SKIP_SYSTEMD_VERIFY").as_deref(),
            Ok("1"),
            "systemd-analyze not found; install systemd or set KBI_SKIP_SYSTEMD_VERIFY=1"
        );
        false
    }

    #[test]
    fn the_real_verifier_passes_a_sound_unit_and_blocks_broken_ones() {
        if !analyze_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let unit = |body: &str| {
            vec![FileSpec::new(
                dir.path().join("kbi-mcp-verifytest.service"),
                format!("[Service]\nType=simple\n{body}\n"),
                0o644,
            )]
        };
        SystemdAnalyze.verify(&unit("ExecStart=/bin/true")).unwrap();
        let unknown = SystemdAnalyze
            .verify(&unit("ExecStart=/bin/true\nExecStartBogus=/bin/sh"))
            .unwrap_err();
        assert!(
            unknown.iter().any(|r| r.contains("Unknown key")),
            "{unknown:?}"
        );
        let missing = SystemdAnalyze
            .verify(&unit("ExecStart=/nonexistent/kbi-verify-test"))
            .unwrap_err();
        assert!(
            missing.iter().any(|r| r.contains("kbi-mcp-verifytest")),
            "{missing:?}"
        );
    }
}
