//! Packages: the strict tar reader against archives from real tools and
//! hostile ones built here, staging into quarantine, expiry, install by
//! digest and removal (ADR-0010 d7 to d11; ADR-0043). The tests run as an
//! ordinary user against temporary directories (Phase 4 plan, design
//! decision 8); ownership by root is checked live (ADR-0043 d15).

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::io::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use kbi_apply::package::{self, Limits, PackageConfig};
use kbi_apply::Layout;
use sha2::{Digest, Sha256};

// ── a tar writer for the tests ──────────────────────────────────────────────

fn put_octal(field: &mut [u8], v: u64) {
    let s = format!("{:0w$o}\0", v, w = field.len() - 1);
    field.copy_from_slice(s.as_bytes());
}

fn seal(h: &mut [u8; 512]) {
    h[148..156].fill(b' ');
    let sum: u64 = h.iter().map(|&c| u64::from(c)).sum();
    let s = format!("{sum:06o}\0 ");
    h[148..156].copy_from_slice(s.as_bytes());
}

fn header(name: &[u8], flag: u8, size: u64, mode: u32, link: &[u8]) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name);
    put_octal(&mut h[100..108], u64::from(mode));
    put_octal(&mut h[108..116], 1000);
    put_octal(&mut h[116..124], 1000);
    put_octal(&mut h[124..136], size);
    put_octal(&mut h[136..148], 1_764_628_800);
    h[156] = flag;
    h[157..157 + link.len()].copy_from_slice(link);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    seal(&mut h);
    h
}

fn rec(key: &str, value: &str) -> String {
    let base = key.len() + value.len() + 3;
    let mut len = base + 1;
    while base + len.to_string().len() != len {
        len += 1;
    }
    format!("{len} {key}={value}\n")
}

#[derive(Default, Clone)]
struct Tar(Vec<u8>);

impl Tar {
    fn block(mut self, h: [u8; 512]) -> Self {
        self.0.extend_from_slice(&h);
        self
    }
    fn data(mut self, d: &[u8]) -> Self {
        self.0.extend_from_slice(d);
        let pad = (512 - d.len() % 512) % 512;
        self.0.extend(std::iter::repeat(0).take(pad));
        self
    }
    fn file(self, name: &str, d: &[u8], mode: u32) -> Self {
        self.block(header(name.as_bytes(), b'0', d.len() as u64, mode, b""))
            .data(d)
    }
    fn dir(self, name: &str, mode: u32) -> Self {
        self.block(header(name.as_bytes(), b'5', 0, mode, b""))
    }
    fn link(self, name: &str, target: &str) -> Self {
        self.block(header(name.as_bytes(), b'2', 0, 0o777, target.as_bytes()))
    }
    fn special(self, name: &str, flag: u8) -> Self {
        self.block(header(name.as_bytes(), flag, 0, 0o644, b""))
    }
    fn pax(self, flag: u8, records: &str) -> Self {
        self.block(header(
            b"././@PaxHeader",
            flag,
            records.len() as u64,
            0o644,
            b"",
        ))
        .data(records.as_bytes())
    }
    fn end(mut self) -> Vec<u8> {
        self.0.extend(std::iter::repeat(0).take(1024));
        self.0
    }
}

// ── fixtures ────────────────────────────────────────────────────────────────

struct Host {
    dir: tempfile::TempDir,
    layout: Layout,
    cfg: PackageConfig,
}

fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::under(dir.path());
    Host {
        dir,
        layout,
        cfg: PackageConfig::default(),
    }
}

/// A descriptor reading `bytes` from an unlinked temporary file.
fn fd_of(bytes: &[u8]) -> OwnedFd {
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(bytes).unwrap();
    use std::io::Seek;
    f.rewind().unwrap();
    OwnedFd::from(f)
}

fn sha(bytes: &[u8]) -> String {
    let h = Sha256::digest(bytes);
    let hex: String = h.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

impl Host {
    fn quarantine(&self) -> PathBuf {
        self.layout.quarantine_dir.clone()
    }
    fn entry(&self, digest: &str) -> PathBuf {
        self.quarantine()
            .join(digest.strip_prefix("sha256:").unwrap())
    }
    fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(self.quarantine())
            .map(|r| {
                r.map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
    fn stage(&self, bytes: &[u8]) -> Result<package::Staged, Vec<String>> {
        package::stage(&self.layout, &self.cfg, fd_of(bytes))
    }
    fn reject(&self, bytes: &[u8], want: &str) {
        let err = self.stage(bytes).unwrap_err().join("; ");
        assert!(err.contains(want), "expected {want:?} in {err:?}");
        assert!(
            self.names().is_empty(),
            "a rejected archive leaves nothing in quarantine: {:?}",
            self.names()
        );
    }
    fn approve(&self, server: &str, digest: &str) {
        fs::create_dir_all(&self.layout.approvals_dir).unwrap();
        fs::write(
            self.layout.approvals_dir.join(format!("{server}.yaml")),
            APPROVAL.replace("SERVER", server).replace("DIGEST", digest),
        )
        .unwrap();
    }
}

const APPROVAL: &str = r#"
server: SERVER
package: { version: 2.1.0, digest: DIGEST }
ring: 1
transport: socket
network: { mode: none }
limits: { memory: 1G, tasks: 64, cpu_quota: 50% }
instancing: shared
max_sessions: 4
"#;

fn sample() -> Vec<u8> {
    Tar::default()
        .dir("./", 0o755)
        .file("./kbi-manifest.yaml", b"name: demo\n", 0o644)
        .dir("./bin/", 0o700)
        .file("./bin/server", b"#!/bin/sh\n", 0o4755)
        .link("./bin/manifest", "../kbi-manifest.yaml")
        .end()
}

// ── archives from real tools ────────────────────────────────────────────────

/// Build a small package tree, then an archive of it with `cmd` run in
/// `dir`; `None` if the tool is not installed here.
fn tool_archive(cmd: &[&str], dir: &Path) -> Option<Vec<u8>> {
    let out = dir.join("out.tar");
    let args: Vec<String> = cmd
        .iter()
        .map(|a| a.replace("OUT", out.to_str().unwrap()))
        .collect();
    let status = Command::new(&args[0])
        .args(&args[1..])
        .current_dir(dir)
        .status()
        .ok()?;
    assert!(status.success(), "{cmd:?} failed");
    Some(fs::read(out).unwrap())
}

fn tool_tree(dir: &Path) {
    let pkg = dir.join("pkg");
    fs::create_dir_all(pkg.join("bin")).unwrap();
    fs::write(pkg.join("kbi-manifest.yaml"), "name: demo\n").unwrap();
    fs::write(pkg.join("bin/server"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(pkg.join("bin/server"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("../kbi-manifest.yaml", pkg.join("bin/manifest")).unwrap();
}

#[test]
fn archives_from_common_tools_are_accepted() {
    let tools: &[(&str, &[&str], &str)] = &[
        ("tar --format=pax", &["tar", "--format=pax", "-cf", "OUT", "pkg"], "pkg/"),
        ("tar --format=ustar", &["tar", "--format=ustar", "-cf", "OUT", "pkg"], "pkg/"),
        ("tar -C pkg .", &["tar", "--format=pax", "-C", "pkg", "-cf", "OUT", "."], ""),
        (
            "python tarfile",
            &[
                "python3",
                "-I",
                "-c",
                "import tarfile; t = tarfile.open('OUT', 'w', format=tarfile.PAX_FORMAT); t.add('pkg'); t.close()",
            ],
            "pkg/",
        ),
    ];
    for (label, cmd, prefix) in tools {
        let work = tempfile::tempdir().unwrap();
        tool_tree(work.path());
        let Some(bytes) = tool_archive(cmd, work.path()) else {
            eprintln!("skipping {label}: not installed");
            continue;
        };
        let h = host();
        let staged = h.stage(&bytes).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        assert_eq!(staged.digest, sha(&bytes), "{label}");
        let root = h.entry(&staged.digest).join(prefix);
        assert_eq!(
            fs::read_to_string(root.join("kbi-manifest.yaml")).unwrap(),
            "name: demo\n",
            "{label}"
        );
        assert_eq!(mode(&root.join("bin/server")), 0o755, "{label}");
        assert_eq!(
            fs::read_link(root.join("bin/manifest")).unwrap(),
            Path::new("../kbi-manifest.yaml"),
            "{label}"
        );
    }
}

#[test]
fn git_archive_with_its_comment_header_is_accepted() {
    let work = tempfile::tempdir().unwrap();
    tool_tree(work.path());
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(work.path().join("pkg"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", work.path())
            .output()
    };
    if git(&["init", "-q"]).is_err() {
        eprintln!("skipping: git is not installed");
        return;
    }
    assert!(git(&["add", "."]).unwrap().status.success());
    let commit = git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@example.invalid",
        "commit",
        "-qm",
        "x",
    ])
    .unwrap();
    assert!(commit.status.success());
    let out = git(&["archive", "--format=tar", "HEAD"]).unwrap();
    assert!(out.status.success());
    let bytes = out.stdout;
    assert_eq!(bytes[156], b'g', "git archive starts with a global header");
    let h = host();
    let staged = h.stage(&bytes).unwrap();
    assert!(h.entry(&staged.digest).join("bin/server").is_file());
}

#[test]
fn plain_gnu_tar_is_rejected_with_the_fix() {
    let work = tempfile::tempdir().unwrap();
    tool_tree(work.path());
    let Some(bytes) = tool_archive(&["tar", "--format=gnu", "-cf", "OUT", "pkg"], work.path())
    else {
        eprintln!("skipping: tar is not installed");
        return;
    };
    host().reject(&bytes, "tar --format=pax");
}

// ── what staging produces ───────────────────────────────────────────────────

#[test]
fn staging_normalizes_modes_and_reports_the_digest() {
    let h = host();
    let bytes = Tar::default()
        .file("a/b/c.txt", b"c", 0o600)
        .file("run", b"x", 0o6700)
        .dir("private", 0o700)
        .dir("sticky", 0o1777)
        .file("plain", b"", 0o2644)
        .end();
    let s = h.stage(&bytes).unwrap();
    assert_eq!(s.digest, sha(&bytes));
    assert_eq!((s.entries, s.bytes, s.existing), (5, 2, false));
    let e = h.entry(&s.digest);
    assert_eq!(mode(&e), 0o755, "the quarantine entry");
    assert_eq!(mode(&e.join("a")), 0o755, "implicit parents");
    assert_eq!(mode(&e.join("a/b")), 0o755);
    assert_eq!(mode(&e.join("a/b/c.txt")), 0o644);
    assert_eq!(mode(&e.join("run")), 0o755, "setuid and setgid stripped");
    assert_eq!(mode(&e.join("private")), 0o755);
    assert_eq!(mode(&e.join("sticky")), 0o755, "sticky stripped");
    assert_eq!(mode(&e.join("plain")), 0o644);
    assert_eq!(h.names(), [s.digest.strip_prefix("sha256:").unwrap()]);
    let quarantine_mode = mode(&h.quarantine());
    assert_eq!(quarantine_mode, 0o755);
}

#[test]
fn padding_after_the_end_marker_is_part_of_the_digest() {
    let h = host();
    let mut bytes = sample();
    bytes.extend(std::iter::repeat(0).take(8192));
    let s = h.stage(&bytes).unwrap();
    assert_eq!(s.digest, sha(&bytes));
}

#[test]
fn staging_again_returns_the_existing_entry_and_resets_its_age() {
    let mut h = host();
    let first = h.stage(&sample()).unwrap();
    let entry = h.entry(&first.digest);
    let old = SystemTime::now() - Duration::from_secs(3600);
    File::open(&entry).unwrap().set_modified(old).unwrap();
    let again = h.stage(&sample()).unwrap();
    assert!(again.existing);
    assert_eq!(again.digest, first.digest);
    let age = fs::metadata(&entry).unwrap().modified().unwrap();
    assert!(age > old + Duration::from_secs(3000), "the age was reset");
    assert_eq!(h.names().len(), 1, "no staging directory is left");
    // An expiry shorter than an hour would have removed the old copy first.
    h.cfg.expiry = Duration::from_secs(60);
    File::open(&entry).unwrap().set_modified(old).unwrap();
    let third = h.stage(&sample()).unwrap();
    assert!(!third.existing);
    assert_eq!(third.swept, 1);
}

#[test]
fn the_sweep_removes_expired_entries_and_leftover_staging() {
    let h = host();
    let old = h.stage(&sample()).unwrap();
    let fresh_bytes = Tar::default().file("x", b"x", 0o644).end();
    let fresh = h.stage(&fresh_bytes).unwrap();
    let past = SystemTime::now() - Duration::from_secs(25 * 3600);
    File::open(h.entry(&old.digest))
        .unwrap()
        .set_modified(past)
        .unwrap();
    fs::create_dir_all(h.quarantine().join(".staging-1-2/sub")).unwrap();
    fs::create_dir(h.quarantine().join("not-ours")).unwrap();
    let s = h
        .stage(&Tar::default().file("y", b"y", 0o644).end())
        .unwrap();
    assert_eq!(s.swept, 2, "the expired entry and the leftover staging");
    let names = h.names();
    assert!(!names.contains(&old.digest[7..].to_string()));
    assert!(names.contains(&fresh.digest[7..].to_string()));
    assert!(
        names.contains(&"not-ours".to_string()),
        "foreign names are left"
    );
    assert!(!names.iter().any(|n| n.starts_with(".staging-")));
}

/// A pipe whose writer sends `bytes` and then, if `hold` is set, stays open
/// without sending more.
fn pipe_of(bytes: Vec<u8>, hold: Option<Duration>) -> OwnedFd {
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };
    std::thread::spawn(move || {
        let mut w = w;
        let _ = w.write_all(&bytes);
        if let Some(d) = hold {
            std::thread::sleep(d);
        }
    });
    r
}

#[test]
fn a_pipe_is_read_to_its_end() {
    let h = host();
    let bytes = sample();
    let s = package::stage(&h.layout, &h.cfg, pipe_of(bytes.clone(), None)).unwrap();
    assert_eq!(s.digest, sha(&bytes));
}

#[test]
fn a_stalled_sender_times_out() {
    let mut h = host();
    h.cfg.read_timeout = Duration::from_millis(200);
    let bytes = sample();
    let half = bytes[..1024].to_vec();
    let err = package::stage(
        &h.layout,
        &h.cfg,
        pipe_of(half, Some(Duration::from_secs(3))),
    )
    .unwrap_err()
    .join("; ");
    assert!(err.contains("no data"), "{err}");
    assert!(h.names().is_empty());
}

#[test]
fn only_readable_files_and_pipes_are_accepted() {
    let h = host();
    let dir = File::open(h.dir.path()).unwrap();
    let (sock, _peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let write_only = File::create(h.dir.path().join("w")).unwrap();
    // O_PATH reports O_RDONLY, but such a descriptor cannot be read.
    let path_only = {
        let c =
            std::ffi::CString::new(h.dir.path().join("w").as_os_str().as_encoded_bytes()).unwrap();
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        assert!(fd >= 0);
        unsafe { OwnedFd::from_raw_fd(fd) }
    };
    for fd in [
        OwnedFd::from(dir),
        OwnedFd::from(sock),
        OwnedFd::from(write_only),
        path_only,
    ] {
        let err = package::stage(&h.layout, &h.cfg, fd).unwrap_err();
        assert!(err[0].contains("regular file or a pipe"), "{err:?}");
    }
}

// ── hostile archives ────────────────────────────────────────────────────────

#[test]
fn hostile_archives_are_rejected_whole_and_leave_nothing() {
    let ok = || Tar::default().file("ok", b"fine", 0o644);
    let gnu = {
        let mut hd = header(b"a", b'0', 0, 0o644, b"");
        hd[257..265].copy_from_slice(b"ustar  \0");
        seal(&mut hd);
        hd
    };
    let v7 = {
        let mut hd = header(b"a", b'0', 0, 0o644, b"");
        hd[257..265].fill(0);
        seal(&mut hd);
        hd
    };
    let bad_sum = {
        let mut hd = header(b"a", b'0', 0, 0o644, b"");
        hd[0] = b'b';
        hd
    };
    let base256 = {
        let mut hd = header(b"a", b'0', 0, 0o644, b"");
        hd[124..136].fill(0);
        hd[124] = 0x80;
        hd[135] = 1;
        seal(&mut hd);
        hd
    };
    let non_utf8 = header(b"caf\xe9", b'0', 0, 0o644, b"");
    let truncated_body = {
        let mut t = ok().block(header(b"big", b'0', 4096, 0o644, b"")).0;
        t.extend_from_slice(&[1u8; 100]);
        t
    };
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "absolute path",
            ok().file("/etc/x", b"", 0o644).end(),
            "absolute",
        ),
        ("dot-dot", ok().file("a/../../x", b"", 0o644).end(), "'..'"),
        (
            "absolute link",
            ok().link("l", "/etc/passwd").end(),
            "absolute",
        ),
        (
            "escaping link",
            ok().link("sub/l", "../../x").end(),
            "leaves the package",
        ),
        (
            "dot-dot after a name in a link",
            ok().link("sub/up", "..").link("s", "sub/up/..").end(),
            "may only begin",
        ),
        (
            "hardlink",
            ok().block(header(b"h", b'1', 0, 0o644, b"ok")).end(),
            "--hard-dereference",
        ),
        ("char device", ok().special("c", b'3').end(), "device"),
        ("block device", ok().special("b", b'4').end(), "device"),
        ("fifo", ok().special("f", b'6').end(), "FIFO"),
        (
            "contiguous file",
            ok().special("k", b'7').end(),
            "entry type",
        ),
        (
            "gnu long name",
            ok().special("././@LongLink", b'L').end(),
            "entry type",
        ),
        ("gnu header", ok().block(gnu).end(), "tar --format=pax"),
        ("v7 header", ok().block(v7).end(), "not a POSIX tar archive"),
        ("bad checksum", ok().block(bad_sum).end(), "checksum"),
        ("base-256 size", ok().block(base256).end(), "base-256"),
        ("non-UTF-8 path", ok().block(non_utf8).end(), "UTF-8"),
        (
            "control character",
            ok().file("a\nb", b"", 0o644).end(),
            "control character",
        ),
        (
            "xattr key",
            ok().pax(b'x', &rec("SCHILY.xattr.user.a", "b"))
                .file("x", b"", 0o644)
                .end(),
            "not accepted",
        ),
        (
            "sparse key",
            ok().pax(b'x', &rec("GNU.sparse.size", "9"))
                .file("x", b"", 0o644)
                .end(),
            "not accepted",
        ),
        (
            "global path",
            ok().pax(b'g', &rec("path", "x")).end(),
            "only a comment",
        ),
        (
            "pax then pax",
            ok().pax(b'x', &rec("path", "a"))
                .pax(b'x', &rec("path", "b"))
                .file("x", b"", 0o644)
                .end(),
            "another pax header",
        ),
        (
            "pax at the end",
            ok().pax(b'x', &rec("path", "a")).end(),
            "no entry",
        ),
        (
            "pax header too large",
            ok().pax(b'x', &rec("comment", &"c".repeat(9000))).end(),
            "larger than",
        ),
        ("no end marker", ok().0, "end-of-archive"),
        (
            "half an end marker",
            {
                let mut t = ok().0;
                t.extend([0u8; 512]);
                t
            },
            "truncated",
        ),
        ("truncated content", truncated_body, "truncated"),
        (
            "zero block inside",
            {
                let mut t = ok().0;
                t.extend([0u8; 512]);
                t.extend(Tar::default().file("x", b"", 0o644).end());
                t
            },
            "zero block inside",
        ),
        (
            "data after the end",
            {
                let mut t = ok().end();
                t.extend(b"trailing");
                t
            },
            "follows the end-of-archive",
        ),
        (
            "repeated file",
            ok().file("ok", b"again", 0o644).end(),
            "appears twice",
        ),
        (
            "file over a directory",
            ok().dir("d", 0o755).file("d", b"", 0o644).end(),
            "appears twice",
        ),
        (
            "directory over a file",
            ok().dir("ok", 0o755).end(),
            "appears twice",
        ),
        (
            "link over a file",
            ok().link("ok", "x").end(),
            "appears twice",
        ),
        (
            "through a link",
            ok().dir("real", 0o755)
                .link("l", "real")
                .file("l/x", b"", 0o644)
                .end(),
            "is a link or a file",
        ),
        (
            "through a file",
            ok().file("ok/x", b"", 0o644).end(),
            "is a link or a file",
        ),
        (
            "file named like a directory",
            ok().file("f/", b"", 0o644).end(),
            "named like a directory",
        ),
        (
            "directory with content",
            ok().block(header(b"d", b'5', 1, 0o755, b""))
                .data(b"x")
                .end(),
            "has content",
        ),
        (
            "too deep",
            ok().file(&vec!["d"; 33].join("/"), b"", 0o644).end(),
            "deep",
        ),
        (
            "path too long",
            ok().pax(b'x', &rec("path", &"p".repeat(256)))
                .file("x", b"", 0o644)
                .end(),
            "longer than",
        ),
    ];
    let h = host();
    for (label, bytes, want) in cases {
        let err = h.stage(&bytes).unwrap_err().join("; ");
        assert!(err.contains(want), "{label}: expected {want:?} in {err:?}");
        assert!(h.names().is_empty(), "{label}: left {:?}", h.names());
    }
}

#[test]
fn the_limits_hold() {
    let mut h = host();
    h.cfg.limits = Limits {
        total: 10,
        entries: 3,
        path: 255,
        depth: 32,
        stream: 8 * 1024,
    };
    h.reject(
        &Tar::default().file("a", &[1; 11], 0o644).end(),
        "total more than",
    );
    h.reject(
        &Tar::default()
            .file("a", b"", 0o644)
            .file("b", b"", 0o644)
            .file("c", b"", 0o644)
            .file("d", b"", 0o644)
            .end(),
        "more than 3 entries",
    );
    let mut padded = Tar::default().file("a", b"", 0o644).end();
    padded.extend(vec![0; 16 * 1024]);
    h.reject(&padded, "larger than 8192 bytes");
    // The pax size is used, and is held to the same limit.
    h.reject(
        &Tar::default()
            .pax(b'x', &rec("size", "11"))
            .file("a", b"", 0o644)
            .end(),
        "total more than",
    );
}

// ── install and removal ─────────────────────────────────────────────────────

#[test]
fn install_moves_the_approved_digest_out_of_quarantine() {
    let h = host();
    let s = h.stage(&sample()).unwrap();
    h.approve("demo", &s.digest);
    let done = package::install(&h.layout, "demo", &s.digest).unwrap();
    assert!(!done.existing);
    assert_eq!(done.path, h.layout.package_dir("demo", &s.digest));
    assert!(done.path.join("bin/server").is_file());
    assert_eq!(mode(&done.path), 0o755);
    assert_eq!(mode(&h.layout.packages_dir.join("demo")), 0o755);
    assert!(!h.entry(&s.digest).exists(), "renamed, not copied");
    // Staged and installed again: accepted, and the quarantine copy goes.
    h.stage(&sample()).unwrap();
    let again = package::install(&h.layout, "demo", &s.digest).unwrap();
    assert!(again.existing);
    assert!(!h.entry(&s.digest).exists());
    // Installed with nothing in quarantine: still accepted.
    assert!(
        package::install(&h.layout, "demo", &s.digest)
            .unwrap()
            .existing
    );
}

#[test]
fn install_refuses_what_root_did_not_approve() {
    let h = host();
    let s = h.stage(&sample()).unwrap();
    let other = sha(b"something else");
    h.approve("demo", &other);
    let err = package::install(&h.layout, "demo", &s.digest).unwrap_err();
    assert!(err[0].contains("names sha256:"), "{err:?}");
    assert!(h.entry(&s.digest).exists(), "nothing moved");
    // Approved, but not staged.
    let err = package::install(&h.layout, "demo", &other).unwrap_err();
    assert!(err[0].contains("stage the archive again"), "{err:?}");
    // No approval record at all.
    assert!(package::install(&h.layout, "nothing", &s.digest).is_err());
    // A shipped name and a malformed digest.
    assert!(package::install(&h.layout, "registry", &s.digest).is_err());
    assert!(package::install(&h.layout, "demo", "sha256:ABC").is_err());
}

#[test]
fn removal_deletes_one_package_directory_only() {
    let h = host();
    let a = h.stage(&sample()).unwrap();
    let b = h
        .stage(&Tar::default().file("x", b"x", 0o644).end())
        .unwrap();
    h.approve("demo", &a.digest);
    package::install(&h.layout, "demo", &a.digest).unwrap();
    h.approve("demo", &b.digest);
    package::install(&h.layout, "demo", &b.digest).unwrap();
    assert!(package::remove_package(&h.layout, "demo", &a.digest).unwrap());
    assert!(!h.layout.package_dir("demo", &a.digest).exists());
    assert!(
        h.layout.package_dir("demo", &b.digest).exists(),
        "the other digest stays"
    );
    assert!(
        !package::remove_package(&h.layout, "demo", &a.digest).unwrap(),
        "already gone"
    );
    assert!(!package::remove_package(&h.layout, "other", &a.digest).unwrap());
    assert!(package::remove_package(&h.layout, "../demo", &b.digest).is_err());
    assert!(package::remove_package(&h.layout, "demo", "sha256:../../x").is_err());

    // A symlinked server directory is not followed.
    let elsewhere = h.dir.path().join("elsewhere");
    let hex = &b.digest[7..];
    fs::create_dir_all(elsewhere.join(hex)).unwrap();
    fs::write(elsewhere.join(hex).join("keep"), "keep").unwrap();
    std::os::unix::fs::symlink(&elsewhere, h.layout.packages_dir.join("linked")).unwrap();
    assert!(package::remove_package(&h.layout, "linked", &b.digest).is_err());
    assert!(elsewhere.join(hex).join("keep").exists());
}

#[test]
fn the_package_tree_is_the_test_users_own() {
    // Ownership by root is checked live; here, files belong to whoever ran
    // kbi-apply, never to the archive's recorded owner (uid 1000 above).
    let h = host();
    let s = h.stage(&sample()).unwrap();
    let uid = unsafe { libc::getuid() };
    let file = h.entry(&s.digest).join("kbi-manifest.yaml");
    assert_eq!(fs::metadata(file).unwrap().uid(), uid);
}
