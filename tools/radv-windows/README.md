# RADV on Windows (experimental)

Runs the engine on RADV, Mesa's Vulkan driver for Radeon cards, on Windows. D3D12 goes through vkd3d-proton to
RADV, which talks to the installed AMD kernel driver. Nothing is installed: the DLLs lie beside `jaxe.exe`, and
removing them goes back to AMD's driver.

On the one card tested it is slightly faster than AMD's driver in the built-in benchmark. Treat it as experimental.

## State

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

## Build

1. Get Mesa's WDDM2 branch, merge request [!47299](https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/47299),
   at commit `953152b99d9b011d6d944a3e26c51d6faa565ca0`.
2. In that tree: `git apply` patches 0001 and 0003 to 0005, all needed. `0002-hang-diagnostics.patch` is only for
   looking into a hang.
3. From an x64 Native Tools prompt: `build.cmd <mesa source> <output folder>`. The tools it needs are listed in it.
   Without flex and bison Meson leaves the driver out and says nothing.
4. Add `d3d12.dll` and `d3d12core.dll` of [vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton) 3.2 (x64)
   and `dxgi.dll` of [DXVK](https://github.com/doitsujin/dxvk) 3.2.1 (x64) to the output folder.
5. Copy the folder's DLLs beside `jaxe.exe` of this branch. The first start compiles every shader again.

For FSR 4, set `RADV_FSR4_DLL` to the full path of `amdxcffx64.dll` in the installed AMD driver's folder under
`C:\Windows\System32\DriverStore\FileRepository`. Without it FSR 3.1 runs.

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
  loaded by full path, or the driver would get the translation layers beside `jaxe.exe`.

## Engine side

- `on_vkd3d()` tells vkd3d-proton from Microsoft's runtime by the loaded `d3d12.dll`, so workarounds for AMD's Windows
  driver stay off on RADV.
- Ray-tracing memory is made whole (`JAXE_RT_WHOLE`, on by default here only). `JAXE_RT_WHOLE=0` uses tiled memory
  instead. That finished a lap without a hang at 56.9 average, with about 0.4 GB less video memory (one lap only).

## Where to help

- Other cards: only an RX 9070 XT was tested here. Patch 0004 only concerns RX 9000.
- Longer play, and comparing the picture side by side with AMD's driver.
- HiZ: the driver runs its full safe mode. `radv_gfx12_hiz_wa=partial` was not measured.
