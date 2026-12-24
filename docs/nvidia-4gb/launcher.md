# Launcher: NVIDIA cards, and NVIDIA cards below 6 GB

State of 24 December 2026, on top of commit `e811395`. This report covers the launcher (`release/`), its tests (`tools/`) and its documents (`docs/`).

## In short

- The launcher now has a setup of its own for NVIDIA cards, and a lighter one for NVIDIA cards below 6 GB.
- The launcher's test scripts pass on the merged state, except one. That one also fails on the untouched base.
- **The small tier does not reach its 30 fps cap yet.** In 11 of the 13 latest game runs, the median of the engine's fps log lines was between 10 and 18.
- Everything in the game was seen on one card only: an RTX 3050 Laptop with 4 GB.

## What the states mean

Every change has exactly one of these states. The state is about the launcher's own choice, not about the value.

| State | Meaning here |
|---|---|
| seen working in the game | The engine's log or settings record of a real game run shows the setting active. This says nothing about speed or picture quality. |
| only tested by the launcher's scripts | A test script checks it. No game run shows that the launcher chose it by itself. |
| only written | The code or text exists. No test script checks it. |
| idea | Nothing is written yet. |

The 13 latest game runs used the merged launcher, compared line by line. They also set most of the small tier's values by hand. Such a run proves that the value works. It does not prove that the launcher picks it alone.

## Every NVIDIA card, with the newest engine

| Setting | Value | Reason | State |
|---|---|---|---|
| `JAXE_NVIDIA_SHADERS` | `1` | The driver refuses some shadow shaders, because they ask for 64 lanes and NVIDIA runs 32. Without replacements those shadow lists are never written. | seen working in the game |
| `JAXE_FAST_COMPUTE_SHADERS` | `0908c3a85098c08c` | Only this one of the Radeon replacements also draws right on NVIDIA. | seen working in the game |
| `JAXE_D3D12_BACKGROUND` | `0` | The driver compiles shaders again in the background for minutes into play. Windows allows turning that off in Developer Mode only. | seen working in the game |
| `JAXE_D3D_BG_IDLE` | `1` | The fallback without Developer Mode: the same threads run at idle priority. | seen working in the game |
| Upscaler on "Profile" | DLSS | Only on RTX cards, and only if `bin\dlss\nvngx_dlss.dll` is there. Otherwise FSR, as before. | only tested by the launcher's scripts |

For DLSS the launcher passes no upscaler switch. The engine then takes DLSS where the card has it, and FSR where not.

## NVIDIA cards below 6 GB

The tier applies to an NVIDIA card with a known size below 6 GB. It does not apply to the PS5 Pro console choice or to the RX 6000 engine. A manual choice by the player wins.

| Default | Value | Reason | State |
|---|---|---|---|
| Console | Series S | The game's own lighter profile. | only tested by the launcher's scripts |
| Output size | 720p | Render targets overflow a small card before textures do. | only tested by the launcher's scripts |
| Upscale quality | Performance | Same reason: smaller render targets. | only tested by the launcher's scripts |
| Frame cap | 30 fps | The project's goal for this class of card. No game run used this cap. | only tested by the launcher's scripts |
| Streaming pool | 2,000 MB | The engine's automatic pool is 1,123 MB on 4 GB. With that the world never loads. | only tested by the launcher's scripts |
| Local shadows | low | The Series S value. Medium doubles the local shadow maps. | seen working in the game |
| Texture detail | 2 levels down | Past the card's memory budget, every frame waits for the PC's memory. | only tested by the launcher's scripts |
| Object detail, grass, small objects | `0.5`, `0.25`, `4` | Less geometry and less memory. | only written |
| Sun shadows, reflections, volumetrics, particles | low | Lighter for the card. | only written |
| Ray-traced sun shadows, dynamic shadows | low, off | Lighter for the card. | only written |
| Shadow distance | low | Fewer far shadows. | only written |
| `JAXE_COMPACT_HEAPS` | `1` | Smaller memory blocks, so less unused video memory. | only written |
| `JAXE_DLSS_PRESET` | `K` | Taken from the hand-made test profile. I hold no separate measurement for it. | only written |

The rows marked "only written" have no assertion in the test scripts. A separate comparison of settings shows that the launcher passes these values. They were active in the game runs too, but those runs also set them by hand.

I have no single measurement for each detail value. Together they come from the hand-made test profile.

## Rules around the tier

| Rule | Reason | State |
|---|---|---|
| A manual pool size, memory management Off, or a manual `JAXE_STREAM_AUTO` or `JAXE_STREAM_FLOOR_MB` wins over the 2,000 MB. | The player decides. | only tested by the launcher's scripts |
| Windows' old 32-bit memory reading does not select the tier. | It says 4 GB for every larger card too. | only written |
| The manual choice "Monitor" keeps the monitor's size. | It was forced to 1080p before. | only tested by the launcher's scripts |
| Ultra reflections raise the lighting to High on the tier too. | Other cards already did this. | only tested by the launcher's scripts |
| The summary line says when a DLSS pick cannot run. | Before, the player saw nothing. | only tested by the launcher's scripts |
| FSR 2x frame generation works together with DLSS. | Other frame generation still needs FSR or XeSS. | only tested by the launcher's scripts |

## Command line and switches for the small tier

- Command line: `--console series-s --stream-budget 2000`
- All NVIDIA cards: the four switches in the first table.
- Small tier in addition: `JAXE_COMPACT_HEAPS=1`, `JAXE_DLSS_PRESET=K`, `JAXE_SHADOW_DISTANCE=low`
- `JAXE_NVIDIA_MESH_GUARD=1` was in the launcher before this branch.

## Changed files

| File | Change | State |
|---|---|---|
| `release/jaxe.ps1` | The tier, the NVIDIA switches, the DLSS choice, English help, three rows in the switch guide. | see the tables above |
| `release/launcher/lang-*.ps1` (ten files) | Help for Upscaler and Console. Turkish also has the switch guide rows. No native speaker has read them. | only written |
| `release/MemoryManagement.md` | One row about the pool. | only written |
| `docs/runtime-switches.md` | Index of switches, made by `tools/switch_index.py`. The check passes with 666 names. | only tested by the launcher's scripts |
| `tools/test_auto_profile.ps1` | New assertions for DLSS, the tier, the pool, and for Radeon and 6 GB cards staying as they were. | only tested by the launcher's scripts |
| `test_lighting_launcher`, `test_reflections_launcher`, `test-xefg`, `test_auto_tune` | They failed on the base, because a function was missing from their import lists. | only tested by the launcher's scripts |
| `test_rebar_launcher`, `test_setup_names`, `test_lens_effects`, `test_launcher_startup` | They looked for launcher text that had moved, or did not load the mod catalogue. | only tested by the launcher's scripts |

**Radeon and Intel:** I compared the launch settings of the old and the merged launcher in 2,432 cases. Radeon and Intel differ in 80. In all 80 the player picks DLSS, which the old launcher did not offer.

## Tests on the merged state

27 runs of 23 scripts: 26 passed, 1 failed. The launcher, its language files and its test scripts have not changed since. The scripts start no game and no engine.

| Result | Tests |
|---|---|
| **failed** | `test_launcher_startup -Wpf`: "Play does not fit after Last session loaded (59 hidden)". The untouched base gives the same error with the same repaired test. Cause not found. |
| passed | `test_auto_profile` (also `-Wpf` and `-Wpf -Upgrade`), `test_auto_tune`, `test_cpu_benchmark`, `test_display_choices`, `test_flare_launcher`, `test_flicker_launcher`, `test_launcher_compile`, `test_launcher_packages`, `test_launcher_responsiveness`, `test_launcher_startup`, `test_launcher_turkish`, `test_lens_effects`, `test_lighting_launcher`, `test_old_mods`, `test_rebar_launcher` (also `-TestUi`), `test_reflections_launcher`, `test_rx6000_auto`, `test_setup_names`, `test_shader_workers`, `test_sharpen_launcher`, `test_stream_policy`, `test_tune_logs`, `test-xefg` |
| **not run** | `test_amdnr_launcher`, `test_compare_perf`, `test_crash_prompt`, `test_launcher_releases`, `test_launcher_saves`, `test_launcher_shaders`, `test_mod_catalog`, `test_native_mochi_ui`, `test_neural_updates`, `test_pipeline_repair`, `test_report_bundle`, `test_scene_tools`, `test_vise_menu_key`. They do not call the changed launch function. Also not run: `test_rebar_launcher -ProbeExe`, which starts an engine, and the Python tests in `tools/`. |

## Tier defaults against the hand-made test profile

The game runs used a hand-made profile. These values differ from what a player gets by default. Switches that only steer the benchmark are left out.

| Setting | Launcher default | Test profile |
|---|---|---|
| Frame cap | 30 | 60 |
| Anti-Lag | on | off |
| Crowds and traffic | game's value | 50 % |
| Depth of field | game's value | off |
| `JAXE_LAZY_COMPUTE` | `0` (this PC has 28 GB of memory) | `1` |
| `JAXE_PRELOAD_THREADS` | `5` (this PC) | `12` |
| `JAXE_NVIDIA_MESH_GUARD` | `1` | not set |
| `JAXE_TEX_COMPACT` | not set | `1` in some runs |
| `JAXE_KEEP_IN_FREE` | not set | `0` in some runs |
| `JAXE_UPLOAD_RESERVE_MB` | not set | `1024` in some runs |

So the measured numbers are not the numbers of a default start. One run with pure defaults is still missing.

About the 13 runs: the benchmark marked all of them as unscored, because its camera check failed or was missing. The fps lines also include loading. The two runs outside the 10 to 18 range had medians of 32 and 60. One made a graphics capture and one used another streaming reserve. I did not check what they showed.

## Open points

| Point | State |
|---|---|
| **Laptops where Windows lists the integrated Radeon first.** With the "Classic" profile rules, the launcher trusts the first adapter in Windows' list. It skips names that end in "Graphics", such as "AMD Radeon(TM) Graphics". It does not skip names such as "Radeon 610M" or "Radeon 680M". It then treats the PC as AMD and leaves out all NVIDIA settings above. I found this by reading the code. No such laptop was tested. A fix would choose the dedicated card first. | idea |
| **Patch T3, softer shadow keys (not merged, `patches/launcher-T3-softer-shadow-keys.patch`).** On the small tier it sets `directional_screen_space_shadow_quality = '0'` and `shadow_soft_shadows = 'low'`. It needs a picture comparison first. A player who leaves the tier keeps both keys, because the launcher does not reset them. | only tested by the launcher's scripts |
| **PS5 Pro console on a card below 6 GB.** This choice is outside the tier, so it keeps the engine's small pool. The world may not load. | idea |
| **Phone or map stays black with the 2,000 MB pool.** `JAXE_STREAM_KEEP_TOTAL=1` may help. The launcher does not set it on NVIDIA. One run with it had a median of 14 fps, and the run before it had 18. One run each proves little. | idea |
| **Assertions** for every default marked "only written", and for the old 32-bit memory reading. | idea |

## Not verified

- No picture was judged for this report.
- No NVIDIA card with 6 GB or more was tried in the game. The same is true for a GTX card and for a PC without Developer Mode.
- A start with only the launcher's defaults, without hand-made settings, was not tried in the game.
