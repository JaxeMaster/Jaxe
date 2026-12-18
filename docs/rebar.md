# Resizable BAR and GPU uploads

On Play, hover over the ReBAR chip under This PC. Copy Launch Info includes the same measurements. The launcher runs the main engine's `gpu-probe` command once in a background process with a 30-second timeout (the first start after an update can take 10-20 s). Drivers, firmware and Windows can all affect the result. The launcher never changes firmware.

| Status | Meaning |
| --- | --- |
| Full | The largest CPU-visible local Vulkan heap covers at least 90% of dedicated VRAM and exceeds 256 MiB. |
| Partial | The window exceeds 256 MiB but covers less than 90%. |
| Limited | At most 256 MiB is visible. Check firmware support for Resizable BAR or Smart Access Memory. |
| Shared memory | D3D12 reports unified memory. |
| Unknown | No reliable measurement. This includes a missing or pre-1.1 Vulkan loader or ambiguous adapter match. |

The probe matches Vulkan to the D3D12 adapter by LUID. It reports D3D12 OPTIONS16 GPU upload support separately. A large window alone cannot guarantee successful D3D12 allocations. The renderer makes its own decision for each buffer. With `JAXE_LOG=info`, look for `graphics heap upload path` in the engine log to see whether a direct graphics heap was actually mapped.

## Comparing upload paths

Under Graphics, open Memory and stability. Restart the game between runs. Keep the same save, route, graphics settings, frame cap and shader cache. Compare frame times and 1% lows over several interleaved runs. Check Advanced switches for overrides first.

| GPU uploads | Direct objects | Direct geometry | What changes |
| --- | --- | --- | --- |
| Auto | Off | Off | Launcher and CLI default. Request direct feed on supported hardware. |
| Staged | Off | Off | Queue graphics feed copies. Scratch can still use GPU uploads. |
| Off | Off | Off | Disable D3D12 GPU upload heaps across the current engine. |
| Auto | On | Off | Also try eligible buffer objects. |
| Auto | Off | On | Also try streamed geometry. |

The two experimental switches can be combined. Off under GPU uploads takes precedence. GPU upload headroom optionally checks the current DXGI local budget before new allocations. The check is a snapshot and cannot reserve memory against concurrent allocations. If the check or allocation fails, the existing fallback applies. Leave headroom off for the original allocation policy.

Without the launcher, leaving `JAXE_FEED_DIRECT` unset or setting it to `auto` requests direct feeding on supported devices. Set it to `0` to opt out. The launcher sets `JAXE_FEED_DIRECT=1` in Auto. Staged sets it to 0. Off also sets `JAXE_GPU_UPLOAD=0`. The optional settings use `JAXE_OBJECT_DIRECT=1`, `JAXE_PIECES_DIRECT=1` and `JAXE_UPLOAD_RESERVE_MB` in MiB. Older standalone engines may ignore new switches.

## Checks

Run `cargo test -p jaxe-gpu --lib -- rebar:: heapfeed:: bufobj:: pieces::` and `tools/test_rebar_launcher.ps1`. For a live launcher chip check, pass `-ProbeExe` with the path to the built jaxe.exe and its matching D3D12 Agility runtime beside it in D3D12.
