# Lens effects and lighting diagnostics

## Enable the effects

Open **Detail > Lighting & effects > Lens effects** in the launcher. Choose a look and start the game. If you already have the game open, restart it to apply the choice.

| Choice | Result |
| --- | --- |
| Native | Default. Use the original halos, starbursts, ghosts and bloom. |
| Soft | Use 65% light halo strength, 65% strength per starburst pass, 50% lens ghost strength and softer bloom. |
| Custom | Show separate controls for starbursts, lens ghosts, bloom and the two experimental precision and exposure options. The launcher remembers these values when switching presets. |

Use **F10 > Picture > Lens flare intensity** to fine-tune the master level during play. It stays independent of the selected look. For the original flare intensity, choose **Native** and set the intensity to **100%**. If the launcher says the RX 6000 engine lacks support, select **Graphics > Memory and stability > Engine > Newest** before selecting a look. The fog guard and invalid pre-exposure correction are automatic.

## Player behavior

* **Lens flare intensity** defaults to **100%** in the launcher and F10 Picture on title build 1.0.2.1. It scales both the frame's flare intensity and the light halos drawn separately by `PS_corona`. At 0% lamps, beams and reflections stay visible. At 100% the selected look is preserved. Cancel restores the prior setting.
* To compare, park facing a bright streetlamp at night and switch between 100%, 0% and 50% in F10. Watch the halo against the dark background. **Soft** and **Custom > Bloom > Soft** apply a 65% halo multiplier before the slider, so a 50% slider gives 32.5% of the original additive halo. These percentages describe the effect before tone mapping.
* A development launcher Profile that wrote 50% migrates to 100%. If an old settings file and the launcher's previous write both say 50% with no recorded manual pick, that case is indistinguishable from the old default. Explicit launcher picks, F10 changes and unowned settings are preserved.
* RX 6000 **Auto** with package 3 uses the current executable and retains the RX 6000 shaders. The lens controls work there and on **Newest**. The legacy **RX 6000 build** lacks the controls. The runtime still checks the title version and hook installation.
* The fog correction checks the native code length and FNV key of the tile classifier before modifying its four instruction ranges. It drops padding coordinates before list reservation. The implementation and decoder tests adapt [LARP aa41b84c](https://git.larpcity.xyz/larpcity/larp/src/commit/aa41b84cf318b7228f52b4afb987dc0d8dfa71b8/crates/larp-shader/tests/fog_tile_bounds.rs) under GPL-3.0-or-later.
* FSR and DLSS keep finite positive pre-exposure. Zero, negative, infinite and NaN inputs use 1.0. Occurrences are counted by category and logged at powers of two.
* The Native lens preset keeps the game’s original glare, ghosts and bloom. The AMD lamp workaround and rendering fixes apply independently.

## ZonX 1.3.3 changes

The **Newest** engine includes the [ZonX 1.3.3 rendering and frame pacing changes](https://github.com/zounio/ZonX/commit/539c2dcd5d8b674de360ce15c577672fd29dea51). The separately distributed RX 6000 engines are unchanged.

On AMD, Jaxe skips the car lens alpha prepass (`3f1c61d954b46f31`) to address sparkling pixels on headlights and taillights. The game still draws the lenses and the light beams. The workaround applies to all three lens presets. To compare it, enter `JAXE_AMD_SKIP_LENS_PREPASS=0` in Advanced switches and restart. Keep the same car and camera position. Compare the lamps at noon and at night, then check the beam on a nearby wall.

For full-size car paint reflections, use the existing **Detail > Reflections > Ultra** setting and **Global illumination > High** on game build 1.0.2.1. Restart after changing it. The game traces glass and water at half size in this mode. Full-size paint can increase GPU load. The two temporal reflection shaders now get the larger workgroup memory allocation by default. The other Radeon lighting options remain separate.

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
| `JAXE_GI_REFLECT_FIX=0` | Disable both temporal reflection rules and their extra group memory. An explicit `JAXE_REFLECTION_RULES=0` also disables them unless the new switch overrides it. |
| `JAXE_AMD_PLAIN_BRANCHES=0` | Disable branch normalization on AMD. |

The shader translator also separates AMD texture size queries with four character head exceptions, keeps 32-lane ballots and computed lane reads within their half of a 64-lane AMD wave, and raises the default iteration budget only for loops containing whole-wave sections. This targets missing fire pixels and long triangles from burning trees.

### Source and tests

The port adapts GPL-3.0-or-later code by zounio and the contributors listed in the [ZonX 1.3.3 notices](https://github.com/zounio/ZonX/blob/v1.3.3/THIRD-PARTY-NOTICES.txt). Credit goes to clancy-larp and its upstream contributors for AMD, wave, depth and fire fixes, DILIH and GimzzyLarp for culling detection, Gatewayzero and LarpCity #5706 via iceboerg00/larp-amd for the worker, iPixzl/larp a0267cf for residency and sousanamain/larp d89cfd7 for upload batching. Jaxe already carried joeytho’s full-size reflection option and the corresponding temporal program edits from VODKA and its contributors.

For an isolated hardware check, run `cargo test --locked -p jaxe-gpu --lib folded_upload_and_async_texture_on_device -- --ignored --nocapture` on a D3D12 device that supports asynchronous residency. This enqueues a committed texture and checks bytes copied across two lists submitted together. It does not evaluate the appearance of an in-game scene.

## Developer experiments

For diagnostics only, use the existing Advanced switches field (`Extra` in `jaxe.ini`) for a controlled run. Remove the entry and restart to restore normal behavior. Multiple entries use a semicolon between them. The launcher clears inherited JAXE variables on Play. With direct engine invocations, set the environment variables for that process. Keep the master at 100% when comparing individual passes.

| Entry | Effect |
| --- | --- |
| `JAXE_OPTICS_TRACE=1000..1120` | Log matching CPU draw and dispatch events for frames 1000 through 1119, upscaler settings, fallback occlusion answers and small floating-point readback completions. A diagnostics build also traces judged reads. `1` logs the whole session and can be expensive. |
| `JAXE_FOG_TILE_BOUNDS=0` | Disable the classifier correction for comparison. |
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
