# Reuse retired GPU copy slots

Copy slot reuse is **on by default** for eligible buffers. To restore the
previous allocator, set `JAXE_COPY_SLAB_REUSE=0` in Extra and restart.
Remove the override or set it to `1` to re-enable reuse. This switch is
independent of `JAXE_OWNED_SLAB`, which uses a one-way allocator.

## Why this path exists

A single surviving buffer can keep a shared heap allocated. Jaxe already
limits this effect by using small heaps on AMD. The allocator reuses holes
for both GPU-owned and uploaded buffers. It adapts VODKA's
[producer-specific pools and zero fill](https://github.com/skuza-oss/vodka/commit/f6426ea6c25a5420dbd9cba92f634add49c36140)
and [retirement fix](https://github.com/skuza-oss/vodka/commit/41441a0175f6d197c8d0057469d8721ebd98084f).
The [original discussion](https://github.com/skuza-oss/vodka/pull/1441#issuecomment-7793090335)
credits adwen-007 and the clearing design discussed by Antoniazog493.

- Each producer has a separate pool. Reuse Jaxe's fullest fitting heap and
  merge adjacent holes. Copies up to 1 MiB are eligible.
  Start with 4 MiB heaps below a 10 GiB budget or when the budget is unknown,
  otherwise 8 MiB. Growth is limited to twice live bytes including the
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
  `tight_saved_kib` measures the removed padding in live buffers.
  `potential_tight_savings_kib` measures the remaining opportunity on
  ordinary slots. Neither includes heap tails or fragmentation.

## Small copies and the VRAM budget

**Tight placement is automatic on supported devices.** Set
`JAXE_COPY_TIGHT=0` and restart to keep reuse with the original 64 KiB
slots. `JAXE_COPY_SLAB_REUSE=0` disables both changes.

- Based on [SlickAmogus's VODKA #3758](https://github.com/skuza-oss/vodka/pull/3758)
  and the [Direct3D 12 tight alignment specification](https://microsoft.github.io/DirectX-Specs/d3d/D3D12TightPlacedResourceAlignment.html).
  Check tier 1 and every page width from 4 through 60 KiB on the device.
  If any size or alignment is incompatible, keep ordinary placement.
  Retry an individual failed placement on ordinary slots (`tight_retries`).
- Add 4 KiB of view space and round to 4 KiB only if this shrinks a slot.
  Separate heaps keep the larger resources aligned and reserve the last
  64 KiB of each page heap. Descriptors and memory counters use the
  actual resource width. The clear uses the same alignment as the slot.
- Root constant and shader resource views carry addresses. If the title
  gives no size or it exceeds the remaining host bytes, Jaxe copies the
  requested data to a zero-padded 64 KiB slot held by the command list.
  Lists return these read-only buffers to an 8 MiB spare pool only after
  completion. Each reuse clears any previously written tail. A cancelled
  recording retains the largest past write length. `padded_roots` counts
  binds and `root_misses` counts new scratch allocations.
- Following [VODKA's copy reservations](https://github.com/skuza-oss/vodka/blob/v0.7.7/crates/larp-gpu/src/cardmem.rs#L648-L714),
  reserve bytes before the driver call. Recheck holes before installing
  a new heap. A failed or redundant allocation returns its reservation.
  Texture growth and direct placements count only positive growth over
  the published copy capacity at the DXGI sample. This includes heaps
  still being created. Deferred releases retain their charge until drop.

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
Reuse held 257 MiB with ordinary placement and 37 MiB with tight
placement, including the zero buffer. These allocator totals
describe a deliberately fragmented workload.

For the additional hardware tests, run `page_neighbours_on_device` with
the OS runtime and with the launcher’s Agility SDK 621. Run
`padded_views_on_device` with the SDK on a supported adapter. Each test
needs a fresh process. The former verifies alternate live neighbours for
both producers, zero fill, guard accounting and trimming. The latter fills
padding with nonzero bytes and reads back both forms of guarded root view.
A plain Cargo test executable may use the OS runtime even when the game
loads the Agility SDK. To test the same runtime as the launcher, link
the test executable with the `D3D12SDKVersion` and `D3D12SDKPath` exports
from [agility.rs](../apps/jaxe/src/agility.rs) and put the matching
`D3D12` directory next to it.

## Original 64 KiB drive benchmark

Before tight placement was added, a release build with `bench` ran the built-in 4,698.6 m route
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

## Tight placement comparison

A second release build (`bench`, code commit `0979179`, executable SHA-256
prefix `120B15914020`) ran eight independent launches on the same RX 9070 XT,
using the 8 GB policy, 7,168 MiB budget and drive settings above. The first
six runs used a mirrored order. Two extra 92% runs followed. Earlier pilot
builds are excluded. Copy reuse and reservation accounting were active for
every run, so this isolates placement at 88% and then compares targets. It
does not measure the effect of reservation accounting by itself.

| Slots | Target | FPS | p99 ms | Worst ms | Mean copies MiB | Local VRAM MiB | Peak MiB | Over budget | Pressure 3–4 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 64 KiB | 88% | 47.21 | 33.81 | 45.6 | 666.6 | 6954 | 7246 | 8/76 | 76/76 |
| Tight | 88% | 44.95 | 40.45 | 56.3 | 346.0 | 6601 | 6769 | 0/77 | 73/77 |
| Tight | 96.875% | 46.33 | 33.45 | 56.9 | 347.1 | 6912 | 7203 | 8/76 | 57/76 |
| Tight | 96.875% | 46.39 | 32.74 | 65.2 | 349.4 | 6770 | 7223 | 1/77 | 55/77 |
| Tight | 88% | 48.72 | 33.94 | 467.5 | 346.6 | 6765 | 6975 | 0/76 | 76/76 |
| 64 KiB | 88% | 47.04 | 34.81 | 44.9 | 662.6 | 7018 | 7282 | 9/76 | 76/76 |
| Tight | 92% | 45.74 | 34.49 | 50.4 | 345.6 | 6813 | 7077 | 0/77 | 71/77 |
| Tight | 92% | 45.75 | 35.98 | 54.7 | 345.4 | 6699 | 6963 | 0/76 | 71/76 |

Copies here are the mean of the pool snapshots **during** each lap, including
heap guards and unused capacity. The original table above used the peak for
the entire launch. Local VRAM, budget and pressure use complete one-second
windows. Each mode's summary gives its two laps equal weight.

- At 88%, tight placement reduced mean copy memory from 664.6 to 346.3 MiB
  and local VRAM from 6,986 to 6,683 MiB. Over-budget samples fell from
  17/152 to 0/153. Jaxe still reported pressure level 3 or 4 in 149/153
  tight samples. Its 88% target was 6,308 MiB.
- Average FPS changed from 47.1 to 46.8. Mean lap p99 worsened from
  34.3 to 37.2 ms. The faster tight lap included a 468 ms hitch and
  averaged fewer draws (5,852 vs 6,499–6,574 for the controls). There
  were also stalls before the lap. The cause remains unclear. These runs
  show memory savings without a demonstrated frame-time improvement.
- The 96.875% comparison grew streamed texture heap capacity by about
  187 MiB on average versus tight placement at 88%. It crossed the
  simulated budget in 9/153 samples. At 92% the two additional laps averaged
  45.7 FPS, with 0/153 samples over budget.
- Across the two tight 88% launches, 477,793 guarded root binds needed
  1,055 scratch allocations through the last copy snapshots (99.78% reuse).
- All eight laps completed with no device loss, placement fallback,
  tight retry or clear retry in telemetry. No manual image comparison,
  long-session test or physical 8 GB test has been done.

For ordinary slots set `JAXE_COPY_TIGHT=0`. For the other runs leave it
unset. Leave the automatic 88% target alone for the default comparison.
For 92% set `JAXE_VRAM_TARGET_PCT=92`. To reproduce the 31/32 experiment
use `JAXE_BENCH_VRAM_31_32=1` in a `bench` build with `JAXE_TEST_VRAM_GB=8`,
`--card-budget 7168` and at least 10 GiB of reported system budget. Check
the effective target in the memory log (6,944 MiB). The startup profile
still prints the 8 GB tier's 88%. Normal builds retain the existing targets.
