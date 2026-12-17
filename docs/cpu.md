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

The launcher leaves storage sizing to Jaxe through 12 logical processors. A 4C/8T machine
gets two workers and a 6C/12T machine gets three. This leaves CPU time for rendering and
shader compilation, with a possible cost to streaming throughput. Above 12 logical processors
the launcher continues to request eight workers. Direct launches above 12 keep the previous
RAM-based limit. Explicit worker counts take precedence.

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
