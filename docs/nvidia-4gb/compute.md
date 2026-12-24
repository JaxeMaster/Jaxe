# Compute shader cost on a 4 GB NVIDIA laptop card

Card: RTX 3050 Laptop, 4 GB, driver 621.01, Windows 11. NVIDIA runs shader waves of 32 lanes only. The console's compute programs use 64.

Nothing in this report was seen working in the game except the replacement for `0908c3a85098c08c`, which the repository already had.

## 1. The heaviest compute programs

Method: `JAXE_CARD_TIMES=1` in the benchmark drive (Series S profile, 720p output, DLSS Performance). The numbers are milliseconds per sampled frame.

Limits of these numbers:
- The log prints only the ten longest zones of each report. So every number is a lower bound. A dash means "not in the printed ten".
- The scenes of the runs were not matched. Compare rows, not runs.
- Of 52.7 ms on the graphics queue, only 18.1 ms was in printed zones. About two thirds of the time is still unnamed.

| Program | Name | No fast set, RT off | No fast set | Only `0908` replaced | All ten replaced | GI low |
|---|---|---|---|---|---|---|
| `87df99711607dd60` | CS_Gather_Classified_19 (cloud and volumetric march) | - | 3.28 | 2.97 | - | 1.68 |
| `2fe078146e7045ff` | CS_Primary_Shade | - | 1.38 | 1.96 | 1.70 | 2.08 |
| `a53a7977fe762268` | CS_IrradianceCache_Shade | - | - | 1.59 | 1.80 | 1.53 |
| `a64f464c720ebaed` | CS_CloudMultiScatteringCache_TimeSliced | 1.69 | 1.70 | 0.84 | 1.57 | 2.38 |
| `8a7b68076089f7a8` | CS_Gather_Classified_17 | 1.32 | - | - | 0.98 | - |
| `0908c3a85098c08c` | CS_CloudDensityField | 1.44 | 1.16 | - | - | - |
| `00167d58cc5a78d7` | CS_CopyLatestWindField | - | 1.12 | 0.41 | 0.41 | - |

Queue totals per sampled frame, with only `0908` replaced: graphics queue 52.7 ms (draws 22.9, compute 24.9, barriers 2.75, the layer's own work 1.6), compute queue 11.3 ms.

The compute queue's largest programs in that run:

| Program | Name | ms |
|---|---|---|
| `fdd56d97a806bcca` | CS_Prop_BatchNoCull | 1.93 |
| `4fb416369fc50b6e` | BatchCullCSMeshlets | 1.21 |
| `55679a0547649d0b` | CS_Tree_BatchCull | 0.73 |
| (copies back to the CPU) | | 0.61 |
| `17af15c4015cb4b6` | CS_Prop_BatchCull | 0.59 |

The Gather_Classified programs are the cloud and volumetric march. They are not global illumination.

## 2. The ten shaders of the fast set

Only `0908c3a85098c08c` has a measured gain on this card. The other nine have none. None of the nine is proven slower either: they were never timed one by one.

With all ten on, the graphics queue took 56.0 ms per sampled frame. With only `0908` on, it took 52.7 ms. The scenes were not matched, so this is a hint, not proof.

| Program | Verdict for NVIDIA | Basis |
|---|---|---|
| `0908c3a85098c08c` | Keep. 1.16 to 1.44 ms as translated. With the replacement it leaves the printed ten. In the sums over all sampled frames it went from 9.3 to 0.7 ms. | Measured |
| `eae3498e6553afa8` | No effect. The file in the `nvidia` folder wins. | Read from the code |
| `0aa7934094794dbf` | Leave out. No reason for a gain with 32 lanes. | Read from the code |
| `191ecaed66eea3b1` | A picture matter, not a speed matter (sun shadows). Left to that work. | Not judged for speed |
| `2dc364df5d3278b8`, `940c2635dc1312f4` | No measured gain. Their arithmetic was not compared with the translation. | Read from the code |
| `34fb51b8a0312e82`, `a25ed0e3d4d521ba`, `f0c91b4d2578f5bf`, `b1317a69b11072be` | No measured gain. They look correct for 32 lanes. | Read from the code |

Setting used since: `JAXE_FAST_COMPUTE_SHADERS=0908c3a85098c08c`.

## 3. Changes, in `patches`

| Change | What it does | State |
|---|---|---|
| `speed-cs-1-uniform-loads-off.patch` | The launcher sets `JAXE_UNIFORM_LOADS=0` on NVIDIA. | only compiled and unit-tested |
| `speed-cs-2-shader-optimizer.patch` (apply after 1) | The launcher sets `JAXE_SHADER_OPT=16717055` on NVIDIA instead of 200959. | only compiled and unit-tested |

Neither was timed. Neither is merged. Radeon values stay as they are; the test checks that. Both change every translation, so the first start translates all programs again.

### `JAXE_UNIFORM_LOADS`

By default the translator puts a "read the first lane" operation behind every load that is the same for all lanes. That serves AMD's scalar registers. NVIDIA only gets extra work from it. The result of the program is the same either way.

37 heavy programs, translated offline:

| | On (default) | Off |
|---|---|---|
| Instructions | 336,247 | 285,730 |
| Buffer reads | 11,796 | 9,863 |
| Views made from the heap | 4,739 | 2,162 |
| Wave operations | 17,069 | 936 |

A tester of oplite/Larp-Lite (issue 1) found that such reads cost about 10 % of the frame rate on an RTX 4090. That fits, but it is another build and another card.

### `JAXE_SHADER_OPT`

The launcher gives NVIDIA the older optimizer (200959). Radeon RX 7000 and 9000 cards already use the newer one (16716031). 16717055 is that value plus bit 1024, an exact shortcut for minimum and maximum with a constant.

Effect on one step of the march loop of `87df99711607dd60`:

| Form | Buffer reads | Views made |
|---|---|---|
| Today | 271 | 116 |
| `JAXE_UNIFORM_LOADS=0` | 227 | 39 |
| and `JAXE_SHADER_OPT=16717055` | 173 | 0 |

Risk: with the newer optimizer, AMD's compiler for RX 6000 cards crashed on about 90 programs. Nobody has checked yet whether NVIDIA's compiler takes all programs.

## 4. Replacement shaders that are not published

Four replacements were made by a script from the translation. They are derived from game code, so they stay out of this branch. None of them ever ran on a graphics card.

| Program | State | Instructions | Buffer reads | Result of the comparison |
|---|---|---|---|---|
| `a64f464c720ebaed` | only compiled and unit-tested, **outdated, do not use** | 4,408 to 3,045 | 142 to 91 | 0 lanes differ, 3,156 of 3,160 instructions reached |
| `87df99711607dd60` | only compiled and unit-tested | 10,750 to 8,580 | 366 to 255, but 10 instead of 271 per loop step | 0 lanes differ, 8,821 of 10,750 instructions reached |
| `2fe078146e7045ff` | only compiled and unit-tested | 51,033 to 35,364 | 1,681 to 878 | 0 lanes differ, 36,496 of 51,033 instructions reached |
| `a53a7977fe762268` | only compiled and unit-tested | 44,611 to 31,418 | 1,459 to 831 | 0 lanes differ, 12,492 of 32,823 instructions reached |

"Compared" means: a simulator on the CPU ran the translation and the new shader on made-up inputs and compared every write bit for bit. For `a53a7977fe762268` and `a64f464c720ebaed` the partner was the translation with the two settings of section 3.

What the comparison does not show:
- It says nothing about speed.
- Made-up inputs do not reach all code, as the table says.
- With normal numbers it noticed only 3 of 40 errors planted in `2fe078146e7045ff`. A stricter mode was added after that. In it, 0 lanes differ for all four, but it reached only 11,538 of 36,943 instructions of that program. Planted errors were not tried in the stricter mode.

### Why the `a64f464c720ebaed` replacement is outdated

The program runs 64 threads in two waves of 32. They share results through group memory behind three syncs. The translation it was made from let a lane leave the program inside a loop, before these syncs. NVIDIA's compiler can then lose track of a wave's lanes, and they read old words. The branch's translator now closes this way out for the program (list `split_folds`). The replacement still has it. It must be made again from the new translation. That build was started and stopped unfinished when the work ended.

## 5. What was ruled out

| Idea | Reason |
|---|---|
| Optimizer bits 256 and 512 (short forms of the console's product rule) | Not exact. Bit 256 was shipped once and removed because of sparks and black patches. |
| `JAXE_HOIST_LOOPS=all` | The output is the same, byte for byte. |
| Lane pairs as a speed measure | Slower by about 0.10 ms in tests of mackarelghost/soggybiscot on an RTX 5070. |
| Another project's form of `2fe078146e7045ff` | 14 to 23 % slower than the translation in the same RTX 5070 tests. |
| Another project's form of `87df99711607dd60` | No published timing, and its license (AGPL) differs from this repository's. |
| All constants of the march loop in registers | 448 words. Far too many. |
| "Fewer draws when the fast set is off" | The logs do not support it. |
| Letting each lane walk only its own lights in `2fe078146e7045ff` | Proven safe for only 4 of 10 loops. State: only written. Its unit tests never ran. Not in this branch. |

## 6. What to try next, in order of expected gain

All of these are in the state "idea", except the first.

1. **Both patches of section 3 in one run.** They are ready. Compare the same parked scene before and after.
2. **A shorter form of the console's product rule, for all programs.** On the console, zero times anything is zero. The translation spells that out with two tests, an `or` and a select. In the four programs of section 4 this is up to a quarter of all operations. larpcity/larp issue 6216 reports +5.9 % frame rate on an RTX 3070 and about 2.3 ms less GPU time on an RTX 3060, both on Linux. That form is wrong for zero times infinity, so it needs a picture check. DXVK's option file says that NVIDIA's compiler knows one exact pattern for this rule from driver 565.57 on. Whether its D3D12 compiler knows it too is open. Test: one program in three forms, timed in one parked scene.
3. **The constants of the cloud march in group memory.** The loop of `87df99711607dd60` reads 448 constant words again in every step. oplite/Larp-Lite issue 1 reports 0.63 to 0.42 ms for a sister program on an RTX 4090.
4. **Name the unseen two thirds of the GPU time.** One run with `JAXE_CARD_TIMES=1` and `JAXE_CARD_TIMES_ALL=1`. No gain by itself, but it may change this order.
5. **Cloud and water settings of the title.** `volumetrics_raymarch_quality=low`, `volumetrics_lighting_quality=low`, `volumetrics_raymarch_resolution_unclamped=off`, `water_simulation_quality=low`, `water_surface_wave_sim_quality=low`. They change the picture. None was tried.
6. **The culling programs on the compute queue** (`fdd56d97a806bcca`, `4fb416369fc50b6e`, `55679a0547649d0b`, about 3.9 ms together). Other projects have shorter forms. They were not read.
7. **One shared source for all 32 Gather_Classified programs.** larpcity/larp pull request 6308 does that. It was not read.

## 7. Tests

| Test | Result |
|---|---|
| `tools/test_auto_profile.ps1`, both patches applied | Passed: exit code 0, no failure |
| `tools/test_rx6000_auto.ps1`, both patches applied | Passed: exit code 0 |
| Window part of the launcher test (`-Wpf`) | Did not run |
| Patch 1, then patch 2 on the branch's launcher | Both apply cleanly |
| Offline translation of 37 programs against the cached ones | 37 of 37 the same |
| Cargo tests for the changes of this folder | Did not run. The patches change no Rust code. |
| Any shader of section 4 on a graphics card | Did not run |
| Any frame rate or GPU time for sections 3 and 4 | Not measured |
