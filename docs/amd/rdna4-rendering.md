# RDNA 4 rendering trials

If neither ordinary nor packed indices exist, the geometry hook now emits an unindexed triangle description. This [#878](https://github.com/JaxeMaster/Jaxe/issues/878) fix applies to every adapter. Packed indices still win when both sources exist.

## Trying the changes

**All nine trials are on by default on supported native RDNA 4 cards.** No launcher override is needed. Keep the matching shader pack with the executable and let shader preparation finish. To disable the trials, set `JAXE_RDNA4=0` in Advanced variables and restart. Remove that entry and restart to restore all nine. No cache deletion is needed.

Only native AMD D3D12 devices with PCI device ID 7550 or 7590 (hexadecimal) honor the setting. The actual adapter controls eligibility. An unknown option disables the whole list. Pick one name or combine names with commas, for example `JAXE_RDNA4=tiles,mips`. An empty value, `auto`, `1` and `all` select all trials.

| Option | Scope | What to watch for |
|---|---|---|
| `tiles` | Publish the mapping fence for geometry unmaps too, including an idle tile under memory pressure. Keeps the existing queues and respects `JAXE_TILES_AFTER_COPIES=0`. | Extra waits during streaming. Compare a staged upload under pressure with a roomy control. |
| `dispatch` | Run the existing GPU argument clamp on unsplit indirect RT work. Preserve count buffers, stride and the separate split path. | Invalid layouts or missing scratch skip that dispatch. Limits can suppress lighting work. |
| `probe` | Reject nonfinite vectors and all-zero directions at five screen probe trace sites. Axis-aligned rays are valid. | Missing or flickering indirect light. |
| `limit` | Bound translated opaque traversal and the two selected replacement programs at 4,095 steps or candidates. Keep any smaller existing replacement cap. | A long legitimate ray can lose a hit. Watch reflections and moving shadows. |
| `mesh` | Order only direct draws of one reported mesh and pixel pair with enhanced barriers and original shaders. | Serialization can cost GPU time. The stop marker alone cannot identify the cause. |
| `mips` | Use the shared [texture read allocator](../mip-read-buffers.md) for demand-zero pages on pool misses of at least 256 KiB. `JAXE_MIP_DEMAND_ZERO=0` still disables this. Buffer reuse remains independent. | Allocation churn and committed memory during rapid streaming. |
| `prebuild` | Reuse DXR sizing results on matching input layouts. Per-thread cache of up to 128 shapes, bypass for over 256 triangle geometries. | Compare CPU time and all three driver sizes. Actual acceleration structure builds and the Radeon rebuild policy are unchanged. |
| `place` | Try merging identical pure arithmetic within the same loop and at most four dominator levels on 33 raymarched light kernels. Keep smaller bodies only when estimated peak overlap does not rise. | This static estimate cannot predict actual register spills. Check compilation time and shader timing. |
| `dxc` | Apply early common subexpression elimination and dead code elimination to 32 translated light gathers. Use the paired compiler and validator from an installed Windows SDK. | Preparation can take longer. If the SDK is absent or a check fails, keep the original translation. |

The probe and binning variants must match the installed base shader digest and bindings. An older pack falls back to its existing policy, including the original binning guard. The separate Radeon lighting option and existing probe optimizer retain their own settings. Changes to translator sources can cause a one-time cache refresh. Trial-specific translation keys include the resolved shader rules and, for DXC, a fingerprint of the tools and pass implementation.

## Verification before merging

Run the offline unit suites, then the isolated device tests in separate processes with the matching shader pack and validator. Check both lighting packs and the prior automatic binning guard. Confirm the selected paths in the logs. Validate the compiled shaders with `python -B tools/test_ray_query_guards.py target/shader-replace`.

Compare off, each option and the combined configuration on the same prepared route. Include dense city traffic, repeated streaming with ample memory and real pressure, and the affected RT scenes. Record frame tails, hitches, memory, device errors, dropped draws and shader activity. Review motion and stills independently. Pipeline creation alone cannot establish gameplay stability, visual parity or a speed gain.

## Related work

- [Index handling in LARP-AMD](https://git.gtahub.st/iceboerg00/larp-amd/pulls/1403) and [Jaxe geometry upload investigation](https://github.com/JaxeMaster/Jaxe/pull/782).
- [Vodka-RDNA indirect work](https://git.gtahub.st/VGLALALA/vodka-rdna/src/commit/5564fcdbd3b48e52b9ccdd1167502db2a4d4c854/crates/larp-gpu/src/indirect.rs), [mip reads](https://git.gtahub.st/VGLALALA/vodka-rdna/pulls/62), [prebuild sizing](https://git.gtahub.st/VGLALALA/vodka-rdna/pulls/49) and [arithmetic placement](https://git.gtahub.st/VGLALALA/vodka-rdna/commit/e7a7645d79c6d2a6e47492d16b2b58aa7795b7e8).
- [Sauce compute optimization](https://git.gtahub.st/wearefreess/Sauce/commit/ba621b8412146b311b8de068763cec1fae1a2a26). Measurements from other renderers do not establish a Jaxe result.
