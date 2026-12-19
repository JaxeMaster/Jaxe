# CPU paths and storage workers

The same x86-64 executable selects instructions at runtime. Building from source needs
Rust 1.89 or newer for the AVX-512 intrinsics. The pinned toolchain already supports them.

## Comparing settings

Change one switch at a time and restart Jaxe. Use the same save, route, graphics settings,
frame cap and shader cache. Compare frame times and stutters over several runs.

| Switch | Default behavior | Override |
| --- | --- | --- |
| `JAXE_BCPACK_FAST` | Decode standard BCPack textures with fast-bcpack. It uses AVX2 when AVX2, BMI1, POPCNT and LZCNT are available and has a scalar fallback. | Set `0` for Jaxe's original strip decoder. |
| `JAXE_SHADOW_AVX512` | Compare buffers in 64-byte chunks when AVX-512F and AVX-512BW are available. Shorter buffers and other CPUs use AVX2, SSE2 or scalar code. | Set `0` to skip AVX-512. |
| `JAXE_DSP_FMA` | Use AVX2 and FMA for mono convolution when both are available. Fused operations can change the last bits of the audio samples. | Set `0` to use the scalar calculation. |
| `JAXE_DSTORAGE_WORKERS` | Size the decompression pool using logical processors and RAM, with the launcher defaults below. | Use a positive number up to 64, or `auto` for a quarter of the logical processors, rounded down and limited to 2–8 workers or one on a single processor. |

## CPU placement

Leave `JAXE_CORES` unset to select placement at startup. The log shows the
process mask, physical and logical counts, fastest processors, L3 sizes in
bytes with their processor masks, the selected mode and the reason.

- Two L3 domains can split task and recording work when they have equal
  nonzero capacity, equal numbers of logical processors and a uniform core
  class and SMT layout. Each domain must be whole and the two must cover
  the process mask without overlap. This includes equal 32+32 MiB and
  96+96 MiB pairs.
- With unequal L3 sizes, such as a 96+32 MiB Ryzen 9 X3D layout, the OS
  places the workers. Changing the order of the records cannot swap the
  jobs between the larger and smaller cache.
- Mixed core classes, including mobile Zen 5 and 5c, never trigger the
  automatic split. The fastest class needs at least 14 available logical
  processors and consistent L3 coverage for automatic binding. Smaller
  classes, clipped cores and unsupported processor groups stay unbound.

For comparison use `JAXE_CORES=free` to leave placement to the OS,
`fast` to request the fastest class and largest cache, `split_l3` to try
the two worker pools explicitly or `title` to use the title's core mapping.
Manual `split_l3` still requires two disjoint masks of equal width covering
the available processors, with at least four logical processors in each.
It can split unequal cache sizes. Manual `fast` retains its 12-processor
minimum. `JAXE_CCD_SINGLE=1` with `fast` requests one sufficiently large
domain on a symmetric CPU.

To inspect the host without launching a game, run
`cargo test -p jaxe-hle inspect_host_topology -- --ignored --nocapture`.

## Worker budgets

The launcher leaves storage sizing to the current engine through 16 logical
processors. Above 16 it requests eight workers. Direct launches above 16
retain the RAM-based limit. The older RX 6000 package keeps its launcher
request of eight above 12. An explicit storage count always wins.

On the current engine the launcher automatically enables balancing for
Ryzen desktops and laptops with 8–16 logical processors. It reads the CPU
name from Windows independently of the graphics card. The preset keeps
the five native recording contexts, assigns one shader and pipeline worker
per three processors and moves Opus decoding to one worker per four
processors, rounding down. Jaxe records graphics commands on the title's
recording threads. The shader count controls a separate pool. The preset
leaves XMA, DSP, storage priority and Radeon driver limits alone.

| Logical processors | Default storage workers | Preset recording | Preset shader and pipeline | Preset Opus |
| --- | --- | --- | --- | --- |
| 8 | 2 | 5 | 2 | 2 |
| 12 | 3 | 5 | 4 | 3 |
| 16 | 4 | 5 | 5 | 4 |

Explicit shader build settings and individual Advanced switches take
precedence. `JAXE_CPU_BALANCED=0` disables the preset. `JAXE_CPU_BALANCED=1`
enables it on any CPU with 8–16 threads on the current engine. Direct
launches can reproduce the table by setting `JAXE_SUBRENDER_WORKERS`,
`JAXE_PRELOAD_THREADS` and `JAXE_APU_WORKERS` individually.

### Checking the preset on your PC

Balancing starts on for eligible Ryzen PCs. No extra game starts are
scheduled. With **Shader build threads** on Auto, empty Advanced switches
and the same power mode, choose **Run benchmark** twice. The first complete
lap measures balancing and the second measures the original recording,
shader and audio settings. Both use the same storage budget and placement.
The comparison skips failed runs, respawns and custom benchmark overrides.

The launcher keeps balancing on if average FPS improves by at least 2%
and the 1% low holds or improves. Otherwise it switches off. The 2% margin
is a heuristic for run-to-run variation. Two runs can still be affected by
cache warm-up, background load and the benchmark's 60 FPS cap. The result
applies to the same launcher version, CPU, thread count, RAM, GPU, driver
and shader wave width. Delete `logs\cpu-balance.json` to repeat the pair.

For a separate storage test, set `JAXE_CPU_BALANCED=0` and compare
`JAXE_DSTORAGE_WORKERS=4` with `8` on 16 threads.
On 12 threads compare `3` with `4` if textures arrive late.
Keep storage priority fixed. Record p95 and p99 frame times, frames over
50 ms per minute, late textures, audio gaps and startup time. Fewer
workers may reduce competition while driving but also delay texture
delivery or shader compilation. On laptops keep the same power mode and
graphics adapter.

## DirectStorage while driving

The first visit to an area still reads and decodes new assets. Later visits can reuse
decoded file data from the `dstorage` cache, even after restarting Jaxe. BCPack textures
and plain ZLIB requests with destinations of at least 16 KiB share the existing files
and use separate size limits. Memory sources bypass the cache.

Use the launcher's Advanced switches to compare the same route with one change at a time.
Compare first visits and repeat visits separately. Watch for long frames and late textures,
especially on 8 GiB cards. A cache hit reads more bytes from disk than the compressed
source, so slower drives may benefit from disabling plain ZLIB caching.

| Switch | Default | Effect |
| --- | --- | --- |
| `JAXE_DSTORAGE_PRIORITY` | `auto` | Workers start below normal. One worker on up to 12 logical processors or two on larger CPUs can temporarily raise priority for a backlog or an overdue request. A fixed value from `-2` to `2` disables the boosts. Use `-1` for the previous behavior. |
| `JAXE_DSTORAGE_PARALLEL_READS` | `1` | Workers open independent handles on demand. Set `0` to share one handle per archive. |
| `JAXE_DSTORAGE_STORE_ZLIB` | `1` | Set `0` to bypass plain ZLIB cache reads and writes while keeping BCPack caching. |
| `JAXE_DSTORAGE_ZLIB_CAP_MB` | `8192` | Plain ZLIB data limit in MiB. Zero disables plain ZLIB caching. |
| `JAXE_DSTORAGE_CACHE_GB` | `256` | BCPack data limit in GiB. |
| `JAXE_KEEP_MIN_FREE_MB` | `4096` | Target free space on the cache volume in MiB, with a minimum of 2048. Low or unknown space pauses new cache writes for 30 seconds. Reads continue. |

Limits apply to new writes. Lowering a limit or disabling caching leaves existing files intact.
On Windows error 1450, a worker releases spare buffers and pending cache copies and retries
the unread portion once. This leaves previously stored entries and active game requests intact.

## Descriptor reads

Readers check one of 4,096 writer counters selected from the 32-byte slot
address. Mixing in higher address bits separates common offsets in different
heaps. This reduces retries when unrelated descriptors are updated at the
same time. The counters use 512 KiB of system memory, up from 8 KiB.

## Texture cache

Changing between the fast and original decoders invalidates the decoded texture store.
Expect it to refill on the next launch. Compare cold runs separately from warm ones,
since cache hits skip decoding.

`JAXE_BCPACK_SCALAR=1`, `JAXE_BCPACK_AVX2=1` and `JAXE_BCPACK_OLD_BC7=1` keep the
original decoder. Custom tables and requests larger than 4 MiB of decoded output also use
the original implementation to bound temporary memory. If the library fails or leaves
nonzero trailing bytes, Jaxe runs its original decoder to check the input.
