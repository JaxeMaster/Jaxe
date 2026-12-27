# Physical allocation for incomplete mip chains

The experimental allocator is **off by default**. Set `JAXE_MIP_TILES=1` before launch to try it. Unset the variable or set it to `0` and restart to use ordinary placed textures everywhere. The setting does not change the HUD, frame limit or save data.

## When the pool is useful

A streamed texture can already be small. For example, when a 2048 × 2048 texture starts at its second level, the host usually creates a 1024 × 1024 resource. That handle has no unused prefix. Creating a reserved texture and mapping tiles would add work with no space to recover.

The allocator tests the first held level relative to the **host** resource (`held - base`). With the switch enabled, streaming can reserve a full virtual chain for a large single-slice BC texture. The compact layout stays available until the tile allocation succeeds. Only new in-place handles with no cached image and no CPU reader can request promotion. Whole ranges, level drops and new images for already open handles use their normal layout. The initial reservation runs outside the shared handle lock, before the handle is published. Whole chains, compact chains, loaded textures, backup textures and ordinary placements keep the existing allocator.

A candidate must pass all of these checks.

- A single 2D BC texture with no extra resource flags, one sample, a long edge of at least 1024 texels and 2–16 levels.
- At least one unused host level and tiled resource tier 2 or higher.
- The driver's tiling must permit the remaining levels to fit in at most 64 tiles. The reduction must be at least half the chain **and** at least eight 64 KiB tiles (512 KiB). The calculation includes the complete packed tail.

A burst can request at most one speculative promotion every four presented frames. Unused opportunities do not carry over. The allocator checks the minimum BC payload against available space and contiguous runs before asking D3D12 for a reserved resource. The check is only an estimate. The driver's layout and successful acquisition of an actual lease still determine eligibility. Growth of an existing allocation does not use this throttle.

The allocator acquires the entire range before publishing a handle. If the layout, budget, heap, clear buffer or range check fails, creation falls back to the existing placed allocator. A published handle keeps its backing. A level change can create another handle with a different allocation.

## Memory and lifetime

Heaps are 1, 2 or 4 MiB. The pool caps total heap allocation at 64 MiB including requests in progress, and retains at most one empty 1 MiB heap. The first mapping covers the suffix. An exclusive, complete handle can add a contiguous higher-detail prefix on the same resource when no earlier changes are pending. Fresh leases are mapped before the upload. A recycled range gets a clear limited to its new levels. Shared textures, shrinking, incompatible shapes and failed reservations use a separate allocation. Check `added_ranges` for actual extra mappings. Uploads and retained-level copies share it. Texture overrides, backup and restore skip missing levels.

The texture and its range retire together after the last GPU reader. Before reusing a range the command list records an [aliasing barrier](https://learn.microsoft.com/windows/win32/direct3d12/using-resource-barriers-to-synchronize-resource-states-in-direct3d-12) and clears the backed levels, including the packed tail. This prevents a missing write from exposing old pixels. Reuse can allocate a separate 4 MiB zero-filled upload buffer that lives for the process.

## Reading the log

With the switch enabled, search the periodic log for `physical mip pool`.

| Field | Meaning |
| --- | --- |
| `placed` | Streamed handle descriptions that skipped the pool before reservation |
| `probes` | Speculative requests that passed the space check and reached reservation |
| `throttled` | New requests left on the compact path by the per-frame limit |
| `no_room` | Requests declined before driver allocation because the suffix cannot fit |
| `fallback` | Attempted reservations that returned to the placed allocator |
| `added_ranges` | Extra tile ranges mapped on existing textures |
| `mappings` | First-use mapping calls issued to the graphics queue |
| `committed_bytes` | Current size of the pool's tile heaps, including free space |
| `held_bytes` | Tile ranges currently held, including those awaiting retirement |
| `heaps_created`, `ranges_reused` | Cumulative heap creation and range reuse counts |

The two byte counters exclude the upload buffer, ordinary placements and driver allocations. Check total device memory separately. Zero mappings can be the expected result when the device supports compact resources for all requested levels.

## Verification

Run the following PowerShell checks in a disposable process on a tier 2 or higher D3D12 device. Each hardware case starts a separate test process because the device, capability cache and retirement queue are global.

```powershell
$env:JAXE_PRELOAD_THREADS = '24'
$env:JAXE_MIP_TILES = '1'
$cases = @(
    'mips::only_growable_handles_can_spend_the_frame_reservation'
    'host::mip_tiles::tests::adds_a_physical_level_on_the_same_resource_and_preserves_tail'
    'texevents::complete_and_compact_handles_keep_placed_storage'
    'texevents::native_shape_selects_tiles_only_for_a_missing_host_prefix'
    'host::mip_tiles::tests::queued_writes_copy_and_retirement_isolate_recycled_tiles'
    'host::mip_tiles::tests::exhaustion_falls_back_before_publishing_a_texture'
    'host::mip_tiles::tests::nonaligned_standard_level_survives_roundtrip_with_its_packed_tail'
    'host::mip_tiles::tests::packed_tail_churn_reuses_one_heap_across_four_submissions'
    'host::mip_tiles::tests::growing_to_full_and_shrinking_preserves_standard_and_packed_levels'
    'host::mip_tiles::tests::disabled_keeps_partial_handles_placed'
)
foreach ($case in $cases) {
    if ($case.EndsWith('disabled_keeps_partial_handles_placed')) {
        $env:JAXE_MIP_TILES = '0'
    }
    $output = cargo test --locked -p jaxe-gpu --lib -- $case --exact --ignored --nocapture --test-threads=1
    $output
    if ($LASTEXITCODE -ne 0 -or !($output -match 'test result: ok. 1 passed')) {
        throw "Failed or missing hardware check $case"
    }
}
```

Before in-place growth, on an RX 9070 XT the native 2048 × 2048 BC7 test requested first levels 0, 1, 6, 9, 10 and 11. All six used ordinary placements. The 2 × 2 and 1 × 1 cases each required only 4 KiB. Simulating a device without unaligned BC support exercised the pool through the regular layout and submission code. Two packed levels shared one 64 KiB range. Four successive submissions of 16 such textures each used one 1 MiB heap in total, recycled 48 ranges and left zero live tiles after retirement. The empty heap remained available for reuse. A 2052 × 2048 texture starting at the 513 × 512 level used 576 KiB of tile ranges and retained both the standard level and the last packed level in readback. A separate forced growth and shrink test held two 384 KiB ranges in a 1 MiB heap and compared the first and last BC7 blocks after copies through a full texture. The forced layouts exercise correctness only.

For a gameplay comparison, use the same release executable, isolated copies of the same Play save and starting caches, 24 workers, identical graphics settings and the same uncapped route. Compare A with the switch off and B with it on, without warmup. Record mappings, memory, frame-time tails, hitches and stability. Check texture detail, streaming transitions and pop-in separately. A run with zero mappings measures the bypass path only. Keep the experiment opt-in until matched gameplay evidence supports a change.

## Hardware feedback and scheduling trials

The diagnostic `jaxe feedback-shader INPUT OUTPUT --instruction OFFSET --texture SRV --feedback UAV` generates a validated DXIL variant for an explicit-LOD pixel sample. Use decimal offsets and heap indices. Bind an SRV and a distinct paired MinMip UAV on a feedback-capable device for replay. Keep the variant out of ordinary caches. The device test samples a missing level and a backed tail, decodes touched regions and maps the requested prefix. Gameplay retention still uses bound views. This diagnostic does not drive automatic eviction.

- `JAXE_VRR_HZ=144` requests 141 FPS pacing on a native tearing-enabled chain. Set the actual maximum panel rate. Generated frames, proxies and vsync bypass the limiter. Unset it for uncapped operation.
- `JAXE_RT_STANDBY=1` suspends eligible dynamic updates and top-level batches while rays are paused. The next fresh inputs rebuild missing structures. One-shot geometry, mixed batches, compaction and queries keep running.
- With `JAXE_RT=off`, `JAXE_NO_RT_LIGHTING=low`, `medium` or `high` uses four, eight or sixteen depth taps for directional contact shading. No reflected radiance or global illumination is reconstructed. The normal compute scheduler handles native compute submissions and keeps graphics lists intact. Check `replacement lighting dispatches` and `asynchronous`. Existing single-queue and compatibility settings take precedence.
- `JAXE_NO_RT_PRUNE=1` with `JAXE_RT=off` omits zero-hit binning, secondary RT traces and hit readback at eight verified sites. A signature mismatch skips the whole group. Live pause never enables these changes.

All options above require a restart. Remove the variables to restore the previous behavior. Check motion, disocclusion, reflections and frame-time tails on a matched route before considering any default change.
