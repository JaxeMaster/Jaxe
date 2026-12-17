# Lens effects and lighting diagnostics

## Enable the effects

Open **Detail > Lighting & effects > Lens effects** in the launcher. Choose a look and start the game. If you already have the game open, restart it to apply the choice.

| Choice | Result |
| --- | --- |
| Native | Default. Use the original starbursts, ghosts and bloom. |
| Soft | Use 65% strength per starburst pass, 50% lens ghost strength and softer bloom. This is a starting point for visual testing. |
| Custom | Show separate controls for starbursts, lens ghosts, bloom and the two experimental precision and exposure options. The launcher remembers these values when switching presets. |

Use **F10 > Picture > Lens flare intensity** to fine-tune the master level during play. It stays independent of the selected look. For a fully native reference, choose **Native** and set the intensity to **100%**. If the launcher says the RX 6000 engine lacks support, select **Graphics > Memory and stability > Engine > Newest** before selecting a look. The fog guard and invalid pre-exposure correction are automatic.

## Player behavior

* **Lens flare intensity** defaults to **100%** in the launcher and F10 Picture on title build 1.0.2.1. At 100% the hook leaves the current frame's intensity alone. Lower settings scale that frame, including its native angular response. A manually selected 50% stays at 50%. Cancel restores the prior setting.
* A development launcher Profile that wrote 50% migrates to 100%. If an old settings file and the launcher's previous write both say 50% with no recorded manual pick, that case is indistinguishable from the old default. Explicit launcher picks, F10 changes and unowned settings are preserved.
* The launcher checks the selected executable for the setting key and hides the slider if it is missing. This detects engine support. The runtime still checks the title version and hook installation. RX 6000 engines 2 and 3 lack the key. Use **Newest** to compare the same code across AMD generations. Changing the engine can affect performance and rendering independently.
* The fog correction checks the native code length and FNV key of the tile classifier before modifying its four instruction ranges. It drops padding coordinates before list reservation. The implementation and decoder tests adapt [LARP aa41b84c](https://git.larpcity.xyz/larpcity/larp/src/commit/aa41b84cf318b7228f52b4afb987dc0d8dfa71b8/crates/larp-shader/tests/fog_tile_bounds.rs) under GPL-3.0-or-later.
* FSR and DLSS keep finite positive pre-exposure. Zero, negative, infinite and NaN inputs use 1.0. Occurrences are counted by category and logged at powers of two.
* Default glare, ghosts, bloom, vignette selection, automatic exposure policy, world lighting, shadow visibility and occlusion results retain the previous rendering paths.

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
| `JAXE_SOFT_BLOOM=1` | Select a compiled variant of the active final shader. Bloom gain reaches one half at peak 0.28 after local scaling. The base scene is unchanged. The loader falls back to native bloom if that variant is absent. |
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
