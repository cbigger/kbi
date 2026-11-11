//! Who is on the other end of a connection, and whether they may use the
//! socket they connected to (ADR-0008 d11; ADR-0009 d4).

use std::io;
use std::mem::MaybeUninit;
use std::os::unix::io::AsRawFd;

use kbi_apply_protocol::Channel;

/// `SO_PEERGROUPS`, in Linux's generic socket ABI (x86 and ARM, the
/// platforms KBI targets). It reports the connected process's actual
/// supplementary groups. Policy has `kbi-apply-units` through
/// `SupplementaryGroups=` in its unit, which an NSS lookup would not show.
const SO_PEERGROUPS: libc::c_int = 59;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    pub gid: u32,
    pub pid: i32,
    /// The process's supplementary groups.
    pub groups: Vec<u32>,
}

/// The peer's credentials (SO_PEERCRED) and groups (SO_PEERGROUPS).
pub fn of(stream: &tokio::net::UnixStream) -> io::Result<Peer> {
    let fd = stream.as_raw_fd();
    let mut cred: MaybeUninit<libc::ucred> = MaybeUninit::uninit();
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`.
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
        return Err(io::Error::last_os_error());
    }
    // SAFETY: getsockopt succeeded and filled the structure.
    let cred = unsafe { cred.assume_init() };

    let mut groups: Vec<libc::gid_t> = vec![0; 64];
    loop {
        let mut len = (groups.len() * std::mem::size_of::<libc::gid_t>()) as libc::socklen_t;
        // SAFETY: the buffer holds `len` bytes; ERANGE reports the size needed.
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                SO_PEERGROUPS,
                groups.as_mut_ptr().cast(),
                &mut len,
            )
        };
        let n = len as usize / std::mem::size_of::<libc::gid_t>();
        if rc == 0 {
            groups.truncate(n);
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ERANGE) && n > groups.len() {
            groups.resize(n, 0);
            continue;
        }
        return Err(err);
    }
    Ok(Peer {
        uid: cred.uid,
        gid: cred.gid,
        pid: cred.pid,
        groups,
    })
}

/// Who may use each socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRules {
    /// The UID allowed on `admin`: 0 on an installed system.
    pub admin_uid: u32,
    /// The GID of `kbi-apply-units`, if the group exists.
    pub units_gid: Option<u32>,
}

impl PeerRules {
    /// Root on `admin`; on `units`, root or a member of `kbi-apply-units`
    /// by primary or supplementary group. The sockets' modes already admit
    /// only these peers; this check is the second line.
    pub fn allows(&self, channel: Channel, peer: &Peer) -> bool {
        match channel {
            Channel::Admin => peer.uid == self.admin_uid,
            Channel::Units => {
                peer.uid == self.admin_uid
                    || self
                        .units_gid
                        .is_some_and(|g| peer.gid == g || peer.groups.contains(&g))
            }
        }
    }
}

/// The GID of group `name`, if it exists.
pub fn group_gid(name: &str) -> Option<u32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    let mut grp: MaybeUninit<libc::group> = MaybeUninit::uninit();
    let mut result: *mut libc::group = std::ptr::null_mut();
    // SAFETY: the buffers outlive the call; the result is read only on success.
    let rc = unsafe {
        libc::getgrnam_r(
            c_name.as_ptr(),
            grp.as_mut_ptr(),
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    Some(unsafe { grp.assume_init() }.gr_gid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(uid: u32, gid: u32, groups: &[u32]) -> Peer {
        Peer {
            uid,
            gid,
            pid: 1,
            groups: groups.to_vec(),
        }
    }

    #[test]
    fn admin_is_root_only_and_units_takes_the_group_too() {
        let rules = PeerRules {
            admin_uid: 0,
            units_gid: Some(990),
        };
        assert!(rules.allows(Channel::Admin, &peer(0, 0, &[])));
        assert!(
            !rules.allows(Channel::Admin, &peer(1000, 990, &[990])),
            "the group does not reach admin"
        );
        assert!(rules.allows(Channel::Units, &peer(0, 0, &[])));
        assert!(
            rules.allows(Channel::Units, &peer(995, 995, &[990])),
            "supplementary"
        );
        assert!(
            rules.allows(Channel::Units, &peer(995, 990, &[])),
            "primary"
        );
        assert!(!rules.allows(Channel::Units, &peer(1000, 1000, &[100])));
        let no_group = PeerRules {
            admin_uid: 0,
            units_gid: None,
        };
        assert!(!no_group.allows(Channel::Units, &peer(995, 990, &[990])));
        assert!(no_group.allows(Channel::Units, &peer(0, 0, &[])));
    }

    #[tokio::test]
    async fn reads_our_own_credentials_and_groups() {
        let (a, _b) = tokio::net::UnixStream::pair().unwrap();
        let p = of(&a).unwrap();
        assert_eq!(p.uid, unsafe { libc::getuid() });
        assert_eq!(p.gid, unsafe { libc::getgid() });
        let mut ours = vec![0 as libc::gid_t; 256];
        let n = unsafe { libc::getgroups(ours.len() as i32, ours.as_mut_ptr()) };
        ours.truncate(n as usize);
        let mut got = p.groups.clone();
        got.sort();
        ours.sort();
        assert_eq!(got, ours);
    }
}
