# Physical allocation for incomplete mip chains

Jaxe automatically uses tiled backing for eligible streamed textures. To use ordinary placed textures, set `JAXE_MIP_TILES=0` and restart. Remove the override or set it to `1` to restore automatic selection. The setting does not change the HUD, frame limit or save data.

## Hardware sampler feedback probe

The diagnostic `jaxe feedback-shader INPUT OUTPUT --instruction OFFSET --texture SRV --feedback UAV` generates a validated DXIL variant for an explicit-LOD pixel sample. Use decimal offsets and heap indices. Bind an SRV and a distinct paired MinMip UAV on a feedback-capable device for replay. Keep the variant out of ordinary caches. The device test samples a missing level and a backed tail, decodes touched regions and uses the finest requested level for a separate allocation. Gameplay retention still uses bound views. This diagnostic does not drive automatic eviction.

## When the pool is useful

A streamed texture can already be small. For example, when a 2048 × 2048 texture starts at its second level, the host usually creates a 1024 × 1024 resource. That compact resource has no unused prefix. If additional detail is likely to stream in, reserving the full virtual chain can let Jaxe map the higher levels later without copying the rest of the texture.

Only a new, uncached in-place handle without a CPU reader can request a larger virtual chain. Jaxe checks pool capacity first and allows one speculative reservation every four presented frames. Unused opportunities do not accumulate. Existing handles can grow independently. The compact layout stays available until a reservation succeeds.

The allocator checks the first held level relative to the host resource (`held - base`). A gap can also occur if the requested top level is not block aligned and the device cannot start a block-compressed resource there.

A candidate must pass all of these checks.

- A single 2D BC texture with no extra resource flags, one sample, a long edge of at least 1024 texels and 2–16 levels.
- At least one unused host level and tiled resource tier 2 or higher.
- The driver's tiling must permit the remaining levels to fit in at most 64 tiles. The reduction must be at least half the chain **and** at least eight 64 KiB tiles (512 KiB). The calculation includes the complete packed tail.

The allocator acquires the entire range before publishing a handle. If the layout, budget, heap, clear buffer or range check fails, creation falls back to the existing placed allocator. An exclusive texture with fully uploaded levels and no pending changes can grow on the same resource. Jaxe prepares the extra tile range outside the shared handle lock, then checks that the handle still owns the same texture and needs the same levels. Shared textures, shrinking and failed growth use the separate allocation path.

Selecting a texture for a live override fixes the range covered by its backup. Later growth uses a separate texture so clearing the override can restore newly streamed detail. If an override arrives during in-place growth, the next repaint pass picks it up after publication.

## Memory and lifetime

Heaps are 1, 2 or 4 MiB. The pool caps total heap allocation at 64 MiB including requests in progress, and retains at most one empty 1 MiB heap. The first mapping covers the initial levels. Growth maps only new ranges before upload. Existing levels and the packed tail stay in place.

The texture and its range retire together after the last GPU reader. Before reusing a range the command list records an [aliasing barrier](https://learn.microsoft.com/windows/win32/direct3d12/using-resource-barriers-to-synchronize-resource-states-in-direct3d-12) and clears the backed levels, including the packed tail. This prevents a missing write from exposing old pixels. Reuse can allocate a separate 4 MiB zero-filled upload buffer that lives for the process.

## Reading the log

With the switch enabled, search the periodic log for `physical mip pool`.

| Field | Meaning |
| --- | --- |
| `placed` | Streamed handle descriptions that skipped the pool before reservation |
| `probes` | New reservations that passed the pool capacity check |
| `throttled` | Requests skipped because of the four-frame limit |
| `no_room` | Requests declined by the capacity check |
| `fallback` | Candidate reservations that returned to the placed allocator |
| `added_ranges` | Additional ranges mapped on existing textures |
| `mappings` | First-use mapping calls issued to the graphics queue |
| `committed_bytes` | Current size of the pool's tile heaps, including free space |
| `held_bytes` | Tile ranges currently held, including those awaiting retirement |
| `heaps_created`, `ranges_reused` | Cumulative heap creation and range reuse counts |

The two byte counters exclude the upload buffer, ordinary placements and driver allocations. Check total device memory separately. Check `added_ranges` to distinguish in-place growth from first-use mappings.

## Verification

Run the following PowerShell checks in a disposable process on a tier 2 or higher D3D12 device. Each hardware case starts a separate test process because the device, capability cache and retirement queue are global.

```powershell
$env:JAXE_PRELOAD_THREADS = '24'
$env:JAXE_MIP_TILES = '1'
$cases = @(
    'texevents::complete_and_compact_handles_keep_placed_storage'
    'texevents::native_shape_selects_tiles_only_for_a_missing_host_prefix'
    'host::mip_tiles::tests::queued_writes_copy_and_retirement_isolate_recycled_tiles'
    'host::mip_tiles::tests::exhaustion_falls_back_before_publishing_a_texture'
    'host::mip_tiles::tests::nonaligned_standard_level_survives_roundtrip_with_its_packed_tail'
    'host::mip_tiles::tests::packed_tail_churn_reuses_one_heap_across_four_submissions'
    'host::mip_tiles::tests::growing_to_full_and_shrinking_preserves_standard_and_packed_levels'
    'mips::only_growable_handles_can_spend_the_frame_reservation'
    'host::mip_tiles::tests::adds_a_physical_level_on_the_same_resource_and_preserves_tail'
    'host::mip_tiles::tests::override_clear_preserves_streamed_detail_after_growth'
    'host::mip_tiles::tests::override_clear_preserves_the_unchanged_suffix'
    'host::mip_tiles::tests::override_waits_until_in_place_growth_has_published'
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

Before in-place growth, the native RX 9070 XT 2048 × 2048 BC7 test requested first levels 0, 1, 6, 9, 10 and 11. All six used ordinary placements. The 2 × 2 and 1 × 1 cases each required only 4 KiB. Simulating a device without unaligned BC support exercised the pool through the regular layout and submission code. Two packed levels shared one 64 KiB range. Four successive submissions of 16 such textures each used one 1 MiB heap in total, recycled 48 ranges and left zero live tiles after retirement. The empty heap remained available for reuse. A 2052 × 2048 texture starting at the 513 × 512 level used 576 KiB of tile ranges and retained both the standard level and the last packed level in readback. A separate forced growth and shrink test held two 384 KiB ranges in a 1 MiB heap and compared the first and last BC7 blocks after copies through a full texture. The forced layouts exercise correctness only.

For a gameplay comparison, use the same release executable, isolated copies of the same Play save and starting caches, 24 workers, identical graphics settings and the same uncapped route. Compare A with the switch off and B with it on, without warmup. Record mappings, memory, frame-time tails, hitches and stability. Check texture detail, streaming transitions and pop-in separately. A run with zero mappings measures the bypass path only.
