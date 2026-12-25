# Second day: what the frame waits for, and what did not help

Work of 25 December 2026 on the test machine of [frame-time.md](frame-time.md). **The goal of 25 fps is not reached.**
Profile: that page's settings with `JAXE_RT=off`, `JAXE_AMBIENT=0.8`, `JAXE_NVIDIA_MESH_FOLD=1`,
`JAXE_STREAM_KEEP_TOTAL=1`, `JAXE_UNIFORM_LOADS=0` and `JAXE_SHADER_OPT=16585983`.

## The scored lap

| Lap | Compute programs | Average | Long frames in the lap | Camera check |
|---|---|---|---|---|
| 08:52 | made at first use (`JAXE_LAZY_COMPUTE=1`, `JAXE_BENCH_ON_DEMAND=1`) | 17.0 fps by the benchmark, 10.6 with the freezes | several of 10 to 20 s | failed, lap not valid |
| 09:22 | made while loading (`JAXE_LAZY_COMPUTE=0`, the launcher's default here) | **15.7 fps**, 1 % low 11.7 | none over 0.4 s | passed |

One lap each. The freezes were compute programs that the driver needs about 5 s each for, compiled in the middle of the
drive. The start before the 09:22 lap did not reach the world within 1,100 s, because it made the missing programs; they
are saved. That start and the lap after it take the PC close to its commit limit (2.5 GB free with a 1.8 GB page file).

## A steady 15 fps

The render size at a third (DLSS Ultra Performance), a cap of 15 (new value of `frame_rate`), `JAXE_EVEN_PACING=1`,
`JAXE_AMBIENT=1.3` and compute programs made while loading. One valid lap each:

| Lap | Average | Within 5 ms of 66.7 ms | Over 75 ms | Longest frame |
|---|---|---|---|---|
| no cap (`JAXE_AMBIENT=0.8`) | 18.6 fps | - | - | 163 ms |
| cap 15, crowd and traffic 50 % | 14.8 fps | 83 % | 7.3 % | 210 ms |
| cap 15, crowd and traffic 25 % | 14.9 fps | 88 % | 4.5 % | 187 ms |

In the last lap no stretch of 10 s fell below 14.2 fps. The pictures show no missing geometry, white blotches or black
boxes. They do show ragged power lines, blocky water reflections and shade that is too dark.

## Cleaner picture and shorter storage waits at 15 fps

The ragged lines and dark shade above had three causes: upscaler sharpening at its maximum, the render size at a third, and
the noise the title fades thin cables with. This profile uses DLSS Performance (640x368), sharpening off,
`JAXE_SOLID_CABLES=1`, `JAXE_AMBIENT=2.5`, crowd and traffic at 25 %. Cables are solid in the pictures.

The last three laps add `JAXE_DSTORAGE_WORKERS=8`, `JAXE_DSTORAGE_PRIORITY=0` and `JAXE_TITLE_PRIO_FLOOR=1`. The three
switches were changed together, so their shares are not known. Waits are for the whole run, start included:

| Lap | Average | Over 75 ms | Frames over 100 ms | Longest frame | Mean storage wait | Waits over 250 ms |
|---|---|---|---|---|---|---|
| cap 15, crowd 50 %, a third | 14.8 fps | 7.3 % | - | 210 ms | 44.3 ms | 363 |
| cap 15, crowd 25 %, a third | 14.9 fps | 4.5 % | 32 | 187 ms | 34.2 ms | 312 |
| new picture (`JAXE_AMBIENT=1.3`) | 14.8 fps | 5.3 % | 18 | 178 ms | 11.3 ms | 27 |
| with the storage switches | 14.7 fps | 6.9 % | 22 | 165 ms | 5.2 ms | 0 |
| and `max_tex_upgrades_per_frame=40` | 14.7 fps | 6.3 % | 22 | 186 ms | 6.5 ms | 5 |
| and `lod_scale=0.75` | 14.6 fps | 10.2 % | 24 | 171 ms | 6.1 ms | 5 |

- Data waits less, but late loading as seen on screen was not measured, and frames did not become more even.
- `lod_scale=0.75` was dropped: more late frames, and 13.1 fps in the heaviest 10 s.
- Card memory stays over its budget (about 4,100 to 4,230 MB against 3,370 MB).
- Beginning frames at 60 a second while the world loads, under a cap of 15, was tried and dropped: 49 and 43 s to the
  world with it, 58 and 43 s without. The first run of each pair was the slow one, so no gain is shown.
- Still open: the frames over 100 ms (next section), streaks and blocks in water reflections, stepped tower edges in the fast
  camera flight. A normal start was checked only up to the title's first screen.

## Stutters: the Reflex sleep

The frames over 100 ms fell at the same places in every lap (35 to 61 s, about 9,700 draws a frame). Stacks of all threads
taken 88 ms into such frames showed the title's main thread inside `NvAPI_D3D_Sleep` in two of four. Reflex times that sleep
in the driver, beside the engine's own even pacing. `JAXE_REFLEX_SLEEP=0` leaves the sleep out and keeps the markers.

Laps with the profile above, set beside laps at a like card clock:

| Reflex sleep | Card clock | Within 5 ms of 66.7 ms | Over 75 ms | Frames over 100 ms |
|---|---|---|---|---|
| on | 1,326 to 1,363 MHz | 84 % | 6.9 % | 22 |
| on | 1,344 to 1,384 MHz | 86 % | 6.3 % | 22 |
| off | 1,342 to 1,355 MHz | 94 % | 2.5 % | 4 |
| on, `lod_scale=0.75` | about 1,285 MHz | 80 % | 10.2 % | 24 |
| off, `JAXE_DSTORAGE_PRIORITY=-1` | about 1,280 MHz | 82 % | 9.6 % | 10 |

- Fewer long frames in both pairs. How even the other frames are follows the card's clock, so its heat (86 to 87 °C).
- The second pair differs in one more setting on each side. The storage priority shows no gain of its own; 0 stays.
- Leaving the sleep out costs about a frame of input delay, by the switch's own description. It was not measured here.
- The first start with the switch ended by itself after 40 s, with no error in the log and no crash record. The cause is
  not known. Two later laps with it ran to the end.

A lap can be spoiled from outside: the driver's scheduled task "NVIDIA Shader Compiler" (`NvOSC.exe`) starts when Windows
takes the PC for idle, which a lap without keyboard or mouse input allows. It used four cores and 5 GB of memory; that lap
had 56 frames over 100 ms and is not counted. It was the only lap with medium reflections, which showed no clearer water.

## With a cooler card

Later the same day the card held 1,520 to 1,690 MHz at the same 86 °C; what changed in its cooling is not known. One lap each,
with `JAXE_REFLEX_SLEEP=0`:

| Lap | Average | On the beat (5 ms) | Late by an eighth | Frames over 100 ms |
|---|---|---|---|---|
| cap 15 | 14.99 fps | 97 % | 0.7 % | 4 |
| cap 15, `lod_scale=0.75`, `small_cull_threshold=2` | 14.97 fps | 97 % | 0.7 % | 7 |
| and textures one level down, streaming `medium` | 14.97 fps | 97 % | 0.9 % | 12 |
| cap 20 | 18.1 fps | 55 % | 36.7 % | 13 |

- 20 fps is not steady: 15.0 to 16.8 fps in the busy streets.
- The higher `lod_scale` left the draws a frame as they were (6,146 and 6,145), so little is gained by it.
- The sharper texture settings showed no difference in pictures taken at the same places of the route.

## White picture above DLSS Performance

With `JAXE_RT=off`, every lit surface was blown out to white at a render size of 736x416 (Balanced), and at 848x480 (Quality)
white and pink patches built up along the lap. At 640x368 the same views were right.

- Cause: `CS_ScreenProbes_TemporalResolve` (`34fb51b8a0312e82`). The programs that trace its rays are dropped, so it blends
  leftovers of memory with its own last frame, and one wrong value stays. With that program left out the view was right.
- Fix: with `JAXE_AMBIENT` set, the stand-in runs in place of the program instead of after it, and the program's other images
  are set to zero. Without `JAXE_AMBIENT` the program still runs and the fault is still there.
- Checked by pictures: Balanced and Performance parked, and 24 places of one lap at Quality. No white or pink patches.
- Left: at Balanced a blue tint in some glossy windows. Its cause is not known.
- Not measured: the frame times with the fix. The one lap with it (14.43 fps, 69 % on the beat) ran with 0.5 GB of free memory
  beside a game download. Before the fix, a lap at Quality gave 14.97 fps, 96 % on the beat and 8 frames over 100 ms.
- The unit tests were not run on this change.
- Profile from here on: `UpscaleQuality=Quality`, `lod_scale=0.75`, `small_cull_threshold=2`, the rest as above.

## What limits the parked frame

- The card. More recorder threads (8), an earlier start order and two shadow cascades changed nothing (61 to 64 ms).
- Heat. After minutes of load the card holds 86 to 87 °C at 29 W and 1,330 to 1,380 MHz; a cool card starts at 1,807 MHz.
- Geometry more than pixels. With a third of the render size in place of half, draws fell from 32.0 to 29.1 ms, the
  graphics queue from 56 to about 48 ms.
- Foliage. Its two mesh programs cost 8.7 ms a frame, 6.9 ms of it for the wind (probe without wind: 1.8 ms).

## Foliage programs

A culled meshlet now emits nothing in place of degenerate triangles, and a plant more than 60 m away leaves its sway out of
the motion vector. Timed by pass: 8.7 to 7.4 ms in one run, 8.0 ms in a second at a lower clock. In whole frames no gain
was measurable (two interleaved pairs, together with the half-rate passes below). No picture fault was seen.

## Tried and dropped

| Method | Result |
|---|---|
| Sky, cloud, wind and fog programs every second frame | wrong picture: dark, grey light and a pale sky; no gain |
| Wind field worked out once a wave, or its loops shared out over the lanes | no gain over the change above |
| Per-draw tables or small buffer objects in the card's memory | no gain beyond the spread of the runs |
| Low tree quality, tree tessellation off | no gain |
| Processor boost off (in turns within one session) | 67.7 and 67.8 ms against 66.4 and 67.3 |
| Core clock offset of +100 and +150 MHz (in turns) | about 3 %, within the drift of the session |

A flicker check between shots does not see a picture that is steady but wrong: it passed the half-rate runs. Compare the
brightness with an earlier run as well.
