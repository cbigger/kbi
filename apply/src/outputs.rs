//! kbi-apply's outputs: the files it generates, and what it remembers about
//! them (ADR-0008 d12 to d15, d18; architecture.md 3.4 steps 6 to 8).
//!
//! - Every accepted request is stored with a hash of each file written for
//!   it, as a record under `<state>/records/<kind>/<name>.json`.
//! - Files are written atomically: a temporary file in the destination
//!   directory, created exclusively with `O_NOFOLLOW`, synced, then renamed.
//! - A generated file that differs from its recorded hash was edited by
//!   root. It is saved beside itself as `<file>.kbi-saved-<time>` and then
//!   regenerated. A file kbi-apply did not record but must now write is saved
//!   the same way.
//! - Only recorded paths are ever removed. Drop-ins kbi-apply did not write
//!   are never read, changed or removed.
//! - Every write stays inside the configured output roots, so a mistake in a
//!   renderer cannot reach anywhere else.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::audit::rfc3339;

/// One file a request produces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSpec {
    pub path: PathBuf,
    pub contents: Vec<u8>,
    /// File mode, such as 0o644.
    pub mode: u32,
    /// A group to own the file, such as `kbi-kernel` for the catalog. The
    /// owner is always kbi-apply's own user, root.
    pub group: Option<u32>,
    /// Mode for any parent directories that must be created.
    pub dir_mode: u32,
}

impl FileSpec {
    pub fn new(path: impl Into<PathBuf>, contents: impl Into<Vec<u8>>, mode: u32) -> Self {
        FileSpec {
            path: path.into(),
            contents: contents.into(),
            mode,
            group: None,
            dir_mode: 0o755,
        }
    }
}

/// What the stored record of a request names: its kind and its subject,
/// such as `unit` and a server name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecordKey {
    pub kind: String,
    pub name: String,
}

impl RecordKey {
    /// Kinds are request-type names; names are server names or usernames.
    pub fn new(kind: &str, name: &str) -> Result<Self, String> {
        let kind_ok = !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase() || c == '-');
        let name_ok = kbi_names::validate_server_name(name).is_ok()
            || kbi_names::validate_username(name).is_ok();
        if !kind_ok || !name_ok {
            return Err(format!("invalid record {kind:?}/{name:?}"));
        }
        Ok(RecordKey {
            kind: kind.to_string(),
            name: name.to_string(),
        })
    }
}

/// A stored request and the files written for it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub request: Value,
    /// Path → `sha256:<hex>` of what was written.
    pub files: BTreeMap<PathBuf, String>,
}

/// What applying a request did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub written: Vec<PathBuf>,
    pub unchanged: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
    /// (file, where root's version was saved).
    pub saved: Vec<(PathBuf, PathBuf)>,
}

impl Applied {
    pub fn changed(&self) -> bool {
        !self.written.is_empty() || !self.removed.is_empty()
    }

    /// One line per saved file, for the reply and the audit log.
    pub fn notes(&self) -> Vec<String> {
        self.saved
            .iter()
            .map(|(file, saved)| {
                format!(
                    "{} was changed outside kbi-apply; that version is saved as {}",
                    file.display(),
                    saved.display()
                )
            })
            .collect()
    }
}

/// systemd, as kbi-apply uses it. Tests record the calls instead.
pub trait Systemd: Send {
    fn daemon_reload(&mut self) -> Result<(), String>;
}

/// The real systemd.
pub struct Systemctl;

impl Systemd for Systemctl {
    fn daemon_reload(&mut self) -> Result<(), String> {
        let status = std::process::Command::new("systemctl")
            .arg("daemon-reload")
            .status()
            .map_err(|e| format!("cannot run systemctl: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("systemctl daemon-reload exited with {status}"))
        }
    }
}

pub fn digest(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    let mut hex = String::with_capacity(71);
    hex.push_str("sha256:");
    for b in hash {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

fn file_digest(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        // A symlink or anything else at the path is never ours.
        Ok(m) if !m.file_type().is_file() => Ok(Some("not-a-regular-file".into())),
        Ok(_) => Ok(Some(digest(&fs::read(path)?))),
    }
}

/// An absolute path with no `.` or `..` components.
fn normalized(path: &Path) -> bool {
    path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

/// `<file>.kbi-saved-<time>`, unused.
fn saved_name(path: &Path, now: SystemTime) -> PathBuf {
    let stamp: String = rfc3339(now)
        .chars()
        .filter(|c| *c != '-' && *c != ':')
        .collect();
    let base = format!("{}.kbi-saved-{stamp}", path.display());
    let mut candidate = PathBuf::from(&base);
    let mut n = 1;
    while fs::symlink_metadata(&candidate).is_ok() {
        n += 1;
        candidate = PathBuf::from(format!("{base}-{n}"));
    }
    candidate
}

/// Write `spec` atomically, replacing whatever is at its path without
/// following it.
fn write_atomic(spec: &FileSpec) -> io::Result<()> {
    let dir = spec
        .path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent directory"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(spec.dir_mode)
        .create(dir)?;
    let name = spec.path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!(".{name}.kbi-tmp-{}", std::process::id()));
    // A temporary file left by a crashed run of ours.
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(spec.mode)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(&spec.contents)?;
        // The mode exactly, whatever the umask.
        f.set_permissions(fs::Permissions::from_mode(spec.mode))?;
        if let Some(gid) = spec.group {
            // SAFETY: fchown on a descriptor we own; uid -1 keeps the owner.
            if unsafe { libc::fchown(f.as_raw_fd(), u32::MAX, gid) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        f.sync_all()?;
        fs::rename(&tmp, &spec.path)?;
        // Make the rename durable.
        fs::File::open(dir)?.sync_all()
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Records and the files they name.
pub struct Outputs {
    state_dir: PathBuf,
    roots: Vec<PathBuf>,
    systemd: Box<dyn Systemd>,
}

impl Outputs {
    pub fn new(
        state_dir: impl Into<PathBuf>,
        roots: Vec<PathBuf>,
        systemd: Box<dyn Systemd>,
    ) -> Self {
        Outputs {
            state_dir: state_dir.into(),
            roots,
            systemd,
        }
    }

    fn record_path(&self, key: &RecordKey) -> PathBuf {
        self.state_dir
            .join("records")
            .join(&key.kind)
            .join(format!("{}.json", key.name))
    }

    pub fn record(&self, key: &RecordKey) -> Result<Option<Record>, String> {
        let path = self.record_path(key);
        match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("corrupt record {}: {e}", path.display())),
        }
    }

    fn store(&self, key: &RecordKey, record: &Record) -> Result<(), String> {
        let mut spec = FileSpec::new(
            self.record_path(key),
            serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?,
            0o600,
        );
        spec.dir_mode = 0o700;
        write_atomic(&spec)
            .map_err(|e| format!("cannot store the record of {}/{}: {e}", key.kind, key.name))
    }

    /// Every stored record, in order.
    pub fn records(&self) -> Result<Vec<(RecordKey, Record)>, String> {
        let mut out = Vec::new();
        let base = self.state_dir.join("records");
        let Ok(kinds) = fs::read_dir(&base) else {
            return Ok(out);
        };
        for kind in kinds.flatten() {
            let kind_name = kind.file_name().to_string_lossy().into_owned();
            let Ok(files) = fs::read_dir(kind.path()) else {
                continue;
            };
            for file in files.flatten() {
                let file_name = file.file_name().to_string_lossy().into_owned();
                let Some(name) = file_name.strip_suffix(".json") else {
                    continue;
                };
                let Ok(key) = RecordKey::new(&kind_name, name) else {
                    continue;
                };
                if let Some(record) = self.record(&key)? {
                    out.push((key, record));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    fn check_target(&self, path: &Path) -> Result<(), String> {
        if !normalized(path) {
            return Err(format!(
                "{} is not an absolute, normalized path",
                path.display()
            ));
        }
        if !self
            .roots
            .iter()
            .any(|root| path.starts_with(root) && path != root)
        {
            return Err(format!(
                "{} is outside kbi-apply's output directories",
                path.display()
            ));
        }
        Ok(())
    }

    /// Save whatever is at `path` beside it, if it is not what kbi-apply
    /// recorded writing there.
    fn save_if_foreign(
        path: &Path,
        recorded: Option<&String>,
        now: SystemTime,
        applied: &mut Applied,
    ) -> Result<(), String> {
        let current = file_digest(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(current) = current {
            if Some(&current) != recorded {
                let saved = saved_name(path, now);
                fs::rename(path, &saved)
                    .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
                applied.saved.push((path.to_path_buf(), saved));
            }
        }
        Ok(())
    }

    /// Make the files of `key` exactly `files`, store `request` as its
    /// record, and reload systemd if anything changed. Every path is checked
    /// before anything is written.
    pub fn apply(
        &mut self,
        key: &RecordKey,
        request: &Value,
        files: Vec<FileSpec>,
    ) -> Result<Applied, String> {
        for spec in &files {
            self.check_target(&spec.path)?;
        }
        let previous = self.record(key)?.unwrap_or_default();
        let now = SystemTime::now();
        let mut applied = Applied::default();
        let mut record = Record {
            request: request.clone(),
            files: BTreeMap::new(),
        };
        for spec in &files {
            let new_hash = digest(&spec.contents);
            let recorded = previous.files.get(&spec.path);
            let current =
                file_digest(&spec.path).map_err(|e| format!("{}: {e}", spec.path.display()))?;
            if current.as_ref() == Some(&new_hash) && recorded == Some(&new_hash) {
                applied.unchanged.push(spec.path.clone());
            } else {
                Self::save_if_foreign(&spec.path, recorded, now, &mut applied)?;
                write_atomic(spec)
                    .map_err(|e| format!("cannot write {}: {e}", spec.path.display()))?;
                applied.written.push(spec.path.clone());
            }
            record.files.insert(spec.path.clone(), new_hash);
        }
        for (path, hash) in &previous.files {
            if !record.files.contains_key(path) {
                self.remove_file(path, hash, now, &mut applied)?;
            }
        }
        self.store(key, &record)?;
        self.reload_if(&applied)?;
        Ok(applied)
    }

    /// Remove every file recorded for `key`, and the record.
    pub fn remove(&mut self, key: &RecordKey) -> Result<Applied, String> {
        let mut applied = Applied::default();
        let Some(previous) = self.record(key)? else {
            return Ok(applied);
        };
        let now = SystemTime::now();
        for (path, hash) in &previous.files {
            self.remove_file(path, hash, now, &mut applied)?;
        }
        let path = self.record_path(key);
        fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
        self.reload_if(&applied)?;
        Ok(applied)
    }

    /// Remove a recorded file. One root edited is saved instead of deleted.
    fn remove_file(
        &self,
        path: &Path,
        hash: &str,
        now: SystemTime,
        applied: &mut Applied,
    ) -> Result<(), String> {
        // A recorded path is re-checked: a corrupt record must not reach outside.
        self.check_target(path)?;
        let current = file_digest(path).map_err(|e| format!("{}: {e}", path.display()))?;
        match current {
            None => {}
            Some(c) if c == hash => {
                fs::remove_file(path)
                    .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
                applied.removed.push(path.to_path_buf());
            }
            Some(_) => {
                let saved = saved_name(path, now);
                fs::rename(path, &saved)
                    .map_err(|e| format!("cannot save {}: {e}", path.display()))?;
                applied.saved.push((path.to_path_buf(), saved));
                applied.removed.push(path.to_path_buf());
            }
        }
        Ok(())
    }

    fn reload_if(&mut self, applied: &Applied) -> Result<(), String> {
        if applied.changed() {
            self.systemd.daemon_reload()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    pub struct Reloads(pub Arc<Mutex<u32>>);

    impl Systemd for Reloads {
        fn daemon_reload(&mut self) -> Result<(), String> {
            *self.0.lock().unwrap() += 1;
            Ok(())
        }
    }

    struct Fixture {
        dir: tempfile::TempDir,
        out: Outputs,
        reloads: Reloads,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let units = dir.path().join("systemd");
        fs::create_dir(&units).unwrap();
        let reloads = Reloads::default();
        let out = Outputs::new(
            dir.path().join("state"),
            vec![units],
            Box::new(reloads.clone()),
        );
        Fixture { dir, out, reloads }
    }

    impl Fixture {
        fn unit(&self, name: &str) -> PathBuf {
            self.dir.path().join("systemd").join(name)
        }
        fn reloads(&self) -> u32 {
            *self.reloads.0.lock().unwrap()
        }
    }

    fn key() -> RecordKey {
        RecordKey::new("unit", "postgres").unwrap()
    }

    #[test]
    fn writes_records_and_skips_what_is_unchanged() {
        let mut f = fixture();
        let path = f.unit("kbi-mcp-postgres.service");
        let applied = f
            .out
            .apply(
                &key(),
                &json!({"type":"unit"}),
                vec![FileSpec::new(&path, "A", 0o644)],
            )
            .unwrap();
        assert_eq!(applied.written, std::slice::from_ref(&path));
        assert_eq!(fs::read_to_string(&path).unwrap(), "A");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(f.reloads(), 1);
        let record = f.out.record(&key()).unwrap().unwrap();
        assert_eq!(record.files[&path], digest(b"A"));
        assert_eq!(record.request, json!({"type":"unit"}));
        let rmode = fs::metadata(f.dir.path().join("state/records/unit/postgres.json")).unwrap();
        assert_eq!(rmode.permissions().mode() & 0o777, 0o600);

        let again = f
            .out
            .apply(
                &key(),
                &json!({"type":"unit"}),
                vec![FileSpec::new(&path, "A", 0o644)],
            )
            .unwrap();
        assert_eq!(again.unchanged, [path]);
        assert!(!again.changed());
        assert_eq!(f.reloads(), 1, "nothing changed, no reload");
        assert!(fs::read_dir(f.dir.path().join("systemd"))
            .unwrap()
            .all(|e| !e.unwrap().file_name().to_string_lossy().contains("kbi-tmp")));
    }

    #[test]
    fn roots_edits_are_saved_then_regenerated() {
        let mut f = fixture();
        let path = f.unit("kbi-mcp-postgres.service");
        f.out
            .apply(&key(), &json!({}), vec![FileSpec::new(&path, "A", 0o644)])
            .unwrap();
        fs::write(&path, "root's edit").unwrap();
        let applied = f
            .out
            .apply(&key(), &json!({}), vec![FileSpec::new(&path, "A", 0o644)])
            .unwrap();
        assert_eq!(applied.written, std::slice::from_ref(&path));
        let (file, saved) = &applied.saved[0];
        assert_eq!(file, &path);
        assert!(saved.to_string_lossy().contains(".kbi-saved-"));
        assert_eq!(fs::read_to_string(saved).unwrap(), "root's edit");
        assert_eq!(fs::read_to_string(&path).unwrap(), "A");
        assert!(applied.notes()[0].contains("changed outside kbi-apply"));
    }

    #[test]
    fn a_file_kbi_apply_never_wrote_is_saved_before_replacing_it() {
        let mut f = fixture();
        let path = f.unit("kbi-mcp-postgres.service");
        fs::write(&path, "hand-written").unwrap();
        let applied = f
            .out
            .apply(&key(), &json!({}), vec![FileSpec::new(&path, "A", 0o644)])
            .unwrap();
        assert_eq!(
            fs::read_to_string(&applied.saved[0].1).unwrap(),
            "hand-written"
        );
    }

    #[test]
    fn a_symlink_at_the_target_is_replaced_not_followed() {
        let mut f = fixture();
        let elsewhere = f.dir.path().join("precious");
        fs::write(&elsewhere, "keep me").unwrap();
        let path = f.unit("kbi-mcp-postgres.service");
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        let applied = f
            .out
            .apply(&key(), &json!({}), vec![FileSpec::new(&path, "A", 0o644)])
            .unwrap();
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "keep me");
        assert!(fs::symlink_metadata(&path).unwrap().file_type().is_file());
        assert!(fs::symlink_metadata(&applied.saved[0].1)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn dropped_files_are_removed_and_others_never_touched() {
        let mut f = fixture();
        let service = f.unit("kbi-mcp-postgres.service");
        let socket = f.unit("kbi-mcp-postgres.socket");
        let edited = f.unit("kbi-mcp-postgres.service.d/50-kbi.conf");
        let roots_dropin = f.unit("kbi-mcp-postgres.service.d/90-root.conf");
        f.out
            .apply(
                &key(),
                &json!({}),
                vec![
                    FileSpec::new(&service, "S", 0o644),
                    FileSpec::new(&socket, "K", 0o644),
                    FileSpec::new(&edited, "D", 0o644),
                ],
            )
            .unwrap();
        fs::write(&roots_dropin, "root's own").unwrap();
        fs::write(&edited, "edited").unwrap();
        let applied = f
            .out
            .apply(
                &key(),
                &json!({}),
                vec![FileSpec::new(&service, "S", 0o644)],
            )
            .unwrap();
        assert!(!socket.exists(), "dropped and unedited: removed");
        assert!(!edited.exists());
        assert_eq!(
            fs::read_to_string(&applied.saved[0].1).unwrap(),
            "edited",
            "an edit is saved, not lost"
        );
        assert_eq!(fs::read_to_string(&roots_dropin).unwrap(), "root's own");

        let gone = f.out.remove(&key()).unwrap();
        assert_eq!(gone.removed, [service]);
        assert!(f.out.record(&key()).unwrap().is_none());
        assert_eq!(fs::read_to_string(&roots_dropin).unwrap(), "root's own");
    }

    #[test]
    fn paths_outside_the_roots_are_refused_before_anything_is_written() {
        let mut f = fixture();
        let good = f.unit("ok.service");
        for bad in [
            f.dir.path().join("elsewhere.service"),
            PathBuf::from("relative.service"),
            f.dir.path().join("systemd/../escape.service"),
            f.dir.path().join("systemd"),
        ] {
            let err = f
                .out
                .apply(
                    &key(),
                    &json!({}),
                    vec![
                        FileSpec::new(&good, "A", 0o644),
                        FileSpec::new(&bad, "B", 0o644),
                    ],
                )
                .unwrap_err();
            assert!(
                err.contains("outside") || err.contains("normalized"),
                "{err}"
            );
            assert!(!good.exists(), "nothing written when any path is refused");
        }
        assert_eq!(f.reloads(), 0);
    }

    #[test]
    fn record_names_are_checked() {
        assert!(RecordKey::new("unit", "postgres").is_ok());
        assert!(RecordKey::new("per-agent-unit", "alice").is_ok());
        for (kind, name) in [
            ("unit", "../x"),
            ("unit", ""),
            ("../unit", "x"),
            ("Unit", "x"),
            ("unit", "a/b"),
        ] {
            assert!(RecordKey::new(kind, name).is_err(), "{kind}/{name}");
        }
    }

    #[test]
    fn records_are_listed_in_order() {
        let mut f = fixture();
        for name in ["zeta", "alpha"] {
            let k = RecordKey::new("unit", name).unwrap();
            f.out.apply(&k, &json!({"n": name}), vec![]).unwrap();
        }
        let names: Vec<String> = f
            .out
            .records()
            .unwrap()
            .into_iter()
            .map(|(k, _)| k.name)
            .collect();
        assert_eq!(names, ["alpha", "zeta"]);
    }
}
