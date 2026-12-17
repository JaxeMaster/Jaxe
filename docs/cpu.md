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
