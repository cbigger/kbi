//! KBI's own strict tar reader (ADR-0040 d2; ADR-0010 d7 and d9; ADR-0043
//! d1 to d7).
//!
//! It reads POSIX ustar and pax archives as a stream and accepts only what a
//! package needs: regular files, directories, and relative symbolic links
//! that stay inside the package. Anything else rejects the whole archive.
//! The reader parses; [`unpack`] writes, relative to directory descriptors.

use std::io::{self, Read, Write};
use std::os::unix::io::{AsRawFd, RawFd};

use super::fsops::{self, cname};

pub const BLOCK: usize = 512;

/// The largest pax header body read. A pax header holds a path of at most
/// 255 bytes and a few short keys.
pub const MAX_PAX: u64 = 8 * 1024;

/// The archive limits (ADR-0010 d9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Total size of the regular files.
    pub total: u64,
    /// Files, directories and links.
    pub entries: u64,
    /// Bytes in a normalized path or a link target.
    pub path: usize,
    /// Components in a normalized path.
    pub depth: usize,
    /// Bytes in the archive stream itself, headers and padding included.
    pub stream: u64,
}

impl Limits {
    /// The package limits: 1 GiB, 100,000 entries, 255-byte paths, depth 32,
    /// and a 2 GiB stream, which holds 1 GiB of content with a header, a pax
    /// header and padding for every entry.
    pub const PACKAGE: Limits = Limits {
        total: 1 << 30,
        entries: 100_000,
        path: 255,
        depth: 32,
        stream: 2 << 30,
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    File { size: u64, executable: bool },
    Dir,
    Symlink { target: String },
}

/// One accepted entry. `path` is normalized: no `.`, no empty components.
/// An empty path is the package root, which only a directory may name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<String>,
    pub kind: Kind,
}

impl Entry {
    pub fn display(&self) -> String {
        if self.path.is_empty() {
            ".".into()
        } else {
            self.path.join("/")
        }
    }
}

/// What the pax extended header before an entry set.
#[derive(Debug, Default, PartialEq, Eq)]
struct Pax {
    path: Option<String>,
    linkpath: Option<String>,
    size: Option<u64>,
}

/// Keys GNU tar, Python and other writers put in every pax header, which
/// KBI does not keep: timestamps, and ownership, which is always root's.
const PAX_IGNORED: &[&str] = &["mtime", "atime", "ctime", "uid", "gid", "uname", "gname"];

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// A header field up to its first NUL.
fn field(b: &[u8]) -> &[u8] {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    &b[..end]
}

/// A POSIX octal number: optional leading spaces, octal digits, then only
/// NULs or spaces. GNU's base-256 form is not POSIX and is refused.
fn octal(b: &[u8], what: &str) -> Result<u64, String> {
    if b.first().is_some_and(|c| c & 0x80 != 0) {
        return Err(format!(
            "the {what} field uses GNU's base-256 form; rebuild with `tar --format=pax`"
        ));
    }
    let start = b.iter().position(|&c| c != b' ').unwrap_or(b.len());
    let digits_end = b[start..]
        .iter()
        .position(|c| !(b'0'..=b'7').contains(c))
        .map_or(b.len(), |p| start + p);
    if digits_end == start || b[digits_end..].iter().any(|&c| c != 0 && c != b' ') {
        return Err(format!("the {what} field is not an octal number"));
    }
    b[start..digits_end].iter().try_fold(0u64, |n, &c| {
        n.checked_mul(8)
            .and_then(|n| n.checked_add(u64::from(c - b'0')))
            .ok_or_else(|| format!("the {what} field is too large"))
    })
}

/// The header checksum: the unsigned sum of the block, with the checksum
/// field counted as spaces.
fn checksum_ok(h: &[u8; BLOCK]) -> Result<(), String> {
    let stored = octal(&h[148..156], "checksum")?;
    let sum: u64 = h
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            if (148..156).contains(&i) {
                32
            } else {
                u64::from(c)
            }
        })
        .sum();
    if sum != stored {
        return Err("a header's checksum does not match; the archive is damaged".into());
    }
    Ok(())
}

fn check_magic(h: &[u8; BLOCK]) -> Result<(), String> {
    if &h[257..263] == b"ustar\0" && &h[263..265] == b"00" {
        Ok(())
    } else if &h[257..265] == b"ustar  \0" {
        Err(
            "the archive is in GNU tar format, which KBI does not accept; \
             rebuild it with `tar --format=pax`"
                .into(),
        )
    } else {
        Err("the archive is not a POSIX tar archive (no ustar header); \
             rebuild it with `tar --format=pax`"
            .into())
    }
}

/// Parse a pax header body. A global header (`g`) may hold only `comment`.
fn parse_pax(body: &[u8], global: bool) -> Result<Pax, String> {
    let mut pax = Pax::default();
    let mut seen: Vec<String> = Vec::new();
    let mut rest = body;
    while !rest.is_empty() {
        let space = rest
            .iter()
            .position(|&c| c == b' ')
            .ok_or("a pax record has no length")?;
        let len: usize = std::str::from_utf8(&rest[..space])
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
            .ok_or("a pax record's length is not a number")?;
        if len <= space + 1 || len > rest.len() || rest[len - 1] != b'\n' {
            return Err("a pax record's length does not match its contents".into());
        }
        let record = &rest[space + 1..len - 1];
        let eq = record
            .iter()
            .position(|&c| c == b'=')
            .ok_or("a pax record has no '='")?;
        let key = std::str::from_utf8(&record[..eq])
            .ok()
            .filter(|k| !k.is_empty() && !has_control(k))
            .ok_or("a pax key is not valid")?;
        let value = &record[eq + 1..];
        if seen.iter().any(|k| k == key) {
            return Err(format!("the pax key {key:?} appears twice in one header"));
        }
        seen.push(key.to_string());
        let text = || {
            std::str::from_utf8(value)
                .ok()
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .ok_or_else(|| format!("the pax {key} is empty or not UTF-8"))
        };
        if global {
            if key != "comment" {
                return Err(format!(
                    "a pax global header holds {key:?}; only a comment is accepted"
                ));
            }
        } else {
            match key {
                "path" => pax.path = Some(text()?),
                "linkpath" => pax.linkpath = Some(text()?),
                "size" => {
                    let v = text()?;
                    if !v.bytes().all(|c| c.is_ascii_digit()) {
                        return Err("the pax size is not a number".into());
                    }
                    pax.size = Some(v.parse().map_err(|_| "the pax size is too large")?);
                }
                k if PAX_IGNORED.contains(&k) => {}
                other => {
                    return Err(format!("the pax key {other:?} is not accepted"));
                }
            }
        }
        rest = &rest[len..];
    }
    if global && seen.is_empty() {
        return Err("a pax global header is empty".into());
    }
    Ok(pax)
}

/// Split and check a path: relative, UTF-8, no control characters, no `..`;
/// `.` and empty components are dropped.
fn normalize(raw: &str, limits: &Limits) -> Result<Vec<String>, String> {
    if raw.starts_with('/') {
        return Err(format!("{raw:?} is an absolute path"));
    }
    if has_control(raw) {
        return Err(format!("{raw:?} holds a control character"));
    }
    let mut parts = Vec::new();
    for c in raw.split('/') {
        match c {
            "" | "." => {}
            ".." => return Err(format!("{raw:?} has a '..' component")),
            other => parts.push(other.to_string()),
        }
    }
    let joined = parts.join("/").len();
    if joined > limits.path {
        return Err(format!("{raw:?} is longer than {} bytes", limits.path));
    }
    if parts.len() > limits.depth {
        return Err(format!(
            "{raw:?} is more than {} directories deep",
            limits.depth
        ));
    }
    Ok(parts)
}

/// A link target must be relative, and may climb only at its start: `..`
/// components first, then names. Each `..` is then applied to a directory
/// that is a real directory of the package, never to the target of another
/// link, so no combination of links can leave the package (ADR-0010 d9, as
/// narrowed while building section 5).
fn check_link(path: &[String], target: &str, limits: &Limits) -> Result<(), String> {
    let at = path.join("/");
    if target.is_empty() {
        return Err(format!("link {at} has an empty target"));
    }
    if target.starts_with('/') {
        return Err(format!("link {at} points to the absolute path {target:?}"));
    }
    if has_control(target) || target.len() > limits.path {
        return Err(format!("link {at} has an invalid target"));
    }
    let mut ups = 0;
    let mut named = false;
    for c in target.split('/') {
        match c {
            "" | "." => {}
            ".." if named => {
                return Err(format!(
                    "link {at} -> {target}: '..' may only begin a link target"
                ))
            }
            ".." => ups += 1,
            _ => named = true,
        }
    }
    if ups > path.len() - 1 {
        return Err(format!("link {at} -> {target} leaves the package"));
    }
    Ok(())
}

/// The archive, as a stream of accepted entries.
pub struct Reader<R: Read> {
    src: R,
    limits: Limits,
    entries: u64,
    total: u64,
    /// Content of the last file entry not yet read, and its padding.
    pending: u64,
    padding: u64,
    ended: bool,
}

impl<R: Read> Reader<R> {
    pub fn new(src: R, limits: Limits) -> Self {
        Reader {
            src,
            limits,
            entries: 0,
            total: 0,
            pending: 0,
            padding: 0,
            ended: false,
        }
    }

    pub fn into_inner(self) -> R {
        self.src
    }

    fn io(e: io::Error) -> String {
        format!("reading the archive: {e}")
    }

    /// One block, or `None` at the end of the stream on a block boundary.
    fn block(&mut self) -> Result<Option<[u8; BLOCK]>, String> {
        let mut b = [0u8; BLOCK];
        let mut filled = 0;
        while filled < BLOCK {
            match self.src.read(&mut b[filled..]) {
                Ok(0) if filled == 0 => return Ok(None),
                Ok(0) => return Err("the archive is truncated".into()),
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Self::io(e)),
            }
        }
        Ok(Some(b))
    }

    fn padding_of(size: u64) -> u64 {
        (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64
    }

    /// Copy `n` bytes of the stream to `out`.
    fn copy(&mut self, mut n: u64, out: &mut dyn Write) -> Result<(), String> {
        let mut buf = vec![0u8; 64 * 1024];
        while n > 0 {
            let want = buf.len().min(n as usize);
            match self.src.read(&mut buf[..want]) {
                Ok(0) => return Err("the archive is truncated".into()),
                Ok(got) => {
                    out.write_all(&buf[..got])
                        .map_err(|e| format!("writing a file: {e}"))?;
                    n -= got as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Self::io(e)),
            }
        }
        Ok(())
    }

    /// Read the current file entry's content into `out`, then its padding.
    pub fn read_content(&mut self, out: &mut dyn Write) -> Result<(), String> {
        let n = std::mem::take(&mut self.pending);
        self.copy(n, out)?;
        let pad = std::mem::take(&mut self.padding);
        self.copy(pad, &mut io::sink())
    }

    fn body(&mut self, size: u64) -> Result<Vec<u8>, String> {
        let mut v = Vec::with_capacity(size as usize);
        self.copy(size, &mut v)?;
        self.copy(Self::padding_of(size), &mut io::sink())?;
        Ok(v)
    }

    /// The next entry, or `None` after the end-of-archive marker. A file's
    /// content not read with [`Reader::read_content`] is skipped.
    pub fn next_entry(&mut self) -> Result<Option<Entry>, String> {
        if self.pending > 0 || self.padding > 0 {
            self.read_content(&mut io::sink())?;
        }
        if self.ended {
            return Ok(None);
        }
        let mut pax: Option<Pax> = None;
        loop {
            let Some(h) = self.block()? else {
                return Err("the archive ends without an end-of-archive marker".into());
            };
            if h.iter().all(|&c| c == 0) {
                match self.block()? {
                    Some(h2) if h2.iter().all(|&c| c == 0) => {}
                    Some(_) => return Err("a zero block inside the archive".into()),
                    None => return Err("the archive's end-of-archive marker is truncated".into()),
                }
                if pax.is_some() {
                    return Err("a pax header is followed by no entry".into());
                }
                self.ended = true;
                return Ok(None);
            }
            check_magic(&h)?;
            checksum_ok(&h)?;
            let flag = h[156];
            if flag == b'x' || flag == b'g' {
                if pax.is_some() {
                    return Err("a pax header is followed by another pax header".into());
                }
                let size = octal(&h[124..136], "size")?;
                if size > MAX_PAX {
                    return Err(format!("a pax header is larger than {MAX_PAX} bytes"));
                }
                let body = self.body(size)?;
                if flag == b'g' {
                    parse_pax(&body, true)?;
                } else {
                    pax = Some(parse_pax(&body, false)?);
                }
                continue;
            }
            return self.entry(&h, pax.unwrap_or_default()).map(Some);
        }
    }

    fn entry(&mut self, h: &[u8; BLOCK], pax: Pax) -> Result<Entry, String> {
        let raw = match pax.path {
            Some(p) => p,
            None => {
                let name = field(&h[0..100]);
                let prefix = field(&h[345..500]);
                let joined = if prefix.is_empty() {
                    name.to_vec()
                } else {
                    [prefix, b"/", name].concat()
                };
                String::from_utf8(joined).map_err(|_| "an entry's path is not UTF-8".to_string())?
            }
        };
        if raw.is_empty() {
            return Err("an entry has an empty path".into());
        }
        let path = normalize(&raw, &self.limits)?;
        let size = match pax.size {
            Some(s) => s,
            None => octal(&h[124..136], "size")?,
        };
        let flag = h[156];
        let kind = match flag {
            b'0' | 0 => {
                if raw.ends_with('/') || path.is_empty() {
                    return Err(format!("file {raw:?} is named like a directory"));
                }
                let mode = octal(&h[100..108], "mode")?;
                Kind::File {
                    size,
                    executable: mode & 0o111 != 0,
                }
            }
            b'5' => Kind::Dir,
            b'2' => {
                if raw.ends_with('/') || path.is_empty() {
                    return Err(format!("link {raw:?} is named like a directory"));
                }
                let target = match pax.linkpath {
                    Some(t) => t,
                    None => String::from_utf8(field(&h[157..257]).to_vec())
                        .map_err(|_| format!("link {raw}: its target is not UTF-8"))?,
                };
                check_link(&path, &target, &self.limits)?;
                Kind::Symlink { target }
            }
            b'1' => {
                return Err(format!(
                    "{raw} is a hardlink, which KBI does not accept; \
                     rebuild the archive with `tar --hard-dereference`"
                ))
            }
            b'3' | b'4' => return Err(format!("{raw} is a device node")),
            b'6' => return Err(format!("{raw} is a FIFO")),
            other => {
                return Err(format!(
                    "{raw} has entry type {:?}, which KBI does not accept",
                    char::from(other)
                ))
            }
        };
        if !matches!(kind, Kind::File { .. }) && size != 0 {
            return Err(format!("{raw} has content but is not a regular file"));
        }
        if !path.is_empty() {
            self.entries += 1;
            if self.entries > self.limits.entries {
                return Err(format!(
                    "the archive has more than {} entries",
                    self.limits.entries
                ));
            }
        }
        if let Kind::File { size, .. } = kind {
            self.total = self.total.saturating_add(size);
            if self.total > self.limits.total {
                return Err(format!(
                    "the archive's files total more than {} bytes",
                    self.limits.total
                ));
            }
            self.pending = size;
            self.padding = Self::padding_of(size);
        }
        Ok(Entry { path, kind })
    }

    /// After the end-of-archive marker, read to the end of the stream:
    /// only zero bytes may follow, as the writer's record padding.
    pub fn finish(&mut self) -> Result<(), String> {
        if !self.ended {
            return Err("the archive was not read to its end-of-archive marker".into());
        }
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match self.src.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) if buf[..n].iter().all(|&c| c == 0) => {}
                Ok(_) => return Err("data follows the end-of-archive marker".into()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Self::io(e)),
            }
        }
    }

    pub fn entries(&self) -> u64 {
        self.entries
    }

    pub fn total(&self) -> u64 {
        self.total
    }
}

fn is_link_or_file(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR))
}

/// Open `name` in `dir` as a directory, creating it (0755) if it is missing.
fn ensure_dir(dir: RawFd, name: &str, at: &str) -> Result<std::os::unix::io::OwnedFd, String> {
    let c = cname(name).map_err(|e| e.to_string())?;
    let created = match fsops::mkdir_at(dir, &c, 0o755) {
        Ok(()) => true,
        Err(e) if e.raw_os_error() == Some(libc::EEXIST) => false,
        Err(e) => return Err(format!("{at}: cannot create directory {name}: {e}")),
    };
    let fd = fsops::open_dir_at(dir, &c).map_err(|e| {
        if is_link_or_file(&e) {
            format!("{at}: {name} is a link or a file in the archive, not a directory")
        } else {
            format!("{at}: cannot open directory {name}: {e}")
        }
    })?;
    if created {
        // The exact mode, whatever the umask.
        fsops::fchmod(fd.as_raw_fd(), 0o755).map_err(|e| format!("{at}: {e}"))?;
    }
    Ok(fd)
}

/// Unpack every entry of `reader` beneath the directory `root`, then check
/// the end of the stream. Ownership is the writer's own (root, when
/// installed); modes are normalized; timestamps are not kept.
pub fn unpack<R: Read>(reader: &mut Reader<R>, root: RawFd) -> Result<(), String> {
    while let Some(entry) = reader.next_entry()? {
        let at = entry.display();
        let Some((name, parents)) = entry.path.split_last() else {
            // `./`: the package root, which exists.
            continue;
        };
        let mut dir: Option<std::os::unix::io::OwnedFd> = None;
        for p in parents {
            let base = dir.as_ref().map_or(root, |d| d.as_raw_fd());
            dir = Some(ensure_dir(base, p, &at)?);
        }
        let parent = dir.as_ref().map_or(root, |d| d.as_raw_fd());
        let c = cname(name).map_err(|e| e.to_string())?;
        let repeated = || format!("{at} appears twice in the archive");
        match &entry.kind {
            Kind::Dir => match fsops::mkdir_at(parent, &c, 0o755) {
                Ok(()) => {
                    let fd = fsops::open_dir_at(parent, &c).map_err(|e| format!("{at}: {e}"))?;
                    fsops::fchmod(fd.as_raw_fd(), 0o755).map_err(|e| format!("{at}: {e}"))?;
                }
                Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                    let st = fsops::stat_at(parent, &c).map_err(|e| format!("{at}: {e}"))?;
                    if !fsops::is_dir(&st) {
                        return Err(repeated());
                    }
                }
                Err(e) => return Err(format!("{at}: cannot create the directory: {e}")),
            },
            Kind::File { executable, .. } => {
                let mode = if *executable { 0o755 } else { 0o644 };
                let mut f = fsops::create_file_at(parent, &c, mode).map_err(|e| {
                    if e.raw_os_error() == Some(libc::EEXIST) {
                        repeated()
                    } else {
                        format!("{at}: cannot create the file: {e}")
                    }
                })?;
                reader.read_content(&mut f)?;
                fsops::fchmod(f.as_raw_fd(), mode).map_err(|e| format!("{at}: {e}"))?;
            }
            Kind::Symlink { target } => {
                let t = cname(target).map_err(|e| e.to_string())?;
                fsops::symlink_at(&t, parent, &c).map_err(|e| {
                    if e.raw_os_error() == Some(libc::EEXIST) {
                        repeated()
                    } else {
                        format!("{at}: cannot create the link: {e}")
                    }
                })?;
            }
        }
    }
    reader.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal_fields_are_strict() {
        assert_eq!(octal(b"0000644\0", "mode"), Ok(0o644));
        assert_eq!(octal(b"   644 \0", "mode"), Ok(0o644));
        assert_eq!(octal(b"00000000017\0", "size"), Ok(15));
        assert!(octal(b"\0\0\0\0", "size").is_err(), "no digits");
        assert!(octal(b"0008\0", "size").is_err(), "not octal");
        assert!(octal(b"12 3\0", "size").is_err(), "junk after the number");
        assert!(octal(&[0x80, 0, 0, 1], "size")
            .unwrap_err()
            .contains("base-256"));
    }

    /// One pax record, with its length computed.
    pub(crate) fn rec(key: &str, value: &str) -> Vec<u8> {
        let base = key.len() + value.len() + 3;
        let mut len = base + 1;
        while base + len.to_string().len() != len {
            len += 1;
        }
        format!("{len} {key}={value}\n").into_bytes()
    }

    #[test]
    fn pax_records_are_strict() {
        let body = [rec("path", "a/b/c.txt"), rec("size", "1234")].concat();
        let p = parse_pax(&body, false).unwrap();
        assert_eq!(p.path.as_deref(), Some("a/b/c.txt"));
        assert_eq!(p.size, Some(1234));
        for k in PAX_IGNORED {
            assert!(parse_pax(&rec(k, "1764628800.5"), false).is_ok(), "{k}");
        }
        assert!(parse_pax(&rec("SCHILY.xattr.user.a", "b"), false)
            .unwrap_err()
            .contains("not accepted"));
        assert!(parse_pax(&rec("GNU.sparse.size", "1"), false).is_err());
        assert!(parse_pax(&rec("path", ""), false).is_err(), "empty path");
        assert!(parse_pax(&rec("size", "12a"), false).is_err());
        assert!(
            parse_pax(b"13 path=abc\n", false).is_err(),
            "length mismatch"
        );
        assert!(
            parse_pax(b"12 path=abc\n", false).is_ok(),
            "the exact length"
        );
        assert!(parse_pax(b"path=abc\n", false).is_err(), "no length");
        let twice = [rec("path", "a"), rec("path", "b")].concat();
        assert!(parse_pax(&twice, false).is_err(), "repeated key");
        assert!(parse_pax(&rec("comment", "f0e994bb"), true).is_ok());
        assert!(parse_pax(&rec("path", "a"), true).is_err(), "global path");
        assert!(parse_pax(b"", true).is_err(), "empty global");
    }

    #[test]
    fn paths_and_link_targets() {
        let l = Limits::PACKAGE;
        assert_eq!(normalize("./a//b/", &l).unwrap(), ["a", "b"]);
        assert!(normalize("./", &l).unwrap().is_empty());
        assert!(normalize("/etc/passwd", &l).is_err());
        assert!(normalize("a/../b", &l).is_err());
        assert!(normalize("a\nb", &l).is_err());
        let deep = vec!["d"; 33].join("/");
        assert!(normalize(&deep, &l).is_err());
        let p = |s: &str| normalize(s, &l).unwrap();
        assert!(check_link(&p("sub/link"), "../a.txt", &l).is_ok());
        assert!(check_link(&p("sub/link"), "x/y", &l).is_ok());
        assert!(
            check_link(&p("link"), "../x", &l).is_err(),
            "leaves the package"
        );
        assert!(check_link(&p("sub/link"), "/etc", &l).is_err());
        assert!(
            check_link(&p("s"), "sub/up/..", &l).is_err(),
            "'..' after a name could climb out through another link"
        );
    }
}
