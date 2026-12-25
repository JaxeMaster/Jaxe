# NVIDIA cards with 4 GB: state of the work, 24 December 2026

This branch collects one day of work on an RTX 3050 Laptop with 4 GB. It is work in progress, not a release.

**The goal is not reached.** It was a smooth 30 fps, with 25 fps on average, on the route of the launcher's own benchmark.
With the whole world loaded the test laptop runs at 8 to 18 fps. The picture is much better than before. The speed is not.

Every change here and in the reports has one of four states: *seen working in the game*, *only compiled and unit-tested*,
*only written*, *idea*. No speed gain is claimed for a change unless a report gives the measured pair.

## Test machine

| Part | Value |
|---|---|
| Card | RTX 3050 Laptop, 4 GB, 55 W limit, driver 621.01. Windows gives the game 3,370 MB of it |
| Processor | Ryzen 9 5900HX, 8 cores, 16 threads |
| Memory | 28 GB, page file 1,792 MB |
| System | Windows 11 Pro, Lenovo IdeaPad 5 Pro 16ACH6 |

**Check the laptop's thermal mode first.** In Lenovo's "Intelligent Cooling" the card stood at 712 MHz. In "Extreme
Performance" (`Fn`+`Q`) it runs at 1,500 to 1,815 MHz. Even there it reaches 87 °C and slows down before it reaches 55 W.
Sources: [IdeapadToolkit](https://www.github.com/reagcz/IdeapadToolkit),
[LenovoLegionToolkit](https://github.com/LenovoLegionToolkit-Team/LenovoLegionToolkit),
[Notebookcheck on this model](https://www.notebookcheck.net/Lenovo-IdeaPad-5-Pro-16ACH6-R7-5800H-RTX-3050.565689.0.html).

## Speed with the whole world loaded

Test profile (below), noon, clear sky, one run each. The camera stands for 30 s and then drives at 20 m/s.

| Run | Standing, about 6,700 draws | Driving | Card memory in use, budget 3,370 MB | Near roads |
|---|---|---|---|---|
| Streaming pool lowered to 2,000 MB | 67.6 to 70.6 ms (14.2 to 14.8 fps) | 12.4 to 17.9 fps | 3,743 to 4,118 MB in runs of this kind | blurry |
| The same with `JAXE_STREAM_KEEP_TOTAL=1` | 79.7 to 84.5 ms (11.8 to 12.5 fps) | 9.9 to 12.8 fps | 4,377 to 4,441 MB | sharp |
| This tree with the same switches, second start | 89.9 to 97.1 ms (10.3 to 11.1 fps) | 8.5 to 10.3 fps, one freeze of 6.8 s | 4,135 to 4,634 MB | sharp |

The first two runs used an earlier build of the same evening. This tree was 10 to 13 ms slower than that build. The card was hotter
(1.43 to 1.56 GHz while standing, 1.55 to 1.64 GHz before), and the whole cloud layer is drawn now. Nobody has separated the two.

- The card is the limit. Its graphics queue fills 96 to 99 % of the frame.
- Earlier runs of this day showed 23 to 28 fps. They do not count: half of the world was missing in them.
- The stock launcher preset was measured once, at 712 MHz: 7.0 fps. It has not been measured at normal clocks.
- No full lap of this build has a valid score. The benchmark wants a fresh camera frame in 90 % of its samples, which needs
  about 110 ms a frame or less without long freezes.

## What the branch changes

"Default" is the value on an NVIDIA card. Other makers keep their behaviour unless a report says otherwise.

### Picture

| Fault | Cause | Change | Switch | State |
|---|---|---|---|---|
| Dark boxes of 16x16 render pixels that flicker | Programs for waves of 64 lanes run as two waves of 32 that meet at barriers. A loop's iteration limit left the program before such a meeting, and the halves then read old words | The loop limit no longer leaves these programs (`emit/lower.rs`, `split_folds.rs`, 176 programs) | none | seen working in the game for `2f03a2df10503cef`, which drew the boxes. The other 175: only compiled and unit-tested |
| Ray-traced and sun shadow lists are never written | The driver refuses the tile classifiers: their translation asks for 64 lanes (0x80070057) | Native tile programs for 32 lanes in `shaders/replace/nvidia` | `JAXE_NVIDIA_SHADERS=0` turns them off | seen working in the game |
| Stair-step blocks in tiled sun shadows, sunlit surfaces that shadow themselves in squares | Shadow programs that need lane pairs or a split multiply-add | `nvidia_shadow_pairs.rs`, `nvidia_shadow_halves.rs`, `nvidia_split_fma.rs` | `JAXE_NVIDIA_SHADOW_PAIRS=0`, `JAXE_NVIDIA_SPLIT_FMA=0` | only compiled and unit-tested: they ran in every drive, but nobody compared the picture without them |
| Objects drawn black, grey or flashing | Mesh pipelines can read old root data when the constant buffer row is a constant | One extra value that is always 0 is added to each row number | `JAXE_NVIDIA_USER_ZERO=0` | only compiled and unit-tested |
| Near roads and walls stay blurry | The title's streaming pool holds all streamed data. Lowered to 2,000 MB it held 1,655 MB of other data and 345 MB of texture detail | The title's total stays, only the texture categories shrink | `JAXE_STREAM_KEEP_TOTAL=1`, off by default | seen working in the game, costs about 12 ms a frame here |
| Broken textures and blocky shadows from the second start on | NVIDIA's Windows driver numbers static samplers in the order they are first made. Saved pipelines keep the old numbers | All static samplers are made in one fixed order at the start (`pipeline/samplers.rs`) | `JAXE_SAMPLER_ORDER=0` turns it off | seen working in the game: the second start loaded 2,459 saved pipelines and drew the same picture as the first. A hard edge in the clouds is gone since. Not compared with the switch off |
| Black dots under lamps with DLSS | The lamps' contact shadows count on the title's own upscaler to hide their grain | Left out while DLSS runs | `JAXE_LAMP_CONTACT_SHADOWS=1` keeps them | only compiled and unit-tested |

### Card memory

The full table, with measured and expected savings, is in [memory.md](memory.md). New here: `JAXE_TEX_COMPACT`,
`JAXE_KEEP_IN_FREE`, `JAXE_GEOMETRY_CHUNK_MB`, `JAXE_FED_HEAP_HIGH`, `JAXE_ALIAS_USED`, `JAXE_LIST_TIGHT`, `JAXE_LAZY_TWINS`
and `JAXE_STREAM_RESERVE_PCT`. `JAXE_LIST_TIGHT` took about 100 MB off the card (121 to 124 MB before, 22 MB after, one run
each). The world still needs about 1,000 MB more than the card has.

### Frame time and freezes

| Change | Switch | State |
|---|---|---|
| A pipeline that the title waits for passes the compile limit | none | seen working in the game: waits of up to 17 s before. One freeze of 6.8 s is left from the last drive: a compute program compiled at its first use. It is saved after that |
| Refused streaming requests give up the core | none | seen working in the game |
| Mesh programs run as one wave of 32 lanes that loops | `JAXE_NVIDIA_MESH_FOLD=1`, off by default | only compiled and unit-tested. **Look at the picture before you trust it** |
| Light stand-in for ray tracing off | `JAXE_RT=off;JAXE_AMBIENT=0.8`, off by default | only compiled and unit-tested |
| GPU time by render target | `JAXE_CARD_TIMES=targets;JAXE_CARD_TIMES_ALL=1` | only compiled and unit-tested |

Ray tracing off alone took 15.5 ms off a frame of 73.8 ms (one pair of runs, older build). It leaves shade nearly black.

### Launcher

The launcher knows a tier for NVIDIA cards below 6 GB. Its defaults and their reasons are in [launcher.md](launcher.md).

### Check of this tree

Two starts in a row, 24 December 2026, test profile, `JAXE_STREAM_KEEP_TOTAL=1`. Looked at: the petrol station the save starts
at, the parked benchmark view, and ten driving pictures. No dark boxes, no blocky shadows, no hard edge in the sky, near roads
sharp, no error in the log. 0 of 880 picture tiles flicker at the petrol station. 2 of 880 do in the parked view, and both are
a passing car. Not looked at: night, lamps, rain, water, interiors, cut scenes, a longer session.

Unit tests of this tree: `jaxe-shader` 187 passed, `jaxe-gpu` 577, `jaxe-hle` 304, `jaxe-game` 76, `jaxe-core` 10, `jaxe` 51,
none failed. Three of them read log output and need `NO_COLOR=1` in a colour terminal. 115 tests are ignored by default and
did not run; most of them need a D3D12 device. Clippy did not run.

## Try it

1. Build: `cargo build --locked --release -p jaxe`. Add `--features bench` for the benchmark tools.
2. Put `jaxe.exe` and the folder `target\shader-replace` (with its `nvidia` folder) into an installed release's `bin`.
3. Switches go into `Extra=` in `jaxe.ini`, separated by `;`. The launcher clears `JAXE_*` environment variables.
4. The first start makes most pipelines anew and looks stuck in the menu for minutes. Judge picture and speed from the second start on.

The test profile is `lab\sets.ps1`. The switches of the runs above are in `lab\plan-keep.ps1` and
`lab\plan-check.ps1`. The scripts in `lab`
expect to lie in a folder `lab` inside an installed release. `lab\two.ps1 -Plan plan-check.ps1 -Drive 6 -Hold 20` starts
the game twice, takes pictures of the game's window only and counts flickering tiles.

## Known faults

- **The first start takes about 9 minutes** here, at full processor load: 1,548 pipelines are made anew. The second took 54 s.
- `JAXE_ALIAS_USED=1` probably causes white blotches. It is off by default ([memory.md](memory.md) says why).
- Near roads and walls stay blurry without `JAXE_STREAM_KEEP_TOTAL=1`, and that switch costs about 12 ms a frame here.
- Dark grain along the pillars under a petrol station's roof. The cause has not been looked at.
- The replaced foliage program `64ea0f3428db6a24` lacks the title's fade variant.
- **Do not use this branch with an AMD card.** AMD translates a few programs at 32 lanes as a second try. The loop limit change alters
  those too, but their cache key stays the same, so old cached translations could stay in use. Nobody has listed them yet.
- Everything over the card's budget is moved by Windows during play. This is the reason for many of the long frames.
- Some foliage near the camera shows a dotted pattern. That is the title's own fade at a very low render size.
- A page file of 1,792 MB leaves too little commit memory. Freezes and slow pipeline compiles follow from it. A page file of
  32 GB should help. This was not tried.

## Next steps, in order of expected gain

1. Get about 1,000 MB off the card: ray tracing off with the light stand-in (-364 MB), unused geometry in tiles of 64 KB to
   the PC's memory (-250 to -400 MB, idea), the twin patches in `patches` (-340 MB expected).
2. Fewer draws: 5 to 7.5 ms per 1,000 draws. The frame has about 6,500.
3. The newer shader optimizer with cheaper loads: 29 % fewer instructions and 38 % fewer buffer reads in 26 heavy programs,
   counted, not timed (`patches\speed-cs-1` and `-2`, `patches\speed-draw-1`).
4. The mesh fold: 380 of 496 mesh programs, about 40 % of the draws.
5. A cooler laptop: 5 to 11 ms.
6. A valid scored lap, for the test profile and for the stock preset.

## Reports

| File | What it holds |
|---|---|
| [picture.md](picture.md) | Every picture fault, cause, fix, evidence, open list |
| [memory.md](memory.md) | Where the 4 GB go, what each change saves, what could go next |
| [texture-objects.md](texture-objects.md) | Depth textures, their colour twins, the largest texture objects |
| [frame-time.md](frame-time.md) | What limits the frame, heat, ray tracing off, test plan |
| [day-2.md](day-2.md) | The second day: a valid scored lap, what the frame waits for, what did not help |
| [draws.md](draws.md) | Draw cost by pass and program, the mesh fold |
| [compute.md](compute.md) | Heaviest compute programs, fast set, optimizer |
| [forks.md](forks.md) | What other projects found, what was ported, what is worth porting |
| [launcher.md](launcher.md) | Launcher defaults for this tier |
| `patches` | Written but not merged, one change each. The report that names a patch gives its state |
| `lab` | The scripts used for measuring and for pictures |

Ported code names its source project in the file and is GPL-3.0-or-later like this repository. Projects that GitHub has
blocked after a takedown were not read. Left out on purpose: screenshots, frame captures, logs, caches and anything
extracted from the game.
