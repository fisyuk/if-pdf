//! Unix: `sysconf`, `statvfs` (macOS: `statfs`, since `statvfs` has 32-bit block counters there),
//! `getrusage`; Linux: the cgroup memory limit files (`cgroup.rs`).
#![allow(unsafe_code)]

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` has no pointers; a negative result means 'no information'.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: the same.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let physical = u64::try_from(pages)
        .ok()
        .zip(u64::try_from(size).ok())
        .and_then(|(pages, size)| pages.checked_mul(size));
    #[cfg(target_os = "linux")]
    {
        let read = |path: &Path| std::fs::read_to_string(path).ok();
        let cgroup = read(Path::new("/proc/self/cgroup"));
        let mountinfo = read(Path::new("/proc/self/mountinfo"));
        let limit = cgroup
            .zip(mountinfo)
            .and_then(|(cgroup, mountinfo)| crate::cgroup::memory_limit(&cgroup, &mountinfo, read));
        if let Some(limit) = limit {
            return Some(physical.map_or(limit, |physical| physical.min(limit)));
        }
    }
    physical
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(target_vendor = "apple")]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` is a zero-terminated C string, `stat` is a buffer for `struct statfs`.
    let code = unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: at code 0 the structure is filled.
    let stat = unsafe { stat.assume_init() };
    stat.f_bavail.checked_mul(u64::from(stat.f_bsize))
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is a zero-terminated C string, `stat` is a buffer for `struct statvfs`.
    let code = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: at code 0 the structure is filled.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion)]
    let (avail, size) = (u64::from(stat.f_bavail), u64::from(stat.f_frsize));
    avail.checked_mul(size)
}

pub(crate) fn peak_rss() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `usage` is a buffer for `struct rusage`.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: at code 0 the structure is filled.
    let usage = unsafe { usage.assume_init() };
    let max = u64::try_from(usage.ru_maxrss).ok()?;
    // macOS is in bytes, the other Unix systems in KiB.
    if cfg!(target_vendor = "apple") {
        Some(max)
    } else {
        max.checked_mul(1024)
    }
}
