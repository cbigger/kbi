//! Packages: staging into quarantine, expiry, installing by digest, and
//! removal (ADR-0010 d7 to d11; ADR-0021 d1 to d3; ADR-0043; architecture.md
//! 10.4).
//!
//! - **Stage.** The archive arrives as a descriptor. Its SHA-256 digest is
//!   computed while it is read, and it is unpacked by KBI's own reader into a
//!   private staging directory, which becomes `quarantine/<hex>/` only once
//!   it is complete.
//! - **Expiry.** Each stage first removes quarantine entries older than the
//!   expiry, and any leftover staging directory.
//! - **Install** renames `quarantine/<hex>/` to `packages/<server>/<hex>/`,
//!   only when the server's approval record names that digest.
//! - **Removal** deletes `packages/<server>/<hex>/` only. The packages
//!   directory is its own record: kbi-apply is its only writer.

pub mod fsops;
pub mod tar;

use std::ffi::CStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::io::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::layout::Layout;
use crate::requests::{parse, valid_digest};
use fsops::cname;
pub use tar::Limits;

/// How long a staged package waits to be installed (ADR-0010 d10). Read
/// from `apply.toml` from Phase 4b section 9 (ADR-0043 d11).
pub const QUARANTINE_EXPIRY: Duration = Duration::from_secs(24 * 60 * 60);

/// The prefix of a staging directory inside quarantine.
const STAGING: &str = ".staging-";

#[derive(Debug, Clone)]
pub struct PackageConfig {
    pub expiry: Duration,
    /// The longest wait for archive data before staging gives up.
    pub read_timeout: Duration,
    pub limits: Limits,
}

impl Default for PackageConfig {
    fn default() -> Self {
        PackageConfig {
            expiry: QUARANTINE_EXPIRY,
            read_timeout: Duration::from_secs(30),
            limits: Limits::PACKAGE,
        }
    }
}

/// `{"type": "stage-package"}`: nothing else. The archive is the descriptor.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageRequest {
    #[serde(rename = "type")]
    pub kind: String,
}

/// `{"type": "install-package", "server": …, "digest": "sha256:…"}`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRequest {
    #[serde(rename = "type")]
    pub kind: String,
    pub server: String,
    pub digest: String,
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn hex_of(digest: &str) -> &str {
    digest.strip_prefix("sha256:").unwrap_or(digest)
}

/// Create a fixed host directory if it is missing, open it, and set its
/// mode to 0755 whatever the umask: quarantine and packages are kbi-apply's
/// alone (ADR-0010 d1; ADR-0021 d1).
fn host_dir(path: &Path) -> Result<OwnedFd, String> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    let fd = fsops::open_dir(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    fsops::fchmod(fd.as_raw_fd(), 0o755).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(fd)
}

// ── reading the archive ─────────────────────────────────────────────────────

/// Reads a descriptor, failing when no data arrives within `timeout`.
struct TimeoutReader {
    file: File,
    timeout: Duration,
}

impl Read for TimeoutReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut pfd = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = self.timeout.as_millis().min(i32::MAX as u128) as i32;
        loop {
            // SAFETY: one valid pollfd.
            let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
            if rc > 0 {
                break;
            }
            if rc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("no data for {} s", self.timeout.as_secs()),
                ));
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
        self.file.read(buf)
    }
}

/// Hashes and counts every byte read, and stops at the stream limit.
struct Hashing<R> {
    inner: R,
    hasher: Sha256,
    read: u64,
    limit: u64,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if self.read > self.limit {
            return Err(io::Error::other(format!(
                "the archive is larger than {} bytes",
                self.limit
            )));
        }
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

/// The archive's descriptor must be a regular file or a pipe, open for
/// reading (ADR-0043 d8).
fn check_archive_fd(fd: &OwnedFd) -> Result<(), String> {
    let st = fsops::fstat(fd.as_raw_fd()).map_err(|e| format!("the archive: {e}"))?;
    let kind = st.st_mode & libc::S_IFMT;
    // SAFETY: F_GETFL on an open descriptor.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    // An O_PATH descriptor reports O_RDONLY but cannot be read.
    let readable = flags >= 0
        && flags & libc::O_PATH == 0
        && matches!(flags & libc::O_ACCMODE, libc::O_RDONLY | libc::O_RDWR);
    if (kind != libc::S_IFREG && kind != libc::S_IFIFO) || !readable {
        return Err("the archive must be a regular file or a pipe, open for reading".into());
    }
    Ok(())
}

// ── staging and expiry ──────────────────────────────────────────────────────

/// A staged archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    pub digest: String,
    pub entries: u64,
    pub bytes: u64,
    /// The digest was already in quarantine; its age was reset.
    pub existing: bool,
    /// Quarantine entries and staging directories removed by the sweep.
    pub swept: usize,
    pub notes: Vec<String>,
}

impl Staged {
    pub fn to_json(&self) -> Value {
        json!({
            "digest": self.digest,
            "entries": self.entries,
            "bytes": self.bytes,
            "existing": self.existing,
            "swept": self.swept,
            "notes": self.notes,
        })
    }
}

/// Remove expired quarantine entries, and every staging directory left by
/// an interrupted stage: with one request at a time, none is in use.
/// Names kbi-apply does not write are left alone. Failures are notes.
pub fn sweep(quarantine: &OwnedFd, expiry: Duration, now: SystemTime) -> (usize, Vec<String>) {
    let mut removed = 0;
    let mut notes = Vec::new();
    let names = match fsops::list_dir(quarantine.as_raw_fd()) {
        Ok(n) => n,
        Err(e) => return (0, vec![format!("cannot list quarantine: {e}")]),
    };
    let now_secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    for name in names {
        let Ok(text) = name.to_str() else { continue };
        let expired = if text.starts_with(STAGING) {
            true
        } else if is_hex64(text) {
            match fsops::stat_at(quarantine.as_raw_fd(), &name) {
                Ok(st) if fsops::is_dir(&st) => {
                    let age = now_secs.saturating_sub(st.st_mtime).max(0) as u64;
                    age >= expiry.as_secs()
                }
                _ => false,
            }
        } else {
            false
        };
        if expired {
            match fsops::remove_tree_at(quarantine.as_raw_fd(), &name) {
                Ok(()) => removed += 1,
                Err(e) => notes.push(format!("cannot remove quarantine/{text}: {e}")),
            }
        }
    }
    (removed, notes)
}

fn staging_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{STAGING}{}-{nanos}", std::process::id())
}

/// Stage the archive read from `archive` (ADR-0010 d8 to d10; ADR-0043 d8
/// to d11).
pub fn stage(
    layout: &Layout,
    cfg: &PackageConfig,
    archive: OwnedFd,
) -> Result<Staged, Vec<String>> {
    check_archive_fd(&archive).map_err(|e| vec![e])?;
    let quarantine = host_dir(&layout.quarantine_dir).map_err(|e| vec![e])?;
    let qfd = quarantine.as_raw_fd();
    let (swept, notes) = sweep(&quarantine, cfg.expiry, SystemTime::now());

    let staging = cname(&staging_name()).map_err(|e| vec![e.to_string()])?;
    fsops::mkdir_at(qfd, &staging, 0o700)
        .map_err(|e| vec![format!("cannot create a staging directory: {e}")])?;
    let unpacked = (|| -> Result<(String, u64, u64, OwnedFd), String> {
        let dir = fsops::open_dir_at(qfd, &staging).map_err(|e| e.to_string())?;
        fsops::fchmod(dir.as_raw_fd(), 0o700).map_err(|e| e.to_string())?;
        let src = Hashing {
            inner: TimeoutReader {
                file: File::from(archive),
                timeout: cfg.read_timeout,
            },
            hasher: Sha256::new(),
            read: 0,
            limit: cfg.limits.stream,
        };
        let mut reader = tar::Reader::new(src, cfg.limits);
        tar::unpack(&mut reader, dir.as_raw_fd())?;
        let (entries, bytes) = (reader.entries(), reader.total());
        let hash = reader.into_inner().hasher.finalize();
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        Ok((hex, entries, bytes, dir))
    })();
    let discard = |reason: String| -> Vec<String> {
        let _ = fsops::remove_tree_at(qfd, &staging);
        vec![reason]
    };
    let (hex, entries, bytes, dir) = unpacked.map_err(&discard)?;
    let entry = cname(&hex).map_err(|e| vec![e.to_string()])?;

    let existing = match fsops::stat_at(qfd, &entry) {
        Ok(st) if fsops::is_dir(&st) => true,
        Ok(_) => {
            return Err(discard(format!(
                "quarantine/{hex} exists and is not a directory"
            )))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(discard(format!("quarantine/{hex}: {e}"))),
    };
    if existing {
        drop(dir);
        let _ = fsops::remove_tree_at(qfd, &staging);
    } else {
        let finish = || -> io::Result<()> {
            fsops::syncfs(dir.as_raw_fd())?;
            fsops::fchmod(dir.as_raw_fd(), 0o755)?;
            fsops::rename_noreplace(qfd, &staging, qfd, &entry)?;
            fsops::fsync(qfd)
        };
        finish().map_err(|e| discard(format!("cannot move the package into quarantine: {e}")))?;
    }
    // The entry's age starts now, for a new and a repeated stage alike.
    fsops::touch_at(qfd, &entry).map_err(|e| vec![format!("quarantine/{hex}: {e}")])?;
    Ok(Staged {
        digest: format!("sha256:{hex}"),
        entries,
        bytes,
        existing,
        swept,
        notes,
    })
}

/// Check a `stage-package` request's body.
pub fn check_stage_request(body: &Value) -> Result<(), Vec<String>> {
    parse::<StageRequest>(body).map(drop)
}

// ── installing and removing ─────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub path: PathBuf,
    /// The digest was already installed.
    pub existing: bool,
}

/// Open `packages/<server>`, creating it (and `packages`) if missing.
fn server_dir(layout: &Layout, server: &str) -> Result<OwnedFd, String> {
    let packages = host_dir(&layout.packages_dir)?;
    let name = cname(server).map_err(|e| e.to_string())?;
    let created = match fsops::mkdir_at(packages.as_raw_fd(), &name, 0o755) {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => false,
        Err(e) => return Err(format!("cannot create packages/{server}: {e}")),
    };
    let dir = fsops::open_dir_at(packages.as_raw_fd(), &name)
        .map_err(|e| format!("cannot open packages/{server}: {e}"))?;
    if created {
        fsops::fchmod(dir.as_raw_fd(), 0o755).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

fn exists_as_dir(dir: &OwnedFd, name: &CStr) -> io::Result<bool> {
    match fsops::stat_at(dir.as_raw_fd(), name) {
        Ok(st) if fsops::is_dir(&st) => Ok(true),
        Ok(_) => Err(io::Error::other("exists and is not a directory")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Install a staged package (ADR-0010 d10; ADR-0043 d12).
pub fn install(layout: &Layout, server: &str, digest: &str) -> Result<Installed, Vec<String>> {
    if let Err(e) = kbi_names::validate_package_server_name(server) {
        return Err(vec![format!("server name {server:?}: {e}")]);
    }
    if !valid_digest(digest) {
        return Err(vec![
            "package digest must be sha256: and 64 lowercase hex digits".into(),
        ]);
    }
    let approval = crate::approval::load(&layout.approvals_dir, server).map_err(|e| vec![e])?;
    if approval.package.digest != digest {
        return Err(vec![format!(
            "the approval record for {server} names {}, not {digest}",
            approval.package.digest
        )]);
    }
    let hex = hex_of(digest);
    let entry = cname(hex).map_err(|e| vec![e.to_string()])?;
    let path = layout.package_dir(server, digest);
    let sdir = server_dir(layout, server).map_err(|e| vec![e])?;
    let quarantine = match fsops::open_dir(&layout.quarantine_dir) {
        Ok(q) => Some(q),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(vec![format!("cannot open quarantine: {e}")]),
    };
    let staged = match &quarantine {
        Some(q) => exists_as_dir(q, &entry).map_err(|e| vec![format!("quarantine/{hex}: {e}")])?,
        None => false,
    };

    if exists_as_dir(&sdir, &entry).map_err(|e| vec![format!("{}: {e}", path.display())])? {
        // Already installed: the quarantine copy is no longer needed.
        if let (Some(q), true) = (&quarantine, staged) {
            fsops::remove_tree_at(q.as_raw_fd(), &entry)
                .map_err(|e| vec![format!("cannot remove quarantine/{hex}: {e}")])?;
        }
        return Ok(Installed {
            path,
            existing: true,
        });
    }
    let Some(q) = quarantine.filter(|_| staged) else {
        return Err(vec![format!(
            "{digest} is not in quarantine (it may have expired); stage the archive again"
        )]);
    };
    fsops::rename_noreplace(q.as_raw_fd(), &entry, sdir.as_raw_fd(), &entry).map_err(|e| {
        if e.raw_os_error() == Some(libc::EXDEV) {
            vec!["quarantine and packages are on different filesystems, \
                  so the install cannot be an atomic rename (ADR-0010 d10)"
                .to_string()]
        } else {
            vec![format!("cannot install {digest}: {e}")]
        }
    })?;
    fsops::fsync(sdir.as_raw_fd()).map_err(|e| vec![e.to_string()])?;
    fsops::fsync(q.as_raw_fd()).map_err(|e| vec![e.to_string()])?;
    Ok(Installed {
        path,
        existing: false,
    })
}

/// Handle an `install-package` request's body.
pub fn install_request(layout: &Layout, body: &Value) -> Result<Value, Vec<String>> {
    let req: InstallRequest = parse(body)?;
    let done = install(layout, &req.server, &req.digest)?;
    Ok(json!({
        "installed": done.path.display().to_string(),
        "existing": done.existing,
    }))
}

/// Remove an installed package directory, `packages/<server>/<hex>/`, and
/// nothing else (ADR-0043 d13). `Ok(false)` if it was not there. Used by the
/// uninstall and update flows that arrive in Phase 4b and Phase 7.
pub fn remove_package(layout: &Layout, server: &str, digest: &str) -> Result<bool, String> {
    if let Err(e) = kbi_names::validate_package_server_name(server) {
        return Err(format!("server name {server:?}: {e}"));
    }
    if !valid_digest(digest) {
        return Err("package digest must be sha256: and 64 lowercase hex digits".into());
    }
    let hex = hex_of(digest);
    let packages = match fsops::open_dir(&layout.packages_dir) {
        Ok(p) => p,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("cannot open packages: {e}")),
    };
    let sname = cname(server).map_err(|e| e.to_string())?;
    let sdir = match fsops::open_dir_at(packages.as_raw_fd(), &sname) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("cannot open packages/{server}: {e}")),
    };
    let entry = cname(hex).map_err(|e| e.to_string())?;
    match exists_as_dir(&sdir, &entry) {
        Ok(true) => {}
        Ok(false) => return Ok(false),
        Err(e) => return Err(format!("packages/{server}/{hex}: {e}")),
    }
    fsops::remove_tree_at(sdir.as_raw_fd(), &entry)
        .map_err(|e| format!("cannot remove packages/{server}/{hex}: {e}"))?;
    Ok(true)
}
