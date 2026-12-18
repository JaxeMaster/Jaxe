# Reuse retired GPU copy slots

Copy slot reuse is **on by default** for eligible buffers. To restore the
previous allocator, set `JAXE_COPY_SLAB_REUSE=0` in Extra and restart.
Remove the override or set it to `1` to re-enable reuse. This switch is
independent of `JAXE_OWNED_SLAB`, which uses a one-way allocator.

## Why this path exists

A single surviving buffer can keep a shared heap allocated. Jaxe already
limits this effect by using small heaps on AMD. The experiment reuses holes
for both GPU-owned and uploaded buffers. It adapts VODKA's
[producer-specific pools and zero fill](https://github.com/skuza-oss/vodka/commit/f6426ea6c25a5420dbd9cba92f634add49c36140)
and [retirement fix](https://github.com/skuza-oss/vodka/commit/41441a0175f6d197c8d0057469d8721ebd98084f).
The [original discussion](https://github.com/skuza-oss/vodka/pull/1441#issuecomment-7793090335)
credits adwen-007 and the clearing design discussed by Antoniazog493.

- Each producer has a separate pool. Reuse Jaxe's fullest fitting heap and
  merge adjacent holes. Keep 64 KiB alignment for copies up to 1 MiB.
  Start with 4 MiB heaps below a 10 GiB budget or when the budget is unknown,
  otherwise 8 MiB. Growth has a soft cap of twice live bytes including the
  request plus 64 MiB. Reuse existing holes even under memory pressure.
- Preserve the alias pool and direct mapped uploads. On failure, continue
  through the old allocation paths.
- At final COM release, retire the slot behind outstanding submissions.
  A subsequent submission copies zeroes over the full range including
  padding. Only after that submission retires can either queue reuse the
  range. Failed or canceled clears go back on the queue. Clearing before
  reuse costs a 1 MiB zero buffer and can clear ranges never used again.
- Set `JAXE_VRAM_TRACE=1` and look for `copy slabs`. Compare
  `copies_with_free_kib` with the baseline's title memory copies, as it
  includes the new pools' unused capacity. `reserved_kib` includes retired
  slots still waiting for a clear. Watch `clear_retries` and `fallback`.
  `potential_tight_savings_kib` estimates removable live padding from
  [VODKA #3758](https://github.com/skuza-oss/vodka/pull/3758). It ignores
  fragmentation and heap tails. Address-only root bindings need a view
  bounds review before reducing alignment.

## GPU tests

Run each hardware case in a fresh process with [Windows Graphics Tools](https://learn.microsoft.com/en-us/windows/ai/directml/dml-debug-layer).
The tests require a debug message callback when `JAXE_D3D12_DEBUG` is set
and fail on device loss or Direct3D errors.

```powershell
$env:JAXE_D3D12_DEBUG = '1'
$env:JAXE_D3D12_GBV = '1'
Remove-Item -LiteralPath Env:JAXE_COPY_SLAB_REUSE -ErrorAction SilentlyContinue
cargo test --locked -p jaxe-gpu --lib heaps::copies::tests::cleared_slots_on_device -- --ignored --exact --nocapture
$env:JAXE_PACK_COPIES = '1'
foreach ($mode in 'default','0','1') {
    if ($mode -eq 'default') {
        Remove-Item -LiteralPath Env:JAXE_COPY_SLAB_REUSE -ErrorAction SilentlyContinue
    } else {
        $env:JAXE_COPY_SLAB_REUSE = $mode
    }
    cargo test --locked -p jaxe-gpu --lib heaps::copies::tests::fragmented_copies_on_device -- --ignored --exact --nocapture
}
Remove-Item -LiteralPath Env:JAXE_COPY_SLAB_REUSE
```

The readback test holds a second reference, cancels and retries a clear,
checks zeroes across a split slot, checks the neighbour and verifies
coalescing for both producers. The fragmentation test keeps one of every
four buffers alive and replaces the rest in batches. With 4,096 live 4 KiB
copies on an RX 9070 XT, the existing path grew from 256 to 448 MiB.
Reuse held 257 MiB including the zero buffer. These allocator totals
describe a deliberately fragmented workload.

## Drive benchmark

A release build with the `bench` feature ran the built-in 4,698.6 m route
on a Radeon RX 9070 XT (16 GB, driver 26.12.1). Each run started a fresh
process with a fresh copy of the bundled benchmark save and the same shader
cache. A separate warm-up lap was excluded. Each policy used the same
off/on/on/off order. Each policy includes two independent launches per mode.

Use Series S, windowed 1920×1080, FSR 4.1.2 Quality (1280×720 internal),
uncapped, motion blur off, no frame generation, no mods, and the same
shader replacements. Disable the D3D12 debug layer and GPU validation
for timing. Set these switches for the benchmark.

```text
JAXE_DRIVE_BENCH=1
JAXE_DRIVE_LAPS=1
JAXE_DRIVE_SPEED=60
JAXE_DRIVE_SETTLE=12
JAXE_DRIVE_GOD=1
JAXE_PERF_LOG=1
JAXE_VRAM_TRACE=1
JAXE_OBJECT_DIRECT=0
JAXE_MEMORY_AUTO=1
JAXE_STREAM_KEEP_TOTAL=1
JAXE_PIPELINE_SMOOTH=1
JAXE_FEED_DIRECT=1
JAXE_SUBMIT_AHEAD=1
JAXE_SEND_AS_PREPARED=1
JAXE_FOLD_SENDS=1
JAXE_ASYNC_COMPUTE=0
JAXE_SUBRENDER_WORKERS=5
JAXE_DSTORAGE_WORKERS=8
JAXE_JOIN_WAKE=1
JAXE_TITLE_PRIO_CLAMP=1
JAXE_SHADER_OPT=16716031
```

For the 8 GB policy, add `JAXE_TEST_VRAM_GB=8` and `--card-budget 7168`.
This sets memory management thresholds. Windows could still use all 16 GB.
For the normal policy, omit both overrides. The test binary reported
a 15,419 MiB DXGI budget with the overrides removed.

Count only complete one-second windows inside the lap timestamps from
`tp-log.txt`. FPS is the number of present intervals divided by their summed
duration. p99 uses the individual `present_us` values from those windows.
Local VRAM is the mean of DXGI usage samples. Over counts samples above
the policy budget. Copy peak uses the roughly ten-second pool log over
the run and includes free capacity in reusable heaps. All memory is in MiB.

| Policy | Reuse | FPS | p99 ms | >50 ms | Local VRAM | Peak VRAM | Over | Copy peak |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| 8 GB | Off | 44.89 | 39.31 | 15 | 6932 | 7204 | 4/77 | 705 |
| 8 GB | On | 46.78 | 35.06 | 0 | 6996 | 7235 | 16/76 | 679 |
| 8 GB | On | 47.39 | 34.21 | 4 | 7008 | 7176 | 10/76 | 679 |
| 8 GB | Off | 47.34 | 32.9 | 1 | 7051 | 7318 | 18/76 | 706 |
| 16 GB | Off | 46.89 | 33.83 | 0 | 7432 | 7597 | 0/77 | 701 |
| 16 GB | On | 46.72 | 33.68 | 0 | 7428 | 7690 | 0/76 | 687 |
| 16 GB | On | 46.38 | 33.79 | 0 | 7428 | 7570 | 0/77 | 687 |
| 16 GB | Off | 46.26 | 32.99 | 0 | 7450 | 7590 | 0/77 | 700 |

The mean sampled copy-pool peak fell by 26.5 MiB on the 8 GB policy and
13.5 MiB on the 16 GB policy. The 8 GB controls varied by 2.45 FPS,
more than the 0.97 FPS difference between modes. The 8 GB policy exceeded
its software budget in 22 of 153 control samples and 26 of 152 reuse
samples. Normal-policy FPS was essentially unchanged.

All eight scored laps finished without a respawn or device removal.
The four reuse runs reported no placement fallback or clear retry.
Tests on physical 8 GB hardware, longer runs and visual comparisons
remain outstanding. For a comparison, repeat the same route with the
default and with `JAXE_COPY_SLAB_REUSE=0` in a fresh process.
