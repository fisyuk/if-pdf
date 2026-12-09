//! Machine information (brief S1-36, R3): physical memory — for the default of the operation memory
//! limit, free space of the destination volume — for `output_bytes` (R4), peak RSS of the process —
//! for the report of the test stand. The only place of platform code (`unsafe`, `#[cfg]`) outside
//! the codec shims; the `libc` and `windows-sys` types do not leak out. If it cannot be found out —
//! `None`: the caller decides (a default and a warning).
//!
//! Here also is what the mechanism and the product share without product concepts (brief S1-46,
//! R3): run resources ([`Resources`]), the output file name ([`check_output_name`]) and the output
//! sink ([`OutputSink`]: a file by name, a streamed write, batch commit [`commit_all`], an
//! in-memory sink [`MemorySink`]).
//!
//! Sources of the calls: Unix — `sysconf(_SC_PHYS_PAGES)`, `sysconf(_SC_PAGESIZE)`,
//! `statvfs`/`statfs` (`f_bavail` — available to an unprivileged user), `getrusage` (`ru_maxrss`:
//! Linux — KiB, macOS — bytes; man getrusage of both systems); Linux also `/proc/self/cgroup`,
//! `/proc/self/mountinfo` and the cgroup memory limit files (the sources are in `cgroup.rs`);
//! Windows — `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `GetProcessMemoryInfo`
//! (`PeakWorkingSetSize`), the Win32 API documentation.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

use std::path::Path;

#[cfg(any(target_os = "linux", test))]
mod cgroup;
mod name;
mod output;
mod resources;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
use windows as sys;

pub use name::{NAME_MAX_BYTES, check_output_name};
pub use output::{CommitError, Error, HostFile, MemorySink, OutputSink, SinkKind, commit_all};
pub use resources::{LIBRARY_MEMORY, MACHINE_SHARE, MAX_THREADS, Resources};

/// Physical memory of the machine, in bytes; on Linux the least of it and the memory limit of the
/// process's cgroup (brief S1-94, decision 6), so that a container's limit is not taken for the
/// host's memory.
pub fn physical_memory() -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::physical_memory().filter(|&bytes| bytes > 0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Free space on the volume that holds `path` (the path must exist), in bytes — available to the
/// process without administrator rights.
pub fn free_space(path: &Path) -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::free_space(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The largest RSS of the process since its start, in bytes.
pub fn peak_rss() -> Option<u64> {
    #[cfg(any(unix, windows))]
    {
        sys::peak_rss().filter(|&bytes| bytes > 0)
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The memory and the peak RSS are present and plausible: the peak is not less than the
    /// allocated and touched buffer, the physical memory is more than the peak.
    #[test]
    fn memory_and_peak_are_plausible() {
        let memory = physical_memory().unwrap();
        assert!(memory >= 256 << 20, "physical memory {memory}");
        let buffer = vec![1u8; 64 << 20];
        assert_eq!(buffer.iter().map(|&b| u64::from(b)).sum::<u64>(), 64 << 20);
        let peak = peak_rss().unwrap();
        assert!(peak >= 64 << 20, "peak {peak}");
        assert!(
            peak < memory,
            "peak {peak} is more than the memory {memory}"
        );
        drop(buffer);
    }

    /// The free space of the temporary folder is present; no path: `None`.
    #[test]
    fn free_space_of_temp_dir() {
        let free = free_space(&std::env::temp_dir()).unwrap();
        assert!(free > 0);
        assert!(free_space(Path::new("/нет/такого/пути/s136")).is_none());
    }
}
