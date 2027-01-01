# Lens effects and lighting diagnostics

## Enable the effects

Open **Detail > Lighting & effects > Lens effects** in the launcher. Choose a look and start the game. If you already have the game open, restart it to apply the choice.

| Choice | Result |
| --- | --- |
| Native | Use the original halos, starbursts, ghosts and bloom. |
| Soft | Use 65% light halo strength, 65% strength per starburst pass, 50% lens ghost strength and softer bloom. |
| Custom | Show separate controls for starbursts, lens ghosts, bloom and the two experimental precision and exposure options. The launcher remembers these values when switching presets. |
| Focused | Default. Keep softer starbursts near the center, suppress colored ghosts and limit the glow around bright lights. |

Use **F10 > Picture > Lens flare intensity** to fine-tune the master level during play. It stays independent of the selected look. For the original flare intensity, choose **Native** and set the intensity to **100%**. If the launcher says the RX 6000 engine lacks support, select **Graphics > Memory and stability > Engine > Newest** before selecting a look. The fog guard and invalid pre-exposure correction are automatic.

### Focused

Focused is on by default in the launcher and engine. When upgrading, profiles with the old Native defaults switch once. The older launcher saved Native even if you never touched it, so an explicit Native choice with all the old defaults looks identical. Saved Soft, Custom and Native with lens tweaks keep their choices. Select **Detail > Lighting & effects > Lens effects > Native** and restart to opt out. The launcher remembers this choice.

Pan past a lamp at night. The long streaks fade as the lamp moves away from the center. A visible light can still illuminate the road. Use **F10 > Picture > Lens flare intensity** to fine-tune glare during play. Focused also applies this slider to the final glow, including the glow around signs.

Focused weights each bright sample before the streak spreads. Both blur families use 65% strength near the center, with a smooth fade from 4.5% to 18% of the source image height. The radius uses the source texture's aspect ratio. This controls camera aim. A centered lamp still relies on the existing light and visibility calculations for its physical facing. The effect cannot identify a freezer or distinguish a centered headlight seen from the side by itself.

The preset uses 65% additive halo intensity, disables lens ghosts and applies a color-preserving rolloff to the separate bloom addition. Local darkening reduces that addition further. The maximum added channel before tone mapping is 0.14 at full intensity and normal exposure. This does not cap the underlying scene or adjust exposure. Use the matching engine and shader pack. A missing Focused shader produces a warning and leaves final bloom unchanged.

## Player behavior

* **Lens flare intensity** defaults to **100%** in the launcher and F10 Picture on title build 1.0.2.1. It scales both the frame's flare intensity and the light halos drawn separately by `PS_corona`. At 0% lamps, beams and reflections stay visible. At 100% the selected look is preserved. Cancel restores the prior setting.
* To compare, park facing a bright streetlamp at night and switch between 100%, 0% and 50% in F10. Watch the halo against the dark background. **Soft** and **Custom > Bloom > Soft** apply a 65% halo multiplier before the slider, so a 50% slider gives 32.5% of the original additive halo. These percentages describe the effect before tone mapping.
* A development launcher Profile that wrote 50% migrates to 100%. If an old settings file and the launcher's previous write both say 50% with no recorded manual pick, that case is indistinguishable from the old default. Explicit launcher picks, F10 changes and unowned settings are preserved.
* RX 6000 **Auto** with package 3 uses the current executable and retains the RX 6000 shaders. The lens controls work there and on **Newest**. The legacy **RX 6000 build** lacks the controls. The runtime still checks the title version and hook installation.
* The fog correction checks the native code length and FNV key of the tile classifier before modifying its four instruction ranges. It drops padding coordinates before list reservation. The implementation and decoder tests adapt [LARP aa41b84c](https://git.larpcity.xyz/larpcity/larp/src/commit/aa41b84cf318b7228f52b4afb987dc0d8dfa71b8/crates/larp-shader/tests/fog_tile_bounds.rs) under GPL-3.0-or-later.
* FSR and DLSS keep finite positive pre-exposure. Zero, negative, infinite and NaN inputs use 1.0. Occurrences are counted by category and logged at powers of two.
* The Native lens preset keeps the game’s original glare, ghosts and bloom. The AMD lamp workaround and rendering fixes apply independently.

## Experimental night glow filter

The filter is **on by default** for supported FSR sessions from 20:00 through 05:59 on the in-game clock. Keep your current sharpening and lens preset. It requires the weather fix, enhanced barriers, compatible motion vectors and the original visible bloom pass. Look for `motion-tracked headlight glow active` in the engine log.

After FSR creates its first context, a background thread prepares the filter. Until the log shows `headlight filter ready`, the game keeps its usual bloom. The filter starts once it has matching motion vectors at night. If preparation fails, the usual bloom stays in use for the session.

To disable the filter, enter `JAXE_STEADY_HEADLIGHTS=0` in **System > Advanced switches** and restart. Remove the switch and restart to restore automatic behavior. An existing `JAXE_STEADY_HEADLIGHTS=1` keeps the same nighttime behavior.

The filter looks for pairs of compact lights moving together. It tracks brightness separately for each side and adjusts existing highlights in the first visible glow image. On FSR 4, a bright pair can also be tracked by both screen positions when motion vectors disagree. Each bulb uses its own last two glow readings to smooth brief flashes while preserving sustained differences in brightness. A bright approaching lamp responds faster when both readings confirm the change. Near a screen edge, a single bright white light can be tracked if its motion is consistent. A gap resets the filter. It never writes to the upscaler output, exposure or beam textures. Screen position and color are clues only. Some pairs can escape detection and an unrelated bright pair can qualify.

To compare, drive toward traffic and past overhead signals. Watch the ends of turns, lamps disappearing behind poles, reflected light and the pools on the road. With recording enabled, **Glow before correction** and **Visible glow** show the same frame at the filter input and output. **Displayed frame** shows only the final image.

## Record flickering headlights and traffic signals

The lamp recorder is off by default. It leaves the upscaler, exposure, glow and beams unchanged. To compare the [headlight circles](https://github.com/JaxeMaster/Jaxe/issues/1085) or [traffic signals](https://github.com/JaxeMaster/Jaxe/issues/435) in motion, keep your current upscaler. For a matching display capture use SDR with frame generation off.

1. Create a local folder with at least 300 MiB free per burst. Under **System > Advanced switches**, enter `JAXE_LAMP_TRACE_DIR=D:\LampTraces` using your folder's absolute path. Restart Jaxe.
2. Keep the lights near the middle of the screen, slightly above center. Press **Shift+2** while the lights pulse. The clipboard screenshot still works. Jaxe saves up to 64 engine frames in a new `lamps-…` folder. Another press during a burst only requests the screenshot.
3. Open [lamp-trace.html](../../tools/lamp-trace.html) locally and choose that single folder. Scrub to a good view and click both bulbs. Check that the markers follow them. A sign, crossing car or pole can fool the tracker. Click again to start a new pair.
4. Compare the HDR source peak, the sum of the glow around each light and the displayed halo. If only the glow pulses, examine the bloom reduction. If only the displayed halo pulses, examine later rendering and other lights in the ring. A trace alone cannot establish the cause.

The recorder targets the original visible bloom pass with enhanced barriers. It reads a 1024 × 320 RGB9E5 or RGBA16F source crop, a matching half-size R11G11B10F glow crop and, when available, an RGBA8 screen crop. The source may already include upscaling. The viewer matches engine frame numbers and adjusts for different render and display sizes. Unsupported passes and busy writers can leave missing frames. Captures contain game imagery and may include overlays. The viewer reads them locally.

Capture adds GPU copies and disk writes. Keep it out of performance tests. Remove `JAXE_LAMP_TRACE_DIR` and restart to disable it.

## Flicker on approaching vehicles with FSR 4

To try the experimental fix, keep **Graphics > Upscaling > Upscaler** on **FSR** and **FSR version** on **4.1 (FSR 4)**. Add `JAXE_FSR_HIGHLIGHTS=1` under **System > Advanced switches**, then restart. Look for `FSR 4 HDR highlight compression recorded` in the engine log. Remove the switch and restart to undo it. Sharpening and flare intensity keep their selected values.

On the RX 9070 XT, the player saw approaching headlights flicker with FSR 4.1.2 and stay steady with 3.1.6. A nighttime test with highlight compression made 4.1.2 look steady to that player. The test used Series X, 2560 × 1440, default render scale, sharpening at 1.0, flare intensity at 100% and frame generation off. Traffic varied between runs. Neither version bound a reactive or transparency mask.

The switch adds one compute pass on the linear HDR output of FSR 4 before the game's tone mapping. It reduces extreme brightness peaks across the image, including other light sources and reflections. This can change bloom and the brightness of traffic signals. It needs a single-mip RGB9E5 output and GPU support for typed reads and writes. It stays off by default. It leaves FSR 2, FSR 3, other upscalers and SDR input alone. The linear HDR input flag is independent of the display's HDR setting.

For the previously tested fallback, select **FSR version > 3.1 (FSR 3)** and restart. **Auto** requests 4.1. The installed runtime determines the exact version.

Keep the lens preset and flare intensity fixed. With frame generation off, park facing traffic at night. Watch each lamp, its halo and the beam on the road separately. Compare the same camera and resolution with FSR on and off. Check a stationary lamp and a daytime drive as controls.

FSR uses reactive and transparency masks to decide how much of a previous frame to keep. When a mask uses a separate texture for a different format, Jaxe refreshes the copy before changing the source texture’s state. If the copy fails, FSR runs without that mask for the frame. A failed color, depth or motion input skips the dispatch. The next valid frame starts fresh history for both FSR and frame generation. These checks are automatic and leave the lens controls alone.

With `JAXE_OPTICS_TRACE` enabled, find `optics FSR` in the engine log. The six `aliases` entries cover color, depth, motion, exposure, reactive and transparency in that order. `Copied` means a separate view was prepared. `Failed` marks an unusable input, including a conflict with the output. Check `reactive` and `transparency` for actual presence. A slot can read `Direct` when the game supplied no texture. If both masks are present and direct throughout a flicker, investigate another cause.

The copy order and failure handling draw on [VGLALALA’s VODKA change](https://github.com/skuza-oss/vodka/pull/3606) and [LarpCity’s FSR work](https://git.larpcity.xyz/larpcity/larp/commit/3e602471c3dae6c6d4d3a67ad089ed9ca4280a49).

## ZonX 1.3.3 changes

The **Newest** engine includes the [ZonX 1.3.3 rendering and frame pacing changes](https://github.com/zounio/ZonX/commit/539c2dcd5d8b674de360ce15c577672fd29dea51). The separately distributed RX 6000 engines are unchanged.

On AMD, Jaxe skips the car lens alpha prepass (`3f1c61d954b46f31`) to address sparkling pixels on headlights and taillights. The game still draws the lenses and the light beams. The workaround applies to all three lens presets. To compare it, enter `JAXE_AMD_SKIP_LENS_PREPASS=0` in Advanced switches and restart. Keep the same car and camera position. Compare the lamps at noon and at night, then check the beam on a nearby wall.

On game build 1.0.2.1, **Detail > Reflections > Ultra** selects full-size car paint, High global illumination and the matching reflection shaders at startup. Glass and water each have a separate full-size option. Restart after changing these settings. Leaving Ultra restores the saved GI preference. Full-size reflections can increase GPU load. Other Radeon lighting options remain independent.

The launcher enables ordered queue submission on a worker, dependency-checked groups and asynchronous paging of committed read-only textures. It retains the normal creation path if a driver rejects paging. Only compatible graphics buffer uploads with explicit transitions can join the game lists. Mixed uploads and card checks retain their fence boundary. The worker drains before presentation, queue release and blocking fence waits. GPU timing disables it.

To compare frame pacing, use the same route at the same resolution after shader warmup, with frame generation off. Check frame times and slow frames alongside missing textures, shadow flicker, geometry and fire effects. The first run may rebuild cached translations. No performance gain has been measured for this Jaxe build.

| Advanced switch | Effect after restarting |
| --- | --- |
| `JAXE_AMD_SKIP_LENS_PREPASS=0` | Draw the original AMD lamp prepass. |
| `JAXE_SUBMIT_AHEAD=0` | Submit on the calling thread, including Jaxe’s usual submission merging policy. |
| `JAXE_SEND_AS_PREPARED=0` | Keep each submission together ahead of memory waits. |
| `JAXE_FOLD_SENDS=0` | Keep the upload signal boundary. The alias `JAXE_COALESCE_SENDS=0` also disables folding. |
| `JAXE_ASYNC_RESIDENT=0` | Create read-only textures resident. |
| `JAXE_CULL_FIRST=0` | Restore the previous pipeline wait policy for depth and culling. |
| `JAXE_GI_REFLECT_FIX=0` | Outside full-size mode, disable both temporal reflection rules and their extra group memory. An explicit `JAXE_REFLECTION_RULES=0` also disables them unless the new switch overrides it. |
| `JAXE_AMD_PLAIN_BRANCHES=0` | Disable branch normalization on AMD. |

The shader translator also separates AMD texture size queries with four character head exceptions, keeps 32-lane ballots and computed lane reads within their half of a 64-lane AMD wave, and raises the default iteration budget only for loops containing whole-wave sections. This targets missing fire pixels and long triangles from burning trees.

### Source and tests

The port adapts GPL-3.0-or-later code by zounio and the contributors listed in the [ZonX 1.3.3 notices](https://github.com/zounio/ZonX/blob/v1.3.3/THIRD-PARTY-NOTICES.txt). Credit goes to clancy-larp and its upstream contributors for AMD, wave, depth and fire fixes, DILIH and GimzzyLarp for culling detection, Gatewayzero and LarpCity #5706 via iceboerg00/larp-amd for the worker, iPixzl/larp a0267cf for residency and sousanamain/larp d89cfd7 for upload batching. Jaxe already carried joeytho’s full-size reflection option and the corresponding temporal program edits from VODKA and its contributors.

For an isolated hardware check, run `cargo test --locked -p jaxe-gpu --lib folded_upload_and_async_texture_on_device -- --ignored --nocapture` on a D3D12 device that supports asynchronous residency. This enqueues a committed texture and checks bytes copied across two lists submitted together. It does not evaluate the appearance of an in-game scene.

## Fog comparisons

**F10 → Picture → Detail → Fog resolution** defaults to 75% of the render
width and height on every GPU. Choose 100% for full resolution. Both use
the same two-pass smoothing filter.

Drag the slider or select it and use Left and Right.
Confirm the choice and restart the game. With an upscaler, 100% follows its input
resolution. A lower setting can reduce GPU work and memory use.

| Slider | Saved value | Fog grid |
|---|---|---|
| 37.5% | `off` | Original reduced grid |
| 50% | `on` | Half the render width and height |
| 75% | `75%` | Three quarters on each axis with smoothing |
| 100% | `100%` | Full render size with smoothing |

Existing `volumetrics_raymarch_resolution_unclamped` choices under `[untested]`
still work. New files list the key under `[picture]`. A missing key or
`default` selects 75%. Explicit values stay in effect across restarts and GPU changes.

At the same render size, 75% has about 2.25 times as many cells as 50% and 100% has
four times as many. Both add two depth-aware passes on compatible fog buffers.
They can cost GPU time and memory. The smoother skips unknown shaders, replacements,
unsupported texture layouts and incomplete reconstruction pairs. On RX 9000 it also
limits isolated blue spikes. An unsupported executable keeps the original 50% grid.
For a grid-only comparison set `JAXE_FOG_FILTER=0` and restart. Check the log for
`fog grid installed` and `fog smoothing recorded` separately. The second message
includes the actual texture dimensions. Compare lit mist against nearby foliage and
check motion and exposure over several sweeps. Particle spray may use another pass.

The grid options were inspired by [Joey and Doc's work in Sauce](https://git.gtahub.st/wearefreess/Sauce/releases/tag/1.5.0).
The depth and display-buffer approach follows [Darner Native and PengVIn](https://git.gtahub.st/TrustNo1/Darner/pulls/1301).
Jaxe uses its own startup calculation, command-list tracking and filter kernels.

The existing tile guard stays on. It rejects the padded row in an 80 × 45 grid before it can consume a slot in either list. This covers the open-sky case in [LARP #5522](https://github.com/leixner/LXlarp/pull/33) without extending every typed buffer view.

Jaxe applies the fog corrections by default to translated shaders. Custom replacements keep their own code and bindings. To compare modes, use **System → Diagnostics → Advanced switches** and restart after changing the value.

| `JAXE_FOG_FIX` | What changes |
|---|---|
| Unset or `1` | Both corrections on AMD. History alone elsewhere. |
| `0` | Original reconstruction and coordinate formats. The separate tile guard stays on. |
| `history` | The two classified passes and the High and Low passes clamp old lighting to one standard deviation around the new samples. They halve the history weight only where the current frame has no sample. |
| `coords` | On AMD, keep the packed tile coordinates as integers in the writer and both readers. Other devices keep their original bindings. |

This adapts [sanleesam's moving-beam work](https://github.com/skuza-oss/vodka/pull/4018) and [whiledos's packed coordinates](https://github.com/skuza-oss/vodka/commit/a0435c2f5880b18d138115a91befd166477cc617) under GPL-3.0-or-later. Only affected translations receive new cache keys. Leave raymarch quality, lighting and full resolution unchanged while comparing.

For outdoor sun shafts, hold the camera still with the sun behind trees, then pan past the same branches. Compare the edges of the beams against roofs and dark foliage. Watch for square patches that persist while stationary and trails that follow the camera.

Use one save with fixed weather and exposure, frame generation off and the same camera path. Compare a moving beam at night, a pole against a foggy lamp, then a slow pan past bright sky. Check stationary fog for additional noise or shimmer and look for missing tiles, trails and light leaking over silhouettes. The effect on [outdoor halos](https://github.com/skuza-oss/vodka/issues/4395) is unverified.

## Developer experiments

For diagnostics only, use the existing Advanced switches field (`Extra` in `jaxe.ini`) for a controlled run. Remove the entry and restart to restore normal behavior. Multiple entries use a semicolon between them. The launcher clears inherited JAXE variables on Play. With direct engine invocations, set the environment variables for that process. Keep the master at 100% when comparing individual passes.

| Entry | Effect |
| --- | --- |
| `JAXE_OPTICS_TRACE=1000..1120` | Log matching CPU draw and dispatch events for frames 1000 through 1119, upscaler settings, fallback occlusion answers and small floating-point readback completions. A diagnostics build also traces judged reads. `1` logs the whole session and can be expensive. |
| `JAXE_FOG_TILE_BOUNDS=0` | Disable the classifier correction for comparison. |
| `JAXE_FOCUSED_FLARES=0` | Disable Focused at startup. Direct launches default to Focused unless a script explicitly sets Soft or a valid glare or ghost strength. Set this switch to 1 to force Focused with manual strengths. Explicit starburst and ghost percentages override its gains. Family overrides still take priority. |
| `JAXE_MASKED_GLARE=0` | Zero RGB in only the eight masked blur programs. |
| `JAXE_UNMASKED_GLARE=0` | Zero RGB in only the eight unmasked programs. |
| `JAXE_STARBURST=65` | Give both families 65% per-pass RGB gain. Individual family values override this common value. |
| `JAXE_LENS_GHOSTS=0` | Zero only the ghost pass. All four gain parameters take integers from 0 to 100, default 100. Alpha and target writes remain present. A chain of passes can compound gains. |
| `JAXE_SOFT_BLOOM=1` | Use 65% light halo strength and the soft final shader. Bloom gain reaches one half at peak 0.28 after local scaling. If the RX 6000 pack lacks this variant, the loader can use the main pack's variant when both native final shaders match byte for byte for the selected vignette. Otherwise bloom stays native and the halo control still works. |
| `JAXE_GLARE_PRECISION=1` | Use a folded sine polynomial at the three unmasked jitter sites. |
| `JAXE_BLOOM_PRECISION=1` | Test a reciprocal residual correction at the pixel bloom weight site, offset 0x14c. |
| `JAXE_EXPOSURE_WAIT=1` | Order compute UAV accesses before the depth-weighted histogram accumulation dispatch. Adds no CPU fence. |
| `JAXE_UPSCALER_AUTO_EXPOSURE=1` | Request automatic exposure even if the title did not request it. Leaving the switch out follows the existing policy. A run that already uses automatic exposure will show no change. |

The precision experiments use sites identified in [Delphinium 4076722e](https://github.com/ranunculoideae/delphinium/blob/4076722edabe/crates/shaders/src/emit/lower.rs). The bloom knee follows the [FEFP experiment](https://github.com/atrawgn/FEFP/blob/3f8d3c38c093/shaders/replace/7c649c422f6208e4.pixel.hlsl). Each translator option enters only the affected program's rules digest. The translator source change itself can trigger an initial cache rebuild. Include both optional final shaders when packaging the release. They live at `shader-replace/soft-bloom/7c649c422f6208e4.pixel.dxil` and `shader-replace/vignette/soft-bloom/7c649c422f6208e4.pixel.dxil`. The standalone irradiance pack stages these files after verifying the historical manifest.

## Measure a run

Read `logs/settings-*.txt` for executable, SHA-256, engine stamp, profile, shader directory, settings and environment. The engine log identifies the final shader file. The [pass inventory](shader-map.csv) maps IDs to stages. Recorded work does not prove GPU completion. Small floating-point resources are exposure candidates only. A matching query fallback does not prove that the lamp consumed that answer.

Capture the same car, headlight color, beam, weather, location, distance and time in each build. Turn off frame generation. Repeat each stationary view after exposure settles. Move around the car separately from panning the camera. Include a lamp behind a pole, a wall, a distant street and a fog pan. A diagnostics build supports `JAXE_CAPTURE`, `JAXE_CAPTURE_FRAMES` and `JAXE_DUMP_TARGETS` for intermediate targets. Repeat without capture to check timing effects.

For SDR PNGs, create a CSV with one rectangular crop per lamp, camera pose and region. Use a separate run name for each repetition and zero-padded frame numbers. Adjust coordinates between poses so the same physical region is measured. Example coordinates below are illustrative.

```csv
run,lamp,angle,region,x,y,width,height,frames
main1,left,0,core,820,514,12,8,front/*.png
main1,left,10,core,827,516,12,8,angle10/*.png
main1,left,0,streak,840,514,48,8,front/*.png
main1,left,10,streak,847,516,48,8,angle10/*.png
```

Run `python tools/measure_optics.py shots.csv > result.csv` with Pillow installed. Include separate halo, ghost, wall and background crops. Mean, temporal standard deviation and head-on ratios use linearized sRGB luminance. Bright pixels use a 0.25 threshold by default. Edge and flat deltas use a fixed first-frame mask. Parity delta compares alternating sequence means. Keep the scene static within a sequence. Tone-mapped PNGs cannot establish HDR radiance.

## Offline checks

* Run `cargo test -p jaxe-game -p jaxe-hle -p jaxe-gpu -p jaxe-shader --lib`, `cargo test -p jaxe-shader --test fog_tile_bounds`, `cargo check -p jaxe --features diagnostics` and `cargo build -p jaxe --release --locked`.
* Run `tools/test_flare_launcher.ps1 -Engine (Resolve-Path target/release/jaxe.exe)` from PowerShell. Tests use disposable INI files. Run `pwsh -NoProfile -STA -File tools/test_lens_effects.ps1` to exercise the WPF controls and the actual launch mapping offscreen.
* Run `python tools/test_optical_shaders.py <local-container-directory> --dxc <path-to-dxc.exe>` with the 89 programs in the inventory. Optionally add `--reference <pre-change-emission-directory>`. The tool validates translated DXIL without replacements, checks exact change sets and inspects optimized multiply guards for the three launcher masks. Local game containers are excluded from this repository.
* For final picture variants use the matching compiler's `dxil.dll` via `JAXE_DXIL`, the built replacement directory via `JAXE_SHADER_REPLACE` and `jaxe translate --validate --list`. Pass `--replacements target/shader-replace` to the shader test to check both vignette choices and both bloom modes.
