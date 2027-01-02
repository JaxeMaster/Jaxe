# RADV on Windows (experimental)

## Choose a driver

The standard Windows ZIP includes RADV. **DX12 (Default)** still uses your installed driver.
On an AMD GPU, select **Graphics → Picture → Graphics driver → RADV (Experimental)** and press
**Play** or **Compile**. No separate download, system driver installation or engine change is needed.

- Jaxe runs D3D12 through vkd3d-proton and Mesa RADV over the installed AMD kernel driver.
  It automatically uses the newest standard engine and shaders, even with an RX 6000 preference.
- Allow the first launch to prepare pipelines. Open **F1** and check **GPU Driver** below **GPU Profile**.
  Jaxe shares shader lists and keeps pipeline blobs separate. Driver changes can invalidate those blobs.
- To switch back, choose **DX12 (Default)** and relaunch. Your previous engine preference still applies.
  Keep the driver DLLs in `bin\radv`. Moving them up to `bin` can override DX12.

Overlays and plugins that use D3D11 need the matching DXVK D3D11 and DXGI libraries in the RADV folder.
Keep the pair together when updating an older installation.

Performance and memory use vary. Bin-local mod and upscaler proxies may not work in the isolated
folder. Anti-Lag 2 can disable itself during loading. See [#827](https://github.com/JaxeMaster/Jaxe/issues/827).

## Stage a standard Windows release

The [local runtime](../../release/radv) contains the patched Mesa driver, zlib, two Jaxe shims
and notices. The x64 build uses Clang 19.1.5 and Meson 1.10.1 with the patches below. Prepare a
separate INPUTS folder with five files. This is a maintainer step only.

1. Extract `x64/d3d12.dll` and `x64/d3d12core.dll` from the [vkd3d-proton 3.2 release](https://github.com/HansKristian-Work/vkd3d-proton/releases/tag/v3.2)
   and both `x64/dxgi.dll` and `x64/d3d11.dll` from [DXVK 3.2.1](https://github.com/doitsujin/dxvk/releases/tag/v3.2.1) directly into INPUTS.
2. Run `python -B tools/radv-windows/prepare_sources.py INPUTS` to download the matching source
   archives from GitHub and assemble the pinned `radv-sources.zip`. You can also reuse the four
   DLLs and source ZIP from a matching Jaxe release.

Start with a clean staging directory containing `bin\jaxe.exe` and the standard Agility SDK.
From the repository root run `python -B tools/stage_radv.py INPUTS STAGE` before zipping the contents
of STAGE. The tool reads only the pinned files in [package.json](package.json) from the repository and INPUTS.
It writes the eight DLLs and a generated SHA-256 manifest under `bin/radv`, the notices under
`licenses/radv` and `radv-sources.zip` beside STAGE. A conflicting file stops staging. Use a fresh
directory for changed inputs. Never stage from an active install.

Keep `radv-sources.zip` beside the playable ZIP for `tools/check_release_zip.py` on both Windows and Linux.
Publish both on the same release page and include both in the checksum list. The source archive
contains the unmodified vkd3d-proton 3.2 source and recursive submodules with extraction and build
instructions. Players only need the playable ZIP.

For a new driver build follow the instructions below.
Verify the upstream downloads and local build, refresh notices and corresponding source, and review
the pins together. The release checker uses the repository pins independently of the in-package manifest.
The launcher stages the engine and SDK on demand. Leave those runtime copies out of the driver pack.

## State

### Windows 11, driver `32.0.32012.4004` (original `feat/radv-windows` measurement by MrEikka)

The built-in benchmark, RX 9070 XT, Ryzen 7 9800X3D, 1920x1080 native, ray tracing on, uncapped, same build, save and
settings, run in the order RADV, AMD, AMD, RADV:

| Driver | Average | 1% low | 5% low |
|---|---|---|---|
| RADV | 58.8 / 59.0 | 47.6 / 47.2 | 49.5 / 48.7 |
| AMD 32.0.32012.4004 | 56.5 / 57.0 | 46.6 / 47.4 | 47.6 / 48.7 |

The averages are about 4% apart; the 1% lows are the same within the noise. RADV used about 0.5 GB more video memory.
FSR reported 4.1.1 on RADV and 4.1.2 on AMD's driver, so that pass is not identical.

No device loss in these laps or in the structure-build stress test. The picture was checked by the benchmark's camera
check only, not compared side by side. Longer play and other cards are not tested.

### Windows 10 `19045`, driver `32.0.32031.5009` (`4bf8bfc` vs `511d73f`, matched FSR `3.1.6`)

Built-in benchmark, RX 9070 XT, 1920x1080 native (`JAXE_UPSCALER=fsr`, `JAXE_UPSCALER_SCALE=1.0`,
`JAXE_FSR_VERSION=3.1` so both arms ran identical `3.1.6`), ray tracing on, uncapped (`JAXE_FRAME_RATE=0`,
`JAXE_VSYNC=0`, `JAXE_LOADING_FPS=0`, `JAXE_PAUSE_FPS=0`, `JAXE_BACKGROUND_FPS=0`, `interval=1ms` and zero VSync waits
verified on all 24 laps below), `JAXE_NO_MODS=1`, `JAXE_CPU_BALANCED=0`, clean save seed, isolated per-arm caches
seeded with `dstorage` only. Every lap completed with zero device loss and zero budget overruns (`over_budget_rows=0`):

| Experiment (`base` vs `head`) | Arm A | Arm B | Avg FPS med (A / B, block Δ) | p95 / p99 / p99.9 ms (A → B) | Med of lap max / worst stall ms (A / B) | `h50` / `h100` / `h500` total (A → B) | Med peak VRAM / max across laps MiB (A / B) | Strict / diag `compare.assess()` |
|---|---|---|---|---|---|---|---|---|
| Native check attempt 1 (`4bf8bfc` vs `511d73f`, both stock AMD) | `main` `4bf8bfc` (`5db5576a`) | `int` `511d73f` (`8be9ca2b`) | `42.05` / `42.13` (`+0.11 / +0.05`, `+0.20%`) | `32.23→32.06` / `39.48→39.54` / `50.51→49.06` | `80.0` (worst `102.5` `A2`) / `80.3` (worst `102.3` `B2`) | `44→36` / `1→1` / `0→0` | `8823.0` (max `8901` `A2`) / `8850.5` (max `8900` `B4`) | `INVALID` (`A2=2/0, A4=2/0`) / `REVIEW`, `failures: []` |
| Native check attempt 2 (`4bf8bfc` vs `511d73f`, both stock AMD) | `main` `4bf8bfc` (`5db5576a`) | `int` `511d73f` (`8be9ca2b`) | `42.02` / `42.18` (`+0.16 / +0.03`, `+0.38%`) | `32.25→32.01` / `39.09→39.17` / `49.51→49.52` | `88.6` (worst `1479.1` `A4`) / `66.3` (worst `82.6` `B3`) | `29→35` / `2→0` / `1→0` | `8853.5` (max `8890` `A4`) / `8891.5` (max `8917` `B3`) | `INVALID` (`B1=1/0`) / `REVIEW`, `failures: []` |
| Driver isolation (`511d73f` stock AMD vs staged RADV) | Stock AMD `32.0.32031.5009` | RADV `0001, 0003–0006` + `amdxc64` (`ac5dca2e`) | `42.26` / `50.39` (`+7.86 / +8.27`, `+19.24%`) | `32.03→24.68` (`-22.94%`) / `39.32→29.46` (`-25.07%`) / `49.80→41.41` (`-16.83%`) | `67.8` (worst `72.9` `A4`) / `66.4` (worst `137.7` `B3`) | `34→23` / `0→1` / `0→0` | `8834.5` (max `8863` `A3`) / `8905.5` (max `8950` `B3`) | `INVALID` (`A3=2/0, B3=1/0`) / `REVIEW`, `failures: []` |

All three 8-lap runs ran `A1 B1 B2 A2 A3 B3 B4 A4` with `pipelines_peak=0` on every lap and `min_vram_budget_mb` `15419`
on stock AMD / `14144–14836` on RADV. Minor open-world traffic shader misses (`1–2` misses with `pipelines_making=0`)
appeared on `A2`/`A4` (attempt 1), `B1` (attempt 2), and `A3`/`B3` (driver isolation); unmodified `compare.py` marks any
lap with `shader_misses > 0` as `INVALID`. Across the 16 native stock-AMD laps, the `511d73f` integrated branch matches
`4bf8bfc` (`+0.20%` and `+0.38%` median FPS, `p95` `-0.53%` and `-0.73%`), while isolating staged RADV on the identical
`511d73f` binary (`8be9ca2ba43509b1a4c9723fa1f9d7c67c423e5582d964314edb125009608613`) delivers `+19.24%` median FPS
(`+7.86 / +8.27` across blocks), `-22.94%` `p95`, `-25.07%` `p99`, `-16.83%` `p99.9`, and `+71.0 MiB` median peak VRAM
(`+51.0 / +90.0` across blocks; worst single stall `137.7 ms` on `B3`, which also had `1` stray miss).

### FSR `4.1.2`, cold-preload traces, moving RT visuals, and DLL-removal check (`32.0.32031.5009`)

- **FSR `4.1.2` WMMA handshake (`f2c32af`):** `tools/radv-windows/amdxc64.c` answers `IAmdExtD3DFactory`
  (`014937ec-9288-446f-a9ac-d75a8e3a984f`), WMMA ops (`f714e11a-...`, `16x16x16` FP8 to FP32), and shader intrinsics
  (`ba019d53-...`), gated on live `ID3D12DeviceExt3::SupportsAGSExtension(D3D12_AGS_EXTENSION_WMMA_FP8 = 100)` from
  vkd3d-proton 3.2. On driver `32.0.32031.5009`, staged RADV enumerates `upscaler versions 4.1.2, 3.1.6, 2.3.4; frame
  generation versions 3.1.6` and creates live contexts with `headers="4.1.1" runs="4.1.2"` both with
  `JAXE_FSR_VERSION=4.1` (`world_reached` `45 s`, `7047` draws/frame) and with `JAXE_FSR_VERSION` unset (`37 s`,
  `7012` draws/frame), zero device loss.
- **Empty-vs-warm cold-preload traces (fixed FSR request):**
  - `1920x1080`, fixed `JAXE_FSR_VERSION=3.1` (`3.1.6`, `f2c32af`): brand-new empty cache `C1-clean` completed startup
    prep (`60621` jobs, `loaded_with_blob=2`), drained render-phase preload (`queued_at_its_start=22842 ms=373093
    still_queued=0`), reached the world at `638 s` (`6856` draws/frame), and finished the lap (`11067` frames,
    `mismatches=0`, `min_vram_budget_mb=14873`). Warm rerun `C2` (`81932` jobs, `loaded_with_blob=2248`,
    `queued_at_its_start=0 ms=0 still_queued=0`) reached the world at `40 s` (`6892` draws/frame, `11329` frames,
    `mismatches=0`, `min_vram_budget_mb=14555`).
  - `2560x1440`, fixed `JAXE_FSR_VERSION=4.1` (`4.1.2`, `511d73f`): brand-new empty cache `C3-clean` (`60621` jobs,
    `loaded_with_blob=3`) drained preload (`queued_at_its_start=22842 ms=377941 still_queued=0`), reached the world at
    `640 s` (`6831` draws/frame), and finished the lap (`9258` frames, `mismatches=0`, `min_vram_budget_mb=14871`). Warm
    rerun `C4` (`81931` jobs, `loaded_with_blob=2236`, `queued_at_its_start=0 ms=0 still_queued=0`) reached the world at
    `44 s` (`6943` draws/frame, `9815` frames, `mismatches=0`, `min_vram_budget_mb=14848`).
  - Neither resolution reproduced a black-screen stall once preload drained; the earlier `2026-12-23` stall ended with
    `pipelines_making` still non-zero before `wait_until_all_made()` finished.
- **Moving RT side-by-side visuals (`1920x1080`, `t=15, 40, 70 s`):** inspected full-frame captures for stock AMD
  (`A`, repeat `A_ctrl`, FSR `3.1.6`) and staged RADV (`B_fsr31`, FSR `3.1.6`; `B_fsr41`, FSR `4.1.2`) across an overpass
  intersection, street market/crosswalk, and waterfront tennis court with palm fronds and bay reflections. All 12 frames
  show intact geometry, lighting, RT reflections/shadows, signage, foliage alpha, and sky gradients with zero black
  frames, corruption, or banding (note: desktop-window capture offsets and `~1–2 s` moving-camera/traffic drift yield
  high pixel MAE even for the `A vs A_ctrl` stock-AMD control).
- **DLL-removal native recovery:** removing the 7 staged RADV DLLs from a copy of the staged folder (leaving `jaxe.exe`
  and `D3D12\D3D12Core.dll`, with `JAXE_FSR_VERSION` and `JAXE_RT_WHOLE` unset) logged zero `vkd3d-proton:` lines
  (`on_vkd3d=false`), `reserved buffers` (`rt_whole=false`), stock `AMD Radeon RX 9070 XT` (`vram_mb=16191`),
  `headers="4.1.1" runs="4.1.2"`, `interval=1ms`, `world_reached` `40 s` (`6918` draws/frame), zero device loss.

### Earlier Windows 10 `19045`, driver `32.0.32031.5009` measurements (`6ffc043e` & `f66ddb4b`, matched FSR `3.1.6`)

| Experiment (Base SHA) | Order | Arm A | Arm B | Avg FPS (A / B) | p95 / p99 ms (A → B) | `h50` / `h100` total (A → B) | VRAM peak (A / B) |
|---|---|---|---|---|---|---|---|
| Stock AMD vs RADV base (`6ffc043e`) | `A1 B1 B2 A2`, `A3 B3 B4 A4` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `40.31` / `49.45` (+22.7%, blocks `+8.38 / +9.30`) | `33.53 → 25.16` / `43.42 → 33.41` | `101 → 51` / `7 → 5` | `9001` / `9041 MiB` (`+40`) |
| Stock AMD vs RADV base (`f66ddb4b`, idle) | `A1 B1 B2 A2`, `A3 B3 B4 A4` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `38.26` / `47.31` (+23.7%, blocks `+8.64 / +9.36`) | `35.59 → 27.47` / `42.89 → 35.62` | `95 → 24` / `5 → 0` | `8620` / `8918 MiB` (`+299`) |
| Stock AMD vs RADV base (`f66ddb4b`, loaded) | `A1 B1 B2 A2` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `35.10` / `43.63` (+24.3%, block `+8.53`) | `39.63 → 30.86` / `53.45 → 43.46` | `237 → 107` / `2 → 3` | `8586` / `8938 MiB` (`+352`) |
| `radv_gfx12_hiz_wa=partial` (`f66ddb4b`) | `A1 B1 B2 A2` | RADV default (`full`) | RADV `partial` | `47.75` / `48.14` (+0.8%, block `+0.39`) | `27.19 → 25.98` / `35.65 → 32.56` | `9 → 3` / `0 → 0` | `8881` / `9054 MiB` (`+174`) |
| `JAXE_RT_WHOLE` (`f66ddb4b`) | `A1 B1 B2 A2` | `JAXE_RT_WHOLE=1` | `JAXE_RT_WHOLE=0` | `47.72` / `46.89` (-1.7%, block `-0.83`) | `26.65 → 27.73` / `34.12 → 36.38` | `11 → 11` / `0 → 0` | `8942` / `8531 MiB` (`-411`) |

In the earlier `6ffc043e` 2×ABBA run, stray traffic misses occurred on three laps (`B1`: `misses=1`, `A3`: `misses=1`,
`B3`: `ppeak=1`). In the earlier `f66ddb4b` runs, `A2` saw `ppeak=1` (idle AMD vs RADV and `radv_gfx12_hiz_wa=partial`),
and the loaded run had `1–3` misses per lap; `JAXE_RT_WHOLE` passed unmodified `compare.py` strictly (`REVIEW`,
`misses=0, ppeak=0`).

A separate 2×ABBA test (on `f66ddb4b`) of a subset of OS-independent ACO/NIR patches extracted from the `linux` branch
(capping SMEM vectorization at 256 bits and moving uniform float ops from SALU to VALU without the conflicted
register-allocation and spill patches, plus 5 upstream precision/post-RA fixes) **regressed** and was **not** included:
median FPS `47.95 → 47.05` (`-1.9%`), `p95` `26.42 → 28.10 ms` (`+6.4%`), `p99` `34.11 → 38.47 ms` (`+12.8%`, FAIL),
`p99.9` `45.24 → 48.06 ms` (`+6.2%`), `h50` `20 → 38`, `h100` `0 → 4`, median of lap maxima `76.4 → 160.4 ms`. Only
revisit those compiler patches if the full register-allocation/spill series rebases cleanly or on native Vulkan
(`jaxe-vk`). Note also that a completely cold pipeline cache under RADV can exceed the drive benchmark's 600 s pre-world
startup cap on the first launch (`638–640 s` observed above at `1080p`/`1440p`); set `JAXE_DRIVE_BOOT=1200` for cold
first runs.

Zero device loss and zero swapchain creation failures across all completed laps. Longer play and other cards are not
tested.

## Build

1. Get Mesa's WDDM2 branch, merge request [!47299](https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/47299),
   at commit `953152b99d9b011d6d944a3e26c51d6faa565ca0`.
2. In that tree: `git apply` patches 0001 and 0003 to 0006, all needed (`0006` is required on Windows 10 `19045` /
   driver `32.0.32031.5009` to avoid `D3DKMTLock2` `0xC000000D`). `0002-hang-diagnostics.patch` is only for looking into
   a hang.
3. From an x64 Native Tools prompt: `build.cmd <mesa source> <output folder>`. The tools it needs are listed in it.
   Without flex and bison Meson leaves the driver out and says nothing. On Khronos `glslang 16.7.0`, rename or copy
   `glslang.exe` to `glslangValidator.exe` if the build expects the old binary name.
4. Add `d3d12.dll` and `d3d12core.dll` of [vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton) 3.2 (x64)
   and both `dxgi.dll` and `d3d11.dll` of [DXVK](https://github.com/doitsujin/dxvk) 3.2.1 (x64) to the output folder.
5. For a local build place the eight DLLs in `bin\radv` and refresh any existing `sha256.json`. Keep the release Agility SDK in
   `bin\D3D12`. The launcher places a copy of `D3D12Core.dll` in `bin\radv\D3D12` for presentation.

For FSR 4 the launcher looks for a signed `amdxcffx64.dll` in the selected AMD adapter's Windows
DriverStore folder. An explicit `RADV_FSR4_DLL` path takes precedence. Without it FSR 3.1 runs. With the `IAmdExtD3DFactory` WMMA handshake
added in `amdxc64.c` (`f2c32af`), driver `32.0.32031.5009` + FidelityFX SDK `2.4.0` runs FSR `4.1.2` natively on Windows
RADV (verified both with `JAXE_FSR_VERSION=4.1` and unset). Pass `JAXE_FSR_VERSION=3.1` when comparing stock AMD and
RADV so both arms run identical `3.1.6` if needed.

## What is in here

- `vulkan-1.c`: stands in for the Vulkan loader and opens the `vulkan_radeon.dll` beside it. The real loader ignores
  `VK_DRIVER_FILES` in elevated processes.
- `amdxc64.c`: hands FSR 4 requests to the library AMD's driver ships, and answers `IAmdExtD3DFactory`
  (`014937ec-9288-446f-a9ac-d75a8e3a984f`), WMMA ops (`f714e11a-...`), and shader intrinsics (`ba019d53-...`) gated on
  vkd3d-proton's `ID3D12DeviceExt3::SupportsAGSExtension(D3D12_AGS_EXTENSION_WMMA_FP8 = 100)` so FSR `4.1.2` runs on
  RADV Windows (`32.0.32031.5009`).
- `0001-ray-query-node-address.patch`: on GFX11 and later the top bits of a node pointer hold the ray flags. On Linux
  the driver overwrites them with the address's own high bits. Windows addresses lie in the lower half, so the flags
  stayed in the address, and any ray query with flags hung the card.
- `0002-hang-diagnostics.patch`: says why the device was lost. `RADV_CRUMBS=1` also prints the last dispatches each
  queue reached, without slowing the card. `RADV_DEBUG=hang` with `RADV_HANG_DIR` writes a full trace, very slowly.
- `0003-loop-barrier-waits.patch`: the shader compiler dropped memory barriers in loops the first time it went over
  them, so the second pass lost the wait. Ray-tracing structure builds then read a tree that was not written yet, and
  the card hung.
- `0004-gfx12-memory-and-shared-images.patch`: GFX12 memory compression, the real chip revision (without it HiZ was
  off), and the layout of images shared with D3D12, which 0005 needs.
- `0005-dxgi-present.patch`: presents through DXGI. Before, each frame was copied by the CPU and drawn with GDI, and the
  card sat idle meanwhile. This took the benchmark from about 43 to 59 fps. The system's `dxgi.dll` and `d3d12.dll` are
  loaded by full path, or the driver would get the translation layers beside `jaxe.exe`. Requires `D3D12\D3D12Core.dll`
  beside `jaxe.exe`.
- `0006-wddm2-vram-lock2-gart-fallback.patch`: adds `ALLOC_HEAP_GART_USWC` as a fallback heap for CPU-visible VRAM
  allocations in `radv_wddm2_fill_alloc_heaps()` when `!(initial_domain & RADEON_DOMAIN_GTT)`. AMD's KMD on Windows 10
  `19045` / driver `32.0.32031.5009` rejects `D3DKMTLock2` with `STATUS_INVALID_PARAMETER` (`0xC000000D`) on resident
  `LOCAL`-only VRAM BOs; adding the fallback fixes startup while keeping 100% `LOCAL` VRAM residency (ReBAR).

## Engine side

- `on_vkd3d()` (`crates/jaxe-shader/src/emit/mod.rs:235`) tells vkd3d-proton from Microsoft's runtime by the loaded
  `d3d12.dll` (and `ntdll` `wine_get_version`), so translator defaults and workarounds for AMD's Windows driver stay off
  on RADV Windows while Wine/Proton and stock Windows behavior remain unchanged.
- `check_relay_completion()` (`crates/jaxe-gpu/src/host.rs`) checks `jaxe_shader::emit::on_vkd3d()` instead of
  `on_wine()`, because vkd3d-proton on Windows can likewise report ordinary fence values after device loss.
- Ray-tracing memory is made whole (`JAXE_RT_WHOLE`, on by default on RADV Windows only). `rt_whole_for()`
  (`crates/jaxe-gpu/src/sparse.rs:273`) intentionally allows `JAXE_RT_WHOLE=0` to turn whole buffers back off (unlike
  upstream's `is_some()` check, which treated any set value as on) so users on RADV Windows can opt into tiled memory
  to save VRAM. On driver `32.0.32031.5009` (1×ABBA, strict `compare.py` `REVIEW`), `JAXE_RT_WHOLE=0` saved `411 MiB`
  peak VRAM (`8942 → 8531 MiB`) at `-0.83 FPS` (`47.72 → 46.89`, `-1.7%`), `p95` `26.65 → 27.73 ms`, `p99`
  `34.12 → 36.38 ms`, with no hang or device loss.

## Where to help

- Other cards: only an RX 9070 XT was tested here. Patch 0004 only concerns RX 9000.
- Longer play, and comparing the picture side by side with AMD's driver.
- HiZ: the driver runs its full safe mode by default. On `32.0.32031.5009` (1×ABBA, `stage-radv-base`),
  `radv_gfx12_hiz_wa=partial` measured `47.75 → 48.14 FPS` (`+0.8%`, within the `0.42` baseline spread), `p95`
  `27.19 → 25.98 ms` (`-4.4%`), `p99` `35.65 → 32.56 ms` (`-8.7%`), `max` `71.3 → 51.8 ms`, `h50` `9 → 3`, and
  `+174 MiB` peak VRAM — worth a 2-block ABBA and side-by-side visual check before considering a default change.
