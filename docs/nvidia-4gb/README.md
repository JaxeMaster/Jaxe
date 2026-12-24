# NVIDIA cards with 4 GB: state of the work, 24 December 2026

This branch collects one day of work on an RTX 3050 Laptop with 4 GB. It is work in progress, not a release.

**The goal is not reached.** It was a smooth 30 fps, with 25 fps on average, on the route of the launcher's own benchmark.
With the whole world loaded the test laptop runs at 10 to 18 fps. The picture is much better than before. The speed is not.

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
| Broken textures and blocky shadows from the second start on | NVIDIA's Windows driver numbers static samplers in the order they are first made. Saved pipelines keep the old numbers | All static samplers are made in one fixed order at the start (`pipeline/samplers.rs`) | `JAXE_SAMPLER_ORDER=0` turns it off | only compiled and unit-tested. The game's log shows that the samplers are made first; no picture was compared yet |
| Black dots under lamps with DLSS | The lamps' contact shadows count on the title's own upscaler to hide their grain | Left out while DLSS runs | `JAXE_LAMP_CONTACT_SHADOWS=1` keeps them | only compiled and unit-tested |

### Card memory

The full table, with measured and expected savings, is in [memory.md](memory.md). New here: `JAXE_TEX_COMPACT`,
`JAXE_KEEP_IN_FREE`, `JAXE_GEOMETRY_CHUNK_MB`, `JAXE_FED_HEAP_HIGH`, `JAXE_ALIAS_USED`, `JAXE_LIST_TIGHT`, `JAXE_LAZY_TWINS`
and `JAXE_STREAM_RESERVE_PCT`. The world still needs about 1,000 MB more than the card has.

### Frame time and freezes

| Change | Switch | State |
|---|---|---|
| A pipeline that the title waits for passes the compile limit | none | seen working in the game: waits of up to 17 s before, none over 0.8 s since |
| Refused streaming requests give up the core | none | seen working in the game |
| Mesh programs run as one wave of 32 lanes that loops | `JAXE_NVIDIA_MESH_FOLD=1`, off by default | only compiled and unit-tested. **Look at the picture before you trust it** |
| Light stand-in for ray tracing off | `JAXE_RT=off;JAXE_AMBIENT=0.8`, off by default | only compiled and unit-tested |
| GPU time by render target | `JAXE_CARD_TIMES=targets;JAXE_CARD_TIMES_ALL=1` | only compiled and unit-tested |

Ray tracing off alone took 15.5 ms off a frame of 73.8 ms (one pair of runs, older build). It leaves shade nearly black.

### Launcher

The launcher knows a tier for NVIDIA cards below 6 GB. Its defaults and their reasons are in [launcher.md](launcher.md).

## Try it

1. Build: `cargo build --locked --release -p jaxe`. Add `--features bench` for the benchmark tools.
2. Put `jaxe.exe` and the folder `target\shader-replace` (with its `nvidia` folder) into an installed release's `bin`.
3. Switches go into `Extra=` in `jaxe.ini`, separated by `;`. The launcher clears `JAXE_*` environment variables.
4. The first start translates shaders again and makes every pipeline anew. Judge the picture from the second start on.

The test profile is `lab\sets.ps1`. The switches of the two runs above are in `lab\plan-keep.ps1`. The scripts in `lab`
expect to lie in a folder `lab` inside an installed release. `lab\two.ps1 -Plan plan-check.ps1 -Drive 6 -Hold 20` starts
the game twice, takes pictures of the game's window only and counts flickering tiles.

## Known faults

- **This exact tree has not been driven yet.** The last test drives used a build without the sampler order, `JAXE_ALIAS_USED`,
  `JAXE_LIST_TIGHT` and the lamp change. The speeds above come from that build.
- A hard, nearly vertical edge in the thin clouds. It stays at one compass direction. The cause is not known
  ([picture.md](picture.md), section 7).
- Near roads and walls stay blurry without `JAXE_STREAM_KEEP_TOTAL=1`, and that switch costs about 12 ms a frame here.
- The petrol station of the saved game showed blocky shadows in an earlier build. It has not been looked at again.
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
| [draws.md](draws.md) | Draw cost by pass and program, the mesh fold |
| [compute.md](compute.md) | Heaviest compute programs, fast set, optimizer |
| [forks.md](forks.md) | What other projects found, what was ported, what is worth porting |
| [launcher.md](launcher.md) | Launcher defaults for this tier |
| `patches` | Written but not merged, one change each. The report that names a patch gives its state |
| `lab` | The scripts used for measuring and for pictures |

Ported code names its source project in the file and is GPL-3.0-or-later like this repository. Projects that GitHub has
blocked after a takedown were not read. Left out on purpose: screenshots, frame captures, logs, caches and anything
extracted from the game.
