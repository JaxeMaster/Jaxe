# Intel GPU compatibility on Windows

Jaxe checks the D3D12 device it actually uses. On a laptop with Intel graphics and a discrete NVIDIA or AMD GPU, choosing the discrete GPU leaves Intel compatibility off. An Intel CPU, a launcher preset and selecting XeSS cannot activate it.

Look for **Intel GPU compatibility** in the startup log. It records the device ID, shared-memory status, shader capabilities and selected policy. A missing policy means Jaxe kept the standard path. This is experimental support. Intel gameplay, visual quality, stability and performance still need hardware testing.

## Automatic behavior

The [device list and checks](../crates/jaxe-gpu/src/host/intel.rs) cover Arc A and B families and integrated graphics on Meteor Lake, Arrow Lake, Lunar Lake and Panther Lake. The selected hardware, device ID and reported memory architecture must agree. Windows software and remote adapters, Wine, unknown IDs, failed feature queries and legacy barrier mode stay outside the profiles. Jaxe still requires enhanced barriers for these GPUs, shader model 6.6 and wave operations supporting 32 lanes.

- Devices with native mesh and barycentric support keep both. If either is missing, Jaxe uses its existing compute and vertex mesh path. Missing barycentrics also enable triangle weights for interpolation. This can increase shader preparation time and memory use. Ray queries follow device support and the ray setting in this path.
- Jaxe orders the histogram and luminance meter before dispatch. It requests that D3D12 stop background optimization unless a background setting was supplied. Check the reported result of that driver request.
- Automatic streaming on integrated devices starts with up to one third of the DXGI process budget, bounded by the title and console limits. A 128 MiB dedicated reservation does not cap all shared graphics memory. The worker checks GPU usage, available RAM and commit headroom. It keeps the original total for required loads and scales large categories. An unknown budget at startup leaves the title pool alone. Fixed budgets and disabled automatic management remain available.

## B-series safeguards and rollback

**All compatible safeguards apply automatically.** Leave `JAXE_INTEL_COMPAT` unset or use `auto`. The earlier `strict` value selects the same behavior.

On supported discrete B-series cards, Jaxe gives each outstanding command list its own allocator. When native mesh dispatch is active, Jaxe binds a conventional graphics pipeline immediately after each mesh command. On devices with DXR 1.1, Jaxe orders successive acceleration structure builds within each call. These safeguards can cost command memory and GPU time.

To isolate a problem, change one option at a time in the launcher’s extra environment settings and restart. Remove the override to restore its default.

| Setting | Effect |
| --- | --- |
| `JAXE_INTEL_COMPAT=0` | Disable all automatic Intel choices. Remove the setting to restore automatic selection. |
| `JAXE_INTEL_MESH_FALLBACK=0` | Disable the missing-feature fallback. A pipeline requiring an unavailable feature may then fail. |
| `JAXE_INTEL_PRIVATE_LISTS=0` | Restore shared command allocators. |
| `JAXE_INTEL_MESH_REST=0` | Disable mesh state restoration. |
| `JAXE_RT_BUILD_BARRIERS=0` | Disable extra build ordering. |
| `JAXE_EXPOSURE_WAIT=0` | Disable both automatic exposure waits. |
| `JAXE_D3D12_BACKGROUND=1` | Leave D3D12 background work to the runtime. |
| `JAXE_STREAM_AUTO=0` | Disable automatic streaming limits. |

Only the `JAXE_INTEL_*` switches are Intel-specific. Explicit settings for existing cross-vendor options still apply independently on other GPUs and with Intel compatibility disabled.

## Hardware checks

Start with frame generation off and keep the same driver, scene and settings. Compare automatic mode with compatibility disabled. Check shader preparation and a warm restart, cutouts, hair, foliage, exposure when entering a tunnel, and the map and phone. For B-series device removal, turn off one safeguard at a time and repeat the same route. Keep device removal diagnostics separate from timing. On integrated GPUs, follow texture quality and memory usage over repeated traversal. Record the selected device, policy, failed pipelines and any removal reason.
