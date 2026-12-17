# Measuring RDNA 4 rendering and streaming

Two switches default to on for RDNA 4 adapters and off elsewhere. Set them in the engine environment before starting Jaxe. Use `0` to disable or `1` to enable. Restart between runs.

| Switch | Work avoided | Conditions |
| --- | --- | --- |
| `JAXE_SKIP_EMPTY_LISTS` | Submitting a closed title command list with no work | Keeps internal lists, barriers, waits, repeats, deferred work, HUD copies and value writes. Disabled during DRED, PIX GPU capture, GPU timing, Tracy and diagnostics builds. The allocator debug line reports empty lists skipped per frame. |
| `JAXE_FSR_BATCH_BARRIERS` | Separate barrier groups for independent FSR textures | Uses the same title layout tracking in both directions. Repeated resources, moved depth twins, pooled aliases and unrecognized states retain individual transitions. |

Other changes apply across adapters. Ray tracing reads whole descriptors, retains shared buffers once and reuses table uploads within a batch while the live snapshot is identical. The mip cache keeps up to 128 successful placements per calling thread and compares the full description, subresource and offset. The decoded storage cache reserves a pending key before copying bytes for its writer. Each destination still receives its own data.

## Device checks

Run these in a fresh PowerShell session with GPU capture and tracing off. The first test verifies fence advancement when every list is omitted, then checks a real barrier and list reset. The second compares cached and direct D3D12 placements. The last times synchronous submissions with 192 empty lists and one barrier. It includes a fence wait. The timings apply only to these operations.

```powershell
$env:JAXE_SKIP_EMPTY_LISTS = '1'
foreach ($fold in '0','1') {
    $env:JAXE_FOLD_BARRIER_LISTS = $fold
    cargo test -p jaxe-gpu --lib empty_title_submission_on_device -- --ignored
}
$env:JAXE_FOLD_BARRIER_LISTS = '0'
cargo test -p jaxe-gpu --lib --release cached_mip_placements_match_d3d12 -- --ignored --nocapture
foreach ($skip in '0','1','1','0') {
    $env:JAXE_SKIP_EMPTY_LISTS = $skip
    cargo test -p jaxe-gpu --lib --release time_empty_title_batch_on_device -- --ignored --nocapture
}
```

## In-game comparison

1. Compare the base commit and PR with the same release build options (`--features bench`), driver, save, lighting, texture budget and RT settings. Enable `JAXE_PERF_LOG=1`. Warm the pipeline cache. Use FSR Quality with frame generation off and no cap.
2. Compare each switch individually in off, on, on, off order. Keep barrier folding fixed. Mark a dense camera turn and a two-minute drive with Ctrl+F3. Compare median frame time and p99 from each run's `present_us` samples. Record stalls above 50 and 100 ms, GPU memory, dropped draws and texture arrival. Keep cold and warm storage runs separate.
3. Check shadows, moving geometry, depth edges, exposure and history resets after resizing. Repeat with frame generation on and check HUD placement. Treat missing draws, late textures, flicker or device removal as regressions regardless of timing.
