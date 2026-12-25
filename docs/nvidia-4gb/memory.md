# Card memory on a 4 GB NVIDIA card

Test card: RTX 3050 Laptop, 4 GB. Windows gives the program a budget of about 3,370 MB of it.
Settings: Series S mode, 1280x720 output, DLSS Performance (640x368 rendered), low detail, streaming pool 2,000 MB, benchmark drive.
All figures come from the program's own memory lines in single runs. There were no repeats, so differences under about 50 MB mean little.

**States used here:** seen working in the game / only compiled and unit-tested / only written / idea.

## Where the memory goes

One run with `JAXE_STREAM_KEEP_TOTAL=1`, without patches 12 and 13. The benchmark stands for 30 s before it drives; the two columns are assigned by that time.

| On the card, MB | Parked, about 15 s in the world | Driving, about 55 s |
|---|---:|---:|
| Geometry (vertex, index and meshlet pieces) | 708 | 835 |
| Streamed textures | 724 | 698 |
| Render targets and other whole textures | 720 | 690 |
| Alias pool (targets that share memory) | 515 | 515 |
| Ray tracing | 257 | 364 |
| Copies of the title's buffers | 320 | 329 |
| The title's graphics heap | 174 | 174 |
| Scratch buffers and tables of the lists | 79 | 124 |
| Sharpening | 7 | 7 |
| Free space inside our own heaps | 366 | 148 |
| In no pool (driver, DLSS, swap chain, shader code, descriptor heaps) | 503 | 553 |
| **In use** | **4,377** | **4,441** |
| **Budget** | **3,370** | **3,370** |

The rows are rounded, so they add up to 4 MB less than the total.

The use went above the card's 4 GB. So the figure must also count memory that Windows has moved to the PC's memory.

### The part in no pool

- It is 139 to 140 MB in the menu, about 420 MB in the first seconds of the world and 510 to 560 MB while driving (up to 644 MB in older runs). It never falls.
- Creating pipelines is not the cause: it was 139 MB with 252 loaded pipelines and 140 MB with 2,312.
- Ray tracing is not the cause: with ray tracing off it was 508 to 523 MB.
- What grows it is therefore first used when the world is drawn. DLSS is made in that moment, but I do not know its share.
- A suspicion, not proven here: scratch memory that the driver reserves for every shader thread, sized by the heaviest shader. Reports about other systems point that way: TrustNo1/Darner #298 and #394 (NVIDIA on Linux), BuxtonBolte/larp-battlemage #1 (Intel).

### Geometry

- One captured frame named 7,482 geometry pieces. They touch 129 to 179 MB when counted in 64 KB tiles, of a span of 582 MB.
- Counted in 1 MB chunks they touch 403 MB. Used and unused pieces lie side by side, so a priority per heap cannot separate them.
- This is one frame. It does not show what ray tracing or shaders read through addresses in tables.

## Why roads were blurry: the texture pool was full

- The title keeps textures and other streamed data in one pool with one total.
- Lowering that total to 2,000 MB left little for textures: about 1,655 MB was other data, so about 345 MB remained for texture detail. The title refused thousands of texture loads per frame.
- `JAXE_STREAM_KEEP_TOTAL=1` leaves the title's own total (3,977 MB) alone and lowers only the texture categories. The switch was already in the program.
- State: seen working in the game. The pictures of the test drive show a sharp world.
- Price: about 4,440 to 4,510 MB in use while driving instead of about 3,730 to 4,110 MB in the runs before, and frames of about 80 to 100 ms instead of 60 to 70 ms.

## What the adaptive memory manager does over budget

Read from its code (`cardmem/auto.rs`) and from the logs of three drives.

- It looks once per second and has five levels: Normal, Elevated, High, Critical, Emergency. Its target is about 2,965 MB of the 3,370 MB budget.
- Over budget it climbs one level per look, or faster when the program stalls. In all three drives it reached Emergency right after the world appeared (within 4 s in the run I timed) and never came down.
- It cannot come down there, because the memory the frame needs is already above the budget. By the time it reached Emergency it had freed 4 MB.
- At Emergency, a card of up to 6 GB loses two detail levels on every streamed texture, near ones included. The larger of this and the player's setting counts. With "texture detail: 2 levels down" chosen, as in our tests, the manager changes nothing more.
- So on a 4 GB card it lowers the picture for good and does not solve the shortage. Players who choose full detail will still see blurry near textures.

## The memory patches

| Patch | Switch | What it changes | Saving | State |
|---|---|---|---|---|
| 2 kept in free space | `JAXE_KEEP_IN_FREE` (on below 6 GB, not on AMD) | Unused detail levels stay in free heap space instead of being dropped and uploaded again | No card memory. Fewer uploads expected, not measured | seen working in the game |
| 3 compaction | `JAXE_TEX_COMPACT=1` (off) | Moves streamed textures out of nearly empty heaps, so the heaps go back to Windows | Measured with `JAXE_KEEP_IN_FREE=0` and `JAXE_UPLOAD_RESERVE_MB=1024`: about 250 to 330 MB for the three together. Its own share is not known | seen working in the game |
| 4 floor for kept textures | none (part of 2) | Leaves 64 MB of heap space free, not 256 | No card memory | only compiled and unit-tested |
| 5 PC heaps | none (not on AMD) | An empty heap in PC memory is not freed because the card is full | No card memory. Fewer remade heaps expected | only compiled and unit-tested |
| 9 diagnostics | none | More detail in the memory lines | None | seen working in the game |
| 10 geometry chunks | `JAXE_GEOMETRY_CHUNK_MB` (1 on NVIDIA, else 4) | Maps geometry memory in 1 MB steps | Expected 41 to 66 MB. Geometry was 499 to 548 MB in one run with it and 580 to 600 MB in two runs without, but other things differed too | seen working in the game |
| 11 graphics heap priority | `JAXE_FED_HEAP_HIGH` (on for NVIDIA) | Asks Windows to keep the title's graphics heap on the card | No memory. Speed gain not measured here | seen working in the game |
| 12 alias pool | `JAXE_ALIAS_USED=1` (**off by default** since 25 December) | Reserves room only for the shared targets earlier runs really used | The pool fell from 515 to 301 MB, but the picture had faults (see below) | seen in the game, **faulty** |
| 13 list buffers | `JAXE_LIST_TIGHT` (on for NVIDIA) | About 770 lists each hold two or three tiny buffers that take 64 KB each. They now use 4 KB pages | Measured: the lists' part on the card fell from 121 to 124 MB to 22 MB at the same points of the drive (one run each). The part in the PC's memory stayed at about 108 MB | seen working in the game |

Patches 4 and 5 were part of builds that ran, but I did not check their effect. For 10 and 11 the log shows the switch is active; that is all I saw.
**Why 12 is off:** its list was filed under a hash of all 644 targets, and that hash changed from start to start, so it had no effect. Now each target has its own key. The first run that found its list had white blotches on a pillar and a glowing car. The next run had the full pool and none of that. One run each, so the pool is the likely cause, not a proven one. 109 unused targets had no place in the smaller pool. Whether they cause it has not been looked at. No gain in speed was seen.
Sources: 3 follows the "bandaid" fork; 10 follows kodachromez and dilih; 11 follows TrustNo1/Darner #1180; the idea behind 13 is also in Nerr/larp-nerr #1. All are GPL-3.0-or-later and are named in the code.

**What to watch with 12:** if a target gets a wrong place, there would be coloured dots or lines at water edges, or wrong blocks in shadows and reflections. Compare with the switch left out.

## Tests

| Tests | Code | Result |
|---|---|---|
| Patches 10, 11 and 12 together | the main tree of the early evening | 8 passed, 0 failed |
| Patches 12 and 13 together, plus the heap, residency and geometry tests | the main tree with 10 and 11 merged, before 12 and 13 were merged there | 25 passed, 0 failed, 5 ignored |

The 5 ignored tests need a real graphics device. They were not run. The new logic of 13 that has a test is the size rule for the argument buffers; the placing itself has no test.

The full unit test suites of the changed library crates ran later, on the published tree, and passed.

## What could go next, from about 4,400 to 3,370 MB

| Step | Expected, MB | Price or risk | State |
|---|---:|---|---|
| 1. Ray tracing off | 364 to 392 (392 measured between two older runs) | Lighting changes | seen working in the game |
| 2. Move geometry unused for some seconds to PC memory in 64 KB tiles, and back when a draw names it | 250 to 400 | Most work. Late reads over the bus. Based on one captured frame | idea |
| 3. Alias pool, patch 12 | 214 measured | Picture faults, see above | seen in the game, faulty |
| 4. List buffers, patch 13 | done: about 100 measured | Low | seen working in the game |
| 5. Interface surfaces at half size, with their depth | 48 to 96 | Softer interface. Halving only the colour breaks it. Effects that use screen positions must be checked | idea |
| 6. DLSS preset E instead of K | 40 to 90, a rough guess | Different picture | idea |
| 7. Low priority for large copies of title buffers that stay idle | about 50 | Windows moves them out first. No lower figure in the log | idea |
| 8. Log the use when each shader is first used, to split the part in no pool | none itself | Shows whether one heavy shader costs a lot | idea |

Steps 2 to 7 together give about 580 to 970 MB. That ends between about 3,470 and 3,860 MB, still over the budget. Reaching 3,370 MB also needs ray tracing off or a smaller texture budget. These are estimates, not results.
The colour twins of shadow maps (about 170 MB) are covered by other work in this branch.

## Ruled out

| Idea | Reason |
|---|---|
| Streaming pool of about 1,120 MB | The world never finishes loading |
| All priorities off (`JAXE_RESIDENCY_PRIORITY=0`) | Reported slower on the same card model (larp #5421) |
| 4 MB blocks for streamed textures | Reported slower in a fork: 388 ms against 146 ms |
| Alias pool in tiles | cuddlyblanket/larp-frontier #61 reached 41 % of its pool; ours is already at 35 % |
| Splitting the alias heap (JaxeMaster/Jaxe #608) | Saves no memory here |
| Smaller graphics heap (174 MB) | The title writes into it directly; it would need a change to the title |
| Smaller NVIDIA shader heap setting | Nothing is reserved in advance, so it frees nothing, and forks report device loss when it is too small |
| A lower render size | Not pursued: the picture is already rendered at 640x368 |
| The forks' half-size interface as it is | It leaves the depth surface at full size, which would break the interface here |
| Dropping idle copies of title buffers | They hold data written by the card, with no other copy |
