//! Peer credentials and NSS lookups. The lookups may block on directory
//! services, so the driver runs them off the router (ADR-0017 d4).

use std::mem::MaybeUninit;
use std::os::unix::io::AsRawFd;

use anyhow::{bail, Result};

/// Credentials extracted from the peer side of a Unix socket via SO_PEERCRED.
#[derive(Debug, Clone)]
pub struct PeerCredentials {
    pub uid: u32,
    pub gid: u32,
    pub pid: i32,
}

/// Extract peer credentials from a connected Unix stream.
///
/// Must be called before the stream is split — `into_split()` consumes it.
pub fn extract(stream: &tokio::net::UnixStream) -> Result<PeerCredentials> {
    let fd = stream.as_raw_fd();

    let mut cred: MaybeUninit<libc::ucred> = MaybeUninit::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;

    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        )
    };

    if rc != 0 {
        bail!(
            "getsockopt(SO_PEERCRED) failed: {}",
            std::io::Error::last_os_error()
        );
    }

    let cred = unsafe { cred.assume_init() };

    Ok(PeerCredentials {
        uid: cred.uid,
        gid: cred.gid,
        pid: cred.pid,
    })
}

/// The username and primary group of `uid`, or `None` if it has no passwd
/// entry.
pub fn lookup_user(uid: u32) -> Option<(String, u32)> {
    let mut buf = vec![0u8; 4096];
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let mut pwd: MaybeUninit<libc::passwd> = MaybeUninit::uninit();

    // SAFETY: the buffers outlive the call, and the result is read only when
    // getpwuid_r reports success.
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            pwd.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };

    if rc != 0 || result.is_null() {
        return None;
    }

    let pwd = unsafe { pwd.assume_init() };
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) };
    name.to_str().ok().map(|s| (s.to_owned(), pwd.pw_gid))
}

/// The names of every group `username` belongs to, including its primary
/// group `gid`. `None` if the lookup fails.
pub fn group_names(username: &str, gid: u32) -> Option<Vec<String>> {
    let ids = get_group_list(username, gid)?;
    Some(ids.into_iter().filter_map(resolve_group_name).collect())
}

/// Get all group IDs for a user via `getgrouplist`.
fn get_group_list(username: &str, primary_gid: u32) -> Option<Vec<libc::gid_t>> {
    let c_name = std::ffi::CString::new(username).ok()?;

    // Start with space for 64 groups; grow if needed.
    let mut ngroups: libc::c_int = 64;
    let mut groups: Vec<libc::gid_t> = vec![0; ngroups as usize];

    let rc = unsafe {
        libc::getgrouplist(
            c_name.as_ptr(),
            primary_gid as libc::gid_t,
            groups.as_mut_ptr(),
            &mut ngroups,
        )
    };

    if rc == -1 {
        // ngroups now holds the required count; retry.
        if ngroups <= 0 {
            return None;
        }
        groups.resize(ngroups as usize, 0);
        let rc = unsafe {
            libc::getgrouplist(
                c_name.as_ptr(),
                primary_gid as libc::gid_t,
                groups.as_mut_ptr(),
                &mut ngroups,
            )
        };
        if rc == -1 {
            return None;
        }
    }

    groups.truncate(ngroups as usize);
    Some(groups)
}

/// Resolve a gid to a group name. Returns `None` if the gid has no group entry.
fn resolve_group_name(gid: libc::gid_t) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let mut result: *mut libc::group = std::ptr::null_mut();
    let mut grp: MaybeUninit<libc::group> = MaybeUninit::uninit();

    let rc = unsafe {
        libc::getgrgid_r(
            gid,
            grp.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };

    if rc != 0 || result.is_null() {
        return None;
    }

    let grp = unsafe { grp.assume_init() };
    let name = unsafe { std::ffi::CStr::from_ptr(grp.gr_name) };
    name.to_str().ok().map(|s| s.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn extract_peercred_from_socketpair() {
        // Create a Unix socketpair and verify we can extract our own uid.
        let (sock_a, _sock_b) = std::os::unix::net::UnixStream::pair().unwrap();
        sock_a.set_nonblocking(true).unwrap();
        let stream = tokio::net::UnixStream::from_std(sock_a).unwrap();

        let creds = extract(&stream).unwrap();
        assert_eq!(creds.uid, unsafe { libc::getuid() });
        assert_eq!(creds.gid, unsafe { libc::getgid() });
        assert!(creds.pid > 0);
    }

    #[test]
    fn looks_up_the_current_user_and_groups() {
        let uid = unsafe { libc::getuid() };
        let (name, gid) = lookup_user(uid).expect("current user has a passwd entry");
        let groups = group_names(&name, gid).expect("group lookup succeeds");
        assert!(!groups.is_empty(), "the primary group is included");
    }

    #[test]
    fn unknown_uid_has_no_user() {
        // uid 4294967294 is unlikely to exist.
        assert!(lookup_user(4294967294).is_none());
    }
}
