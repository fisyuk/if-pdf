//! Windows: `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `GetProcessMemoryInfo`,
//! `GetFinalPathNameByHandleW`.
#![allow(unsafe_code)]

use std::os::windows::ffi::{OsStrExt, OsStringExt as _};
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_NAME_NORMALIZED, GetDiskFreeSpaceExW, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub(crate) fn physical_memory() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>()).ok()?,
        dwMemoryLoad: 0,
        ullTotalPhys: 0,
        ullAvailPhys: 0,
        ullTotalPageFile: 0,
        ullAvailPageFile: 0,
        ullTotalVirtual: 0,
        ullAvailVirtual: 0,
        ullAvailExtendedVirtual: 0,
    };
    // SAFETY: `status` is a structure with `dwLength` filled, as the call requires.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullTotalPhys)
}

pub(crate) fn free_space(path: &Path) -> Option<u64> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0u64;
    // SAFETY: `wide` is a zero-terminated UTF-16 string; the result is in `available`, the other
    // pointers are null (the call allows it).
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

pub(crate) fn peak_rss() -> Option<u64> {
    let size = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    // SAFETY: a zeroed structure of numbers is a valid value.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = size;
    // SAFETY: the pseudo-handle of its own process and a buffer of size `size`.
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.PeakWorkingSetSize as u64)
}

/// `GetFinalPathNameByHandleW` with `FILE_NAME_NORMALIZED | VOLUME_NAME_DOS`: the result is the
/// length without the terminating zero, or the size needed with it where the buffer is short, or
/// 0 on failure (the Win32 API documentation).
pub(crate) fn real_path(file: &std::fs::File) -> Option<PathBuf> {
    let handle = file.as_raw_handle();
    let mut buffer = vec![0u16; 512];
    for _ in 0..2 {
        let size = u32::try_from(buffer.len()).ok()?;
        // SAFETY: `handle` is open for the lifetime of `file`; `buffer` holds `size` UTF-16 units.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                buffer.as_mut_ptr(),
                size,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        };
        let length = usize::try_from(length).ok()?;
        if length == 0 {
            return None;
        }
        if length < buffer.len() {
            buffer.truncate(length);
            let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer));
            return path.is_absolute().then_some(path);
        }
        buffer = vec![0u16; length];
    }
    None
}
