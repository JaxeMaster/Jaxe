# Experimental Radeon RX 400/500 compatibility

Leave the launcher on **Auto**. A recognized RX 460, 470, 480, 550, 560, 570, 580 (including 2048SP) or 590 uses the RX 400/500 card in the existing profile grid. Detail still follows available memory. The launcher exposes an opt-out under advanced switches. Set `JAXE_POLARIS_AUTO=0` to restore the previous enhanced-barriers requirement. Remove the override to restore Auto.

For **Auto** on Polaris, both Classic and Updated choose Series S, up to 1080p output and FSR Performance. Smaller displays use 936p or 720p. Each choice applies only while its setting follows the profile. For example, selecting Monitor keeps the monitor size without changing the console setting. Changing adapters re-evaluates the defaults. The separate standard benchmark preset still has its own fixed settings.

The engine also detects the adapter on direct launches. It keeps scanning for an enhanced-barrier device before accepting a Polaris fallback. The fallback needs an AMD hardware adapter, a matching RX model, a successful feature query explicitly reporting no enhanced barriers and the command-list interface used by Jaxe. A failed feature query or an unsupported unrelated GPU retains its existing diagnosis. Setting the switch to 1 cannot force legacy rendering on an RDNA card.

## What changes on a fallback device

- D3D12 resource states and ResourceBarrier calls replace enhanced layouts and barriers. Buffer state tracking is local to the command list. Legacy mode keeps both queues and their fences, using direct lists for both so texture transitions can include pixel shader reads. Compute-only buffer transitions exclude index and pixel access.
- A compute pass writes triangle indices and attributes. An unpack vertex shader feeds the pixel shader. Indirect work uses a GPU preparation pass. Polaris normally uses 64 MiB of output scratch for up to 8,192 groups in one pass. The actual capacity also depends on the shader's output size per group. The input bound remains 4,096 records. Larger calls can still lose geometry.
- Unsupported rasterizer, blend and sampler combinations are adjusted at pipeline creation. Host ray tracing stays off even on a DXR-capable device forced into legacy mode. Listed ray queries return misses. Replacements requiring acceleration structures or the ray positions pool are excluded. Ordinary interpolated attributes use the rasterizer. Explicit barycentrics and vertex differences are approximations. Lighting, shadows and material details may differ.
- The benchmark counts each recorded emulated mesh call once, including a direct draw split across multiple scratch fills. Device removal diagnostics can mark argument preparation, compute and unpack draws separately.
- Translations and pipeline blobs are keyed separately. The existing native paths retain their profile settings and cache inputs.
- Polaris preloads known slow compute shaders when the title lists or creates them, even before a complete opening has been recorded. Workers also build missing cache entries for unseen `CS_RaytracingResolve` permutations and release those pipelines. Expect extra startup work on a cold cache.
- The bundled shader pack has seven Polaris variants for the distant shadow, checkerboard shadow, ray binning and particle collision passes. They treat rays as misses, so particles may pass through surfaces. A missing or mismatched variant leaves the guarded fallback in place. Fixed Wave32 replacements are excluded on Wave64-only adapters. Package the full `shader-replace` tree including its `polaris` subdirectory.

## Verification

### Legacy validation and geometry

On a failed command list close, save the first debug-layer error, list type and recent markers. Enable `JAXE_D3D12_DEBUG=1` for one run with Windows Graphics Tools installed. Confirm the log says the debug layer is active. Enable `JAXE_D3D12_DRED=1` for marker history. The first validation error may predate the failed list. Remove the diagnostic entries after the test. The device line reports the OPTIONS3 immediate-write mask. Unsupported list types keep the shared, CPU-zeroed indirect budget.

- Large streamed geometry uses committed memory by default on legacy drivers to avoid reserved-buffer copies. This can increase memory use. Directly mapped geometry, ray tracing and texture tiles keep their existing policies. Set `JAXE_POLARIS_WHOLE_GEOMETRY=0` to allow reserved buffers on eligible devices.
- The default `JAXE_POLARIS_MESH_CHUNKS=2` combines two 32 MiB chunks into one output. If allocation fails, the renderer reuses 32 MiB in two passes. Each pass gets an independent dispatch, draw and group ID range. Use `1` for the previous 32 MiB single pass. Values 3 through 64 request serial passes, each limited to 4,096 groups or the scratch capacity rounded down to a multiple of four. Extra passes cost time even when empty.

Test one override at a time and restart. Remove it to restore automatic selection.

### Experimental adjacent mesh draws

Pairing is automatic with the legacy renderer and noted command lists. Native devices ignore these settings. The second output is allocated on demand. A failed allocation or a layout requiring multiple passes keeps the two draws serial.

| Process setting | Behavior |
|---|---|
| Unset or `JAXE_POLARIS_PAIRS=1` | Try eligible pairs with two independent outputs. At default capacity the second adds 64 MiB only when needed. |
| `JAXE_POLARIS_PAIRS=observe` | Count candidate pairs and execute both draws separately. |
| `JAXE_POLARIS_PAIRS=0` | Use ordinary serial recording. |

Two adjacent, uncounted, single-record mesh commands must share a signature and argument buffer. The recorder keeps command order, never pairs across a list chunk, and refuses overlapping or out-of-range records. Only audited buffer-reading mesh programs and matching pixel shaders with no shader stores are candidates. Queries, partial lists, quad masks, missing color targets and unrecognized pipelines keep the serial path. The compute phase runs both jobs into independent outputs before either unpack draw. The two raster draws retain their original order.

Check the `Polaris adjacent mesh pairs in interval` log. `single_records` counts single eligible-format commands. The other fields count pairs. `observed` precedes host buffer, allocation and binding checks. `paired` counts recorded pairs after successful binds. The rejection fields identify the stage that kept a pair serial. Recording a zero-group command does not prove that geometry was visible. Compare totals over the same scene since recording and replay can cross a reporting boundary.

Start with observation. If there are candidates, compare the serial override and automatic execution in separate processes with matched starting caches. Check viewport validity, geometry in motion, missing draws, frame-time tails, VRAM and device health. Leave the switch unset for normal play.

### GPU timings and profile checks

For a diagnostic run, set `JAXE_POLARIS_TIMES=1` and leave `JAXE_CARD_TIMES` at its sampled default.
Look for `Polaris mesh GPU totals across marked lists` in the engine log. Each record reports GPU milliseconds and interval counts for indirect preparation, mesh compute and unpack drawing on one queue. The intervals include the transitions up to the next mark. Direct dispatches skip preparation. These are aggregate sampled times. Discard reports with dropped marks and leave extra timing disabled for scored runs.

When staging a forced drive with a simulated GPU, pass the host's actual RAM and logical thread count to the launcher. Verify the generated environment before launching. The launcher defaults to `JAXE_LAZY_COMPUTE=0` at 23 GB or more of system RAM. Lower-memory machines retain the targeted Polaris preload.

For a standalone FSR flyby, set `JAXE_FSR_PATH` to the staged `bin/fsr` folder, as the launcher does. Confirm the upscaler and camera hook in the log. A completed route without viewport samples is invalid.

Run the launcher tests in tools/test_rx6000_auto.ps1 and tools/test_auto_profile.ps1 with `-Wpf -Polaris` for the latter. Run the GPU and shader library tests. The ignored legacy WARP test checks transitions, copies and indirect arguments. In separate processes, use the private shader fixture with the polaris_mesh integration test (host feature) and the polaris_pipeline GPU test. The latter requires a compiled replacement directory.

For a diagnostic drive only, a build with the `bench` feature accepts `JAXE_SMOKE_POLARIS=1` together with `JAXE_DRIVE_BENCH=1`. The opt-out takes precedence. The launcher does not set the force switch. The hardware probe and ordinary Play retain automatic selection. This exercises the fallback on a newer adapter with its own driver and physical memory. It cannot verify a physical RX 580.

With the same two switches, run the ignored `polaris_smoke_disables_host_rt_and_uses_direct_lists` test alone to check device initialization without a game launch. With both switches unset, the ignored `polaris_keeps_picture_replacement_and_excludes_rt` test uses a native device and the bundled shader pack to compare replacement selection.

On an RX 580 2048SP, start with Auto and check the log for the Polaris legacy selection. Confirm the first rendered frame, then load a save and check geometry, hair, lighting, moving shadows, pipeline errors, device removal and a warm restart. Repeat with the opt-out and confirm the enhanced-barrier error. On a mixed system confirm the supported discrete GPU wins. Gameplay stability and performance on Polaris remain unverified.

## Sources

Adapted under GPL-3.0-or-later from [Vodka Legacy](https://github.com/cgz12345/vodka-legacy/tree/4ea86be0286022ec0e94050defc0d7f1314b88f1), including its [barrier translation](https://github.com/cgz12345/vodka-legacy/blob/4ea86be0286022ec0e94050defc0d7f1314b88f1/larp/crates/larp-gpu/src/barriers/legacy.rs) and [mesh and shader compatibility patch](https://github.com/cgz12345/vodka-legacy/blob/4ea86be0286022ec0e94050defc0d7f1314b88f1/patches/larp-nomesh-compat.patch). Credit to lucabae for [Polaris pipeline investigation](https://github.com/cgz12345/vodka-legacy/pull/144) and cicicitroen/pascal-gtx10 for ray-query miss lowering. Related reports include [Jaxe #368](https://github.com/JaxeMaster/Jaxe/issues/368) and [Old Wolf's RX 580 notes](https://github.com/bymsec/victory-rx580/blob/main/rx580/NOTES.md).
