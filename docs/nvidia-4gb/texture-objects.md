# Depth twins and local shadow maps on a 4 GB card

Test card: GeForce RTX 3050 Laptop, 4 GB. Windows gives the program a budget of 3,370 MB.
All work is from 24 December 2026. One MB here is 1,048,576 bytes, as in the program's own log.

## In short

- About 338 MB of the 690 MB of "texture objects" are local shadow maps and their colour twins.
- In 11 captured frames of our test scene none of them was in use, as far as the captures can show.
- Patches 1 and 2 alone save nothing. All 314 twins are still made.
- Patch 3 should keep about 169 MB of twins from being made. Patch 4 should do the same for the maps.
- Nobody has run patch 3 or patch 4 in the game yet. The savings are expectations, not measurements.

## What a colour twin is

The game creates many depth textures that shaders may also write directly ("unordered access").
The console allows this. D3D12 on a PC does not allow unordered access to a depth texture.

So the program makes a second texture of the same size in a colour format. This is the colour twin.

1. When the game switches the texture to unordered access, the program copies the depth into the twin.
2. Shaders write into the twin.
3. When the game switches back, the program copies the twin into the depth texture.

A twin takes as much memory as its depth texture. It is only needed if a shader really writes.

## How much memory this takes

Counted in a run with `local_shadow_quality = low`:

| Local shadow map | Count | Maps, MB | Twins, MB |
|---|---:|---:|---:|
| 256x256, 3 slices | 100 | 37.5 | 37.5 |
| 512x384 | 76 | 28.5 | 28.5 |
| 768x768 | 24 | 27.0 | 27.0 |
| 1536x1536 | 4 | 18.0 | 18.0 |
| 256x256, 6 slices | 24 | 18.0 | 18.0 |
| 128x128, 6 slices | 76 | 14.25 | 14.25 |
| 768x768, 3 slices | 4 | 13.5 | 13.5 |
| 512x512, 6 slices | 4 | 12.0 | 12.0 |
| **Sum** | **312** | **168.75** | **168.75** |

- The game makes the whole pool at start: 104 slots with three shapes each. On the console the three shapes share one piece of memory. On the PC each shape is a texture of its own.
- We found no setting that changes the number of maps. `local_shadow_quality` changes their size.
- Texture objects took 888 MB in a run with `medium` and 687 MB in a run with `low`. The two runs used different builds, so part of the 201 MB may have another cause.
- We looked at 11 captured frames from the start of our benchmark, at noon. In none of them was one of these maps drawn into, cleared or bound through a descriptor table. Our captures cannot rule out a read through a heap index.
- At night and indoors the game will use more of them.

## The changes

| Patch | What it does | State |
|---|---|---|
| 1, twin counter (merged) | Adds the number and the memory of maps and twins to the memory line in the log. | seen working in the game |
| 2, lazy twins (merged) | Makes a twin at its first use, not together with the depth texture. Switch: `JAXE_LAZY_TWINS`. | only compiled and unit-tested |
| 3, `patches/twins-3-lazy-twins-exit.patch` | Makes no twin when the game only takes a new map out of unordered access. Corrects the count of patch 1. | only compiled and unit-tested |
| 4, `patches/twins-4-lazy-shadow-maps.patch` | Gives the depth texture itself no memory until something uses it. Switch: `JAXE_LAZY_DEPTH`. Needs patch 3. | only written |

Notes:

- **Patch 1** prints its line, but it counted only 106 of the 314 textures. The three shapes of a slot share one address, and the line counted one texture per address. Patch 3 corrects this.
- **Patch 2** was part of the builds we ran. It saved nothing. The game creates all maps in the unordered access state. Right after that it takes all of them out of it in one go. The program treated this as a use and made every twin.
- **Patch 3** treats that step as "nothing was written yet". A twin is now made in two cases: a map goes into unordered access, or it leaves unordered access in a command list that ran shaders before.
- **Patch 4**: an earlier version passed `cargo check`. The final file was moved to the newer code and only applied, not compiled. Its unit test never ran.
- On AMD cards only the text in the log is new: both switches are off there. We did not test on an AMD card.
- `JAXE_LAZY_TWINS=0` and `JAXE_LAZY_DEPTH=0` bring back the old behaviour.

## The fault in the first version of patch 3

The rule needs to know whether shaders ran earlier in the same command list. The first version asked the PC command list.

The program sometimes splits one list of the game into several PC lists. The second PC list starts with a clean marker. It would say "no shader ran", although one ran in the first part. The program would then make no twin, and what the shader wrote into the map would be lost. The result could be a missing or outdated shadow.

The corrected version also asks whether the list was split. If it was, it assumes that shaders ran.

We found this fault by reading the code. The first version never ran in the game.

## Tests

| Check | Tree | Result |
|---|---|---|
| `cargo test --locked -p jaxe-gpu --lib -- barriers::` | patches 1 to 3 | 48 passed, 0 failed, 1 ignored (it needs a D3D12 device) |
| `cargo check --locked -p jaxe-gpu` | patches 1 to 3, a slightly older tree | passed |
| `cargo check --locked -p jaxe-gpu --features diagnostics` | patches 1 to 3 | passed |
| `cargo check -p jaxe-gpu` | an earlier version of patches 3 and 4 | passed |
| Unit test of patch 4 | | did not run |
| Any run in the game | patches 3 and 4 | did not run |

The new test in patch 3 is `a_twin_is_made_where_shaders_may_write_it_only`.
The one in patch 4 is `a_textures_slices_are_left_unmade_together`.

## How to check it in one run

Look for this part of the memory line, which the log repeats every 10 seconds. This one is from a run without patch 3:

```
depth textures with unordered access: 106 (51 MB) with a host copy (made so far by barriers.rs:1366 312, host.rs:3831 2), 2 (2 MB) without; their colour twins: 106 (55 MB) made, 0 (0 MB) not made
```

- With patch 3 the count should rise to about 314, and most twins should be "not made".
- With patch 4 most depth textures should be "without" a host copy.
- "Texture objects" in the same line should fall by up to about 169 MB for each patch.
- Compare the picture at night and indoors, where many lamps cast shadows. Look for missing, outdated or flickering shadows.

Risks:

- The first use of a map now makes it during play. This can cost a short hitch. The old way made all of them at once, which took 0.4 to 0.8 seconds on one thread while loading.
- Maps and twins stay once they are made, so the saving gets smaller over time. Logs from another project show this: about 125 twins after three minutes (Darner #331) and 194 in a run of about an hour (Darner #19).
- A map written in one command list and taken out of unordered access in another, without ever being switched into it, would be missed. In our logs the game takes all its shadow maps out of it before it uses them.

## The largest texture objects

These are the groups in the 690 MB. Sizes come from the program's list of textures, readers from the captured frames. Render size was 640x368. "Table" means a descriptor table.

| Group | MB | Written by | Read by |
|---|---:|---|---|
| Local shadow maps, 312 textures | 168.75 | nobody in our frames | nobody seen |
| Their colour twins | 168.75 | nobody in our frames | nobody seen |
| Interface picture, 2x 3840x2160 RGBA8 | 63.75 | `PS_BlitDiffuse` and others | the program, when it shows the picture |
| Irradiance cache, 2x 1280x2560 R11G11B10 and 2x 1280x2560 R16 | 37.5 | `CS_IrradianceCache_Shade`, `CS_IrradianceCache_RadianceCopy`, `CS_IrradianceCache_GatherCopy` | `CS_IrradianceCache_IntegrateIrradianceSH`, `CS_Primary_Shade`, `CS_RaytracingResolve` |
| 3x 4224x4224 BC1, filled while the world loads | 27.9 | the game's processor code | no table in our frames; purpose unknown |
| Water and ocean simulation, many of 256x256 and 512x512 | about 25 | `CS_Sweep`, `CS_InverseFFT_X`, `CS_InverseFFT_Y` | the water programs |
| Trail map, 2048x2048 RGBA8 and probably 2048x2048 RG8 | 24 | `PS_TrailMapPropGrassFlatten_UAV` | `MS_VS_Transform`, `PS_DeferredTexturedStdNC` |
| Primary light probes, 2x 2304x576, 2x 2048x512, 2x 1280x320 | about 22 | `CS_Primary_SpatialFilter`, `CS_Primary_ShadeCopy` | other `CS_Primary_*` programs |
| 1x 4096x4096 R8 with 4 mips | 21.25 | nobody in our frames | nobody seen; purpose unknown |
| Screen buffers, 640x368, many formats | 10 or more | most passes | most passes |
| Game picture, 2x 1280x720 RGBA8 | 7.5 | `PS_CopyDithering` | the program, when it shows the picture |
| Water flow map, 1536x1536 | 4.5 | nobody in our frames | `PS_FlowDirection`, `PS_NormalsTopDown` |
| 1x 2048x2048 A8, probably letter shapes | 4.0 | nobody in our frames | one program without a name |
| The rest, mostly textures below 1 MB | about 105 | | |

- About 387 MB of this was never touched in our frames: the shadow maps, their twins, the BC1 group and the 4096x4096 texture.
- Two big textures are not in this list, because they lie in a memory pool that is counted apart: the sun's shadow map (1536x6144, 18 MB) and the depth texture of the interface (3840x2160, about 64 MB).

## What could go next

| Step | Expected gain | State |
|---|---|---|
| Run patch 3 in the game, then patches 3 and 4 | up to 169 MB each, less the maps in use | idea |
| Interface picture at the size of the output, not 4K | about 48 MB at 1920x1080, about 57 MB at 1280x720, and perhaps its depth texture | idea |
| Let the three shapes of a shadow slot share memory, as on the console | the maps could never take more than 73.5 MB at `low`, against 168.75 now | idea |
| Find out what the 4096x4096 R8 and the three BC1 textures are for | up to 49 MB, if they can wait for a first use | idea |

About the interface picture: Jaxe itself asks the game for 3840x2160 whenever the output is not 4K (`crates/jaxe-hle/src/settings.rs`). A smaller size needs a matching size of the game's interface memory. larpcity/larp #14 reports a crash at start when the two do not fit. We also do not know how the interface looks at another size: linux-native #7 keeps 4K on purpose, because the interface is laid out for it.

## What other projects did

- larpcity/larp #2394 and its pull request #2420 follow the same idea as our patch 2. Four unused 4K depth textures saved 193 MB in a separate test. In the game both sides made the same 312.5 MB of twins, so nothing was saved there. We think the cause is the same as in our patch 2.
- Darner has a switch for lazy twins too (#19, #331).
- We found nobody who makes the pool smaller or lets the maps themselves wait.

## Ruled out

- Making the twin when a view of it is created: the log shows a view for every map, used or not.
- Reserved textures, or twins that stay outside card memory: more complex, and no better than not making them.
- One shared twin for each shape: two maps can be in use at the same time.
- Giving back maps that were not used for a while: the game keeps shadows of things that do not move in them.
- Fewer slots through a change to the game's code: shadows would be lost.
