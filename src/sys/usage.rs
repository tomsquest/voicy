//! The CPU time and the memory this process uses, and gives back.

use std::time::Duration;

/// CPU time this process used, from /proc (Linux, 100 clock ticks a second).
pub fn cpu_time() -> Duration {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // utime and stime: fields 14 and 15, counted after the ")" ending field 2
    let ticks: u64 = stat
        .rsplit_once(')')
        .map_or("", |(_, rest)| rest)
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|field| field.parse::<u64>().ok())
        .sum();
    Duration::from_millis(ticks * 10)
}

/// One heap for all threads: in glibc's one per thread, each model loaded leaves
/// pieces that [`release_memory`] can't give back. Call before any thread starts.
pub fn single_heap() {
    // SAFETY: mallopt only sets a limit of malloc's.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

/// Hands the memory freed back to the system: glibc keeps what loading the model
/// took, or the last session, otherwise.
pub fn release_memory() {
    // SAFETY: malloc_trim only returns free heap pages to the system. glibc's:
    // Linux builds of voicy link glibc.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// This process's peak memory, `VmHWM` in /proc.
pub fn peak_memory_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}
