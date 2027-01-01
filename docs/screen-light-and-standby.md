# Experimental ray standby and screen lighting

Leave all switches unset for the usual paths. Test one at a time with a restart.
See [renderer trials](renderer-trials.md) for additional controls and native lighting replay.

## Pause ray tracing

Use `JAXE_RT_START_PAUSED=1` with RT enabled to arm the device in standby. Use F10 → Quick to resume. Manual pause uses mixed standby automatically. With a normal start, set `JAXE_RT_STANDBY_MIXED=0` to restore whole-batch decisions. Set `JAXE_STANDBY_CHAINS=0` to keep build and update chains live during mixed standby. These controls never pause RT themselves.

Both options inspect the batch headers before preparing geometry. A fully rebuildable batch bypasses scratch lookup, placement, decode and the builds themselves. In a mixed batch, independent updates and top-level builds pause while retained jobs keep their original scratch boundaries. Repeated destinations and retained top-level dependencies keep mixed batches intact. A one-shot geometry build may have no further inputs, and compaction and queries have observable outputs. Those stay live. The next fresh update reconstructs a retired destination. A stale completion cannot publish a retired view. A transition requests a fresh history on the next FSR, DLSS or XeSS dispatch.

## Gather eligibility

With `JAXE_RT=off` the renderer automatically skips empty dispatches in the known lighting chain. Set `JAXE_EMPTY_GATHER=0` to disable this path or `JAXE_PRUNE_LIGHTING=0` to disable only the extended checks. Turning off RT pruning or GPU work reduction also disables this path. This covers zero-dimensional direct grids and zero-maximum indirect calls. An indirect shader that still requires an unavailable host ray structure returns the same bind failure before preparing its arguments. The activity log separates empty and unbound work. Both gathers write diffuse lighting, metadata and specular results, including clears on early exits. Disabling rays alone does not remove these consumers. A positive maximum can still execute. Do not elide such work based on an unobserved GPU counter.

## Automatic RT-off indirect lighting

When the effective RT mode is Off, Jaxe automatically repairs indirect lighting with Experimental lighting Off or with any screen lighting tier selected. It requires a Radeon GPU with the standard descriptor limits and both bundled fixed-parity gathers from the same fast compute or Radeon lighting pack. If the world pair is missing or incomplete, Jaxe tries the standard RT Off repair as a pair. With neither pair available, incompatible overrides or a legacy path, Jaxe keeps the original shaders. This keeps your RT setting intact. Auto and On keep the ordinary gathers when they are the effective RT mode.

The two passes handle fully open and fully occluded surfaces, skip invalid reflection probes and clear unused specular outputs. If the scene supplies sky lighting, they use its color and visibility to fill a limited amount of missing diffuse light before material tint and exposure. The fill fades into the existing distant lighting. It cannot reconstruct unseen reflections or light a scene with no sky contribution. It leaves lens effects and the water reflection setting alone.

The world pair also uses the surface normal, roughness and nearby light to fill a missing specular probe. It estimates enclosure from visibility and integrates a short range of scattering. It runs independently of the optional screen pass. Look for `selected RT-off world sky` in the log. Set `JAXE_WORLD_LIGHTING=0` and restart to use the previous repair, logged as `selected guarded RT-off indirect light for both final gathers`. Remove that override and restart for Auto.

Set `JAXE_RT_OFF_INDIRECT=0` and restart to disable the repair. Remove the override or set it to `1` and restart to restore automatic selection. Compare the same camera at night with the same exposure, flare intensity and screen lighting tier. Check dark roads, interiors, reflective vehicles and camera motion. Gameplay quality and frame cost remain unverified.

## Depth-based screen lighting

Choose **Experimental lighting** under **Detail → Lighting and shadows** in the launcher or **F10 → Picture → Detail** in game. Both save `screen_lighting`. Restart the game to apply changes. Profile, Default and Off leave normal lighting in place. Low, Medium and High explicitly turn off host ray tracing for that session and select the matching contact and screen lighting tier. Use an upscaler, SDR and no frame generation. If the screen pass cannot run, host ray tracing stays off for the session.

Advanced switches take precedence. An explicit RT-on setting or `JAXE_SCREEN_LIGHT=0` blocks the saved preset. To use the manual path, set `JAXE_RT=off` and `JAXE_SCREEN_LIGHT=1`. An explicit `JAXE_NO_RT_LIGHTING` sets the tier. Remove overrides to follow the saved choice.

- **Low** interpolates the nearest four radiance probes on a grid spaced four pixels apart. Adjacent tiles share a border and weight incoming light by scene depth.
- **Medium** reconstructs surface normals from depth and marches a reflected ray up to eight steps.
- **High** uses 16 reflection steps. It estimates scattered light from the eight neighboring pixels at similar depths and integrates the density along the viewing ray.

Only visible screen data is available. These probes are local to the frame. Check for halos, missing offscreen reflections, edge shimmer and changes to embedded HUD elements. Validate sky, silhouettes, moving vehicles, resizing, camera changes and pause/resume during streaming.

A separate compute queue runs between two graphics submissions. Graphics queues its wait immediately before submitting the output list. Resetting or releasing a list discards any unsubmitted depth copy while preserving a previously submitted one. It needs a submitted R32 depth plane (including plane zero of a 32-bit float depth and stencil texture) with valid camera data, hardware compute, a native presentation slot, an unscaled 8-bit SDR scene plane and at most 4096 × 2160. The title’s separate interface planes are drawn after lighting. Missing or unsupported inputs keep ordinary presentation. Look for `screen lighting compute slot`. Budget up to four depth buffers and three sets of aligned color, depth and result buffers. Measure queue waits, frame times and memory separately. No speed or visual improvement has been established.
