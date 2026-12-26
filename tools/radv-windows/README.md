# RADV on Windows (experimental)

Runs the engine on RADV, Mesa's Vulkan driver for Radeon cards, on Windows. D3D12 goes through vkd3d-proton to
RADV, which talks to the installed AMD kernel driver. Nothing is installed: the DLLs lie beside `jaxe.exe`, and
removing them goes back to AMD's driver.

On the one card tested it is faster than AMD's driver in the built-in benchmark. Treat it as experimental.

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

### Windows 10 `19045`, driver `32.0.32031.5009` (rebased onto `main` with patch `0006`, matched FSR `3.1.6`)

Built-in benchmark, RX 9070 XT, 1920x1080 native (`JAXE_UPSCALER=fsr`, `JAXE_UPSCALER_SCALE=1.0`,
`JAXE_FSR_VERSION=3.1` so both arms ran identical `3.1.6`), ray tracing on, uncapped (`JAXE_FRAME_RATE=0`,
`JAXE_VSYNC=0`, `JAXE_LOADING_FPS=0`, `JAXE_PAUSE_FPS=0`, `JAXE_BACKGROUND_FPS=0`, `interval=1ms` verified),
`JAXE_NO_MODS=1`, `JAXE_CPU_BALANCED=0`, identical `jaxe.exe` and clean save seed (`v2026.12.23.1`
`SARC0015~f3ad35e1a05a7da0\v29\0`), isolated per-arm caches:

| Experiment (Base SHA) | Order | Arm A | Arm B | Avg FPS (A / B) | p95 / p99 ms (A → B) | `h50` / `h100` total (A → B) | VRAM peak (A / B) |
|---|---|---|---|---|---|---|---|
| Stock AMD vs RADV base (`6ffc043e`) | `A1 B1 B2 A2`, `A3 B3 B4 A4` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `40.31` / `49.45` (+22.7%, blocks `+8.38 / +9.30`) | `33.53 → 25.16` / `43.42 → 33.41` | `101 → 51` / `7 → 5` | `9001` / `9041 MiB` (`+40`) |
| Stock AMD vs RADV base (`f66ddb4b`, idle) | `A1 B1 B2 A2`, `A3 B3 B4 A4` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `38.26` / `47.31` (+23.7%, blocks `+8.64 / +9.36`) | `35.59 → 27.47` / `42.89 → 35.62` | `95 → 24` / `5 → 0` | `8620` / `8918 MiB` (`+299`) |
| Stock AMD vs RADV base (`f66ddb4b`, loaded) | `A1 B1 B2 A2` | AMD `32.0.32031.5009` | RADV `0001, 0003–0006` | `35.10` / `43.63` (+24.3%, block `+8.53`) | `39.63 → 30.86` / `53.45 → 43.46` | `237 → 107` / `2 → 3` | `8586` / `8938 MiB` (`+352`) |
| `radv_gfx12_hiz_wa=partial` (`f66ddb4b`) | `A1 B1 B2 A2` | RADV default (`full`) | RADV `partial` | `47.75` / `48.14` (+0.8%, block `+0.39`) | `27.19 → 25.98` / `35.65 → 32.56` | `9 → 3` / `0 → 0` | `8881` / `9054 MiB` (`+174`) |
| `JAXE_RT_WHOLE` (`f66ddb4b`) | `A1 B1 B2 A2` | `JAXE_RT_WHOLE=1` | `JAXE_RT_WHOLE=0` | `47.72` / `46.89` (-1.7%, block `-0.83`) | `26.65 → 27.73` / `34.12 → 36.38` | `11 → 11` / `0 → 0` | `8942` / `8531 MiB` (`-411`) |

In the `6ffc043e` 2×ABBA run (`p50 24.70 → 19.92 ms`, `p99.9 54.65 → 50.03 ms`, `max 159.1 → 146.3 ms`, `h500 0 → 0`,
Block 2 executed after a brief lock handoff on a transient non-DWM GPU redraw blip, passive desktop apps idle), stray
open-world traffic misses occurred on three laps (`B1`: `misses=1`, `A3`: `misses=1`, `B3`: `ppeak=1`; all other five
laps `misses=0, ppeak=0`). Unmodified `compare.py` marks any lap with shader/pipeline activity `INVALID`; diagnostic
`compare.assess()` reported `REVIEW` with zero metric failures.

Stray open-world shader/pipeline misses (`0–3` misses or `1` pipeline creation during a warm lap) also occurred
occasionally in the earlier `f66ddb4b` runs: in the idle AMD vs RADV run only `A2` saw `ppeak=1` (all four RADV laps
had `misses=0, ppeak=0`), in the earlier loaded run all four laps had `1–3` misses, and in `radv_gfx12_hiz_wa=partial`
only `A2` saw `ppeak=1`. Diagnostic `compare.assess()` reported `REVIEW` with zero metric failures for all three.
`JAXE_RT_WHOLE` passed unmodified `compare.py` strictly (`REVIEW`, zero failures, `misses=0, ppeak=0` on all four
laps).

A separate 2×ABBA test (on `f66ddb4b`) of a subset of OS-independent ACO/NIR patches extracted from the `linux` branch
(capping SMEM vectorization at 256 bits and moving uniform float ops from SALU to VALU without the conflicted
register-allocation and spill patches, plus 5 upstream precision/post-RA fixes) **regressed** and was **not** included:
median FPS `47.95 → 47.05` (`-1.9%`), `p95` `26.42 → 28.10 ms` (`+6.4%`), `p99` `34.11 → 38.47 ms` (`+12.8%`, FAIL),
`p99.9` `45.24 → 48.06 ms` (`+6.2%`), `h50` `20 → 38`, `h100` `0 → 4`, `max` `76.4 → 160.4 ms`. Only revisit those
compiler patches if the full register-allocation/spill series rebases cleanly or on native Vulkan (`jaxe-vk`). Note also
that a completely cold pipeline cache under RADV can exceed the drive benchmark's 600 s pre-world startup cap on the
first launch and finish populating on the second launch.

Zero device loss and zero swapchain creation failures across all completed laps. The picture was checked by the
benchmark's camera check only, not compared side by side. Longer play and other cards are not tested.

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
   and `dxgi.dll` of [DXVK](https://github.com/doitsujin/dxvk) 3.2.1 (x64) to the output folder.
5. Copy the folder's DLLs beside `jaxe.exe` of this branch, and **keep the Agility SDK `D3D12\D3D12Core.dll` beside
   `jaxe.exe`** (without it, `System32\d3d12.dll` loaded by `0005-dxgi-present.patch` returns `0x887E0003`,
   `D3D12_ERROR_INVALID_REDIST`, and swapchain creation fails). The first start compiles every shader again.

For FSR 4, set `RADV_FSR4_DLL` to the full path of `amdxcffx64.dll` in the installed AMD driver's folder under
`C:\Windows\System32\DriverStore\FileRepository`. Without it FSR 3.1 runs. On driver `32.0.32031.5009` paired with
FidelityFX SDK `2.4.0`, `amdxcffx64.dll` loads cleanly (`UpdateFfxApiProvider` returns `S_OK`), then requests
`IID_IAmdExtD3DFactory` (`014937ec-9288-446f-...`), which `amdxc64.c` returns `E_NOINTERFACE` for, falling back to FSR
`3.1.6`. Pass `JAXE_FSR_VERSION=3.1` when comparing stock AMD and RADV on that driver so both arms run identical
`3.1.6`.

## What is in here

- `vulkan-1.c`: stands in for the Vulkan loader and opens the `vulkan_radeon.dll` beside it. The real loader ignores
  `VK_DRIVER_FILES` in elevated processes.
- `amdxc64.c`: hands FSR 4 requests to the library AMD's driver ships.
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

- `on_vkd3d()` tells vkd3d-proton from Microsoft's runtime by the loaded `d3d12.dll`, so workarounds for AMD's Windows
  driver stay off on RADV.
- Ray-tracing memory is made whole (`JAXE_RT_WHOLE`, on by default here only). `JAXE_RT_WHOLE=0` uses tiled memory
  instead. On driver `32.0.32031.5009` (1×ABBA, strict `compare.py` `REVIEW`), `JAXE_RT_WHOLE=0` saved `411 MiB` peak
  VRAM (`8942 → 8531 MiB`) at `-0.83 FPS` (`47.72 → 46.89`, `-1.7%`), `p95` `26.65 → 27.73 ms`, `p99`
  `34.12 → 36.38 ms`, with no hang or device loss.

## Where to help

- Other cards: only an RX 9070 XT was tested here. Patch 0004 only concerns RX 9000.
- Longer play, and comparing the picture side by side with AMD's driver.
- HiZ: the driver runs its full safe mode by default. On `32.0.32031.5009` (1×ABBA, `stage-radv-base`),
  `radv_gfx12_hiz_wa=partial` measured `47.75 → 48.14 FPS` (`+0.8%`, within the `0.42` baseline spread), `p95`
  `27.19 → 25.98 ms` (`-4.4%`), `p99` `35.65 → 32.56 ms` (`-8.7%`), `max` `71.3 → 51.8 ms`, `h50` `9 → 3`, and
  `+174 MiB` peak VRAM — worth a 2-block ABBA and side-by-side visual check before considering a default change.
- FSR 4 on FidelityFX SDK `2.4.0`: implement `IID_IAmdExtD3DFactory` (`014937ec-9288-446f-...`) in `amdxc64.c` if
  required to avoid falling back to FSR `3.1.6`.
