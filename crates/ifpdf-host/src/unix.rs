//! Unix: `sysconf`, `statvfs` (macOS — `statfs`: у `statvfs` там 32-битные счётчики
//! блоков), `getrusage`.
#![allow(unsafe_code)]

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` без указателей; отрицательный итог — «нет сведений».
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: то же.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let pages = u64::try_from(pages).ok()?;
    let size = u64::try_from(size).ok()?;
    pages.checked_mul(size)
}

fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(target_vendor = "apple")]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    // SAFETY: `path` — строка C с нулём в конце, `stat` — буфер под `struct statfs`.
    let code = unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: при коде 0 структура заполнена.
    let stat = unsafe { stat.assume_init() };
    stat.f_bavail.checked_mul(u64::from(stat.f_bsize))
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let path = c_path(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` — строка C с нулём в конце, `stat` — буфер под `struct statvfs`.
    let code = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: при коде 0 структура заполнена.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion)]
    let (avail, size) = (u64::from(stat.f_bavail), u64::from(stat.f_frsize));
    avail.checked_mul(size)
}

pub(crate) fn peak_rss() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: `usage` — буфер под `struct rusage`.
    let code = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if code != 0 {
        return None;
    }
    // SAFETY: при коде 0 структура заполнена.
    let usage = unsafe { usage.assume_init() };
    let max = u64::try_from(usage.ru_maxrss).ok()?;
    // macOS — байты, прочие Unix — КиБ.
    if cfg!(target_vendor = "apple") {
        Some(max)
    } else {
        max.checked_mul(1024)
    }
}
