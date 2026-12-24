# Frame time on a 4 GB NVIDIA laptop: what limits it and what helps

Work of 24 December 2026. The goal was an average of 25 fps in the benchmark drive, played smoothly at a 30 fps cap. **The goal is not reached.** With the full world loaded the game runs at 12 to 15 fps.

## In short

- **The card limits the frame, not the processor.** Its graphics queue fills 96 to 99 % of the frame.
- **The largest single gain we measured is ray tracing off (`JAXE_RT=off`):** 15.5 ms less a frame (-21 %). It darkens shaded areas. A stand-in for the lost light is written, but it has never run in the game.
- **Heat costs a lot.** The card slows down at about 87 °C and never reaches its 55 W limit.
- Ray tracing off and a cool card together should still leave the game short of 25 fps. The number of draws has to fall as well.

Every change below has one of four states: *seen working in the game*, *only compiled and unit-tested*, *only written*, *idea*.

## Test machine and settings

| Part | Value |
|---|---|
| Card | RTX 3050 Laptop, 4 GB, power limit 55 W. The driver gives the game 3,370 MB. |
| Processor | Ryzen 9 5900HX, 8 cores, 16 threads |
| Memory | 28.5 GB usable, page file 1,792 MB |
| Game profile | Series S, 1280x720 output, DLSS performance (640x368 inside), low settings, streaming budget 2,000 MB |

## What limits the frame

These are means over steady 5-second windows: card at least 90 % busy, at least 5,000 draws a frame. Runs are named by their start time.

| Run | Frame | fps | Draws a frame | Graphics queue | of it draws | of it compute | Card clock |
|---|---|---|---|---|---|---|---|
| 17:24 | 68.0 ms | 14.7 | 6,657 | 65.5 ms | 34.0 | 25.9 | 1,685 MHz |
| 18:56 | 76.8 ms | 13.0 | 6,995 | 74.3 ms | 38.0 | 30.2 | 1,582 MHz |
| 19:02 | 74.0 ms | 13.5 | 6,547 | 72.8 ms | 36.7 | 30.2 | 1,512 MHz |
| 19:04 | 75.7 ms | 13.2 | 6,559 | 72.3 ms | 36.7 | 29.6 | 1,517 MHz |
| 19:07 | 76.1 ms | 13.1 | 6,617 | 73.4 ms | 37.4 | 30.3 | 1,540 MHz |
| 20:55 | 68.8 ms | 14.5 | 6,352 | 66.4 ms | 35.3 | 25.7 | 1,719 MHz |
| 20:59 | 84.5 ms | 11.8 | 7,392 | 84.0 ms | 45.3 | 32.8 | 1,624 MHz |

- The runs differ in build and settings, so the table shows the limit. It does not rank the runs.
- Barriers and small items make up the rest of the queue, about 6 ms.
- A second queue does 12 to 14 ms of compute in parallel (runs up to 19:07).
- **The log misleads here.** "ms waiting for the GPU" counts only the waits of the engine's own sending thread. It can show 0 ms while the card is 98 % busy.
- The 19:04 and 19:07 runs were about 280 MB less over the memory budget than the 19:02 run. They were not faster.

## Critical path of a frame

The card's graphics queue is the critical path. The processor works next to it (runs 18:56 to 19:07):

| Thread | Time a frame | What it does |
|---|---|---|
| Title main thread | 19 to 21 ms | waits for its own jobs to end |
| Title submit thread | 23 to 26 ms | waits until the recorder threads have made the lists |
| Title submit thread | 24 to 33 ms | waits at present for the sending thread |
| Engine's sending thread | 35 to 47 ms | prepares and sends; 22 to 32 ms of it waits for the card |
| Landing thread | 9 to 17 ms | copies results back, on its own thread |

Once the card gets faster, the wait for the recorders becomes the next limit. The game needs about 8 to 11 of the 16 logical processors now. I estimate about 14 at 25 fps, so little is left over for other programs.

## Heat and power

| Case | Clock | Power | Temperature | Samples slowed by heat |
|---|---|---|---|---|
| Two cool runs, 15:18 and 15:21 | 1,810 to 1,815 MHz | 39 to 40 W | 84 °C | 0 % |
| 19:02 | 1,524 MHz | 33 W | 86.5 °C | 98 % |
| 20:55 | 1,716 MHz | 38 W | 86 °C | 68 % |
| 20:59 | 1,614 MHz | 35 W | 86.4 °C | 94 % |

- These are means over all samples with the card at least 90 % busy, so the clocks differ a little from the first table.
- The card never came near its 55 W limit. Temperature sets the clock.
- Expected gain from full clock, for a run at about 1,540 MHz: 5 ms (rough fit over 198 windows) to 11 ms (if frame time follows the clock exactly).
- Processor and card share one cooler. In the evening runs, hung helper processes of the development tools used about 5 of the 16 logical processors. That adds heat and takes processor time.
- **Compare two runs only at equal clocks.** The 20:55 run was 10 % faster than the 19:07 run, and its clock was 12 % higher.

## The five changes

| # | Change | Switch | Gain | State |
|---|---|---|---|---|
| 1 | A pipeline that a title thread waits for may use the compiler's memory reserve. Before, slow background compiles held the only permit. Not on AMD. | none, always on | Measured: waits of up to 17 s before, none over 0.8 s in the runs after it, although the limit fell to one permit again in six runs. No A/B run. | seen working in the game |
| 2 | A title thread gives up its core after 16 refused requests for streaming memory in a row. | none, always on | Measured: refused requests fell from 0.3 to 1.1 million a second to at most 51,000. No fps gain claimed. | seen working in the game |
| 3 | Leaves out the driver's Reflex sleep and keeps its markers. | `JAXE_REFLEX_SLEEP=0` | Expected: steadier frames, about one frame more latency. No fps while the card is the limit. | only compiled and unit-tested |
| 4 | Raises title threads that ask for idle or lowest priority to one step below normal. | `JAXE_TITLE_PRIO_FLOOR=1` | Expected: earlier streaming, no fps. | only written (it compiles in the evening build, but its unit test has not run and the switch was never set in a run) |
| 5 | Light stand-in for ray tracing off. | `JAXE_AMBIENT=0.8`, only with `JAXE_RT=off` | Expected: gives back the light in the shade. It costs some card time, amount unknown. | only compiled and unit-tested |

**One long freeze is left.** The check of the published tree stood still for 6.8 s: a compute program was compiled at its first use, and the driver needed that long for it. The test profile compiles compute programs at their first use (`JAXE_LAZY_COMPUTE=1`); the launcher's default for this PC compiles them before the game starts. The finished program is saved, so it does not happen again.

Sources: change 2 takes its threshold from GhostX. Change 3 follows larpcity/larp. Change 4 follows larp #996 and Darner #921. Change 5 is ported from saka-at/vicity #27 (GPL-3.0-or-later).

**Why change 4 exists.** Eight title threads run at idle priority. In a sample with the full world loaded, 1.3 to 1.4 of them were waiting for a processor on average, and at most 0.05 were running. One waited in 60 % of the samples and never ran. It is not proven that one of them is the streaming pager.

## Ray tracing off and the light stand-in

Two runs that differ only in this switch, at the same card clock:

| At about 6,850 draws | Ray tracing on | Ray tracing off | Difference |
|---|---|---|---|
| Frame | 73.8 ms | 58.3 ms | -15.5 ms (-21 %) |
| Graphics queue | 66.7 ms | 55.3 ms | -11.4 ms |
| of it compute | 28.5 ms | 20.4 ms | -8.1 ms |
| of it draws | 33.0 ms | 29.9 ms | -3.1 ms |

- This is one run each, three windows each, in a still scene, on an older build. It needs a repeat.
- The switch itself is *seen working in the game*.
- **Price:** the bounced light is gone and shade turns nearly black.
- The stand-in estimates that light from the picture on screen. It runs after two of the title's programs: `34fb51b8a0312e82` (`CS_ScreenProbes_TemporalResolve_ReflectiveCaustics`) and `e6d8226a6870f577` (`CS_CacheScreenSpaceRadiance`).
- A captured frame shows that both programs run and use the image formats the stand-in expects.
- Faults reported elsewhere with ray tracing off: a dark phone screen indoors (Darner #1160) and lamps that pulse at night (Darner #1117, #1166). The later fixes for the lamps are not ported.

## Freezes

- Freezes of 4 to 24 s came from the limit on pipeline compiles. It follows the free commit memory of Windows. With a page file of 1,792 MB it fell to one compile at a time while 6 to 10 GB of memory were free. Change 1 deals with this.
- A larger page file (32 GB) should remove the cause. Darner #474 reports a large gain from it on another card. We did not try it. State: *idea*.
- Short waits remain: up to 0.77 s in the 20:59 run. Compute pipelines are made at their first use when `JAXE_LAZY_COMPUTE=1` is set.
- The benchmark lap was not scored because of the freezes. The check wants a fresh camera frame in 90 % of its samples, and the lap had 87.2 %.

## Ruled out

| Idea | Reason |
|---|---|
| Lower internal resolution | It is already 640x368. The cost is in draws, compute and memory. |
| Second queue off, ordering shortcuts off | No measurable gain. |
| Less card memory over the budget, for fps | About 280 MB less gave no faster frame. It may still help streaming. |
| `JAXE_RT_FAST_TRACE=1` or `all` | DropItLikeItsHot #272 measured that it costs more than it saves. |
| More storage worker threads | Only 0.4 to 1.2 of the 4 were busy. |
| `JAXE_ASYNC_RESIDENT=0` | These waits are about 2 ms and do not follow the frame time. |
| `JAXE_COPY_ON_GRAPHICS` | Known to add jitter on a Radeon card. |
| Pinning threads to cores | The processor has one shared cache, so there is nothing to gain. |
| `JAXE_EVEN_PACING` | Acts only with frame generation. |
| `JAXE_SMART_TRIM` | Drops only textures that the title has already released. |
| Pruning small objects from ray tracing | Its author reports only 0.4 to 0.6 ms. |

## Test plan, still to do

One change per run, each against the baseline. Let the laptop cool first, and note the card clock of every run.

Baseline: streaming budget 2,000 MB, `max_tex_upgrades_per_frame = 20`, and `JAXE_DRIVE_WEATHER=0;JAXE_WEATHER_FIX=0;JAXE_TEX_COMPACT=1;JAXE_KEEP_IN_FREE=0;JAXE_UPLOAD_RESERVE_MB=1024`.

| Run | Change | Question |
|---|---|---|
| 1 | none | baseline |
| 2 | `JAXE_RT=off` | Do the 15 ms hold on the present build? |
| 3 | `JAXE_RT=off;JAXE_AMBIENT=0.8` | Is the light right, and what does it cost? Compare with run 2. |
| 4 | global illumination low | Gain unknown. Watch for flicker. |
| 5 | none | drift by heat |
| 6 | `JAXE_RECORD_PRIORITY=1` | Is the wait for the recorders shorter? |
| 7 | `JAXE_TITLE_PRIO_FLOOR=1` | Does the world load earlier? |
| 8 | `JAXE_REFLEX_SLEEP=0` | Are frames steadier? |
| 9 | `JAXE_DSTORAGE_PRIORITY=1` | Are there fewer slow reads? (10.6 % took over 100 ms in one run) |
| 10 | `JAXE_LAZY_COMPUTE=0`, and leave out `JAXE_BENCH_ON_DEMAND=1` | Are the short waits gone? Prepare all pipelines first. |
| 11 | `JAXE_WAIT_SPIN_US=0` | Does it save processor time and heat? |

Three more runs only show where time goes, and their fps must not be compared: `JAXE_CARD_CLOCK=1`, `JAXE_CARD_TIMES=1`, `JAXE_CPU_PROFILE=1`. Diagnostics builds cost 10 to 23 ms a frame, so their fps do not count either.

## What to try next, by expected gain

All gains here are expectations for this laptop, except where marked.

| Order | Step | Gain | State |
|---|---|---|---|
| 1 | Ray tracing off with the light stand-in | -15.5 ms measured for the switch alone, stand-in cost unknown | only compiled and unit-tested (the stand-in) |
| 2 | Fewer draws: draw distance, small objects, crowds, shadows | 5 to 7.5 ms per 1,000 draws (from comparing scenes) | idea |
| 3 | Cooler laptop, no other programs | 5 to 11 ms | idea |
| 4 | Global illumination low | unknown; one early run hints at a gain, but two other settings differed | idea |
| 5 | `JAXE_RECORD_PRIORITY=1` | none until the card is faster; saka-at #65 reports 12 to 14 % on a fast desktop with a Radeon card | idea |
| 6 | Title threads held at normal priority | about 3 % on a fast desktop (Darner #1177) | idea |
| 7 | Low-memory changes of larp #6254 and ZonX #4495 | reported on an RTX 3060 Laptop 6 GB: 18-22 to 27-29 fps | idea |
| 8 | 30 fps cap that drifts against a 60 Hz panel (larp-frontier #64) | smoothness only, matters once 30 fps is reached | idea |

**Can it reach 25 fps (40 ms)?** Take the 20:55 run at 68.8 ms. Full clock gives about 65 ms. Ray tracing off gives about 52 ms. Some 2,000 draws fewer would then be needed. This is an estimate, not a result.

## Tests that ran

| Change | Test result |
|---|---|
| 1 and 2 | 6 passed, 0 failed |
| 3 | 1 passed, 0 failed |
| 4 | **Did not run to its end.** It was stopped for a game measurement and not repeated. |
| 5 | 5 passed, 0 failed. One of them compiles the stand-in's shaders. |

These are targeted unit tests only. I did not run the full test suite.

## Limits of these numbers

- Almost every comparison rests on one run per setting.
- Card times are sampled: one frame in 16.
- Heat and other programs changed during the day.
- Nothing here was tested on AMD. Change 1 leaves AMD as it was. Change 2 also acts there.

`lab/critpath.py` prints the per-thread times of a run: `python lab/critpath.py <run log> [from HH:MM:SS] [to HH:MM:SS]`, in the log's own time (UTC).
