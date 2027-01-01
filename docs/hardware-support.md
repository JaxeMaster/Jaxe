# Legacy hardware and low memory support pack

The classic Windows launcher uses **Auto** by default. Launch normally. The launcher checks the CPU, GPU and system RAM independently on each launch. A PC with a high core count and an 8 GB graphics card can get the texture policy alone. A four-core PC with plenty of graphics memory can get the audio changes without reducing image quality.

On **Play**, a green **Legacy support selected automatically** indicator in **This PC** shows the CPU core and thread counts, **Low RAM mode** with the installed capacity, or both. Hover over it for the options Auto selected. The GPU profile stays separate. A GPU-only selection leaves the indicator hidden.

These examples show the same simulated four-core PC with 8 GB of RAM and 8 GB of VRAM. The checkmark shows what Auto selected. The engine can keep idle buffers until memory pressure rises.

| Hardware support off | Hardware support on Auto |
|---|---|
| ![This PC without the automatic indicator](hardware-support-off.png) | ![This PC showing CPU 4C / 8T and Low RAM mode (8 GB)](hardware-support-auto.png) |

Under **System → Legacy hardware and low memory → Hardware support**, the switches in **Auto** show which changes the launcher requests. Check **Preview Launch** and the engine log. The engine verifies the actual device, CPU topology or memory again before making a change. Some options only take effect under pressure.

- **Auto** uses hardware detection, including on upgrade from a launcher with no saved mode.
- **Custom** uses only the options you select, with the same checks. Earlier preview installations with On retain their manual choices here.
- **Off** disables the pack and preserves your Custom choices. A saved Off stays off. Detect returns to Auto and resets Custom.

Restart the game after changing the mode. These settings stay local to the PC and are excluded from shared profiles. The separate **Older graphics cards** option is unchanged. Gameplay gains on constrained hardware remain unverified. See the [AVX1 compatibility path and its limits](cpu.md#avx1-compatibility-on-windows) for AVX-only systems.

## Which changes apply

| Symptom | Option | When it applies and what to check |
|---|---|---|
| Roads sharpen late when driving | **Late storage reads** | Most small CPUs already use the automatic policy. If you manually pinned two readers on eight threads, first try removing just that override. This option lets you retain a matching manual count and request the same late-read protections. Check `stream scheduling` and `dstorage: workers`. |
| Dedicated video memory exceeds its budget | **Smaller texture pools** | Five compact pools with a 32 MiB top block use 16 MiB on a discrete 6–8 GB adapter. Check the actual `top block` log line, allocation stalls and shared usage. A larger texture may need its own allocation. |
| System RAM or commit headroom runs low | **Idle RAM release** | Up to 16 GiB of physical RAM. Temporarily stop retaining idle texture read buffers under sustained pressure. Watch `support pack RAM` for pause, bytes released and recovery. This pool is small and the option does not guarantee play on 8 GB. |
| Sound breaks up on a busy CPU | **Audio decoding** | Use one separate Opus worker. Check `audio decoder` for the worker count. |
| Reverb stutters or uses too many threads | **Audio reverb** | Use one convolution worker. Check `audio convolution pool`. Listen while driving and loading. |

The audio options target two to four fast cores with at most eight visible threads. Existing worker settings, including the bare audio aliases, take priority. Neither option raises XMA thread priority.

The storage option requires 2–6 fast cores, 2–12 visible threads, automatic storage priority and a manual count equal to the normal shared count. It preserves FIFO, the chosen count and individual opt-outs. A fixed priority or a different count stays in control. See [streaming work](stream-work.md).

Texture blocks are chosen once per process. Automatic memory management must be active. A manual `JAXE_TEX_BLOCK_MB` choice, a simulated capacity, unknown local budget or shared-memory GPU excludes this option. Existing compact-pool selection stays in control. Nothing reduces resolution, upscaling quality, RT, texture detail or the game's total streaming budget.

For the RAM option, two consecutive samples with less than 3 GiB of physical or commit headroom pause retention. Three consecutive samples with at least 4 GiB of both allow retention again. The [standard read buffer limits](mip-read-buffers.md) remain the upper bound. Active reads keep their buffers. An explicit `JAXE_MIP_READ_POOL` selection wins.

## Separate missing detail from low resolution

Look in **Preview Launch** for `lod_scale`. When the profile leaves this at `default` and **Draw distance** is 100%, the [trees option](driving-trials.md) extends the standard 1× object detail distance to 1.5×. Select **World detail (LOD)** 1 to keep 1×.

The launcher multiplies an explicit **World detail (LOD)** by **Draw distance** and rounds down to a supported step. With world detail at 0.75, a 50% distance produces 0.25, the lowest step. Try changing only distance to 75% for a 0.5 result. Keep textures, population and upscaling fixed. Look at nearby faces, object outlines and signs at the same stop. More detail can increase streaming and video memory use. Return to the original distance if stutters increase.

To try a smaller population independently, put `JAXE_CROWD_DENSITY=15;JAXE_TRAFFIC_DENSITY=15` in Advanced switches. Either percentage can be 10, 15 or 20. Remove those two overrides to return to the Detail controls. These percentages do not change object detail distance.

A saved FSR version does not turn on a second upscaler alongside XeSS. Frame generation can require FSR inputs when **Game** is selected. Check the actual upscaler context, the XeFG status and the matching launch settings. A game's own frame generation line can say Off when XeFG is requested separately. To make a control run, check both frame generation selectors and verify the launch preview and the runtime log.

## Check the result

Compare Off and Auto using the same scene, prepared caches and display settings. Use Custom to isolate one change at a time. Compare a fast pass, a stop at the same road markings for ten seconds and a return to the district. Try without frame generation first. Check frame times and sound as well as FPS. If the picture stays soft, check **Texture detail** separately. A manual one-level reduction can keep nearby textures coarser even after requests finish. Under emergency pressure the engine may also reduce detail.

With a Save Logs archive, run the following command from a source checkout.

```powershell
python -B tools/test_support_report.py
python -B tools/support_report.py "logs.zip"
```

The report reads matching run logs, timelines and optional settings in memory. It separates requested settings, the last observed upscaler context and XeFG status reports. Status counts do not measure generated frames. Worker settings and RAM transitions cover the session. RAM bytes count idle buffers retired at transitions, not process savings. Storage and local memory reports start at the first scene timestamp. A status completion may cover multiple requests. Slow examples are selected samples and memory reports are irregular. Missing counters do not establish zero delays. Compare matched runs before drawing conclusions.

## Direct engine use

Direct engine commands bypass launcher detection. For an isolated CLI test set `JAXE_SUPPORT_PACK` to a comma-separated subset of `storage,textures,ram,apu,dsp`. Remove it and restart to roll back. The launcher owns this key and ignores attempts to supply it through Advanced switches. Its built-in benchmark and rollback engine exclude the pack. Other existing switches still apply.

Run `bin\jaxe.exe cpu-probe` to print the host features detected by this executable. It opens no title. A successful probe does not establish that the processor can run the title or every native library.
