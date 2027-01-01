# CPU paths and storage workers

The same x86-64 executable selects instructions at runtime. Building from source needs
Rust 1.89 or newer for the AVX-512 intrinsics. The pinned toolchain already supports them.

## AVX1 compatibility on Windows

Jaxe automatically selects the compatibility path on x86-64 hosts with
usable AVX and SSE4.2 but no AVX2. This includes Sandy Bridge and Ivy
Bridge CPUs when the operating system enables AVX. Run `jaxe.exe cpu-probe`
to check the features visible to Jaxe. The startup log reports
`legacy AVX compatibility selected` when the path is active. Selection
is independent of the launcher CPU, memory and graphics settings.

| Feature | What the loader does |
|---|---|
| AVX2 | Uses same-length AVX equivalents for selected bit operations, moves, blends and broadcasts. Handles other supported integer, shift, shuffle, masked access and gather instructions in the exception handler. |
| FMA3 and F16C | Evaluates fused operations and converts half precision with the original operands and rounding mode. |
| BMI1 and BMI2 | Handles ANDN, BEXTR, BLSI, BLSMSK, BLSR, BZHI, MULX, PDEP, PEXT, RORX, SARX, SHLX and SHRX. |
| ADX and MOVBE | Updates the affected carry or overflow bit and handles byte-swapped reads and writes. |
| [TZCNT](https://www.felixcloutier.com/x86/tzcnt) and [LZCNT](https://www.felixcloutier.com/x86/lzcnt) | Prepares registered count sites when the CPU would silently execute an older instruction instead. |

The loader prepares a separate derived image in the normal image cache.
The original files stay unchanged. Startup and late-loaded title DLLs
use the same policy. Inspection and AVX2 hosts skip this work. The
`legacy AVX image prepared` log line reports direct replacements and
count sites. These are static counts. The periodic console instruction
debug report includes the number of faults handled so far when nonzero.

### Limits and recovery

Frequent faults can be expensive. Synthetic CPU tests do not establish
gameplay speed or compatibility on every processor. Unavailable Windows
extended state, inaccessible operands, unsupported segments and unknown
instructions can still stop execution. The loader handles up to 128
concurrent title images and retains up to 128 distinct count tables.
It does not translate Jaxe itself, the allocator, host DLLs or plugins.
Keep portable compiler settings when building for another computer.

Set `JAXE_LEGACY_AVX=0` and restart to disable the whole path. This also
selects the ordinary image cache. `JAXE_LEGACY_BMI=0` disables only the
13 BMI operations listed above. Disabling required translations can
leave a CPU unable to run the title.

### Verification

Run `cargo test --locked -p jaxe-loader --lib` for the portable checks.
On a Windows reference machine with AVX2, BMI1, BMI2, FMA and F16C,
run `cargo test --locked --release -p jaxe-loader --lib console_insn:: -- --include-ignored --nocapture`.
A child process compares synthetic instructions with native hardware
and exercises Windows exception delivery and a prepared test image.

## Comparing settings

Change one switch at a time and restart Jaxe. Use the same save, route, graphics settings,
frame cap and shader cache. Compare frame times and stutters over several runs.

| Switch | Default behavior | Override |
| --- | --- | --- |
| `JAXE_BCPACK_FAST` | Standard textures use fast-bcpack where eligible. BC7 strips use [packed indices](stream-work.md) on AVX2/BMI2 CPUs by default except on AMD families below `0x19` (before Zen 3), where `pext` uses microcode. This preserves the library path for compatible small chunks. Large BC6/7 requests can use the wide strip decoder. | Set `0` for the strip decoder or `1` to prefer the library. Set `JAXE_BC7_PACKED=0` to disable packed indices, or `JAXE_BC7_PACKED=1` to force them on pre-Zen 3 AMD CPUs. |
| `JAXE_SHADOW_AVX512` | Compare buffers in 64-byte chunks when AVX-512F and AVX-512BW are available. Shorter buffers and other CPUs use AVX2, SSE2 or scalar code. | Set `0` to skip AVX-512. |
| `JAXE_DSP_FMA` | Use AVX2 and FMA for mono convolution when both are available. Fused operations can change the last bits of the audio samples. | Set `0` to use the scalar calculation. |
| `JAXE_DSTORAGE_WORKERS` | Size the decompression pool using logical processors and RAM, with the launcher defaults below. | Use a positive number up to 64, or `auto` for a quarter of the logical processors, rounded down and limited to 2–8 workers or one on a single processor. |
| `JAXE_FAST_DETILE` | Thin RDNA2 `_S`/`_D` textures (256 B, 4 KiB, 64 KiB) use AVX2 256-byte micro-tile detiling when AVX2 is available. Thick 3D textures, XOR swizzles, R8 `_D`, and unaligned mip tails use the scalar strip path. | Set `0` to use the scalar strip path. |

For automatic scheduling on small and hybrid CPUs, see [fast driving experiments](stream-work.md#fast-driving-experiments). The launcher marks its own storage worker count so the engine can distinguish it from a manual choice. An explicit count in Advanced switches wins even if it matches the preset.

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

The Windows launcher chooses a worker budget automatically on the current
engine. It checks the CPU manufacturer and name, then cross-checks physical
cores, logical processors and Windows efficiency classes against the process
affinity mask. The GPU does not select a CPU family. If the readings disagree,
the mask excludes processors, a process CPU set is selected, or the topology
spans multiple processor groups or sockets, the launcher skips CPU-specific
tuning. The RX 6000 rollback engine and irradiance diagnostic runs retain
their own settings.

| Detected CPU | Automatic changes |
| --- | --- |
| Ryzen, 4, 6 or 8 cores with SMT on | Five recording contexts, one compiler per three threads and one Opus worker per four threads, rounded down. Excludes Threadripper. |
| Recognized uniform Intel Core i, 4 or 6 cores with HT on | One Opus worker. Limit compilers to physical cores minus two, with a minimum of two. |
| Recognized uniform Intel Core i, 8 cores with HT on | Apply the same compiler ceiling and leave audio alone. |
| Listed Intel Core or Arc G3 with two or three efficiency classes | Allow one compiler per fastest core plus one per pair of cores in the next class, with a minimum of two. Ignore SMT siblings and any third class in this calculation. Keep audio and recording at their standard settings. |
| Other CPUs and ambiguous layouts | Keep standard settings. |

The Intel model lookup covers 184 uniform and 217 hybrid desktop and mobile
models from the [Intel catalog](https://www.intel.com/content/www/us/en/ark.html).
It preserves model suffixes. The detected physical count and fast-core count
must match the listing. On three-class CPUs the two slower class sizes must
also agree. If Windows combines E and LP cores, the model's ordinary E count
limits compilation. For CPUs with only fast and LP cores, the second class
is the LP class. The launcher leaves unknown models on standard settings.
Ryzen uses its own family, physical core and SMT checks. If its brand string
includes a physical core count, that must agree with Windows too.

Intel compiler limits only take effect below the engine's Auto worker count,
including the Radeon ceiling of eight. For example, an i5-12400F with 6 cores
and 12 threads gets four compilers and one Opus worker. With HT off, it
keeps Auto. Uniform Intel models must also match their listed physical
core count. Disabling E-cores on an i5-12600K cannot select the i5-12600
preset. With SMT off, an 8-core Ryzen keeps Auto even though its thread
count matches a 4-core Ryzen with SMT. The hybrid Intel calculation works
with or without HT. It counts fast cores directly, then checks the available
threads for the Auto ceiling and storage budget. The launcher leaves CPU
placement to the engine and Windows.

Storage stays under engine control through 16 logical processors. Above 16,
the launcher normally requests eight workers. For Intel hybrids above 16,
limit that request to one worker per four threads, rounded down, and at most
four with up to 16 GB of RAM or six with up to 24 GB. For example, a 6P+8E+2LP
laptop with 22 threads and 16 GB gets four storage workers. On the rollback
engine the original eight-worker request above 12 threads still applies.

Explicit shader build settings and individual Advanced switches take
precedence. `JAXE_CPU_BALANCED=0` disables the profile. A value of `1`
uses the matching profile even after a negative comparison. It cannot
bypass CPU checks. The launch summary and log show the selected policy.
Direct engine launches keep their own defaults.

### Model-specific scheduling

These additions are automatic on the current Windows launcher with the full
listed core and thread counts. Turning off HT, hiding cores, selecting an
unrelated suffix or using an inconsistent layout skips the model addition.
The normal hybrid worker calculation can still apply with HT off.

| Model | Launcher choice | Scope and evidence |
| --- | --- | --- |
| i5-12400F | `JAXE_HELPER_PRIORITY=above` | Raise the wide refresh pool, lander and late helper to above normal. Keep the dedicated submit thread at its existing priority. [VIctory-INTEL 80c70b71](https://github.com/djesseazy/VIctory-INTEL/commit/80c70b719f2cd0c21d7acbb2b19caccc469b43ba) |
| i5-12600K | `JAXE_SUBMIT_AHEAD_PRIORITY=above` | Lower only the dedicated submit-ahead thread from highest to above normal. Keep existing eager close behavior. [vodka e4ac1e54](https://github.com/skuza-oss/vodka/pull/3252) |
| i5-13500H | `JAXE_TITLE_PRIO_CLAMP=normal` | Cap normal game priority requests at normal. Keep lower priorities, time-critical audio and background mode unchanged. [JustCity faa9574a](https://github.com/JustNowaa/JustCity/commit/faa9574abc55d267ec4db2184240ba7256a95a09) |
| i5-13600KF | `JAXE_SUBRENDER_ORDER=1` | Let one long, ready recording task start early at a time. [clancy-larp 43b986fd](https://github.com/ka1qux/clancy-larp/commit/43b986fded0c9d6d1b60d6ec66da2c92ef6e2a82) |

The recording scheduler checks the supported game build and both queue call
sites. It measures phase duration, looks ahead up to 24 queued tasks within
the current batch and considers ready work averaging at least 3 ms. It keeps
the next dequeue in FIFO order after a promotion. It leaves wake events,
submission order and affinity unchanged. The upstream result used a CPU
affinity restriction. Jaxe makes no such restriction. These are candidate
settings for local comparison, with no guaranteed frame-rate gain.

To keep the previous behavior for one addition, use `auto` for helper
priority, `highest` for submit priority, `1` for the title limit or `0`
for recording order. An explicit recording priority overrides automatic
helper and submit choices. Explicit expanded recording counts skip automatic
ordering. The new switches require a matching engine and launcher build.

### Changes shared by all CPUs

The shadow merge streams unbounded comparisons and stops the budgeted
scan before staging an excess range. It keeps the existing settle fallback
and selects SIMD from actual CPU features. The XMA output stage reads up to
two contiguous PCM slices and drains the written samples together. Both
paths run automatically, independently of the worker profile.
See [vodka 65921bd0](https://github.com/skuza-oss/vodka/pull/2057) and
[vodka 7c6c5d18](https://github.com/skuza-oss/vodka/pull/2710).

### Checking the preset on your PC

Balancing starts on when a profile applies. The launcher never schedules
extra game starts. Scoring requires an engine with the `bench` feature
(`cargo build --release --locked -p jaxe --features bench`). A plain release
build still picks profiles, but cannot write the performance log for this
comparison. With **Shader build threads** on Auto, empty Advanced
switches and the same power mode, choose **Run benchmark** twice. The first
complete lap measures balancing and the second uses standard settings.
The comparison needs two valid [detached camera](frame-work.md#drive-camera)
laps. It skips failed runs, respawns, custom benchmark overrides and the
legacy chase camera. A pending score from the older camera is discarded.
Completed balancing decisions are preserved.

The launcher keeps balancing on if average FPS improves by at least 2%
and the 1% low holds or improves. Otherwise it switches off. The 2% margin
is a heuristic for run-to-run variation. Two runs can still be affected by
cache warm-up, background load and the benchmark's 60 FPS cap. The result
applies to the same policy, CPU topology, launcher version, CPU, thread count,
RAM, GPU, driver and shader wave width. Delete `logs\cpu-balance.json` to
repeat the pair.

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
