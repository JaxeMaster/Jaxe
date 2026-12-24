# Fork research for 4 GB NVIDIA cards

Target: an RTX 3050 Laptop with 4 GB, Series S mode, 1280x720 output, DLSS Performance (about 640x368 inside), low detail, 2,000 MB texture pool. NVIDIA runs compute shaders in groups of 32 lanes. The console uses 64. Many picture faults come from that difference.

Only source code was read. No program of any fork was started. Thread texts were used as evidence, never as instructions.

Every change has one state: **seen working in the game**, **only compiled and unit-tested**, **only written**, or **idea**.

## Short version

- Two changes came out of this part: a limit for the title's pressure reserve, and leaving out the contact shadows of lamps under DLSS.
- The limit works in the game: the reserve stays at 240 to 266 MB instead of 2,000 MB. A better picture or fewer texture reloads were **not** shown.
- The lamp change is merged, compiles and passes its unit test. Nobody has looked at a lamp-lit scene.
- 774 shader programs have a rule in some fork and none here. Six were ported. The others are already covered, or do not apply at these settings.
- A dotted pattern in some sun shadows is still open. No fork thread describes it.

## State of the changes from this part

| Change | Switch | Source | State |
|---|---|---|---|
| Limit for the title's pressure reserve | `JAXE_STREAM_RESERVE_PCT` (12 by default, 100 = the title's own rule) | own code, idea from larpcity/larp issue #3237 | **seen working in the game** (the limit itself, in the log; no gain shown) |
| No lamp contact shadows on NVIDIA with DLSS | `JAXE_LAMP_CONTACT_SHADOWS` (0 = out, 1 = keep) | larpcity/larp 6046b2c1 | **only compiled and unit-tested** |
| Reflection ray prepasses translated wave-wide | none | 15 forks | **idea** |

### Tests since the last report

| Test | Result |
|---|---|
| Two unit tests of the pressure reserve, in the real `jaxe-gpu` crate | ran: 2 passed, 0 failed |
| All unit tests of `jaxe-shader` on the published tree, the lamp rules, cache keys and switches among them | ran: 187 passed, 0 failed, 8 ignored |
| Offline translation of the two reflection prepasses in today's form | ran: both translate to 32 lanes |
| The same two programs in the wave-wide form | **did not run** |

## The pressure reserve

**What it is.** The title keeps part of its texture pool free when memory gets tight. It calls for more each time it feels pressure. With a pool lowered to 2,000 MB, that reserve can grow to the size of the whole pool. Then nothing is left for textures.

**What the game log shows.** One drive used the title's own rule. Four used the limit of 12 percent.

| Drive | Title wants | Kept | Reserve began | Texture changes, all | Per 10 s | Bursts over 1,000 changes |
|---|---|---|---|---|---|---|
| title's rule (100) | 2,000 MB | 2,000 MB | 7 times in 5 lines | 74,504 | 14,901 | 21 |
| limit 12, first | 2,000 MB | 266 MB | 10 in 7 | 98,077 | 14,011 | 29 |
| limit 12, second | 2,000 MB | 263 MB | 8 in 7 | 105,018 | 15,003 | 32 |
| limit 12, third | 2,025 MB | 254 MB | 8 in 7 | 105,091 | 15,013 | 33 |
| limit 12, fourth | 2,000 MB | 263 MB | 11 in 7 | 94,226 | 13,461 | 31 |

One log line covers 10 seconds, so the drives had different lengths. The "per 10 s" column allows for that.

**What it means.**
- The title really does claim the whole pool. That part of the theory is confirmed.
- The limit holds. Early in a drive the kept value is a little above 240 MB, later exactly 240. Probably the pool is still larger at first.
- The number of texture changes did **not** go down. The reserve also begins about as often as before.
- So this limit alone does not explain or cure the late textures. There is only one drive with the title's rule. The drives also served other tests, so other settings may differ. A clean pair is still missing.

**Next test.** Drive the same route three times with `JAXE_STREAM_RESERVE_PCT=100` and three times without. Compare the pictures, not only the log. If big bursts go missing, try 25. `JAXE_STREAM_KEEP_TOTAL=1` is another way to avoid the lowered pool.

## Lamp contact shadows

**Fault.** With local shadows on low, ground under a lamp can show flickering black dots under DLSS or FSR. The title's own upscaler hides them. The dots come from short contact shadows that are traced with noise.

**Change.** Six variants of `CS_GenerateShadowMasks` jump over that trace. One conditional branch (`s_cbranch_scc1`) becomes `s_branch`, with the same target. This also saves 12 depth reads per light and pixel.

Programs: `0a5ecfee6b79e13b`, `12b0005a30bc18a9`, `208e39fafbdf639d`, `5cf00dc39042edaf`, `b53dd5baea7ac7da`, `bc76c37f9fa3672b`. Two of them ran in the frame we captured.

**Default.** Out on NVIDIA unless the upscaler is off. AMD is unchanged.

**Risk.** Lamps lose their short contact shadows. The flicker was not seen on the test card yet.

**How to test.** Stand under a street lamp at night. Compare `JAXE_LAMP_CONTACT_SHADOWS=1` with `=0`. A noon scene shows nothing.

## The dotted shadow (open)

- In still pictures, the shadow of a mast has a regular pattern of lit dots, about one every 2 inner pixels in both directions.
- It does not move. Twelve pictures of the same view are almost identical there.
- After the newest shader fixes the upper part of that shadow is solid. The lower part still has the dots.
- One driving picture, enlarged, shows dots and dashes in a similar grid. There they also sit on wires, leaves and roof edges, not only in shadows. This may be a second fault. A possible cause is the title's dotted fade between detail levels, seen before DLSS has smoothed it. That is a guess.
- Our captures cannot show it: they keep only every second row and column.
- No fork thread was found that describes it.

**Next steps.** Add a capture at full size. Then compare the five shadow programs with a split-lane rule here: `f133e35efed2a48a`, `20b78ee1…`, `ce79e9eb…`, `fa0bd10a…`, `be6ce5d8…`. State: **idea**.

## What was ported, and from where

All ported code is GPL-3.0-or-later. Each file names its source in its header or beside the ported code.

| File here | Source | By this part? |
|---|---|---|
| `crates/jaxe-shader/src/emit/by_hash/lamp_contact.rs` | larpcity/larp 6046b2c1 (DanteP and lukaslw-lab) | yes |
| pressure reserve limit in `crates/jaxe-gpu` | own code, idea from larpcity/larp issue #3237 | yes |
| stale user data in mesh-shader pipelines (black or flashing objects) | larpcity/larp 038c34ec | found here, ported elsewhere |
| smallest and largest depth in the shadow map's mip levels (dark 16x16 tiles) | larpcity/larp, also in 12 other forks | found here, ported elsewhere |
| depth tile byte, `2f03a2df10503cef` (black squares on sunlit ground) | GimzzyLarp pull request #112 | ported elsewhere |
| `emit/by_hash/nvidia_shadow_pairs.rs`, `nvidia_shadow_halves.rs` | bandaid and GhostX | ported elsewhere |
| `emit/by_hash/nvidia_split_fma.rs` | DropItLikeItsHot 1.4, VODKA 0999d634 | ported elsewhere |
| `emit/bitcode/opt/mesh_fold.rs`, `emit/mesh_plan.rs`, `shaders/replace/nvidia/*` | bandaid | ported elsewhere |
| `crates/jaxe-gpu/src/mips/compact.rs` | bandaid | ported elsewhere |
| `crates/jaxe-gpu/src/ambient.rs` | vicity 57c20099 | ported elsewhere |
| sleep switch for Reflex | larpcity/larp 531e793 | ported elsewhere |

bandaid was read at c42c70bc and GhostX at 962dbc9f. The state of the rows "ported elsewhere" is not judged here.

## Worth trying next

All of these are **ideas**. Gains are expectations unless a number with a source is given.

| Order | What | Source | Expected gain |
|---|---|---|---|
| 1 | Let hair take part in the tiled sun shadows when local shadows are low. This tree does not have it. | DropItLikeItsHot #451, larp-frontier #13, larp-more-better `hair.rs` | Backlit hair is no longer almost white. No speed gain. |
| 2 | 16 MiB texture blocks (`JAXE_TEX_BLOCK_MB=16` exists) and a pool of 2,400 MB | larpcity/larp #5782, same class of card | Uncertain. With the title's own pool of 3,977 MB, 16 MiB blocks were about 25 percent faster there. With a fixed pool in another build they were about 29 percent slower. So test both here. A pool of 2,400 MB was the best there; 2,300 and 2,500 were worse. |
| 3 | Try again when the zero-filled buffer for textures could not be made | larpcity/larp 01c1a913, 1e8332b6 | On a full card, one failure no longer spoils textures for the rest of the session. Not confirmed here. |
| 4 | Create texture views before their readers run | larpcity/larp 11994edc, 37f309a8 | Fewer wrong or flashing textures. Try `JAXE_TEXTURE_QUEUE=0` first. If nothing changes, skip it. |
| 5 | A capture at full size | proposed in larpcity/larp #2208 | Makes 2-pixel patterns visible. Needed for the dotted shadow. |
| 6 | Guard group memory reads of idle lanes in `5dc3b25986622949`, `6f225b641c5b0708`, `34992f2b65a789a5`, `cbf9b65f2249ba96`, `bad01f53f53248e5` | 11 to 20 forks | Fewer possible device losses on NVIDIA. No change in the picture. |
| 7 | Reflection prepasses `7168dd781ca7efb9` and `d2b169b82f67ec5b` wave-wide at half size too | 15 forks, Darner #966 | Perhaps no 4x4 squares on car paint and glass. Weak: our translation is exact by reading, and larpcity/larp #4658 saw no change. |
| 8 | A larger shader heap in the NVIDIA driver profile | vespera | vespera saw waits of 0.25 to 3.6 s at the default of 512 MiB. This is a driver setting, so the player must decide. |
| 9 | Hand-written shaders for five slow passes; mip work off the submitting thread | larpcity/larp 0fc48a1a, 3bb6c427, 58f4edc2, fad4e5d2 | Shorter frames. No number for a 4 GB card. |

**Shader fixes not compared yet.** These larpcity/larp commits looked missing in a quick search. Nobody has compared them with this tree line by line: ca056094, 960492f8, ddeceb8c, ee93df2d, 236f4d10, 62785bee, 35746f06, 3c5225dc, 2f9219ce, 7a2ba38a, f917e45e, ba0bd057, 51f81121, b824b0d2, 4249fbfa, 5591d6a8, c50948c1, 5a58cdce, 3bc997b1. Two that looked missing are here: 9b3d8db9 (rounding of reciprocals) and c33625af (road normals, as `JAXE_ROAD_GRADIENTS`).

## What does not apply, and why

| Rules in forks | Why not |
|---|---|
| 685 programs for global illumination on Ultra (`CS_RaytracingResolve` and helpers; GhostX, golden-hour, larp-nerr) | They matter above 65,536 light probes. We have 3,680. |
| `39f0e9aeb156a61c`, `b538852f58c99307` | Our code is right when probes are 16 pixels apart or more. Ours are 32 apart. |
| `576082ffa6c8171c`, `ff6fdf23ce0b9048`, `71883e40620a567a`, code change for `34992f2b65a789a5` | Only for full-size reflections. We trace 320x184. |
| Raw reflection rows, among them `dce085c0…`, `03e3e26783a5799b`, `049459e0…` | Only for Ray Reconstruction or Ultra lighting. |
| `9a33a94e28209a2f` | Only for full-size water. |
| 19 `CS_ShadowRenderTiled` programs in larp-more-better | Only for ultrawide screens. |
| `130d3d04172e5456` and six `CS_RaytraceVBuffer` programs | Wrong only at about 4K and above. |
| `1aa247ed3653b616` (water tiles) | Our replacement shader already does this without lane tricks. All 17 forks and our own rule give the same program. |
| `40c310aabce182f4`, `e6ac855a4cddb16d` | Already here in another form. Used only from medium local shadows up. |
| `f0c91b4d2578f5bf` | Our translation is exact by reading. |
| `022eb4531da1421b`, and four `CS_ReconstructRaymarch` rows in golden-hour | Already here. The four rows came from Jaxe. |
| `b8f3f7979d6bbc50`, `4e9b58cc637d9272`, `eae3498e6553afa8`, `67353810417f6c19` | Covered by the NVIDIA replacement shaders. |
| Vignette, lens glare and ghost rules (11 forks) | A matter of taste, not a fault. |
| ZonX's reuse of taken texture views | Ruled out here after reading the code. |

## Threads read

"Applies" means: useful for a 4 GB NVIDIA card at the settings above.

| Repo and number | What it says | Applies? |
|---|---|---|
| larpcity/larp #3237 | Textures stay coarse when the player returns to a place. It also explains how the pressure reserve grows. | yes, basis of the limit |
| larpcity/larp #5782 | 4 GB card: pool sizes, block sizes and DLSS presets compared. In DLSS Performance the default preset M was the fastest. | yes |
| larpcity/larp #5489 | RTX 3050 Ti Laptop 4 GB: very slow, crash in an early scene | as a number only |
| larpcity/larp #5194 | GTX 1660 6 GB at about 800x448: what works, what is slow | partly, that card has no ray tracing units |
| larpcity/larp #6254 | Review of ZonX's work for cards with little memory | partly |
| larpcity/larp #433, #1938 | Objects or textures turn black and flicker on NVIDIA | yes, fix is in this tree |
| larpcity/larp #4979 | Dark squares in sunlight come from a test in the shadow tile classifier | yes, tried in this tree |
| larpcity/larp #5957 | RTX 4050 Laptop: flicker with DLSS and FSR, not without | yes. The lamp change may help, not proven |
| larpcity/larp #5726 | RTX 3060, Series S profile: shadows flicker whatever is set | yes, cause not settled |
| larpcity/larp #4216, #5420 | Flicker with global illumination on low | yes. Use medium, as the launcher does |
| larpcity/larp #4658 | Reflections in 4x4 blocks, caused by a program that was broken in that build | no, but useful against idea 7 |
| larpcity/larp #2208 | Sawtooth pattern; full-size captures proposed | the capture idea does |
| larpcity/larp #2974 | Driver hang at world entry on Linux, RTX 5080 | no |
| DropItLikeItsHot #451, larp-frontier #13 | Hair is too bright in the sun when local shadows are low | yes, not here yet |
| DropItLikeItsHot #456 | Bundle for water, filtering, fog and shadows | mostly no. Its sun depth part is already here |
| DropItLikeItsHot #459 | Faster local shadow classifier | no, only from medium local shadows up |
| Darner #966 | Reflection prepasses wave-wide | unclear, see idea 7 |
| GimzzyLarp #112 | No black squares on sunlit ground | yes, in this tree |
| larp-nerr #11 | Dark band and splotches with lighting on Ultra | no |
| Jaxe #515 | Blocky vehicle shadows from indirect light | its switch `JAXE_MOTION_DENOISE` is in this tree. Effect on NVIDIA not checked |

In larpcity/larp, issues and pull requests have separate numbers. The numbers in this table are issues there. Commits are given by hash for that reason.

## Published numbers for similar cards

These are other people's results. They are not comparable one to one.

| Card | Settings | Result | Source |
|---|---|---|---|
| RTX 3050 Laptop 4 GB | 1280x720, DLSS Ultra Quality with preset O, pool 2,400 MB, a private build | 82 to 85 ms (about 12 fps) | larpcity/larp #5782 |
| RTX 3050 Laptop 4 GB | 1280x720, preset O, pool 3,977 MB, unmodified main line | 189 and 202 ms with 32 MiB blocks; 135 and 157 ms with 16 MiB blocks | larpcity/larp #5782 |
| RTX 3050 Ti Laptop 4 GB | 960x544 to 1080p, pool 2,000 MB | 3.6 to 3.7 fps | larpcity/larp #5489 |
| GTX 1650 4 GB | 960x540 | 6.9 fps | VIctory-LITE readme |
| GTX 1660 6 GB | 800x448 | 26 fps indoors, 14 outdoors | larpcity/larp #5194 |
| RTX 3060 Laptop 6 GB | not comparable | 18 to 22 fps before, 27 to 29 after tuning | larpcity/larp #6254 |
| RTX 4050 Laptop 6 GB | 1120x624, Series S | median 18 to 22 fps | vespera |
| RTX 4050 Laptop 6 GB | 1280x720 | 14 to 18 fps while driving | vespera |
| RTX 4050 Laptop 6 GB | 720p without upscaler | about 30 fps | larpcity/larp #5957 |
| RTX 3060 12 GB | 1120x624 | 21 to 22 fps | larpcity/larp #4216 |
| RTX 3060 12 GB | Series S profile | 20 to 25 fps | larpcity/larp #5726 |

No published result shows a 4 GB card at 25 fps or more outdoors. That makes a 25 fps average on such a card an open goal, not a known result.

## Forks read

Rule tables of all of these were compared with ours. "Rules only" means that nothing else was studied in depth.

| Fork | Commit | What it gave |
|---|---|---|
| larpcity/larp | de284c54 | the main line; source of both changes above |
| dasidk/bandaid | c42c70bc | studied by other parts of this work |
| GhostX/GhostX | 962dbc9f | studied by other parts of this work |
| JonathanMXO/vespera | 9bfe8c3f | memory work and numbers for a 6 GB laptop |
| RicerBoy/DropItLikeItsHot | 3cce9485 | hair shadows, split multiply-add |
| cuddlyblanket/larp-frontier | 2d1a3881 | hair shadows |
| larp-more-better | 82a3657a | hair shadows, ultrawide rules |
| gimzzy/GimzzyLarp | a7cce162 | black squares on sunlit ground |
| zounio/ZonX | 4e2ced9f | low-memory streaming |
| JHXPRJCT/JHX | 84319597 | reasons for wave-wide reflection prepasses |
| Nerr/larp-nerr | 1766c1fe | rules for Ultra lighting |
| SenorFinn/golden-hour-source | be804567 | rules for Ultra lighting; fog rows from Jaxe |
| JohnPort/J-BOX | 86cd8179 | depth tile byte |
| Aduh17/VIctory-LITE | 7b26ecba | one number for a GTX 1650 |
| fixafail/Legend | 79c878e9 | rules only |
| AvixWinner/larp-winner | ce21d52c | rules only |
| dagorhir-larpiest/dagorhir | 0c936088 | rules only |
| jaylikesbunda/VIKit | 33ae78fc | rules only |
| sh4rron/vcrr | 912b7bd2 | rules only |
| WIESZJAK/WIESZJAKbuild | 085b7f01 | rules only |
| Kosko4578/yotikz | 35cd6010 | rules only |
| Thanontos/CNF-Inevitable-Build | 285b8cd3 | rules only |
| BuxtonBolte/larp-battlemage | 2e5a427f | rules only |
| chvabalo-interactive/sludgemu | 52651508 | rules only |
| VIBox/VIBox | bc1be213 | rules only |
| mackarelghost/soggybiscot | 9af323b0 | rules only |
| Viking/viking | 7621c976 | rules only |
| oplite/Larp-Lite | 710b3698 | rules only |
| DelusionalWizard/Delusion | db93ad4e | rules only |
| Panzanella/linux-native | caf73523 | rules only |

## Forks not read

- **Blocked by GitHub after a takedown, not touched:** `Aduh17/larp` and `Aduh17/mandy-4gbvram`. No copy was looked for elsewhere.
- **No public source found:** SomeRandomGame, harp, PROJECT H4NN4H, Yahiake/larp, Lumice/warp-linux.
- **Programs only, no source, skipped:** Larp (NO RTX), QuicksilverVI, Leonida-Larp-City-Launcher.
- **No link to a repository in the build list:** larp (cnf), VictoryArch.
- **Hosted on Radicle, not cloned:** PengVIn, mythical-larp, freaky-larp.
