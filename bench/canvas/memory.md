# Canvas process memory on macOS

`memory.rs` samples the calling process and returns two byte counts in order.

1. Resident memory comes from `proc_pidinfo(PROC_PIDTASKINFO)`, field `pti_resident_size`. This is current RSS, including resident code, stacks and shared mappings. It differs from peak RSS and the macOS memory footprint measure. A failed or short read stops the run.
2. Live allocated memory comes from `malloc_zone_statistics(NULL, ...)`, field `size_in_use`, summed across Darwin malloc zones. It includes allocation rounding and unrelated live allocations. It excludes freed blocks retained by the allocator and memory mapped outside malloc. This measures the Rust process using its default system allocator.

The two reads are sequential. Sample outside timed sections, warm up the process, and subtract a baseline with the same inputs and buffers alive. Report which objects remain live. Use fresh processes to isolate cases. RSS may stay high after freeing memory. Neither count measures the serialized document alone.

For Node, `process.memoryUsage().rss` is the closest process-level comparison. V8 `heapUsed` excludes external buffers, includes unreachable objects until collection and covers only the current isolate. Report `external` and `arrayBuffers` separately if needed. The latter is included in the former. Avoid treating their sum or V8 heap usage as equivalent to Darwin malloc usage. Report whether GC was explicitly invoked.

## Sanity check

On Apple silicon with optimized standalone Rust, a 64 MiB byte vector touched every 4 KiB produced these sample readings. Values vary across runs.

| Point | Resident bytes | Live malloc bytes |
|---|---:|---:|
| Before allocation | 1,556,480 | 12,704 |
| Vector live | 68,681,728 | 67,121,568 |
| Immediately after drop | 68,681,728 | 12,704 |

Live malloc bytes increased by exactly 67,108,864 and returned to baseline. The probe uses the 96-byte Darwin task record from `sys/proc_info.h` and the malloc statistics layout from `malloc/malloc.h`. Recheck these layouts if porting the probe.
