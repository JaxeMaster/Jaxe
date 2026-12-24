# Draw cost on an NVIDIA laptop card with 4 GB

Card: RTX 3050 Laptop, 4 GB. The title renders 640x368 and DLSS makes 1280x720 of it.
The full world runs at 13 to 18 fps. One frame takes 55 to 77 ms, and the card is busy all the time.

Every change below has exactly one of four states: **seen working in the game**, **only compiled and unit-tested**,
**only written**, **idea**. No change in this report has been seen working in the game.

## Summary

- Draws cost about 29 ms a frame, compute on the graphics queue about 28 ms, and compute on the second queue about 11 ms.
- The cost seems to follow the number of draws and triangles, not the number of pixels. That comes from soggybiscot's
  measurements on an RTX 5070. It is not measured on this card.
- Foliage is the most expensive geometry per draw: 20 to 54 microseconds, against about 4 for ordinary world geometry.
- The time shown as "title: barriers" (3 ms) also holds the whole DLSS pass. DLSS had no time zone of its own.
- The mesh fold has never run on a card. It is off by default and should stay off until someone has compared the picture in
  the game.

## Where the draw time goes

Two sources are combined here:

- The draws come from one captured frame (3338): 6,391 draws and 1,921 dispatches.
- The times come from the sampled GPU timer: 76 report lines from seven runs with the full world, about 333 sampled frames.

The timer names only the ten heaviest zones in each line. "Measured" is the part it named. The rest of the cost is spread
over the other draws by their number, so it is an estimate. A row with 0 measured is a pure estimate. The rows add up to
about 1 ms less than the total: that part could not be assigned to a draw of this frame.

| Pass | ms a frame | measured ms | draws | ms per 1,000 draws |
|---|---|---|---|---|
| G-buffer, opaque world, 6 targets, 640x368 | 12.7 | 4.5 | 3,057 | 4.2 |
| G-buffer, foliage and far models, 3 targets, 640x368 | 5.3 | 4.0 | 476 | 11.2 |
| Sun shadow map, 4 cascades of 1536x1536 | 3.3 | 0.1 | 956 | 3.4 |
| Depth only, 640x368 | 2.4 | 0 | 705 | 3.3 |
| Forward colour, 640x368 | 1.2 | 0.1 | 342 | 3.6 |
| G-buffer, skinned models, 6 targets | 1.1 | 0 | 326 | 3.3 |
| Glass and transparent | 0.6 | 0 | 181 | 3.3 |
| Forward prepass | 0.4 | 0 | 120 | 3.3 |
| Small maps, 256x256 | 0.3 | 0 | 93 | 3.3 |
| All other draws | 0.5 | 0.1 | 135 | about 3.5 |
| **All draws** | **28.8** | | **6,391** | **4.5** |

Other work on the graphics queue: title barriers with DLSS 3.0 ms, the layer's own work 1.8 ms, other title commands 0.6 ms.

Only the sun shadow map is drawn larger than the picture needs. Its cost is geometry, so a smaller map would save little.
Two draws write the 1280x720 output. Everything else is 640x368 or smaller.

### Heaviest programs

| Mesh program | What it draws | ms a frame | draws | microseconds a draw | folds |
|---|---|---|---|---|---|
| `89a622617919c92a` | foliage, skinned | 1.74 | 32 | 54 | no |
| `b7a81f5b96f4ca93` | ordinary world geometry | 1.70 | 255 | 6.6 | yes |
| `adc5c689b0552cc2` with pixel `64ea0f3428db6a24` | foliage | 1.12 | 24 | 47 | no |
| `0a2ea81ca59d6510` | vehicles | 0.99 | 65 | 15 | yes |
| `adc5c689b0552cc2` with pixel `d3bf7d8dc468a3d7` | foliage | 0.90 | 44 | 20 | no |
| `38ad582f523fd7cf` | cables | 0.87 | 71 | 12 | yes |
| `45f081396c2c59ba` | far models | 0.68 | 161 | 4.2 | no |
| `a6a6702e5c2a8ba9` | terrain | 0.17 | 8 | 21 | no |

Two more programs matter by their number of draws: `3a087a87f2a2ad3c` (560 draws) and `8f690b0f5dbbce02` (364 draws).
Their cost is about 1.1 ms each. That is an estimate by count. Neither folds.

### Barriers

The frame has 712 barrier calls from the title: 677 global entries and 1,769 texture entries. None is empty.
401 of them stand between two dispatches and 31 between two draws.

In the captured command order DLSS runs directly after such a call. The timer opened no zone there, so the DLSS time was
added to the barriers. The logs fit this. The typical cost per run stays between 2 and 4 ms while the draws vary between 9
and 31 ms. The exact share of DLSS is not measured yet. Scaled from NVIDIA's public table for an RTX 3060, preset K should
cost about 1.6 ms here.

## The changes

| Change | Switch | State |
|---|---|---|
| Mesh fold | `JAXE_NVIDIA_MESH_FOLD` | only compiled and unit-tested |
| Half rounding by the card | `JAXE_SHADER_OPT` without bit 131072 | only compiled and unit-tested |
| Card times by target | `JAXE_CARD_TIMES=targets` with `JAXE_CARD_TIMES_ALL=1` | only compiled and unit-tested |
| Time zone for DLSS | none | only written |
| Newer shader optimizer on NVIDIA | `JAXE_SHADER_OPT=16585983` | idea |

### Mesh fold

**What it does.** The title's mesh programs run 128 threads in a group. NVIDIA runs 32 threads in a wave, so one group is
four waves. Each wave reads the same shared data again: the meshlet, the instance and its matrices. The fold runs the group
as one wave of 32 threads that loops. It makes the shared reads once, ahead of the loop. The loop stops after the last
vertex or triangle of the meshlet. The program also declares its real counts instead of 128 and 128.
The method is ported from bandaid (GPL-3.0-or-later).

**Why it should help.** This is the work of a folded group compared with today's group. It was counted in the translated
programs and is not a time measurement.

| Loops the meshlet needs | buffer reads | instructions |
|---|---|---|
| 1 (up to 32 vertices or triangles) | 25 % | 26 % |
| 2 (up to 64) | 45 % | 48 % |
| 3 (up to 96) | 66 % | 71 % |
| 4 (up to 128) | 86 % | 94 % |

Larp-Lite's own notes report about 16 % less time for folded programs on an RTX 4080 SUPER. I know of no timing on a 4 GB
card.

**How many fold.** Of the 496 mesh programs drawn in the logged runs, 380 fold and 116 are refused. In frame 3338, 2,604
mesh draws use a program that folds and 2,814 use one that does not. The other 973 draws use vertex programs.

**Why programs are refused.** Nearly all refused programs do work for each thread before the counts are known, so the
counts cannot be made once for the group. An earlier build of the pass gave this reason for 114 programs. It refused 4
others because their threads look at each other in further ways. The final build refuses 116, and I did not count the
reasons again. A refused program keeps today's form.

**Tests on the mesh fold**

| Test | Result |
|---|---|
| Two unit tests of the pass, on the rebased code | passed |
| Six other tests selected with them, among them the shader cache keys and the switch list | passed |
| Translation of all 496 drawn mesh programs, before the rebase | all translate, 380 changed |
| Interpreter comparison of old and new form on made-up data, before the rebase | 490 programs, 2,877 groups. No folded program differed. 27 programs were flagged. None of them folds, and their code is unchanged |
| The same translation and comparison after the rebase | **did not run** |
| Type check of the GPU crate after the rebase | **did not finish** in my copy |
| In the game, or on any card | **did not run** |

The two files that hold the pass are the same before and after the rebase. The code around them changed: graphics programs
now add a zero to their user data rows on NVIDIA. The comparison has not covered the two together.

**Could it draw wrong or missing geometry?** I know of no case. These gaps remain:

- It changes 380 programs at once. A fault would show as missing or broken world geometry.
- The comparison used made-up data and an interpreter, not a card or a driver.
- Six programs could not be compared at all. I did not check whether they fold.
- It relies on a 32-thread mesh group running as one wave. NVIDIA cards do this, but Direct3D does not promise it.

**So it should be off by default** until someone has compared the picture in the game. The tree has it that way: it needs an
NVIDIA card and `JAXE_NVIDIA_MESH_FOLD=1`.

**How to test it.** Start twice at the same place, once with the switch at `1` and once without it. The first start translates
the mesh programs again, so measure the second start. Look for holes, missing objects and flicker in buildings, vehicles
and cables.

### Half rounding

The console rounds 16-bit float results to the nearest even value. The translator adds about 20 instructions after each such
result, for cards that round toward zero. Reports in larp #3299 (RTX 5070 Ti) and DropItLikeItsHot #353 (RTX 4090) say that
NVIDIA's own conversion already rounds correctly for every input. The extra instructions would then be wasted on NVIDIA.

| Program | share of its instructions |
|---|---|
| far model pixel program `59b1ba494f18c894` | 51 % |
| vehicle mesh program `0a2ea81ca59d6510` | 15 % |
| world mesh program `b7a81f5b96f4ca93` | 7 % |

The launcher test for this change passed. A second test asks the card itself about all 2^32 inputs. It compiled before the
rebase, but **it has never run on this card**. Run it before the change becomes the default:
`cargo test -p jaxe-shader --features host --test half_rounding -- --ignored --nocapture`.
This change is a separate patch. It was not part of the merge.

### Card times by target

The normal timer names draws by program and shows only the heaviest ones. This mode adds up draws by the set of targets they
write, with the number of draws. It would replace the estimates in the first table with measured times. It compiled before
the rebase and applied to the main tree unchanged. It has no unit test of its own and has not run in the game.

### Time zone for DLSS

One line gives DLSS its own zone in the timer. It makes nothing faster. It corrects the barrier number.

### Newer shader optimizer

The tree already has a stronger optimizer from larp-amd. The launcher uses it on RDNA 3 and RDNA 4 only. I translated 26 of
the heaviest programs of this scene with it, without the half rounding instructions, and counted:

| | instructions | buffer reads |
|---|---|---|
| 26 programs together | 29 % fewer | 38 % fewer |
| `b7a81f5b96f4ca93`, world | 31 % fewer | 38 % fewer |
| `0a2ea81ca59d6510`, vehicles | 34 % fewer | 30 % fewer |
| `89a622617919c92a`, skinned foliage | 24 % fewer | 32 % fewer |
| `adc5c689b0552cc2`, foliage | 24 % fewer | 34 % fewer |

These are counts, not times. The same optimizer made AMD's compiler fail on RDNA 2, so the first start on NVIDIA needs
attention. The value in the table of changes also sets bit 1024, which my counts did not include.

## Ruled out, with the reason

| Idea | Reason |
|---|---|
| Merge or narrow barriers | An RTX 3050 trace in larp #2975 puts all barrier calls at 0.33 ms a frame. Tests there on an RTX 3090 and RTX 4080 gained nothing |
| Fewer mip copies | They cost about 0.01 ms a frame |
| Async compute on NVIDIA | A report for an RTX 3050 found it about 5 % slower |
| Join single indirect draws | Slower in the reports I read |
| Real counts without the fold | larp #2975 expects no gain |
| Write the foliage programs as one wave by hand | Only about 5 to 9 % fewer instructions |
| Hand-written mesh programs from one fork | Slower than the plain translation, by its own notes |
| Variable rate shading | Loses picture quality, and pixels are not the limit at 640x368 |
| Trim unread mesh outputs | They cost nothing |

## Title settings

| Setting | What you lose |
|---|---|
| `local_shadow_quality` low | No objects. Lamp shadows are coarser. This is the title's own Series S value |
| `JAXE_SHADOW_CASCADES=3` or `2` | No objects. Far sun shadows disappear |
| `lod_scale` 0.5, `grass_lod` 0.25, `small_cull_threshold` 4 (in use now) | Far objects, grass and small objects vanish or appear late |

The last row can cause visible pop-in. The title's own values bring these objects back and cost draws.

## What to try next, in order of expected gain

The order is a judgement from instruction counts. No gain here is measured.

1. The newer optimizer without the half rounding instructions: `JAXE_SHADER_OPT=16585983`. It reaches almost every program.
   All shaders are translated again once. **Idea**
2. The mesh fold, after a look at the picture. It reaches about 40 % of the draws. **Only compiled and unit-tested**
3. Half rounding alone, if the optimizer causes trouble: `JAXE_SHADER_OPT=69887`. **Only compiled and unit-tested**
4. One run with card times by target and the DLSS zone, to replace the estimates in this report.
   **Only compiled and unit-tested** for the first, **only written** for the second
5. DLSS preset E or F instead of K. Scaled from NVIDIA's table it could save about 1 ms, but the picture gets worse,
   and NVIDIA calls both presets outdated. **Idea**
6. Cheaper legacy multiply (bit 512 of `JAXE_SHADER_OPT`): about 5 % fewer instructions in the same 26 programs, counted
   without the optimizer. **Idea**

## One picture fault found on the way

The title fades some foliage by drawing only part of every 2x2 pixel block. Our replacement pixel program
`64ea0f3428db6a24` has no such variant, so these draws appear whole. In one run this hit about one draw every two frames.
It does not hide objects. There is no patch yet.
