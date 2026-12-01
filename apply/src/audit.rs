//! kbi-apply's audit log, `/var/lib/kbi/audit/apply.log`: one JSON line per
//! request, accepted or rejected (architecture.md 3.4, step 10).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

/// A UTC time as RFC 3339, to the second.
pub fn rfc3339(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub struct AuditLog {
    path: PathBuf,
}

impl AuditLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        AuditLog { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn open(&self) -> io::Result<fs::File> {
        if let Some(dir) = self.path.parent() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&self.path)
    }

    /// Whether a record could be appended now. kbi-apply refuses every
    /// request while it cannot, rather than change the host unrecorded.
    pub fn writable(&self) -> io::Result<()> {
        self.open().map(drop)
    }

    /// Append one record. The log is created 0600 in a 0700 directory, and
    /// opened for appending only.
    pub fn append(&self, record: &Value) -> io::Result<()> {
        let mut f = self.open()?;
        let mut line = serde_json::to_vec(record)?;
        line.push(b'\n');
        f.write_all(&line)
    }

    /// The record for one request, with the reply's result when it has one,
    /// such as a staged archive's digest (ADR-0043 d14).
    pub fn record(
        channel: &str,
        peer_uid: u32,
        peer_pid: i32,
        request: &Value,
        accepted: bool,
        reasons: &[String],
        result: Option<&Value>,
    ) -> Value {
        let mut record = json!({
            "time": rfc3339(SystemTime::now()),
            "channel": channel,
            "peer": { "uid": peer_uid, "pid": peer_pid },
            "request": request,
            "accepted": accepted,
            "reasons": reasons,
        });
        if let Some(result) = result {
            record["result"] = result.clone();
        }
        record
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    #[test]
    fn rfc3339_dates() {
        assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            rfc3339(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00Z"
        );
        assert_eq!(
            rfc3339(UNIX_EPOCH + Duration::from_secs(1_794_485_045)),
            "2026-11-12T12:04:05Z"
        );
    }

    #[test]
    fn appends_lines_privately() {
        let dir = tempfile::tempdir().unwrap();
        let log = AuditLog::new(dir.path().join("audit/apply.log"));
        log.append(&json!({"n": 1})).unwrap();
        log.append(&json!({"n": 2})).unwrap();
        let text = fs::read_to_string(log.path()).unwrap();
        assert_eq!(text, "{\"n\":1}\n{\"n\":2}\n");
        let mode = fs::metadata(log.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dmode = fs::metadata(dir.path().join("audit"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dmode, 0o700);
    }

    #[test]
    fn a_symlinked_log_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("apply.log")).unwrap();
        let log = AuditLog::new(dir.path().join("apply.log"));
        assert!(log.append(&json!({})).is_err());
    }
}
