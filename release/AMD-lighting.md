# Radeon lighting and irradiance diagnostics for [#93](https://github.com/JaxeMaster/Jaxe/issues/93)

## Normal Play

Play and Compile Shaders automatically select Radeon lighting on RX 7000 (RDNA3) and RX 9000 (RDNA4) cards with at least 16 GB of detected VRAM. The RX 9070 XT benchmark used about 1.3 GB more VRAM with the fix. Cards with less or unknown VRAM stay opt-in. The graphics preset, ultrawide resolution and frame generation do not determine the selection.

- **Fixes > Lighting or shadows flicker (Radeon)** shows the setting for the next launch. **Turn off** writes `JAXE_RADEON_LIGHTING=0`, **Apply** writes `1`, and **Reset** removes the override so the hardware default applies again. Restart the game after changing it.
- Other AMD cards on the current engine can opt in. The separate RX 6000 engine, custom shader directories and non-AMD cards keep their own paths.
- While lighting is active, the launcher ignores conflicting overrides for guarded shaders, synchronization and alias sharing. In particular, enabling all fast compute replacements would overwrite the two FinalGather and two history shaders. The launcher retains `JAXE_FAST_COMPUTE_SHADERS=b1317a69b11072be` in that case. Unrelated hash lists and explicit fast compute Off still work.
- The Fixes page and launch summary identify ignored switches. They remain saved for use with Radeon lighting off. Check `logs/settings-*.txt` for `JAXE_RADEON_LIGHTING=1`, `JAXE_IRRADIANCE_GUARD=1` and `JAXE_ASYNC_COMPUTE=0`. Alias sharing defaults to off at 16 GB and above even when lighting is off.
- Normal Play keeps the player's graphics settings, FPS cap and compiler worker selection. It uses five recording workers. It leaves the driver's conservative automatic shader worker limit intact. The diagnostic shortcut deliberately changes these settings for reproduction.
- On RX 7000 and RX 9000 cards with at least 16 GB, **Direct buffer objects → Auto** requests direct writes to eligible buffers while lighting is active. Saved **Off** settings stay off. Select **Auto** to try direct uploads on an existing installation. Copies use the graphics queue. You can compare the two changes independently with `JAXE_OBJECT_DIRECT=0` and `JAXE_COPY_ON_GRAPHICS=0` in Advanced variables.
- The allocation readbacks stay active even when their log lines are filtered. For a short capture, set `JAXE_LOG=info` in Advanced variables and restart. Remove it afterwards. Four records per active frame can grow the log quickly.

## What was missing in v2026.12.17.1

The tag included the code from [#109](https://github.com/JaxeMaster/Jaxe/pull/109), including the updated shadow sources. The public ZIP used the ordinary RX 9000 preset. It omitted the standalone launcher, its executable and its shader directory. Normal Play never set the guard or allocation trace, and the ZIP lacked the guarded temporal shader. The standard fixed-parity files also lacked the capture's clear and age flags. Checking source presence or comparing only shader hash names misses these differences.

The normal release now shares the existing executable, shader directory, descriptors and both committed-hit fixes. Cargo adds eleven programs under `bin/shader-replace/radeon-lighting/` once packaged. The GPU loader selects six root substitutions by filename, takes the static FinalGather and history programs from this directory, and retains the ordinary root's view and interface declarations. The guard looks up its measured variant relative to the selected history program.

| Programs | Build requirements |
| --- | --- |
| `4e816e1ef600ddcf`, `559d9f0184e15fe3`, `b1eb5db361c10621`, `c07823591d4c66c0` | Shadow fixes built with the capture's newer DXC |
| `f22a76fcb967ee59`, `f607780aa8e502d0` | Reference traversal and irradiance control with `-Dprecise=` |
| `finalgather-static/{2dc364df5d3278b8,940c2635dc1312f4}` | Fixed parity, GI clear, half clear and age guard together |
| `lighting-history/{34fb51b8a0312e82,f0c91b4d2578f5bf}` | Temporal history and corrected normals with half clear |
| `lighting-history/stability/34fb51b8a0312e82` | Half clear, lighting stats and irradiance guard together |

## Build and verify the release

Use a clean Windows checkout. The measured compiler pair is Windows SDK 10.0.26100.0 DXC 1.8.2502.11 for the ordinary set and DXC 1.9.2609.5 for the four shadows. Point the second path at your local installation. Without `JAXE_LIGHTING_DXC` the build uses the ordinary compiler for both. Such a build needs separate validation.

```powershell
$env:DXC = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\dxc.exe'
$env:JAXE_LIGHTING_DXC = 'C:\tools\dxc-1.9.2609.5\bin\x64\dxc.exe'
cargo build --locked --release -p jaxe
$reference = .\tools\stage-irradiance-limit.ps1 -SdkDxc $env:DXC -VerifyReference
.\tools\test_lighting_launcher.ps1 -Package $reference
```

Package the new executable, `release/jaxe.ps1`, `release/Jaxe-Irradiance-Limit.cmd` and **all** of `target/shader-replace` recursively under `bin/shader-replace` alongside the usual runtime files. The standalone reference directory is for comparison and does not go in the public ZIP. Extract the actual candidate ZIP into an empty folder. Run this from the build checkout, with the path pointing at the extracted folder containing `jaxe.ps1`.

```powershell
.\tools\test_lighting_launcher.ps1 -Bundled -Package $unpacked -Reference $reference
```

The test checks the ordinary Play settings, opt-out, manual overrides, hardware selection, old engine, diagnostic profile and packaged bytes. This revision has 183 files in the release shader tree and matches 162 of the standalone files. The other seven are two non-static FinalGather and five diagnostic counter variants that normal play never requests. The 169-file reference manifest for the December 17 capture is `52e3109f30797f38b7cf9e9a0e9cc173b1474ac1e2c9534e36cf1247279d03c3`. Only the two committed-hit gather shaders changed from the December 16 capture. Review any future digest change against the per-file manifest.

## Reproduce the observed profile

Close the game. In a configured release, select 1440p, FSR 4.1 Ultra Quality, default GI, RT on and frame generation off. Run **Jaxe-Irradiance-Limit.cmd** or `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\jaxe.ps1 -NoGui -IrradianceLimit`. The latter always uses the bundled path. A separately staged profile also works and the shortcut prefers its dedicated script when present. To return to ordinary settings, close the game and use Play. To disable the default lighting changes as well, use the opt-out above.

The shortcut selects the new engine, 24 shader preload workers, five subrender workers, uncapped frame rate, default title TAA, default directional shadows and reflections, default motion blur and 0.4 sharpening. As in the original run it leaves local shadow quality and the global texture LOD scale untouched. It also disables alias sharing and omits the newer RX 9000 memory and graphics-copy overrides. It keeps the saved resolution, upscaler, frame generation and RT selections. The observed machine used an RX 9070 XT, Series X settings, 2560×1440, FSR 4.1 Ultra Quality, default GI, RT on and frame generation off. The shortcut sets info logging, including in shells that inherited a different `RUST_LOG`.

## What runs

- **Ordering.** Use the ordered graphics queue, the main branch's enhanced-barrier order fix, current-frame ray tracing structures, local shadow isolation, and synchronization around FinalGather, the probe chain and reflections. Keep RT fast trace off.
- **Shaders.** Select both fixed-parity FinalGather variants with inactive-output clears and age checks. Use corrected material normals, temporal GI history and half-resolution clears. Keep the signed reflection guide, resource matching, spatial and temporal rules and the Radeon outlier filter. The two reference shaders `f22a76fcb967ee59` and `f607780aa8e502d0` use the tested compiler flags. Alternative nearest-first traversal and the separate recovery experiment stay off. Only `b1317a69b11072be` is selected from fast compute.
- **Irradiance guard.** `JAXE_IRRADIANCE_GUARD=1` tracks pairs of shadow-trace dispatch arguments. The guarded temporal replacement checks for an extreme workload switch and validates history before changing lighting. Its counters distinguish eligibility from pixels changed. The profile does not impose a minimum work count.
- **Irradiance trace.** `JAXE_IRRADIANCE_LIMIT_TRACE=1` and `JAXE_LIGHTING_MONITOR=1` capture the 88-byte count table before and after the allocator, table update and both scheduler calls. The allocator and update also sample byte 28 of each declared constant source when readable. Each copy group has GPU barriers on both sides. The extra copies, ordering and logging can affect timing. Removing them changes the experiment. Keep the wider probe chain off because it takes precedence over this trace.

## December 17 gameplay result

On the RX 9070 XT the player reported visible flickering with the stock release and no visible flickering with the staged profile using the same official executable. In the five minutes beginning with the first allocation record, the monitor sampled **16,147 frames** with **zero severe dark events** and 168 candidates. All **11,896** allocation groups had one allocator, one update and two scheduler calls. Both sampled limit sources agreed in all groups. The analyzer reported zero missed, full or failed readbacks. Some frames have no allocation group.

The two sessions differed in settings as well as GPU work. The monitor can miss localized changes. Test ordinary Play separately against the shortcut before release. Keep the same save, camera sweep, time of day, graphics settings, cache state and duration. Compare a stock opt-out run, normal Play and the diagnostic shortcut. Record visual results, severe events, frame times, memory pressure and GPU resets. If simplifying the profile, vary one factor at a time, especially GPU copies versus log output.

## Check a run

Check `logs/settings-*.txt` for the expected switches. With info logging, the bundled path should report `guarded=true`, both static FinalGather variants, one fast addition, 91 usable replacements and zero refusals on this revision. A loaded variant alone cannot establish that its descriptor limits and private counters passed at runtime. Look for `AMD irradiance guard: temporal shader bound`, `AMD irradiance allocation`, the shader replacement count and any rejected bindings in `logs/run-*.log.err`. Use the analyzer on that file.

```powershell
$log = 'path\to\run.log.err'
python tools/inspect_lighting.py $log --summary
python tools/inspect_lighting.py $log --irradiance-limits > limits.csv
python tools/inspect_lighting.py $log --guard > guard.csv
```

Allocation rows join by submitted frame and count-table allocation. A complete row has one allocator (`7f29f243f0128590`), one virtual-table update (`5ff1c28eb25904c0`) and two scheduler calls (`29cb081b31c4db70`). The analyzer checks the allocator against the lesser of the request count and source limit. It compares slot 15 with the observed rounding to groups of 32, bounded by the request count. This relationship is empirical. The source copy alone cannot prove which value a shader read from a separate scratch descriptor. Missing measurements stay blank. A blank dark-region count means there was no matching detailed picture report.

Severe detections require at least 20 dark regions, more dark than bright regions and peak change of at least 0.12. Detections within three frames are grouped. Other reported candidates include smaller changes and movement. A quiet log can miss localized changes.

## Observations

Two five-minute gameplay windows used the same 91 replacement shader hashes. The player could reproduce broad darkening in the earlier run and could no longer provoke it in the trace run. The two windows covered different gameplay and followed separate startups. The earlier session ended in a GPU timeout after its measurement window. The cause of the timeout is unknown.

| Measure | Sorter and guard | Same profile with allocation trace |
| --- | ---: | ---: |
| Sampled frames | 12,882 | 15,466 |
| Severe detections | 90 | 0 |
| Candidate windows | 1,654 | 274 |
| Guard split reports | 511 | 0 |
| First dispatch empty in split reports | 44 | 0 |
| Mean reported frame time | 25.59 ms | 22.50 ms |

The trace captured 13,107 complete allocation rows in the five-minute window. Both readers reported a limit of 32,768 throughout. No request group with pending work received zero. The earlier build lacked source-limit instrumentation. Its split reports describe downstream workload counts.

This is evidence of reduced flicker in one session. It does not isolate a particular shader or establish a performance gain. For a controlled follow-up, hold scene, camera, cache state and settings constant and vary only the copy barriers and readbacks. Track the appearance of the original symptom alongside the counters.

## Further diagnostics

The following controls are for individual investigations outside the captured profile. The profile sets its lighting flags after reading launcher overrides. Use a separate launch for wider probe measurements.

Search the run log and its .err companion for `AMD lighting`. Use info logging. The monitor reads strips of rendered frames before the launcher overlay. It saves no pictures and cannot inspect interpolated frames created by frame generation.

### Reading a run

| Log entry | What it means |
|---|---|
| guards configured | Startup values for the monitor, detailed probes, optional synchronization, ray start correction and crash workaround. |
| recorded passes and interventions | Recognized shadow, denoise and indirect lighting dispatches, extra barriers, failed binds and prevented readback splits. These measure recorded work. |
| sampled frames | Samples read, busy slots skipped and candidate windows in the interval. One event can match multiple windows. |
| shader failures, rejected windows and pass samples | Per-shader bind failures, rejected windows due to menu/loading, image motion or gaps, and detailed sample coverage. A failed bind can include an intentional skip by the unbuilt ray-tracing guard. |
| possible flicker in rendered frame | First candidate per interval. Frame identifies the middle image. Lag gives spacing in frames. Dark and bright count changed regions. Peak is the strongest absolute luma difference in the sampled output. |
| candidate context | A rate-limited event summary including matching shader failures, FSR resets, motion and relative changes. The observation is a lead to investigate. |
| rolling sample | Measurements before, during and after that event. A missing measurement is unknown. |

The detector compares groups of three frames spaced 1, 4, 12 or 30 frames apart. It looks for at least three regions changing in the same direction while most of the view returns to its previous appearance. It rejects intervals with reported menu or pause activity, missing pictures, no recent lighting work or substantial edge movement. Camera movement is estimated from image edges and, with detailed probes, motion vectors. Moving lights and scene cuts can still trigger it. Small, slow or moving artifacts can be missed.

### Detailed probes

Enable `JAXE_LIGHTING_PROBES=1` for a diagnostic run. The GPU copies up to four thin strips from each supported texture into a bounded pool of up to 16 MiB. Readbacks can change timing. Check `coverage` for which signals were available. Missing or unsupported views and unavailable buffers can leave gaps.

- `exposure` is the first texel of an explicit exposure input when supplied. FSR internal automatic exposure may be unavailable. `pre_exposure` is the multiplier passed to FSR.
- `fsr_in` and `fsr_out` are sampled around the FSR call. `motion_px` is the median sampled motion vector magnitude after applying FSR scale.
- `shadow`, `indirect` and `denoise` identify shader families. The key includes the shader hash, table slot, entry and DXGI format. Only directly resolvable texture bindings with known state are sampled. The first two eligible outputs and up to two denoiser inputs can include auxiliary data. A packed R32_UINT value measures bit occupancy. Do not interpret it as brightness.
- `deltas` compare the middle sample with the mean of two similar neighbours, dividing by the larger of 0.05 and the absolute mean. The detector skips missing or inconsistent comparisons. The strongest pixel difference and the change in a strip average are different quantities.
- The history retains up to 150 frames. Logs include selected frames bracketing the event and allow 18 more frames for measurements to arrive. Recording and submission can fall on different frames. Repeated writes to the same binding yield one reported value per frame.

### Comparing runs

Use the same stationary interior view, settings and duration. Compare candidates per sampled frame and frame times. Check that the relevant passes ran. A quiet log alone cannot prove a fix.

| Switch | Default | Test |
|---|---|---|
| JAXE_LIGHTING_SYNC | 0 | Set to 1 to add synchronization before recognized lighting passes. Compare with detailed probes off. |
| JAXE_LIGHTING_PROBES | 0 | Set to 1 for the pass measurements above. Requires the monitor. |
| JAXE_LIGHTING_MONITOR | 1 | Set to 0 for a performance baseline without automatic frame sampling. |
| JAXE_RT_MIN_T | 1 | Set to 0 to disable the nonnegative ray start guard. Changes the shader cache key. |
| JAXE_KEEP_READBACK | 1 | Set to 0 to allow splitting texture readback submissions. Only affects live send-as-prepared splitting. |

Keep crash protection settings unchanged during comparisons. For suspected frame generation artifacts, compare the same view with frame generation off.
### FinalGather experiments

The normal path still translates both original shaders. For a test build, include the two compiled files from target/shader-replace/finalgather in bin/shader-replace/finalgather. Use the standard AMD descriptor heap. The switches are independent and default to off.

| Switch | Effect when set to 1 |
| --- | --- |
| JAXE_FINAL_GATHER_0 | Replace 2dc364df5d3278b8 |
| JAXE_FINAL_GATHER_1 | Replace 940c2635dc1312f4 |
| JAXE_REFLECTION_PROBES | With lighting probes enabled, sample up to two eligible inputs and outputs on reflection resolves 71883e40620a567a and 34992f2b65a789a5. This leaves shared memory and spatial filters unchanged. |

With the monitor and lighting probes on, hold the apartment view steady. Compare both switches off, then variant 1 alone, variant 0 alone and finally both. Keep GI, frame generation and RT unchanged. Verify "shader replaced" with each requested hash. A request alone does not confirm application. Compare the number of low-motion dips over equal durations. Repeat with probes off to check for timing effects.

The fg_atlas, fg_spec1, fg_spec2, fg_diffuse and fg_packed signals sample adjacent columns of the texture, including both checkerboard phases. These are strip averages across the resource and may include unchanged pixels. The fg_no_reservoir fraction measures metadata bit 7. A fallback may succeed even with this bit set. Missing or unsupported textures give no measurement. A correlated dip cannot establish the cause or confirm a fix.

Both experimental shaders are adapted from [Hyperport](https://github.com/mr-zetra/hyperport/tree/0202fa49292397e3921d0d4a879260f22ba10f9e/shaders/replace) under GPLv3. They include frame-dependent checkerboarding, atlas sizing from reciprocal width and missing-probe guards. Jaxe also skips reading the age buffer when the selected index is negative.

### Native TAA and shadow diagnostics

The advanced launcher switch JAXE_LIGHTING_TAA=1 requests game setting taa=1 with the selected upscaler unchanged. Without the switch Jaxe requests default, which may already resolve to 1. The standard post-load frame reset still runs. Compare settings logs and the same camera view with only this switch changed. The launcher writes the game settings file as usual.

With lighting probes enabled, the additional detector looks for a dip or rise in six or more shaded blocks with at least three stable bright references. It checks distances of 1, 4, 12 and 30 frames. A one-frame interval can catch alternating brightness. The original large-flash detector and frame recorder thresholds remain unchanged. Movement and animated lights can still produce candidates.

Each rolling sample includes recorded counts in shadow, shadow denoise and indirect order. All are command recording estimates. The shadow_without_denoise field lists frames with a recognized shadow dispatch and no bound 0ea6fac38d096770 dispatch recorded in the same interval. Recording can span presentation boundaries. Check repeated gaps and binding failures before drawing conclusions. A recorded pass does not prove correct GPU output.

Related work includes [El1xr ambient oscillation](https://github.com/bonemeld/El1xr/pull/393), [LARP-AMD game AA](https://github.com/iceboerg00/larp-amd/releases/tag/v2026.12.06-amd-4.5.1) and [Clancy-Larp native denoising](https://github.com/ka1qux/clancy-larp/commit/b607339d2d2024b9dea9a5d2d1fd643217482177). Jaxe lacks the ambient feedback pass and title denoiser disable switch targeted by those other patches.

### Local shadow isolation on Radeon

The implementation in local_shadow.rs adapts [VODKA PR 3392](https://github.com/skuza-oss/vodka/pull/3392) at revision 5201cd9fee055feb76cbd186931787dc0f1ceebd under GPLv3. This experimental workaround suspects an extra depth clear and depth-only draws on a separate command list. It does not establish that the game intended those draws to be discarded.

| JAXE_LOCAL_SHADOW_ISOLATION | Behavior |
| --- | --- |
| unset | Observe with detailed lighting probes, otherwise off |
| 0 | Off |
| observe | Log eligible auxiliary clears and matching depth-only draw counts without redirecting writes |
| 1 | Redirect matching full clears and depth-only draws to a command-list-owned private texture |

Qualification requires two consecutive submissions in distinct frames with the expected pair of depth shader combinations and matching game and host resource identities. Identification expires after three frames. Only a 1024 by 1024 single-sample, single-layer R16 typeless texture with a D16 view qualifies. If allocation fails the original target stays in use. Watch for missing local shadows as well as improvements. An isolation applied log records intervention, not visible success.

Compare observe and 1 while leaving all other options unchanged. Check whether candidate frames coincide with the darkening. Compare the same camera movement and stable scene with both modes. Keep crash protection and glass prepass defaults. A separate experiment, JAXE_FINAL_GATHER_SYNC=1, adds full barriers on the same command list before and after the two gather shaders. It does not synchronize independent queues. Leave broad lighting sync off for this comparison.

The optional replacement shaders now reject invalid fallback indices before diffuse and translucent reads and skip nonfinite probe depths. The existing ambient and sky paths remain active. No previous-frame color is injected. The lighting history line lists absolute empty fractions, which include cases where a spatial fallback is available. The normalized delta score has a 0.05 denominator floor. Do not interpret that score as a percentage change for small fractions. Integer occupancy is reported separately from diffuse luminance. Missing atlas samples remain unknown if the texture or its state cannot be safely resolved.

### Reflection diagnostics

Use JAXE_LIGHTING_MONITOR=1, JAXE_LIGHTING_PROBES=1 and JAXE_REFLECTION_PROBES=1 on AMD. Keep JAXE_RT=on. With JAXE_RT_FAST_TRACE=0, Jaxe reports build counts and preserves the game's original acceleration structure flags. For a fast trace comparison, turn Radeon lighting off with `JAXE_RADEON_LIGHTING=0` for both runs before switching fast trace to 1. Compare the same camera movement and resolution. Change one switch at a time.

JAXE_REFLECTION_SYNC=1 adds same-list barriers before and after the recognized reflection prepasses, temporal resolves, spatial filters, probe reflection resolve and ray-miss work. This can cost performance. Generic blur and history names are observed only. Named stages may be missing in stripped shader containers. The two temporal resolves, two prepasses and two spatial filters also have hash matches. Counts reflect recording, which can differ from GPU execution order.

The atlas sampler accepts combined shader-read state 224 for eligible non-depth textures on direct lists. Readback uses the resource's actual copy format. The _rgb9e5 label identifies native RGB9E5, a matching shader view, or a 32-bit unsigned output on a resource previously viewed through the RGB9E5 cast. A prior cast is evidence of use, not proof that every write to a reused texture is color. Unconfirmed 32-bit unsigned data uses _uint_occupancy and does not count as reflection brightness.

AMD reflection history reports dispatch counts and available packed-light measurements. AMD sampled light logs the fraction of sampled black pixels and whether sampled luminance was identical at the same binding on the preceding frame. Either can be normal. Missing samples are unknown. Multiple writes to the same binding can collapse into a single recorded measurement per frame. The sampler reads strips, not every pixel.

Run python tools/inspect_lighting.py PATH_TO_LOG to list low-motion events with stable neighboring samples, no reported reset or binding failure, and at least a 10% FSR input loss. Optional --start and --end use UTC log time in YYYY-MM-DDTHH:MM:SS format. The output uses the actual neighboring mean, unlike the bounded score in the raw log. Timestamps denote log emission and can trail the rendered frame.

### Reflection rules and checkerboard comparisons

JAXE_REFLECTION_RULES=1 enables the [vodka-rdna reflection rules](https://github.com/VGLALALA/vodka-rdna/tree/706416a850753b4217a851475c10a3bbea097ed1/crates/larp-shader/src/emit/by_hash) adapted under GPLv3. This switch couples the 4608-byte shared-memory allocation to the matching fill and read instructions for 71883e40620a567a and 34992f2b65a789a5. It also corrects the spatial filters ff6fdf23ce0b9048 and 63381c3250b287fa. Program size and FNV identify each binary. Both the changed code and allocation enter its shader cache key. The upstream symptom was periodic stripes at full reflection resolution. A half-resolution lighting dip needs separate verification.

JAXE_FIXED_PARITY=1 selects the finalgather-static subdirectory for whichever FinalGather replacements are enabled. The frame counter remains in the noise calculation. The checkerboard row selection uses tile and column only. Without this flag the replacements use frame-dependent row selection. Both replacement switches off uses the original translated shaders. Include both finalgather and finalgather-static from target/shader-replace in test distributions.

Spatial diagnostics prioritize table 1 and budget up to twelve eligible texture inputs and six outputs per spatial dispatch. The shared readback pool is capped at 256 buffers (32 MiB). For candidate integer mask inputs the _mask_bit2 measurement reports bit 2 occupancy. For RGBA16F outputs _hit_x reports channel X. These names do not prove the semantic meaning of each binding. Check consecutive samples for changes in history and mask coverage. Unknown state, depth-only resources, unsupported formats and exhausted readbacks can leave gaps.

### Checkerboard shadow and atlas tests

The shadow replacements follow the [OceanDrive checkerboard investigation](https://oceanport.site/SpaYco/OceanDrive/commit/ae52ef934f2856fab1c338436140a41980295920). In linear mode 559d9f0184e15fe3 writes the traced pixel and its reconstructed horizontal neighbor to both pools. Two shared memory barriers order the reads within its single Wave32 group. The full resolution variant 4e816e1ef600ddcf also mirrors its linear write. The nine-sample branches in b1eb5db361c10621 and c07823591d4c66c0 average the center and eight neighbors before encoding. The two-pixel packed path keeps its original layout.

Set JAXE_LIGHTING_DEEP=1 alongside JAXE_LIGHTING_MONITOR=1 and JAXE_LIGHTING_PROBES=1 for the additional checks. Both local test launchers set these flags. Discovery checks compute dispatches for 120 presented frames after each newly observed FinalGather atlas, then follows matching shader hashes. Expect extra CPU work during discovery. A matching UAV is a candidate writer. An indirect dispatch can run zero groups, a bound UAV can go unused, and a copy or an alias may fall outside this check. Compare atlas_writer samples with fg_atlas and fsr_in in the same frame. The probes only read eligible textures in known states.

For the checkerboard shader, possible_stale=true means one side of adjacent R8_UINT pairs changed at least 16 times and at least four times as often as the other side. The log shows counts around selected events, including the recovery frame. Natural edges and movement can cause an imbalance. Missing samples cannot establish stability. The checkerboard statistics do not identify a packed pixel's individual nibbles.

Run python tools/inspect_lighting.py with the run's .log.err path to summarize selected low-motion drops of at least 10% at FSR input. The report includes candidate writers and adjacent-pixel counts when available. Timestamps refer to log emission and can lag the sampled frame.

### Screen probe lighting tests

When using the launcher, set `JAXE_RADEON_LIGHTING=0` before testing the broad chain sampler. The sampler takes precedence over guarded temporal lighting and requires info logging, `JAXE_LIGHTING_MONITOR=1`, `JAXE_LIGHTING_PROBES=1`, `JAXE_LIGHTING_DEEP=1` and `JAXE_PROBE_CHAIN=1`. The sync switch also works independently. Neither switch changes the RT guard, the shader worker count or the upscaler.

| Program | Measurement |
|---|---|
| 11eeb27c2d15980d | Tile light buffer occupancy when available |
| f22a76fcb967ee59 | RT structure bindings and nonempty fraction of sampled 12-byte records at table 1, entry 11 |
| b48d48f8304e5bd3 | Miss pass recording and eligible texture views |
| 6bb493a39685ddcc | Injection input and output buffers, eligible texture inputs and before/after UAV samples |
| 8cb27ccf2d50c606 and 17e736204a05a105 | Matched atlas output or filter binding, with mip and before/after values |
| 51b2cf55e244b3f5 | Responsiveness filter recording and eligible views |
| 2dc364df5d3278b8 and 940c2635dc1312f4 | Atlas SRV samples by exposed mip, plus gather outputs |
| 34fb51b8a0312e82 | Jaxe's own temporal pass and its eligible views |

The [XTP investigation](https://github.com/MiamiGame/XTP/blob/32c20b0f7ab7f431266ab4ac36785f8843d921c7/docs/analysis/light-chain.md) motivated the pass selection. Its missing-light failure is a hypothesis here. The [VODKA temporal shader](https://github.com/skuza-oss/vodka/blob/60e4ffd275b137d62f52967b6cead63df72a98d3/shaders/replace/34fb51b8a0312e82.compute.hlsl) compiled with DXC but declares 31 space2 bindings. Jaxe's replacement interface cannot supply those tables. The test retains the translated temporal shader.

Run `python tools/inspect_lighting.py path/to/run.log.err --chain` to see the frames immediately before, during and after a dark burst. A question mark means missing data. Compare the same binding, offset and mip across frames. The prefix `atlas_writer` identifies matching resources. A UAV binding alone does not establish which pixels were written. SRV samples identify visible levels, not the LOD chosen per pixel. Counts and RT view status use recording frames, while readbacks use submission frames. Check adjacent frames when matching them.

The sampler keeps at most four strips of 256 records per buffer. It reports fractions of nonempty records or words. Nonzero records may be stale and zero records may be valid misses. The probes do not prove ray correctness or nonzero indirect group counts. A missing buffer, unsupported texture, unknown resource state or exhausted readback pool can leave a gap. The added measurements and synchronization can affect performance. Keep the scene fixed and compare the same settings before attributing a change to the test.

### Combined Radeon lighting experiment

When compiled with the optional ordered traversal and guard defines, the shader `f22a76fcb967ee59` uses a [Ravana-inspired](https://github.com/iamsandakelum/ravana/commit/0b3a5f5333e2f66ef9666b50505a0ddaa94541bc) loop for the first three queries. Each hardware query retains the native opaque bound. A nonopaque winner is presented to the existing material test. On rejection the next ray starts one float beyond the hit. A 16-step limit can miss deeper intersections, and coincident surfaces can tie. This mode may cost GPU time. All five sites support [committed-hit guards](https://github.com/DismalWraps/Palmline/blob/HEAD/shaders/replace/f22a76fcb967ee59.compute.hlsl). Sites four and five implement the [SandBar](https://github.com/SandBar-developer/VIctory-SandBar/commit/03cdd3b1cf48ba42af2ef4352d89b3a562ae2a6d) bound on the front-face minimum when a back face was committed.

The optional `JAXE_RDNA_REFLECTIONS=1` path adapts [Morfin 596682cc](https://github.com/xmorvay/Morfin/commit/596682cc8021a81ffb391efbd7da1a884211f5e5) under GPLv3. Both spatial hashes can supply Jaxe's R11G11B10 color and RGBA16F guide. The filter uses the guide's X channel as a distance estimate. The 71883e40620a567a resolve must read both textures on the same direct list. With tracking enabled, a verified unrelated compute dispatch may intervene. The pass uses private scratch, restores layouts and rebinds the title pipeline. Indirect work requires a single record without a counter and a GPU predicate checking nonzero dimensions. A recorded pass can still be predicated off. Look for `reflection filter recorded` and `reflection filter skipped`. This filter targets isolated bright glints. It cannot reconstruct missing indirect illumination.

Use `python tools/inspect_lighting.py <run.log.err> --chain` for three-frame bursts and rolling candidates. Changes show total ray records, changed records and changed counts for each of three words. The writes map indicates a difference between sampled before and after fingerprints. Equal fingerprints cannot prove an omitted write. UAV inventory identifies missing response and tile-light bindings. Chain mode allows 512 readback buffers (64 MiB payload) versus 256 normally. Pool exhaustion, missing eligible outputs and failed reads have separate counters. The measured and missed counts use different units and do not define a loss percentage.

On the prior run at frame 35629 the two spatial output strips and the resolve input were 58.2% below their adjacent-frame means. The resolve output was down 35.0%. Atlas mips 0 to 3 were +4.8%, +1.3%, -19.2% and -42.9%. Each comparison is within one binding. The strips do not cover identical texels across levels. These observations motivate checking mip generation and do not identify the cause.

### Lighting history experiment

The shader changes adapt [VIctory-MA 1de3870a](https://github.com/MahanYTT/VIctory-MA/commit/1de3870a90518994b3522251b2026c4656bb64ed) under GPLv3. The two new replacements map the upstream CBV, SRV, texture SRV and UAV sidecars to Jaxe's heap and byte-shift tables.

Look for actual shader replacement messages for both FinalGather hashes, 34fb51b8a0312e82 and f0c91b4d2578f5bf. A request can still be refused by runtime interface validation. The temporal shader discards invalid taps, normalizes remaining weights and zeros rejected colors before multiplication. The source change addresses stale lighting on inactive pixels. It has not been established as the cause of the apartment flicker.

The resource tracker stays on one direct list and one presentation frame. A verified unrelated compute dispatch can intervene. Missing pipelines, unresolved or indexed writes, replaced intervening programs, conflicting UAVs and graphics preparation invalidate pending work. Both resources must still be readable and bound at the opaque resolve. A recorded filter may still be predicated off.

Check `AMD reflection guide discontinuity` for changes of at least 25% in the guide X strip with the spatial input and output alongside it. `tools/inspect_lighting.py --chain <log>` groups responsiveness samples by recording dispatch ID. These IDs distinguish repeated writes and do not imply GPU execution order. `AMD lighting: unsampled outputs by shader and reason` includes input-only observations. No observed UAV is counted separately from failed copies. The reason is the last rejection seen for that dispatch. The fallback sampler looks for buffer outputs when no usable texture was found. Unknown states are never forced into a copy.

### Volume and reflection guide experiment

#### What the log measures

* `AMD tile-light output descriptor` records the actual resource dimension, format, width, height, depth and mip. Only the R32_UINT 3D output of 11eeb27c2d15980d uses the new volume readback. The capture takes four evenly spaced rows through all slices within the fixed 128 KiB budget. Width is reduced if necessary. Depth above 128 is unsupported. Per the [El1xr range decoder](https://github.com/bonemeld/El1xr/commit/fcf28ae02c5d738766448598d4a9b167abf2dcfe), all ones means empty. The low and high 16 bits give inclusive first and last indices. Reversed ranges are invalid. Mean span includes zeros for empty and invalid texels. A wider range need not mean more lights contribute.
* [Veloce's signed guide finding](https://github.com/MySlop/veloce/commit/7ce29ce65702403032fde70dfc746daa0829494e) only applies to the full-resolution RGBA16F guide. The filter uses absolute X only if that exact spatial output reappears as the opaque temporal resolve's table 1 word 16 SRV. Other filter variants retain positive-only checks. The strip estimates count finite nonzero full-resolution X magnitudes as hits and finite positive half-resolution X as hits. Zeros count as misses and nonfinite values are separate. They are proxies for ray outcomes.
* `AMD reflection filter GPU results` distinguishes dispatch readbacks, executed dispatches, bright outliers entering guide checks, rejected candidates and clamped candidates. Counts are for measured dispatches only. Zero executions with samples means predication skipped the filter. No samples can also mean no matched pair or exhausted resources. The GPU counters add synchronization and atomic operations.
