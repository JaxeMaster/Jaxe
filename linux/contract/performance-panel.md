# Performance panel

F1 steps from the full panel to compact, strip, frame rate only and hidden, as
in the Windows build, and the title is not given the key. Frame rate only is
the number and "FPS" with nothing behind it. The strip adds the frame time, the
processor's load and the card's in one row. The compact panel has the frame
graph, the lows, stutters, load and memory. The full panel adds the computer,
the busiest threads, video memory by use, what the picture is made with and the
release (the commit, for a build of the source).
While frames are generated, the shown rate stands in brackets after the
title's. Unavailable measurements use `-`. The benchmark lap runs without the
panel, and an authored route with the full one. The player's level comes back
after the run. See [the benchmark contract](benchmark.md) for the export.

## Appearance and refresh

`display.perf_hud` selects the starting level outside a benchmark: `full`,
`frame` (compact), `fps` (strip), `mini` (frame rate only) or `off`. F1 and the
F10 menu save the level they choose to it, about a second after the last change; a benchmark's own level is never saved.
`display.perf_hud_alpha` sets opacity from 0 to 1 for every visible level.
Its default is 1.
`display.perf_hud_background` sets the opacity of a panel's background (its
ground and the graph's well) from 0 to 1, times `display.perf_hud_alpha`; the
figures, lines and graph drawn on it keep `display.perf_hud_alpha`. Frame rate
only has no background. Its default is 1.
`display.perf_hud_scale` sets panel scale from 0.5 to 2 with a default of 1.
The panel shrinks to fit the window when needed.
`display.perf_hud_corner` puts the panel in the top left (the default), top
right, bottom left or bottom right corner, the same margin in from both edges.
The F10 menu changes all five while the title runs; the HUD
takes a new look from its next panel.

With frame generation the panel is copied onto each frame shown, not blended:
it follows the level and the corner, but is drawn opaque at scale 1.

The HUD worker gathers statistics, paints the panel and prepares premultiplied
RGBA pixels at up to 4 Hz. The frame graph and frame number share that cadence.
The present thread copies a new panel to its sampled image once per published
update and records the overlay draw. The overlay is anchored to the output
window. HDR blends it into the linear grid before encoding the output. The
benchmark curtain replaces the panel while it is shown.

## Sources

| Value | Source |
| --- | --- |
| FSR configured | Resolved fidelity preset from `display.fsr4` |
| FSR active | A successful FidelityFX upscaling dispatch since the previous sample, with the dispatch's provider, model and input/output extents |
| Frame generation configured | The frame generation switch: resolved `display.frame_generation`, then the F10 menu's row |
| Frame generation active | The served state and successful generation callbacks since the previous sample. `Paused` while a benchmark samples presents. Preparing a frame does not increment the generated count. |
| VRAM resident | Card-wide kernel VRAM usage from sysfs |
| VRAM allocated | Vulkan device-local heap usage from `VK_EXT_memory_budget`, if available |
| VRAM by use | Tracked resource footprints for acceleration structures, textures, render targets and buffers. Other is the device heap usage minus these footprints, bounded at zero. |
| CPU | Process and thread user/system ticks from procfs, compared across an approximately one-second window and expressed as a percentage of one logical CPU |

Resource footprints are updated when resources are created or released. Placed
and address resources can refer to shared backing, so these footprints need not
sum to the physical device heap usage. Owned acceleration structures contribute
only when their backing is separate from tracked title buffers. The kernel does
not supply the corresponding resident split. FidelityFX DLL memory is not
sampled separately. The CPU list matches threads by TID and start time and shows
the three busiest threads available in both snapshots.
