# Findings and optimizations on Linux

What made this build faster, what was tried without success, and how it was measured.

Everything here was measured on an RX 9070 XT with a Ryzen 7 9800X3D, over the launcher's benchmark lap at 1920x1080
with FSR 4 Native AA, Series X detail, no frame generation and no frame limit. The graphics card was the limit in all
of these laps: the processor handed over its work about 12 ms before the card got to it. Other cards have not been
measured.

## Results

One lap each, with the desktop using about 5 % of the card every time.

| Build | Average fps | 1 % low | p99 frame |
| --- | --- | --- | --- |
| Before this work | 69.3 | 52.4 | 19.2 ms |
| All rewritten shaders | 70.6 | 56.5 | 18.3 ms |
| Compute in sequence, six recording threads | 71.4 | 58.7 | 18.0 ms |
| Scene data in video memory, fewer waits | 77.7 | 64.5 | 16.7 ms |

## What made frames shorter

### Scene data in video memory: about 1.0 ms a frame

Nearly every draw reads the descriptor tables, the shader constants and the scene pools. The processor fills them, and
the title asks for most of them as ordinary cached memory. On the console that is the card's memory too. On a PC it is
system memory, so the card fetched the same data over PCIe for each draw.

The parts the processor only writes now stay in video memory. The code is in
[`scene_buffers.rs`](crates/jaxe-game/src/scene_buffers.rs), the switch is `experiments.scene_buffers` (on by default).

### Rewritten shaders: 0.39 ms a frame

Several of the heaviest shaders have hand-written versions. Compared shader by shader over the same stretch of the
route, none was slower than the original by more than 0.007 ms, so RDNA 4 cards now use all of them. The switch is
`display.fast_shaders`.

### Compute in sequence with graphics: about 0.15 ms a frame

A dispatch costs about 0.76 µs on a compute queue and 0.18 µs on the graphics queue, whatever its size. One pass alone
sends 358 dispatches of a single group, which took 0.27 ms on the compute queue. RDNA 4 cards now run the compute work
in sequence with the graphics work, and six threads record it. The switches are `experiments.recording_async_compute`
and `experiments.recording_threads`.

### No waiting for the same queue: 0.12 ms a frame

Jaxe puts short set-up work of its own, such as uploads, in front of the title's submissions. Each submission waited for
that work even when it had run on the same queue. Such a wait makes the kernel empty the card before the next job
starts. A barrier inside the queue does the same job without the gap. The code is in
[`sync.rs`](crates/jaxe-gpu/src/d3d12x/sync.rs) (`ran_prologue`).

## What did not help

Each of these was measured and left as it was.

- **Compression for images that compute shaders write:** at most 0.1 ms.
- **The other modes of the driver's depth buffer workaround:** 0.9 fps slower.
- **Grouping draws by material:** no effect. The card was not held up by draw commands.
- **The sky's compute work beside the graphics work:** no gain. Handing the work over took as long as the overlap saved.
- **Ray tracing structures built beside the graphics work:** no gain, and it stopped the card once.
- **Driver switches**, such as no primitive binning, another start order for compute groups or fewer cache flushes: all
  within the error.
- **Faster recording on the processor:** cannot raise the average while the card is the limit.

## Before you move a buffer to video memory

- Find out who reads it. A read from video memory takes the processor about a microsecond. With the whole buffer pool
  on the card the title ran at 7 fps, because it reads some of those buffers back while it culls.
- Memory moves in pages of 2 MiB. One page stayed behind at first because a neighbouring buffer covered its other half,
  and that page held the tables every draw reads. Check that a page really moved.

## 8 GB of video memory

The lap was also flown with the program limited to what an 8 GB card has left beside a desktop, by a hard limit of the
kernel on a 16 GB card.

| Video memory | Average fps | 1 % low | p99 frame |
| --- | --- | --- | --- |
| 16 GB | 77.7 | 64.5 | 16.7 ms |
| Limited to 8 GB | 60.6 | 45.9 | 22.4 ms |

It finished without errors. About 6.8 GB of its data moved to system memory, which is where the lost frames went. A
real 8 GB card also has a slower chip, so expect less than this. Nothing is reduced on cards with more memory.

## Measuring a small change

- Two laps of the same build differ by half a frame per second or more, which hides anything below 0.2 ms. Switch the
  change on and off every 24 frames within one lap and compare neighbouring blocks. That brings the error down to
  between 0.015 and 0.045 ms.
- Other windows use the card too. A video on the second screen took 5 to 10 % of it and cost up to 5 % of the frame
  rate. Keep the same windows open, note the desktop's share and alternate between the builds.
- Compare how long the card was busy, not only the frame rate.
- Compare shaders one by one over the same stretch of the route. A sum hides the ones that got slower.
