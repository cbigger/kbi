//! Quarantine and its entries are 0755 whatever the umask (ADR-0021 d1,
//! ADR-0043 d10). A test binary of its own, because the umask is
//! process-wide and other tests run in parallel threads.

use std::fs;
use std::io::{Seek, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::OwnedFd;

use kbi_apply::package::{self, PackageConfig};
use kbi_apply::Layout;

fn header(name: &[u8], flag: u8, size: u64) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name);
    h[100..108].copy_from_slice(b"0000644\0");
    h[108..116].copy_from_slice(b"0000000\0");
    h[116..124].copy_from_slice(b"0000000\0");
    h[124..136].copy_from_slice(format!("{size:011o}\0").as_bytes());
    h[136..148].copy_from_slice(b"00000000000\0");
    h[156] = flag;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].fill(b' ');
    let sum: u32 = h.iter().map(|&c| u32::from(c)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

#[test]
fn quarantine_is_0755_whatever_the_umask() {
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::under(dir.path());
    let mut bytes = header(b"bin/tool", b'0', 2).to_vec();
    let mut data = b"x\n".to_vec();
    data.resize(512, 0);
    bytes.extend(data);
    bytes.extend([0u8; 1024]);
    let mut f = tempfile::tempfile().unwrap();
    f.write_all(&bytes).unwrap();
    f.rewind().unwrap();

    // SAFETY: the only test in this binary.
    let old = unsafe { libc::umask(0o077) };
    let staged = package::stage(&layout, &PackageConfig::default(), OwnedFd::from(f));
    unsafe { libc::umask(old) };
    let s = staged.unwrap();

    let mode = |p: &std::path::Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    let entry = layout.quarantine_dir.join(&s.digest[7..]);
    assert_eq!(mode(&layout.quarantine_dir), 0o755);
    assert_eq!(mode(&entry), 0o755);
    assert_eq!(mode(&entry.join("bin")), 0o755, "implicit parents");
    assert_eq!(mode(&entry.join("bin/tool")), 0o644);
}
