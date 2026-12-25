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
- Still open: 18 to 24 frames over 100 ms a lap, streaks and blocks in water reflections, stepped tower edges in the fast
  camera flight. A normal start was checked only up to the title's first screen.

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
