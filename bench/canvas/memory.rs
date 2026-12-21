use std::{ffi::c_void, ptr::null_mut};

#[cfg(not(target_os = "macos"))]
compile_error!("The canvas memory probe requires macOS");

const PROC_PIDTASKINFO: i32 = 4;

// sys/proc_info.h, struct proc_taskinfo.
#[repr(C)]
#[derive(Default)]
struct TaskInfo {
    virtual_size: u64,
    resident_size: u64,
    times: [u64; 4],
    counters: [i32; 12],
}

// malloc/malloc.h, malloc_statistics_t.
#[repr(C)]
#[derive(Default)]
struct MallocStats {
    blocks_in_use: u32,
    size_in_use: usize,
    max_size_in_use: usize,
    size_allocated: usize,
}

unsafe extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, size: i32) -> i32;
    fn malloc_zone_statistics(zone: *mut c_void, stats: *mut MallocStats);
}

pub fn memory() -> (u64, u64) {
    let mut task = TaskInfo::default();
    let mut stats = MallocStats::default();
    let size = size_of::<TaskInfo>() as i32;
    // Both buffers match the Darwin ABI. A null zone requests totals across all zones.
    let written = unsafe {
        malloc_zone_statistics(null_mut(), &mut stats);
        proc_pidinfo(
            std::process::id() as i32,
            PROC_PIDTASKINFO,
            0,
            (&raw mut task).cast(),
            size,
        )
    };
    assert_eq!(
        written, size,
        "proc_pidinfo failed or returned a short record"
    );
    (task.resident_size, stats.size_in_use as u64)
}
