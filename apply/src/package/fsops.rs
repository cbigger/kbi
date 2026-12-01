//! File operations relative to directory descriptors (ADR-0010 d9).
//!
//! Package content is untrusted, so paths are never assembled as strings and
//! resolved by the kernel: every step opens one component relative to an
//! open directory, with `O_NOFOLLOW`, so a symbolic link is never followed.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::io;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::Path;

fn cvt(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

/// A name as a C string. Names come from validated paths; a NUL is refused.
pub fn cname(name: &str) -> io::Result<CString> {
    CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in a name"))
}

const DIR_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// Open a directory by absolute path, refusing a symlink as the last
/// component. The fixed host directories above it belong to root.
pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    let c = CString::new(path.as_os_str().as_encoded_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in a path"))?;
    // SAFETY: c is a valid C string.
    let fd = cvt(unsafe { libc::open(c.as_ptr(), DIR_FLAGS) })?;
    // SAFETY: open returned a new descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Open the directory `name` inside `dir`, never through a symlink.
pub fn open_dir_at(dir: RawFd, name: &CStr) -> io::Result<OwnedFd> {
    // SAFETY: dir is an open directory; name is a valid C string.
    let fd = cvt(unsafe { libc::openat(dir, name.as_ptr(), DIR_FLAGS) })?;
    // SAFETY: openat returned a new descriptor we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub fn mkdir_at(dir: RawFd, name: &CStr, mode: u32) -> io::Result<()> {
    // SAFETY: dir is an open directory; name is a valid C string.
    cvt(unsafe { libc::mkdirat(dir, name.as_ptr(), mode as libc::mode_t) }).map(drop)
}

/// Create a new regular file `name` in `dir`: exclusive, never through a
/// symlink.
pub fn create_file_at(dir: RawFd, name: &CStr, mode: u32) -> io::Result<File> {
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: dir is an open directory; name is a valid C string.
    let fd = cvt(unsafe { libc::openat(dir, name.as_ptr(), flags, mode as libc::c_uint) })?;
    // SAFETY: openat returned a new descriptor we own.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn symlink_at(target: &CStr, dir: RawFd, name: &CStr) -> io::Result<()> {
    // SAFETY: both are valid C strings; dir is an open directory.
    cvt(unsafe { libc::symlinkat(target.as_ptr(), dir, name.as_ptr()) }).map(drop)
}

/// `lstat` of `name` inside `dir`.
pub fn stat_at(dir: RawFd, name: &CStr) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is valid; fstatat fills it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    cvt(unsafe { libc::fstatat(dir, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) })?;
    Ok(st)
}

pub fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is valid; fstat fills it.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    cvt(unsafe { libc::fstat(fd, &mut st) })?;
    Ok(st)
}

pub fn is_dir(st: &libc::stat) -> bool {
    st.st_mode & libc::S_IFMT == libc::S_IFDIR
}

pub fn fchmod(fd: RawFd, mode: u32) -> io::Result<()> {
    // SAFETY: fd is open.
    cvt(unsafe { libc::fchmod(fd, mode as libc::mode_t) }).map(drop)
}

/// Rename within or between directories, never replacing what is there.
pub fn rename_noreplace(from_dir: RawFd, from: &CStr, to_dir: RawFd, to: &CStr) -> io::Result<()> {
    // SAFETY: both directories are open; both names are valid C strings.
    cvt(unsafe {
        libc::renameat2(
            from_dir,
            from.as_ptr(),
            to_dir,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    })
    .map(drop)
}

/// Flush the whole filesystem holding `fd`: one call for every file of an
/// unpacked package, instead of one `fsync` per file.
pub fn syncfs(fd: RawFd) -> io::Result<()> {
    // SAFETY: fd is open.
    cvt(unsafe { libc::syncfs(fd) }).map(drop)
}

pub fn fsync(fd: RawFd) -> io::Result<()> {
    // SAFETY: fd is open.
    cvt(unsafe { libc::fsync(fd) }).map(drop)
}

/// Set a directory's modification time to now, without following links.
pub fn touch_at(dir: RawFd, name: &CStr) -> io::Result<()> {
    // SAFETY: a null times pointer means "now"; name is a valid C string.
    cvt(unsafe {
        libc::utimensat(
            dir,
            name.as_ptr(),
            std::ptr::null(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    })
    .map(drop)
}

/// The names in an open directory, without `.` and `..`.
pub fn list_dir(dir: RawFd) -> io::Result<Vec<CString>> {
    // fdopendir takes ownership of the descriptor it is given, so give it a
    // duplicate positioned at the start.
    // SAFETY: dir is open.
    let dup = cvt(unsafe { libc::fcntl(dir, libc::F_DUPFD_CLOEXEC, 0) })?;
    // SAFETY: dup is a directory descriptor we own; fdopendir takes it.
    let stream = unsafe { libc::fdopendir(dup) };
    if stream.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: fdopendir failed, so dup is still ours to close.
        unsafe { libc::close(dup) };
        return Err(e);
    }
    // SAFETY: stream is a valid DIR*.
    unsafe { libc::rewinddir(stream) };
    let mut names = Vec::new();
    loop {
        // readdir signals errors only through errno; clear it first.
        // SAFETY: errno is thread-local.
        unsafe { *libc::__errno_location() = 0 };
        // SAFETY: stream is a valid DIR*.
        let entry = unsafe { libc::readdir(stream) };
        if entry.is_null() {
            let errno = unsafe { *libc::__errno_location() };
            // SAFETY: stream is a valid DIR*, closed once.
            unsafe { libc::closedir(stream) };
            if errno != 0 {
                return Err(io::Error::from_raw_os_error(errno));
            }
            return Ok(names);
        }
        // SAFETY: d_name is NUL-terminated within the entry.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            names.push(name.to_owned());
        }
    }
}

/// The ID of the mount holding `fd`, where the kernel reports one.
fn mount_id(fd: RawFd) -> Option<u64> {
    // SAFETY: a zeroed statx is valid; statx fills it.
    let mut stx: libc::statx = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::statx(
            fd,
            b"\0".as_ptr().cast(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            &mut stx,
        )
    };
    (rc == 0 && stx.stx_mask & libc::STATX_MNT_ID != 0).then_some(stx.stx_mnt_id)
}

/// The deepest tree `remove_tree_at` descends. Packages are at most 32 deep.
const MAX_REMOVE_DEPTH: usize = 64;

/// Remove `name` in `dir` and everything beneath it. Symbolic links are
/// removed, never followed, and a directory on another mount is refused,
/// so the removal cannot leave the tree it was given.
pub fn remove_tree_at(dir: RawFd, name: &CStr) -> io::Result<()> {
    remove_tree_inner(dir, name, 0)
}

fn remove_tree_inner(dir: RawFd, name: &CStr, depth: usize) -> io::Result<()> {
    let st = stat_at(dir, name)?;
    if !is_dir(&st) {
        // SAFETY: dir is open; name is a valid C string.
        return cvt(unsafe { libc::unlinkat(dir, name.as_ptr(), 0) }).map(drop);
    }
    if depth >= MAX_REMOVE_DEPTH {
        return Err(io::Error::other(format!(
            "{} is nested more than {MAX_REMOVE_DEPTH} directories deep",
            name.to_string_lossy()
        )));
    }
    let child = open_dir_at(dir, name)?;
    let parent = fstat(dir)?;
    let mine = fstat(child.as_raw_fd())?;
    let other_mount = match (mount_id(dir), mount_id(child.as_raw_fd())) {
        (Some(a), Some(b)) => a != b,
        _ => false,
    };
    if mine.st_dev != parent.st_dev || other_mount {
        return Err(io::Error::other(format!(
            "{} is a mount point; it is not removed",
            name.to_string_lossy()
        )));
    }
    for entry in list_dir(child.as_raw_fd())? {
        remove_tree_inner(child.as_raw_fd(), &entry, depth + 1)?;
    }
    drop(child);
    // SAFETY: dir is open; name is a valid C string.
    cvt(unsafe { libc::unlinkat(dir, name.as_ptr(), libc::AT_REMOVEDIR) }).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn remove_tree_removes_links_not_their_targets() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), "keep").unwrap();
        let tree = dir.path().join("tree");
        fs::create_dir_all(tree.join("a/b")).unwrap();
        fs::write(tree.join("a/b/f"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("a/link")).unwrap();
        let base = open_dir(dir.path()).unwrap();
        remove_tree_at(base.as_raw_fd(), &cname("tree").unwrap()).unwrap();
        assert!(!tree.exists());
        assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "keep");
    }

    #[test]
    fn opening_through_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        std::os::unix::fs::symlink("real", dir.path().join("link")).unwrap();
        let base = open_dir(dir.path()).unwrap();
        assert!(open_dir_at(base.as_raw_fd(), &cname("real").unwrap()).is_ok());
        assert!(open_dir_at(base.as_raw_fd(), &cname("link").unwrap()).is_err());
        assert!(open_dir(&dir.path().join("link")).is_err());
    }

    #[test]
    fn listing_skips_dot_entries() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "").unwrap();
        fs::create_dir(dir.path().join("b")).unwrap();
        let base = open_dir(dir.path()).unwrap();
        let mut names: Vec<_> = list_dir(base.as_raw_fd())
            .unwrap()
            .into_iter()
            .map(|c| c.into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["a", "b"]);
        // A second listing of the same descriptor starts again.
        assert_eq!(list_dir(base.as_raw_fd()).unwrap().len(), 2);
    }

    #[test]
    fn rename_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("a")).unwrap();
        fs::create_dir(dir.path().join("b")).unwrap();
        let base = open_dir(dir.path()).unwrap();
        let fd = base.as_raw_fd();
        assert!(rename_noreplace(fd, &cname("a").unwrap(), fd, &cname("b").unwrap()).is_err());
        rename_noreplace(fd, &cname("a").unwrap(), fd, &cname("c").unwrap()).unwrap();
        assert!(dir.path().join("c").is_dir());
    }
}
