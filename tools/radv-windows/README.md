# RADV on Windows (experimental)

Runs the engine on RADV, Mesa's Vulkan driver for Radeon cards, on Windows. D3D12 goes through vkd3d-proton to
RADV, which talks to the installed AMD kernel driver. Nothing is installed: the DLLs lie beside `jaxe.exe`, and
removing them goes back to AMD's driver.

**It is slower than AMD's driver today.** It is here for people who want to try it or improve it.

## State

One lap each of the built-in benchmark, RX 9070 XT, Ryzen 7 9800X3D, 1920x1080 native, uncapped, same build and save:

| Driver | Average | 1% low | 5% low |
|---|---|---|---|
| AMD 32.0.32012.4004 | 57.0 | 46.5 | 47.6 |
| RADV, ray tracing on | 41.3 | 35.7 | 36.9 |
| RADV, ray tracing off (`JAXE_RT=off`, an earlier build) | 43.5 | 37.6 | 39.4 |

Two laps in a row with ray tracing on finished without a device loss. Only this one card was tested. The picture was
checked by the benchmark's camera check only, not compared side by side.

## Build

1. Get Mesa's WDDM2 branch, merge request [!47299](https://gitlab.freedesktop.org/mesa/mesa/-/merge_requests/47299),
   at commit `953152b99d9b011d6d944a3e26c51d6faa565ca0`.
2. In that tree: `git apply 0001-ray-query-node-address.patch` (needed), and `0002-hang-diagnostics.patch` if you want
   to look into a hang.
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

## Engine side

- `on_vkd3d()` tells vkd3d-proton from Microsoft's runtime by the loaded `d3d12.dll`, so workarounds for AMD's Windows
  driver stay off on RADV.
- Ray-tracing memory is made whole (`JAXE_RT_WHOLE`, on by default here only). With tiled memory the card hung in the
  structure builds. `JAXE_RT_WHOLE=0` brings that back for testing. It costs video memory: about 9.5 GB in use on
  the lap above.

## Where to help

- Speed: the card is the limit (100% busy). The Windows port does not use GFX12's memory compression.
- Tiled memory: why page table updates and structure builds do not go together.
- Other cards: only an RX 9070 XT was tested here.
