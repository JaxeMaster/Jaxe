# Investigating AMD shader compiler and device failures

## Scope

Record the adapter, driver, build, shader options and the first failing operation. Check the effective settings on other vendors too. Some translation rules are shared and explicit overrides can change the defaults.

## Crash families

- `0xc0000005` in `amdxc64.dll` is an access violation. Check whether it happened during pipeline creation.
- `0x887A0001` means `DXGI_ERROR_INVALID_CALL`. Check the call and its arguments.
- `0x887A0005` means `DXGI_ERROR_DEVICE_REMOVED`. Check `GetDeviceRemovedReason` separately.
- `0x887A0006` means `DXGI_ERROR_DEVICE_HUNG`. Keep the queue, fence values and last submitted work with the report.

Investigate descriptor reads, heap addresses, the breakable-glass prepass and submission order separately. A nearby breadcrumb alone cannot identify the cause.

For an indirect compute stop at `6d7fe7745ab9c6d8`, see [Radeon GPU hangs at ray binning](ray-binning-hangs.md).

## Reviewing a new workaround

1. Gate hardware-specific behavior by vendor and affected generations.
2. Check the affected shader or source pattern before applying the change.
3. Preserve the existing fallback if the expected bytes are absent.
4. Include changes to generated code in the effective shader cache key.
5. Record the failure without assuming the card is defective.

## Current implementation points

- [Shader lowering](../../crates/jaxe-shader/src/emit/lower.rs) selects separate size-query handles in `size_view_handle`. Check the buffer, texture and waterfall paths alongside [handle merging](../../crates/jaxe-shader/src/emit/bitcode/opt.rs). The `heap_first_lane` workaround defaults on for RDNA 2.
- [Pipeline creation](../../crates/jaxe-gpu/src/pipeline/make.rs) skips breakable-glass prepass `cad3ecfdcdcf2a7d` on AMD unless `JAXE_AMD_GLASS_PREPASS=1`.
- [The pipeline compiler guard](../../crates/jaxe-gpu/src/pipeline/blobs.rs) defaults on for AMD. A caught compiler fault can skip a pipeline, so check the picture as well as startup. Device failures still need separate investigation.
- [The host](../../crates/jaxe-gpu/src/host.rs) reports removal context. [The min/max tracker](../../crates/jaxe-gpu/src/minmax_watch.rs) names shaders affected by bit 4096 of `JAXE_SHADER_OPT`.

## Hardware validation matrix

| GPU | Required check |
|---|---|
| RX 6000 / RDNA 2 | heap first lane, byte offset views fallback, breakable glass, bedroom carpet during a pan |
| RX 7000 / RDNA 3 | mesh counts, float max/min, precompile, removed-device report |
| RX 9000 / RDNA 4 | wave32 mesh, ray tracing, precompile, removed-device report |

## Direct mesh ordering for Pay ’n’ Spray reports

On native Windows with enhanced barriers, Jaxe checks the selected Radeon adapter's name and PCI ID. RX 7600, 7600 XT, 7900 GRE, 7900 XT and 7900 XTX automatically order mesh and pixel work before each direct draw with mesh `04b9be3756e8f41c` and pixel `1af4a50c7fb40c97`. This applies wherever that pair runs. It keeps both original shaders and the draw. Replacements, compute emulation, indirect calls and other shader pairs keep their existing behavior.

The [RX 7900 GRE reports](https://github.com/JaxeMaster/Jaxe/issues/258#issuecomment-8231354839) lack draw breadcrumbs. [An RX 7900 XT trace](https://github.com/JaxeMaster/Jaxe/issues/3#issuecomment-7885605852) names this pair. Crash prevention and the frame cost of ordering these draws remain unverified.

Look for `ordered direct shop mesh draw` once per process. With DRED enabled, ordered direct draws include `mesh_barrier=1`. To compare, set `JAXE_RDNA3_SHOP_BARRIER=0` in Advanced and restart. Remove the override or use `auto` to restore automatic selection. Even `1` requires a matching adapter. No cache reset is needed. The indirect guard and cable profile below are independent.

## RX 7900 XT and XTX profile

On the current Windows engine, the launcher selects the following settings when **Indirect mesh dispatch guard** is set to **Profile** on an RX 7900 XT or XTX. Preparation and Play use the same settings. Other models keep their existing defaults. Saved Off, Auto and On choices and individual Advanced overrides take precedence.

| Switch | Profile value | Effect |
|---|---|---|
| `JAXE_GUARD_MESH_INDIRECT` | `reported` | Selects three mesh and pixel shader pairs from [Waxman and Log Jam](https://github.com/JaxeMaster/Jaxe/issues/158). |
| `JAXE_MESH_GUARD_LITE` | `1` | Checks dimensions without the cumulative workload limit or GPU counters for single 12-byte records without a count buffer. |
| `JAXE_MESH_BARRIER` | `reported` | Orders the mesh and pixel stages before each such indirect call. |
| `JAXE_CABLE_BARRIER` | `full8` | Keeps [power lines](https://github.com/JaxeMaster/Jaxe/issues/3#issuecomment-8039660501) at original thickness and orders direct cable draws in groups of up to eight. |

The new barriers require original shaders and enhanced barriers on native Windows. The engine rechecks the selected adapter. Full cable coverage also requires the RDNA3 LOD fix. The first direct cable draw on each command list gets a barrier, then every eighth such draw. Each indirect cable call gets a barrier and restarts the count. A barrier cannot separate records inside a single indirect call.

Lightweight checks preserve empty draws and reject oversized X counts. A sequence of valid draws may still be expensive. Counted or larger calls and lightweight shader creation failures use the budgeted path. When lightweight mode is selected and validation is unavailable, the engine skips the affected draw with a warning. Geometry may be missing in that case. Frame cost, motion quality and crash prevention on the two affected cards remain unverified.

### Verification and rollback

- Look for `check=Dimensions` and `ordered indirect mesh and pixel work` for the matching pair. Waxman uses mesh `4e12d1e7c112dfc2` and pixel `a5650efaef2741c6`. A recorded barrier adds `mesh_barrier=1` to that draw's DRED marker. Look for `full_cables=true` and `every=8` near power lines.
- For the previous Profile behavior, set `JAXE_MESH_GUARD_LITE=0;JAXE_MESH_BARRIER=0;JAXE_CABLE_BARRIER=0` in Advanced and restart. This restores the reported guard's workload budget, counters and thinner lines. To disable the whole profile, choose **Off** and clear manual overrides.
- To isolate a difference, change one setting at a time and repeat the same save after restarting. `JAXE_MESH_GUARD_LITE=0` alone restores counters. `JAXE_CABLE_BARRIER=full` orders every cable call at full thickness. The older `1` option still requests ordering alone. Clear overrides and choose **Profile** to return to the new defaults.

The ordering options use Jaxe's existing barrier. See [KXR 1.8.7](https://github.com/AGVibecoder/KXR/releases/tag/v1.8.7), [LARP-AMD #1447](https://git.gtahub.st/iceboerg00/larp-amd/pulls/1447) and [#1460](https://git.gtahub.st/iceboerg00/larp-amd/pulls/1460) for background.

## Waxman Island mesh as compute (automatic on RDNA 3)

On an RX 7900 XT the card stops at Waxman Island in mesh `4e12d1e7c112dfc2`, also with its arguments checked and its draws ordered ([#158](https://github.com/JaxeMaster/Jaxe/issues/158)). `JAXE_MESH_COMPUTE=reported` runs that one program as compute and draws its triangles with an ordinary vertex shader, the path every mesh takes on cards without mesh shaders. Every other mesh keeps the mesh stage. Check that the object and its shadows remain visible.

- Automatic on detected RDNA 3 and 3.5 adapters with native mesh support under Windows. No switch is needed. The existing `reported` setting still works.
- The first draw allocates up to 256 MiB of VRAM. That program and its pipelines compile once more.
- Look for `JAXE_MESH_COMPUTE: this mesh program runs as compute` in the log. Remove any `JAXE_LEAVE_OUT` entry for this mesh first, or it is not drawn at all.
- The combined [Waxman test](../../README.md) accepts `JAXE_RDNA3_WAXMAN=auto` for this path. An explicit `JAXE_MESH_COMPUTE=0` blocks Auto. The pair-only `depth` and `compute` trials take precedence over `reported`.
- Set `JAXE_RDNA3_WAXMAN=0` in **System → Diagnostics → Advanced switches** and restart for native rendering. Clearing both switches restores Auto.

## Verification

- For [#592](https://github.com/JaxeMaster/Jaxe/issues/592), keep AMD crash fix on Auto and clear any `JAXE_RX6000_LIVE_LANES` override. Restart and pan across the pink bedroom carpet, then hold still. Check for bright and dark specks. The RX 6000 guard defers rejection in `a5650efaef2741c6` while keeping the alpha cutout and distance fade. Check that thin cutouts and fading objects still look right.
- Start with a clean pipeline cache.
- Warm the pipeline cache and repeat the same scene.
- Run with the crash workaround disabled only in an isolated A/B copy.
- Capture `0x887A` and `amdxc64.dll` lines in `crashes.log`.
- Verify that `cargo test --locked -p jaxe-shader -p jaxe-gpu --lib` passes.

Record failures, visual changes and frame-time tails for matched runs. This checklist describes existing behavior. It makes no claim of a speedup or a resolved crash.
