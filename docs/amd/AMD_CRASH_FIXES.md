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

## Verification

- For [#592](https://github.com/JaxeMaster/Jaxe/issues/592), keep AMD crash fix on Auto and clear any `JAXE_RX6000_LIVE_LANES` override. Restart and pan across the pink bedroom carpet, then hold still. Check for bright and dark specks. The RX 6000 guard defers rejection in `a5650efaef2741c6` while keeping the alpha cutout and distance fade. Check that thin cutouts and fading objects still look right.
- Start with a clean pipeline cache.
- Warm the pipeline cache and repeat the same scene.
- Run with the crash workaround disabled only in an isolated A/B copy.
- Capture `0x887A` and `amdxc64.dll` lines in `crashes.log`.
- Verify that `cargo test --locked -p jaxe-shader -p jaxe-gpu --lib` passes.

Record failures, visual changes and frame-time tails for matched runs. This checklist describes existing behavior. It makes no claim of a speedup or a resolved crash.
