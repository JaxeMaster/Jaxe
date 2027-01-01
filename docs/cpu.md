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

### Experimental load-time translation

The [AVX1 investigation](avx1-translation.md) explains the progression
from startup diagnostics to driving tests and the remaining evidence gap.
On this branch the extra passes start automatically when the loader
selects AVX1 compatibility. Check `legacy AVX translation settings` for
`translation=true`. No switch forces these passes onto an AVX2 host.
Set `JAXE_LEGACY_TRANSLATION=0` and restart to keep automatic compatibility
without the extra passes, page shortcut, observer or temporal override.
Remove it and restart to restore automatic selection. The individual
controls below apply within the experiment.

For one frequently sampled startup routine the loader can translate
register-only 32-bit RORX and ANDN operations before execution. The
`legacy startup BMI instructions translated` line reports the counts
installed in memory.
Set `JAXE_LEGACY_BMI_NATIVE=0` and restart to compare with the exception
path. Remove the setting to restore automatic selection.

In selected startup loops the loader can split 256-bit integer
operations into pairs of 128-bit AVX operations. It also uses an AVX
masked store with matching four- or eight-byte lanes and interleaves
the halves for the supported 64-bit permutation. The startup log reports
`masked_stores` and `vector_calls`. Unsupported sites retain exception
handling. Set `JAXE_LEGACY_VECTOR_NATIVE=basic` to keep just the first
two loops, or `JAXE_LEGACY_VECTOR_NATIVE=0` to disable these loop
replacements. Restart after changing the setting. Remove the setting to restore
automatic selection.

The broader pass uses the main executable's runtime function table.
It checks each candidate against a second decode from the function entry,
the mapped bytes and the host's missing features. It handles register
shifts, bit extraction, bit masks, counts, rotates and selected vector
operations. Six checked routines also allow adjacent instructions to
share a replacement. A memory shift keeps its read at the original
instruction address. Unrecognized cases retain their existing handling.

The `legacy function translation` line reports additional installations
and elapsed time. Set `JAXE_LEGACY_FUNCTIONS=0` and restart to keep
only the earlier replacements and full operand queries. The BMI and
vector switches above also control their respective portions of this
pass. The basic vector setting limits it to the earlier two loops.

During loading the same checks cover more vector operations and masked
stores. Two small shift routines and two callers of a packed multiply-add
routine have separate checks because the leaf routines lack unwind entries.
The packed path preserves fused rounding and uses the original routine for
nonstandard rounding, unmasked exceptions, misaligned output or records
spanning pages. The log reports `masked`, `leaf_shifts` and `fused_calls`.
Set `JAXE_LEGACY_LOADING=0` and restart to compare without these additional
replacements. The loading counters stay on. Remove it to restore automatic
selection.

On processors without FMA, eligible single-precision register operations
use a shared helper. Jaxe checks the registers and operand order at load
time. The helper keeps a separate copy of the AVX registers on each
calling thread's stack and rounds each multiply-add once. The log counts
these sites as `fused_registers`.

Loading workers can also use direct AVX replacements for masked reads,
broadcasts and lane swaps. The `masked_reads` count covers loads with
per-lane masks. Two additional checked leaf routines handle register
arithmetic and a bit field update. To compare with the previous loading
path, set `JAXE_LEGACY_WORKERS=0` and restart. Remove the setting to
restore automatic selection.

When the worker path is active, the loader can also translate selected
single- and double-precision fused operations with memory inputs, broadcasts,
bit operations, two byte-swapped stores, unsigned multiply and short vector
sequences. The log counts calls that use memory operands as `memory_ops`.
These calls access the original address at the original width. A memory
fault inside a helper can report a different instruction address. The
ordinary fallback remains available at untranslated sites. To restore
the previous worker path, set `JAXE_LEGACY_MEMORY=0` and restart. Remove
the setting to enable automatic selection again.

The loading loop pass covers memory-input ANDN, selected vector
loads, lane shuffles, widening operations and checked pairs of short
instructions. It also checks the actual length of an already decoded
instruction near a page boundary. For example, a six-byte instruction
with eight bytes left on the page needs only that page. Count markers
still require room for the original operation. Set `JAXE_LEGACY_LOOPS=0`
and restart to compare with the previous worker and page checks.

The intro pass uses the existing fused arithmetic helpers in additional
checked leaf routines. It also handles signed comparisons, short vector
pairs and register permutations across both halves of a 256-bit vector.
Translated instructions avoid a fault and its page checks. Remaining
faults still validate the current mapping. Set `JAXE_LEGACY_INTRO=0`
and restart to disable this pass. Disabling the loop pass also disables it.

On AVX-only hosts the next pass also checks small routines without
Windows unwind entries. It starts at a direct call target verified from
an existing function and checks the instruction boundaries, return and
mapped bytes. Other entry points keep the fallback. The translation
log counts these checked routines as `direct_leaves` and installed
register conversions as `half_registers`. A CPU with F16C keeps its
native half conversions.

This pass also covers double-precision register FMA, additional vector
shifts, permutations, widening and some byte-swapped reads. Set
`JAXE_LEGACY_SIMD=0` and restart to disable the extra translations.
Disabling the intro pass also disables them. The shared arithmetic
fixes for half underflow and signed zero still apply.

On CPUs missing F16C, the operand pass also handles half conversions
that read or write memory. Each conversion reads or writes exactly 8
or 16 bytes. The log reports queued memory conversions as `half_memory`
and failed installations in `skipped`. The latter only counts attempted
installs. Other sites may still take the fallback. The pass also handles
selected integer vector operations, byte-swapped memory accesses, an
indexed audio mix and pairs with verified instruction boundaries.
Set `JAXE_LEGACY_OPERANDS=0` and restart to disable this pass.
Disabling the SIMD pass also disables it.

The scene pass translates short register operations in the main image.
It can combine a signed comparison and a saturating pack in one call
when both instructions are verified and the second has no separate
entry. Selected bit counts and vector operations have checked neighbors.
Other replacements keep the same instruction length, including 32-bit
lane interleaves and 128-bit masked loads and stores. The log reports
queued pairs as `scene_pairs` and installed interleaves as `unpacks`.
The fallback still checks current page permissions on each exception.
Set `JAXE_LEGACY_SCENE=0` and restart to disable this pass.
Disabling the operand pass also disables it.

The gameplay pass covers additional short comparisons and packs in
sound and gameplay routines, signed vector conversions, blends, shifts
with separate counts per lane, and selected memory operands. Only
verified code ranges are eligible. A branch into the second instruction
prevents pairing. Long shift sequences use the loader's variable-size
code buffer. The log reports whether this pass is enabled as
`play_translation`. Check the installed counts and `skipped` separately.
Set `JAXE_LEGACY_PLAY=0` and restart to keep the earlier scene pass
without these additions. Disabling the scene pass disables both.

The next pass recognizes repeated signed packs followed by a second
pack or an upper-lane extract, including on sound threads. It also
handles selected shifts, permutations and byte-swapped reads. It runs
before the first game thread starts. Check `stream_translation` in the
loader log. Set `JAXE_LEGACY_STREAM=0` and restart to disable this pass
while retaining the gameplay pass. Disabling the gameplay pass also
disables this pass.

On the same approved image, the loader also handles short register
operations with a verified neighbor and selected blocks outside the x64
unwind table. It checks the original instruction boundaries and prepared
bytes before installation. Ambiguous branch targets stay on the fallback.
Check `block_translation` and `block_pairs` alongside the installed count
and `skipped`. Set `JAXE_LEGACY_BLOCKS=0` and restart to disable these
additions and the single-precision path below. Disabling the stream
pass also disables them.

On the same legacy path, the playback pass covers additional leaf code,
short mask comparisons on sound threads, stack-source BLSR and bit scans.
It runs before execution and retains exception handling for unverified
instructions. Check `playback_translation` in the loader log. Set
`JAXE_LEGACY_PLAYBACK=0` and restart to disable this pass and its dependent gap scan.

On the approved main image, a cached index of verified executable regions
between Windows runtime functions lets the loader follow branches beyond
early returns. Each replacement needs an independent decode, a matching
instruction boundary from the image walk and unchanged live bytes. This
pass only replaces single instructions of at least five bytes. The loading
log gives the installed count in `gap_sites`. Set `JAXE_LEGACY_GAPS=0`
and restart to skip this pass alone. No writable cache or saved machine
addresses are required. The wide FMA helper now retries only the affected
lanes on a mixed vector, masking them before conversion.

On AVX hosts missing FMA, `wide_fma` uses double precision for the exact
product and corrects midpoint rounding before converting back to single
precision. Packed operations process four lanes together. Set
`JAXE_LEGACY_WIDE_FMA=0` and restart to use the shared software arithmetic for translated operations.

The loader shares AVX1 code between single-precision operations with the
same operand order, registers, width and signs. Normal cases save three
temporary vector registers for scalar and 128-bit inputs, or four for
256-bit inputs. Tiny nonzero results, NaNs and rounding midpoint cases
return to the full-state helper before the destination is written.
The original memory load still runs once. Set `JAXE_LEGACY_DIRECT_FMA=0`
and restart to keep wide arithmetic but disable these direct routines.

Check `direct_fma_entries` in the translation summary alongside `skipped`.
It counts generated routines across the register and memory tables.
During observation, `wide_fma_delta` counts single-precision calls to the
full-state helper, excluding direct completions and exception handlers.
Each thread reports complete batches of 4,096 calls. Pending calls may
appear in a later interval or go unreported when a thread exits. A low
count with direct routines enabled is expected. Neither count measures time.

For legacy AVX with Series S, explicit 1920x1080 output and the host
upscaler switched off, Jaxe keeps the temporal mode used at other
resolutions. This leaves the stock UI pool intact. The change requires
a recognized image and selector. Ultrawide output has its own path.
Set `JAXE_LEGACY_TEMPORAL=0` and restart to restore the stock choice.

Loading intervals report the part of `code_check_delta_ms` spent on
checks that required a full region query as `region_check_delta_ms`.
The timers sum elapsed time across threads. They can exceed the window
length. Site samples record the last completed handler at each poll.
Separately, `thread_sites` lists the most frequently sampled Windows
thread ID and instruction pairs, up to 32 instead of eight when the new
pass is enabled. At most one completed handler per poll
contributes a pair. Match IDs to sound thread messages in the same run.
Neither sample list measures the fraction of all exceptions at each site.

For a fault in resident code, Jaxe asks Windows for the current image
allocation and the protection of the instruction page. It uses a full
region query for possible page crossings and when the page checks are
unavailable. For a small read within one resident data page it checks
that page's current permissions before asking Windows to copy the data.
Writes retain full region checks. The loader never reuses permissions
from an earlier fault.
Set `JAXE_LEGACY_PAGE_QUERY=0` and restart to force full region queries
for comparison. Remove it to restore automatic selection.

### If the window never opens

Check the last legacy startup line for thread setup, DLL attachment,
TLS callbacks or entry. On an AVX-only launch Jaxe also checks for a
first present after roughly 4, 10, 20, 30, 35, 40, 60, 90 and 120 seconds
on the title thread.
If the process is still waiting, each report includes a title thread
stack, the last fallback site and cumulative BMI, vector/scalar and
declined fallback counts. `code_page_checks` and `code_region_checks`
show which validation path ran. `code_check_ms` is the part of handler
time spent querying instruction mappings. If a frame appears during
observation, Jaxe logs these counters even on a quick launch. Handler
time sums work across threads and can exceed elapsed time.
The observer polls the latest fault about every 50 ms while checks are
advancing. `frequent_sites` shows up to five addresses and their sample
counts since the previous report. These are estimates of activity. Use
the cumulative counters for totals. The stack is omitted under a
debugger. Set `JAXE_STALL_S=0` to disable these timed checks.

If it stays stuck, wait for the 120-second sample before stopping it and
use Save Logs. Review the report before sharing. An unchanged site alone cannot
tell a busy loop from repeated calls to the same instruction.

### If the window opens but stays black

After detecting the first present, Jaxe logs `legacy loading` every ten
seconds for up to ten minutes, including intervals with no new frames.
Disabling the operand pass restores the five-minute sampling window.
Check `new_presents`, `bmi_delta`, `vector_scalar_delta`, `declined_delta`
and `frequent_sites` together. Handler and code check times sum work across
threads within each interval. This phase reads counters without suspending
workers. Note when the first visible picture appeared or how long the
window stayed black, then use Save Logs.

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
and exercises Windows exception delivery and a prepared test image. It also checks the BMI replacements against
native arithmetic flags, register aliases and full-width results.
Vector checks cover both halves, overlapping registers, all four- and
eight-lane store masks and inactive lanes across a page boundary.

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
