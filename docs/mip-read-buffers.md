# Texture read buffers

Windows uses both buffer reuse and demand-zero allocation by default. These affect CPU staging memory for streamed texture levels. GPU upload selection, fence ordering and display settings are unchanged. Restart after changing an environment variable. Set either allocator switch to `0` or `off` to disable it. Set both to `0` to restore fresh zeroed heap buffers. Remove both overrides to return to the combined path.

| JAXE_MIP_READ_POOL | JAXE_MIP_DEMAND_ZERO | Read path |
|---|---|---|
| 0 | 0 | Fresh zeroed heap storage per read |
| 0 | 1 | Fresh Windows demand-zero pages for requests of at least 256 KiB |
| 1 | 0 | Reuse existing storage when possible, heap on misses |
| 1 or unset | 1 or unset | Default. Reuse first, then demand-zero on large misses, then heap |

On [native RDNA 4](amd/rdna4-rendering.md), setting `JAXE_RDNA4=0` or selecting a list without `mips` also disables demand-zero allocation. Buffer reuse still follows `JAXE_MIP_READ_POOL`.

A failed Windows reservation falls back to the ordinary heap. Windows accounts for committed memory immediately. The first access can move page-fault cost to storage workers. The session-end log reports actual reuse, successful demand-zero allocations and heap allocations when either feature is enabled.

## Reuse and pressure

- Only reads of 64 KiB through 8 MiB can borrow storage. Take the smallest block that fits, allowing at most 12.5% extra capacity. Contention bypasses the pool.
- The limit covers idle blocks, including page rounding for Windows reservations. It excludes active reads and allocator overhead. With at least 4 GiB of both physical and commit headroom the limit is 64 MiB. It falls to 16 MiB below 4 GiB and zero below 2 GiB or if the sample fails.
- The performance worker checks on its roughly one-second ticks. It releases idle blocks if over the current limit or after ten seconds without a hit. It never invalidates active holds. Reclamation can be delayed when sampling is busy.
- A reused block holds initialized, potentially old bytes. The destination is write-only until all pieces arrive. For a short copy, decode or cache hit, storage zeros the unwritten tail of that request before acknowledging the whole range. Failed reads do not publish their data. The final reference releases the allocation.

## Capture a diagnostic drive

Build with `cargo build --locked --release -p jaxe --features diagnostics,bench`. Use the usual isolated native drive configuration with submit-ahead enabled. Add `JAXE_MIP_TRACE=1`, `JAXE_DRIVE_BENCH=1` and an empty, writable `JAXE_DRIVE_DIR`. The two allocator switches remain independent. Choose one lap for the fixed windows below. Keep tracing off for scored comparisons.

The recorder reserves up to 2,097,152 events in per-thread chunks before timing. The first flight callback starts its monotonic clock. After the reporter ends, the driver creates `mip-trace.csv` in the drive directory. An existing file is never overwritten. The trace is private. A crash can lose it. Timing and memory overhead remain possible even when no events drop.

Run `python -B tools/measure_mip_trace.py <trace-file>` with Python 3.10 or later. The reader sorts the chunks and rejects missing footers, drops and inconsistent counts. It expects serialized texture sends on one worker. Check focus, route completion, actual native mode and device health separately.

- Start and end are nanoseconds relative to the first callback. Thread IDs are process-local. Values are bytes for allocations and storage fills, source upload region counts for texture sends, FIFO numbers for enqueues and workers, and per-process opaque labels for waits and releases. Cycle deltas are available for allocations, residency and the title fence detour. A zero can mean unavailable.
- The reader uses the longest native Present return interval ending in [82, 82.3) seconds, a [50, 51) control and complete intervals ending in [5, 93) with at least 2,000 source upload regions. Intervals crossing an active texture send are marked separately. Missing or ambiguous FIFO links cannot identify the producer.
- Only blocking single-object waits lasting at least 100 µs are retained. The trace excludes spin polls and filters fence and list-close scopes below 25 µs. A unique successful semaphore release on another thread during the wait is a candidate. Concurrent waiters, handle reuse and unobserved wake sources limit attribution. A release entry timestamp precedes the host call.
- Inspect how many heavy intervals have matches before interpreting the matched median. Residency can contain allocations and waits. Worker storage fills include other work besides page faults. Timings can overlap. Do not sum categories or infer a GPU stall or gameplay gain from this trace alone.

## Verification

Run the GPU and HLE library tests and the application tests with default features and again with diagnostics. The isolated reuse fixture needs at least 2 GiB of physical and commit headroom to retain a 256 KiB block. Run `python -B tools/test_measure_mip_trace.py` for the reader controls. Compare all four configurations on the same prepared workload before drawing performance conclusions. Include frame tails, memory pressure, stability and moving texture quality.

Related investigations include [Vodka-RDNA #62](https://git.gtahub.st/VGLALALA/vodka-rdna/pulls/62), [Sauce #7](https://git.gtahub.st/wearefreess/Sauce/pulls/7), [Vilocity #69](https://git.gtahub.st/INFIERNO/Vilocity/pulls/69), [PlayGreg6 #1500](https://github.com/PlayGreg6Web/playGreg6web/pull/1500) and [Vodka-RDNA #58](https://git.gtahub.st/VGLALALA/vodka-rdna/pulls/58).
