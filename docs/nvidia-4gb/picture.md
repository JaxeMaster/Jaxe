# Picture faults on NVIDIA cards: what was found and fixed

Target card: GeForce RTX 3050 Laptop, 4 GB, Windows 11. Scene: outdoor daytime city drive.

One fact explains most faults here. The console runs many compute programs with 64 lanes per wave. NVIDIA runs 32 lanes only. The translator must cut such a program in two, and some of the ways to do that can go wrong.

"State" is one of four words: **seen working in the game**, **only compiled and unit-tested**, **only written**, **idea**.
Fixes marked "only compiled and unit-tested" were in the game builds of the last test drives, except where noted. Nobody compared the picture with and without each of them, so their effect is not shown.

## Overview

| Fault | Fix | State |
|---|---|---|
| Dark, flickering 16x16 pixel boxes in the sun | Loop limit moved ("fold") in `CS_DepthProcessingHBO` 2f03a2df10503cef | seen working in the game |
| The same hazard in 175 other split programs | The same fold, with a list for the cache key | only compiled and unit-tested |
| Tree cull programs that the fold misses | `patches/picture-7-fold-branched-loops.patch` | only written |
| Wrong count of ray traced shadow tiles | Patch 1, tile balance | only compiled and unit-tested |
| Objects drawn black, grey or flashing | Patch 2, user zero | only compiled and unit-tested |
| Stair-step blocks in tiled sun shadows | Patch 3, shadow pairs | only compiled and unit-tested |
| One shadow program refused by the translator | Patch 4, parked pairs | only compiled and unit-tested |
| Sunlit surfaces that shadow themselves in squares | Patch 5, split multiply-adds | only compiled and unit-tested |
| Wrong textures and blocks from the second start on | Patch 6, sampler order | seen working in the game |
| Hard vertical edge in the clouds, no clouds left of it | gone with patch 6 | seen working in the game |
| Squares in the sky while the camera turns | larger typed buffer views, not ported yet | idea |

Patches 1 to 6 and the list `split_folds.rs` are in this branch's code. Patch 7 is not; it lies in `patches`.

## 1. Dark tile boxes, split programs and the loop limit

**Seen.** About 32 tiles of 16x16 pixels stay dark in direct sun and flicker. They sit at nearly the same screen places in every run.

**Cause.** The chain, from the picture back to the source:

1. The tile word of each dark tile is 0. `ShadowTileClassify` 9991e29feaa26e3e skips a tile when a flag byte says so.
2. That byte is 255 in exactly the wrong tiles. By the program's own code it can never exceed 15.
3. The only writer is `CS_DepthProcessingHBO` 2f03a2df10503cef. It is a 64-lane program that we split over two 32-lane waves. The two halves exchange values at barriers that the translator adds.
4. The translator adds a safety limit to each loop. At the limit, a lane left the program with a bare `ret`. With such a way out in front of a barrier, the NVIDIA compiler did not keep the lanes of a half together. The halves then read words from before they met.

**Fix.** `fold_limits` in `emit/lower.rs` moves the limit test to a normal way out of the loop. No `ret` is left in front of the barrier. It now also runs for programs whose barriers come from the translator.

A second guard is in the tree too: a code rule after GimzzyLarp #112 keeps only the four valid bits of the flag before it is stored.

**Evidence.** A captured frame showed the tile words and flag bytes. The boxes were gone in the game with the fold. In the 20 pictures of the last two test drives, looked at in reduced size, no such box is visible and the sun shadows are there. Offline, the program has one `ret` instead of two and the same number of barriers.

**How far it reaches** (all compute programs with 64-lane waves, translated before and after, for a 32-lane host):

| Count | Before | After |
|---|---|---|
| Programs translated | 1,150 of 1,151 | 1,150 of 1,151 |
| Programs with a limit `ret` in front of a group barrier | 125 | 8 |
| Of these, used in the test scene | 37 | 3 |

- The one refused program, 07c93bfb77fecebb, is refused in both cases.
- 176 programs change. 58 of them run in the test scene. They are listed in `emit/by_hash/split_folds.rs`, so that old cached translations are not used.
- The 8 left over: 55679a0547649d0b, 89d08e561897d4e5, b96880482a17f632 (replaced by our own shader), and 21f7ad7863620328, 2889c21328c69e58, 651c3e09492461e5, 7c9a6a83826cdfac, 888af37a584acf98 (not used in the scene).
- 12 more programs have a limit `ret` in front of wave operations only, for example `CS_Prop_BatchCull` 17af15c4015cb4b6. Whether that does harm is not known.

State: 2f03a2df10503cef **seen working in the game**; the other 175 **only compiled and unit-tested**.

## 2. Tree cull programs

**Seen.** No fault is proven. They are the last split programs of this scene with the hazard of section 1.

**Cause.** `CS_Tree_BatchCull` 55679a0547649d0b and `CS_Tree_BatchCull_ImposterOnly` 89d08e561897d4e5 walk a hierarchy in a loop with two jumps back. One is a plain jump, the other a conditional branch. The fold wanted all jumps back to be plain.

**Fix.** `patches/picture-7-fold-branched-loops.patch`: in split programs one plain jump back is enough. The two programs get a new cache tag (31).

**Before merging:**

1. Recompute the two `ours` values (64-bit FNV-1a of the file) for `emit/by_hash.rs` and `emit/lower.rs` in `key_sources.rs`. They are not in the patch. Without them every cached translation is made again.
2. Compile it.
3. Translate all 64-lane compute programs before and after, and add every other changed program to the new list in the patch.
4. Check that no `ret` is left in front of a barrier in the two programs.

Other way: the bandaid fork runs exactly these two programs as lane pairs (see section 3). That needs two lines of data, if they translate in that form here.

State: **only written**. The patch applies to the tree and its two code files parse. It was never compiled.

## 3. Shadow programs: pairs, halves, parked pairs, split multiply-adds

There are two ways to run a 64-lane program on 32 lanes. A *split* program is two host waves that meet at barriers. A *lane pair* program lets each host thread do the work of two console lanes, so it needs no meeting.

| Patch | Cause | Fix | Evidence |
|---|---|---|---|
| 3, shadow pairs | Tiled shadow programs exchange lanes across the two halves. Several forks report 16x16 stair steps on RTX 40 and 50 cards. | 11 tiled shadow programs run as lane pairs, on NVIDIA only. `JAXE_NVIDIA_SHADOW_PAIRS=0` turns it off. | bandaid and ghostx carry the same rule; larpcity #2549. In our game test the picture stayed correct, but the dark boxes of section 1 stayed too. |
| Shadow halves | As lane pairs, five cross-lane shadow programs need more registers than the card has, and other people saw whole tiles stay dark. | They go back to split programs: `by_hash/nvidia_shadow_halves.rs`. | Upstream (#432), bandaid and ghostx made the same move. |
| 4, parked pairs | f133e35efed2a48a was then refused by the translator, so its tiles were dropped. | A code rule for this one program, after larpcity #432. | It translates again. The result is byte-identical to the upstream change. |
| 5, split multiply-adds | A surface normal is rebuilt from differences of nearly equal fused products. The driver decides whether to fuse, and the result was wrong. | In 18 tiled shadow programs a multiply and an add replace the fused form, on NVIDIA only. `JAXE_NVIDIA_SPLIT_FMA=0` turns it off. | DropItLikeItsHot 1.4 and vodka #1225. Offline, all 18 programs have no fused operation left, and other programs keep their translation. |

Two notes on patch 5:

- That all 18 programs go wrong has only been shown elsewhere for ab5455fc6abb804f.
- 191ecaed66eea3b1 is a replaced shader. Its NVIDIA variant is made by the build. Check that the build output has it, because an install without that file uses the shared one.

State of all four: **only compiled and unit-tested**.

## 4. Tile balance (patch 1)

**Cause.** `CS_ShadowTileBalanceRTCost` 7b2c3c1db2298f44 decides which shadow tiles are traced and which are drawn. A loop in it can run past the end of its table.

**Fix.** The loop bound is held at 11, as in the bandaid fork. **Evidence.** The fork's rule and the program's code. It did not change the dark boxes of section 1.

State: **only compiled and unit-tested**.

## 5. User zero (patch 2)

**Seen.** Objects drawn black, grey or flashing.

**Cause.** On NVIDIA, pixel programs in mesh shader pipelines can read old root data when the constant buffer row is a constant.

**Fix.** The host sets one extra value that is always 0, and the shader adds it to each row number. The driver can then no longer treat the row as a constant. Graphics stages on NVIDIA only. AMD translations stay the same.

**Evidence.** Upstream commit 038c34ec in larpcity. Unit tests and byte comparison here.

**Gap.** Four hand-written NVIDIA shader files still read constant rows: the two foliage includes, 7c649c422f6208e4 and c3f65a5eb6b8cbb3. The quad mask pixel shader does too.

State: **only compiled and unit-tested**.

## 6. Sampler order (patch 6)

**Seen.** Upstream reports describe wrong textures and blocky surfaces that appear on a later start, often after an update, and go away when the pipeline cache is rebuilt.

**Cause.** The driver numbers static samplers in the order in which it first sees them. A saved pipeline keeps these numbers. In the next run the order can differ. The pipeline then samples through wrong samplers, and no error is reported.

**Fix.** All known static samplers are made in a fixed order right after the device is created. The place numbers are part of the name of each saved pipeline. Switch: `JAXE_SAMPLER_ORDER=0` turns it off.

**Evidence.** GimzzyLarp #40, Revive #109, larpcity #1149 and #2206.

**Seen in the game.** The published tree was started twice. The first start made 1,494 pipelines anew. The second one loaded 2,459 saved ones and made one. Both draw the same picture: the still road at the petrol station differs by 2.6 of 255 on average, and by more than 24 nowhere. The edge in the sky (section 7) is gone in both.

**Still open.** Nobody compared the two starts with `JAXE_SAMPLER_ORDER=0`. If wrong pictures come back, the driver's own shader cache may hold the same error. Revive #109 has a further step for that, a marker sampler in each root signature.

State: **seen working in the game**.

## 7. Vertical edge in the sky (gone)

**Now.** Both starts of the published tree show whole clouds across the picture, and the clouds that were missing on the left are there. The same scene, weather and time of day showed the edge in the last build before it. The sampler order (section 6) is the change that fits: a repeating map read through a clamping sampler loses everything past its border. Other changes came into the build at the same time, so only a run with `JAXE_SAMPLER_ORDER=0` would prove it.

The notes from before the fix follow.

**Seen.** A hard, nearly vertical edge near the middle of the picture. Left of it the sky is clean and each row of pixels is flat. Right of it there is thin haze, and the cirrus clouds are cut at the edge. The edge is 10 to 20 pixels wide at 1920x1200. It leans slightly.

**What is known.**

- It stays at the same compass direction during a whole drive. So it is not a screen tile, and it is very far away or tied to the direction.
- The clouds are made in three steps. `CS_CloudMap` 1f69e52b2cb228b9 blends weather images into a flat map. `CS_CloudDensityField` 0908c3a85098c08c makes a volume from it. `CS_FarScatter_NoCloudLights` 585ecfc8622dffca marches through that volume.
- The flat map and the volume repeat. They are read with a wrapping sampler. Curves and one weather image are read with a clamping sampler.
- `CS_SkyMain` 348e1e8c414c7eca draws only stars and the milky way over the sky table. It is not the source.
- No fork thread describes this edge. larpcity #3845 and #4123 are about seams in thick 3D textures, and that fix is in this tree already.

**Best guess at that time.** At the border of the repeating map one side is read with the wrong sampler. This would cut the clouds along a straight line in the world.

State: **seen working in the game**.

## 8. Tests

| Test | Result |
|---|---|
| `cargo check -p jaxe-gpu` with patch 6 | passed |
| `cargo test -p jaxe-gpu --lib pipeline::samplers` | 3 passed, 0 failed |
| Patch 7: `git apply --check` and parse with `rustfmt` | passed |
| Patch 7: compile and translate | did not run |
| 11 shadow programs without lane pairs, before and after the fold (32-lane hosts that are not NVIDIA) | did not run |
| AMD's forced 32-lane path, before and after the fold | did not run |

The last two were stopped during their build. So there is **no list for other hosts**. It matters for this reason: the tag in `split_folds.rs` is used only when the host's largest wave is 32 lanes. AMD translates a few programs at 32 lanes as a second try. The fold changes those too, and their cache key does not change. Make that list before this goes to AMD users.

## 9. Ruled out

| Idea | Why not |
|---|---|
| The tiled shadow program 191ecaed66eea3b1 draws the dark boxes | Forced to write "lit", the boxes stayed dark |
| Ray tracing | Same boxes with it on and off |
| The tests in `ShadowTileClassify` | All four off, same boxes |
| Barrier shortcuts, second queue | All off, same boxes |
| A race in `CS_CopyShadowTileCounts` 1b665832ef2a0ca6 | A safe replacement ran, same boxes |
| Lane pairs for 2f03a2df10503cef | Not needed after the fold |
| Exempt counted loops from the limit (part of larpcity #432) | A hang on an RTX 4080 is reported |
| Clamp a negative ray start (GimzzyLarp #46) | The formulas in our shaders cannot get negative with valid normals |
| larp-more-better #34, #46, #54; larp-frontier #35, #47; larpcity #5395 | No fix in the thread |
| Jaxe #346, #516, #579, #592 | AMD only, or no cause found |

## 10. Open list, best first

1. **Typed buffer views that are too short.** larpcity #5522 (commit e9ff69c1), GimzzyLarp #45. `CS_GenerateRayCoords` 022eb4531da1421b writes more tiles than the view holds, and the rest is dropped. Fog and clouds then keep old content. Upstream lets each typed view reach 4 KiB further, inside its buffer. In this tree: `elements_inside` in `crates/jaxe-gpu/src/descriptor/host.rs`, two callers. State: idea.
2. **Proof for the sampler order:** two starts with `JAXE_SAMPLER_ORDER=0`, then look at the sky (section 7).
3. **Patch 7** and the lists for other hosts.
4. **Upstream fixes for 32-lane hosts that this tree lacks**, all in larpcity:

| Commit or number | What it covers | Programs of this scene |
|---|---|---|
| ddeceb8c (#2096) | Lane checks that forget the value already in the target register | not counted |
| c35dbc4c (#6131), #6160 | Waves that meet inside a loop which lanes leave one by one | df3cf10a274e26ca |
| 38d35b8a (#132) | Counters in shared memory, two or more per program | 369cbe906ea72764 |
| 3782be1c, 5abd782a (#5980), ba0bd057 (#4114) | Exact rules, barriers in wide waves, branches on empty masks | not counted |
| #521 | Tile mark shared by the whole group in the replacement of 191ecaed66eea3b1 | 191ecaed66eea3b1 |

5. **Rules of other forks for used programs:** a water guard for `CS_TemporalResolve2_Water` 9a33a94e28209a2f, e07a678d3f79d4cd (reads by idle lanes), and 71883e40620a567a, 63381c3250b287fa, ff6fdf23ce0b9048 (opaque ray queries). All in bandaid.
6. **`CS_GenerateMaterialMasks` f0c91b4d2578f5bf:** two forks use a wider wave form against small unlit blocks. This tree does not.
7. **Point sampling at texel edges.** Downsampling passes that read exactly between two texels can pick the other one on NVIDIA. Candidates: af702fa3ced4e6be, e4a4da9c0f4d810e, 5c6224a6bc3a4066, 9bdd33d77fb8ca0f, 2da4beb386509b77, 139e01b0f71621d9, 3811b0734e389cd6, 6c4160eab4a573bb.
8. **Late textures.** In one test drive a painted wall and some near trees were still drawn with very coarse textures. larpcity #3237 names a limit on texture upgrades per frame. Not examined.
9. **Log line about descriptors of destroyed objects.** At least ten per run. It could cause flicker. Not examined.
10. **Fork threads not read yet:** DropItLikeItsHot #236, #242, #244, #370; Darner #1015, #1046, #1055, #1068; larpcity #2414, #2990, #6178; larp-more-better #136.

## Sources

Ported code is GPL-3.0-or-later and names its source in the file: larpcity/larp (upstream), bandaid, ghostx, DropItLikeItsHot, GimzzyLarp, Revive, vodka.
