# Resizable BAR and GPU uploads

On **Play > This PC**, open **ReBAR > Details**. **Copy** includes the selected GPU, driver, Windows build, upload support, measurements and any probe errors. **Copy Launch Info** includes the same report. The main engine runs `gpu-probe` once in the background with a 30-second timeout. The first start after an update can take 10-20 seconds. The check never changes GPU preferences, drivers or firmware.

| Status | Meaning |
| --- | --- |
| Full | The largest CPU-visible local Vulkan heap covers at least 90% of dedicated VRAM and exceeds 256 MiB. |
| Partial | The window exceeds 256 MiB but covers less than 90%. |
| Limited | At most 256 MiB is visible. Check firmware support for Resizable BAR or Smart Access Memory. |
| Likely active (DirectX) | D3D12 supports direct uploads on a dedicated GPU but the probe couldn't verify the VRAM window. This is an inference from [Microsoft's GPU upload heap specification](https://microsoft.github.io/DirectX-Specs/d3d/D3D12GPUUploadHeaps.html#how-do-we-detect-if-gpu-upload-heaps-are-supported). |
| Integrated GPU or Shared memory | Vulkan identifies an iGPU or D3D12 reports unified memory. The dedicated VRAM comparison does not apply. |
| Software, remote or virtual adapter | The selected adapter cannot establish ReBAR status for a local graphics card. |
| Vulkan check failed, missing VRAM reading or check failed | Open Details for the reason. Missing data cannot establish that ReBAR is disabled. Older engines may report Unknown without a reason. |

## Checking the GPU and driver

When you switch between **Classic** and **Updated**, the launcher compares the active profile with the last GPU check again. Open **ReBAR > Details** to see the DirectX PCI vendor and device IDs. If Windows has one matching device and calls it something else, both names appear in the details and the copied report.

**Jaxe GPU** uses the main engine's D3D12 selection rules. The launcher starts with Windows hardware information. **Graphics > Automatic profiles > Classic** keeps the previous adapter selection and streaming rules on upgrades. The ReBAR diagnostic still shows the engine's GPU. With **Updated**, a background check updates the card badge and automatic settings using the engine's local adapter and dedicated memory reading. A capped 32-bit Windows memory reading appears as unknown. Shared memory does not count as dedicated VRAM. Saved choices stay intact. Before the check finishes, if it fails, or when running without the launcher window, the Windows selection can differ from the engine's. If the engine selects integrated graphics and you have a dedicated card, check its driver and select **High performance** for `jaxe.exe` under **Windows Settings > System > Display > Graphics**. Restart the launcher and check the selected GPU again.

The launcher matches the [Windows display driver](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-videocontroller) by PCI vendor and device ID, or by name for older engines. It skips ambiguous matches. The age comes from the driver package date. A package older than 180 days triggers a reminder. This offline check cannot confirm the latest release. **Driver downloads** opens the selected manufacturer's site. The Windows version number can differ from the vendor's package version shown under Vulkan driver.

The probe saves DirectX results before starting Vulkan. It matches Vulkan 1.1 or later to the selected [Windows adapter and node](https://docs.vulkan.org/refpages/latest/refpages/source/VkPhysicalDeviceIDProperties.html). Duplicate matches must agree on GPU type and visible memory. With Vulkan 1.2 or later it also reads the [driver name and details](https://docs.vulkan.org/refpages/latest/refpages/source/VkPhysicalDeviceDriverProperties.html) when available.

For a second opinion, run `vulkaninfo --summary` in a terminal if installed. Compare the GPU names, types, API versions and drivers with the report. [The summary lists Vulkan devices](https://github.com/KhronosGroup/Vulkan-Tools/blob/main/vulkaninfo/vulkaninfo.md). GPU 0 can differ from the adapter Jaxe selects, and the summary omits the memory heaps used to estimate ReBAR. Jaxe queries Vulkan directly and works without this utility.

The probe reports D3D12 OPTIONS16 GPU upload support separately. A large window alone cannot guarantee successful D3D12 allocations. The renderer makes its own decision for each buffer. With `JAXE_LOG=info`, look for `graphics heap upload path` in the engine log to see whether a direct graphics heap was actually mapped.

## Comparing upload paths

Under Graphics, open Memory and stability. Restart the game between runs. Keep the same save, route, graphics settings, frame cap and shader cache. Compare frame times and 1% lows over several interleaved runs. Check Advanced switches for overrides first.

| GPU uploads | Direct objects | Direct geometry | What changes |
| --- | --- | --- | --- |
| Auto | Off | Off | Request direct feed without direct geometry. |
| Staged | Off | Off | Queue graphics feed copies. Scratch can still use GPU uploads. |
| Off | Off | Off | Disable D3D12 GPU upload heaps across the current engine. |
| Auto | On | Off | Also try eligible buffer objects. |
| Auto | Off | On | Request direct uploads for streamed geometry by default. |

The two experimental switches can be combined. Off under GPU uploads takes precedence. GPU upload headroom optionally checks the current DXGI local budget before new allocations. The check is a snapshot and cannot reserve memory against concurrent allocations. If the check or allocation fails, the existing fallback applies. Leave headroom off for the original allocation policy.

Without the launcher, leaving `JAXE_FEED_DIRECT` unset or setting it to `auto` requests direct feeding on supported devices. Set it to `0` to opt out. The launcher sets `JAXE_FEED_DIRECT=1` in Auto. Staged sets it to 0. Off also sets `JAXE_GPU_UPLOAD=0`. Direct geometry defaults to on. Set `JAXE_PIECES_DIRECT=0` to disable it. Saved Off choices still apply. Optional settings include `JAXE_OBJECT_DIRECT=1` and `JAXE_UPLOAD_RESERVE_MB` in MiB. Older standalone engines may ignore new switches.

On Windows RADV Jaxe leaves GPU uploads off. The bundled vkd3d-proton 3.2 can block every later allocation once they pass its limit of one sixteenth of video memory. `JAXE_GPU_UPLOAD=1` turns them on for a comparison.

On supported discrete RX 6000 and RX 7000 cards with matching profiles, the launcher enables `JAXE_STAGED_UPLOAD_BATCH=1`. Auto still prefers direct feeding. When the staged path runs, ordered, disjoint heap writes can share a dedicated copy queue submission with independent buffer uploads. Readbacks, aliases, unresolved overlaps and graphics queue routing stay separate. Upload mode Off skips the default. One cold staged run showed two additional long frames. To restore separate submissions, set `JAXE_STAGED_UPLOAD_BATCH=0` in Advanced Switches and restart. See [RX 6000 defaults](scene-diagnostics.md#rx-6000-defaults) and [RX 7000 defaults](scene-diagnostics.md#rx-7000-defaults).

On RDNA 4, direct geometry prepares up to four 256 MiB buffers during loading. This can add startup time. The pool is limited to one twelfth of the effective memory target and leaves at least 2 GiB under that target at allocation time. The upload reserve still applies. Under memory pressure Jaxe can discard unused buffers. If preparation fails or the pool fills, new buffers use ordinary copies. Oversized pieces with their own buffers also use copies. Set `JAXE_PIECES_DIRECT=0` and restart to skip preparation without changing other upload paths.

On Linux, keeping the buffers that nearly every draw reads in video memory saved about 1.0 ms a frame. See [Findings from the Linux build](linux-findings.md) for which buffers can move and which can't.

## Geometry upload queue

Play enables `JAXE_PIECES_QUEUE` by default so the renderer can collect completed geometry uploads while a loader holds the geometry registry. This applies to staged uploads and refills even with direct writes enabled. The renderer can defer reclaiming memory until the next submission or allocation. Reuse still requires a completed fence. Restart with `JAXE_PIECES_QUEUE=0` to collect uploads under the registry lock again.

Bench builds report peak registry acquisition, cleanup, and copy collection times in microseconds per reporting interval. The default path collects its pending copies during cleanup. The separate queue reports cumulative publication and deferral counts and the current outstanding bytes. A deferral means the registry was busy. It does not measure time saved.

## Checks

Run `cargo test -p jaxe-gpu --lib -- rebar:: heapfeed:: bufobj:: pieces::` and `tools/test_rebar_launcher.ps1`. Use `-TestUi` in an STA PowerShell session to test the controls. For a live check, pass `-ProbeExe` with the path to the built jaxe.exe and its matching D3D12 Agility runtime beside it in D3D12.
