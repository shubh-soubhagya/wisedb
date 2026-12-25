//! Process ki peak RAM (peak RSS / working set).

/// Ab tak ki sabse zyada RAM, bytes. Pata na chale to 0.
#[cfg(windows)]
pub fn peak_rss_bytes() -> u64 {
    // Win32 `PROCESS_MEMORY_COUNTERS` (psapi.h) ka hu-ba-hu layout.
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        rest: [usize; 7], // baaki fields, hume nahi chahiye
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c = Counters::default();
    let size = std::mem::size_of::<Counters>() as u32;
    c.cb = size;
    // SAFETY: `c` poora `size` bytes ka valid, writable struct hai; pseudo-handle hamesha valid hota hai.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, size) };
    if ok == 0 {
        0
    } else {
        c.peak_working_set as u64
    }
}

/// Ab tak ki sabse zyada RAM, bytes. Pata na chale to 0.
#[cfg(not(windows))]
pub fn peak_rss_bytes() -> u64 {
    // Linux: /proc/self/status mein `VmHWM:  1234 kB`.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        })
        .map_or(0, |kb| kb * 1024)
}
