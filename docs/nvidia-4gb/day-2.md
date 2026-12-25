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
