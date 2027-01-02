# Driving and rendering trials

**All ten features are on by default.** Each engine feature still checks its prerequisites. Leave both switches unset for normal play. In Extra switches, use `JAXE_DRIVING_TRIALS=0` to disable the nine engine changes or `JAXE_GPU_RECOVERY=0` to disable the recovery prompt. Restart after changing either setting.

For an isolated comparison, `JAXE_DRIVING_TRIALS=detail,reads` selects only the two texture features. Use lowercase names. Unknown names have no effect. Clear the override or use `all` to restore all nine.

| Name | What changes | What to check |
|---|---|---|
| `detail` | After three consecutive camera samples at 28 m/s or faster, request one finer middle-distance texture band. Stop below 22 m/s, on a cut or after missing samples. Manual reductions, pressure and less than 512 MiB of known headroom block the boost. | Compare moving road detail, time until a texture sharpens and stalls after stopping. The farthest and nearest bands stay unchanged. |
| `barriers` | After a full barrier and compute-only work on a direct list, limit the producer wait for a pixel or vertex shader read. Preserve the consumer and all access bits. Requires stage tracking. | Measure graphics waits. Check mixed workloads, indirect draws and transitions. |
| `blas` | With at least 512 MiB of headroom, allow completed static ray-tracing meshes with up to 128 KiB of positions into the retired cache. Its slab, chunk and 2 MiB position limits still apply. | Check rebuilds, reflection stability, freed inputs and eviction under pressure. Larger entries can displace smaller ones. |
| `history` | Request fresh temporal history when consecutive camera positions are at least 64 m apart. The upscaler and frame generator share the reset. | Compare world entry and city transitions with a continuous drive. A brief loss of temporal detail is possible. |
| `reads` | Prefer a high-priority BCpack read when the game has polled its following status. Limit bypasses to two turns and preserve class, staging and realtime constraints. | Check request-to-display delay and background queue age. A polled status indicates demand. Actual pixel visibility is unknown. |
| `radeon` | Skip a zero-weight second reflection atlas sample in both final gathers on eligible native RX 9000 configurations. Requires the matching fast compute or Radeon fixed-parity pair, standard descriptor limits and the RDNA 4 DXC path. | Compare both gathers with RT on. Existing indirect lighting takes precedence with RT off. Missing companions keep the selected pair. |
| `trees` | Raise low or medium tree and impostor quality to high and extend the standard 1× object detail distance to 1.5×. Explicit quality and distance choices take priority. | Approach the same trees from both directions. Check shadows, detail changes, geometry cost and memory. Set World detail (LOD) to 1 for the original distance and check it survives a restart. |
| `predict` | During preparation move up to 32 previously used graphics variants with identical shader sets behind recorded waits of 8 ms or more. Requires saved wait data and a matching pipeline list. | Check startup, first-use waits and memory on a repeated route. No additional pipeline descriptors are created. |
| `memory` | Count pending texture heap growth until the allocator returns. Delay automatic pool increases when reservations consume the spare capacity. Keep mandatory allocation fallback. | Test sustained pressure and recovery on 6 and 8 GiB cards as well as a roomy control. Pending reservations alone cannot force a shrink. |

`detail` and `history` use the camera at FSR, DLSS or XeSS dispatch. A path without that camera feed cannot infer travel or cuts. A camera jump is one possible source of stale history. Other lighting flashes and gaps in tree coverage need separate investigation.

## After a GPU hang

When a normal single-player Play session exits with an error and the host records a GPU hang, the next matching launch within 24 hours can offer 30 FPS with frame generation and the driving trials off. This uses the existing temporary recovery profile. It leaves the original settings and diagnostic log in place. Declining consumes the offer too. Changed profiles, explicit frame rate or generation switches, successful exits, and recovery sessions are excluded.

If Play reports the known bad_optional_access stack in winmm.dll, the launcher can offer one start with standard FSR, default TAA and frame generation off. This requires the same managed OptiScaler or AMD-NR proxy and unedited configuration. The offer expires after 24 hours and follows the same recovery opt-out. Manual installations are excluded.

After the recurring breakpoint tracked in #621, Play can offer a single start with Mods, the mod menu and frame generation off. Only accept if you can safely load without those mods. Avoid saving over progress that requires a mod. Files installed manually outside the managed loaders can still run. The offer follows the same 24-hour limit and recovery opt-out.

This only affects the next start. It cannot restore unsaved progress. To disable both groups and restart with the previous behavior, set `JAXE_DRIVING_TRIALS=0;JAXE_GPU_RECOVERY=0` in Extra switches.

## Texture detail after a memory spike

If the automatic memory profile stays at Critical on a 7–9 GiB card, try `JAXE_MEMORY_MIDDLE_RECOVERY=1` in Advanced switches and restart. After 16 quiet one-second samples with at least 256 MiB below the target, Jaxe can restore middle-distance detail while retaining the far-distance reduction. A quick relapse doubles the wait. Two quick relapses suspend this shortcut until normal recovery. Manual detail reductions still apply. Restoring detail may increase memory use and stutter. Remove the switch and restart to revert.

## Checking the shaders

Build the app and point `JAXE_TEST_SHADER_PACK` at the directory containing `shader-replace`. Run `cargo test --locked -p jaxe-gpu indirect_gathers_need_both_bundled_shaders -- --ignored` to verify the two matching pairs and fallback on altered input. With the D3D12 fixture built as described in `tools/test_rt_off_indirect.cpp`, pass the original DXIL, its matching `gather-single` DXIL and `--same` to compare all six output planes. Use both shader files from both packs. A fixture match still needs a moving-scene check.
