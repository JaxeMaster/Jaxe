# Scene diagnostics and performance controls

The renderer samples automatically. There is no new gameplay overlay. To inspect a problem later, keep the run log and use the **Quick** page in F10. A controller opens that page directly with **LB + RB + View**. Use the D-pad to move, A to choose, B to close and the bumpers to change pages. The existing View + Menu shortcut still opens settings.

## RX 6000 defaults

On the current engine, Auto or the RX 6000 profile requests exact packed BLAS reuse and packed index reads for RT position copies. The engine requires a discrete AMD RX 6000 model and a matching Navi 2x device ID. This works with either Series S or Series X. The RDNA2 build ordering, four-build limit, position fallback, size handling and shader crash guards stay in place.

Auto still prefers direct uploads. Eligible staged transfers can share a copy submission with independent uploads. Upload mode Off skips the batching default. Check `RX 6000 rendering options` in the log for the device and requested options. Use the counters below for actual reuse.

With AMD crash fix on Auto or On, the launcher also requests a narrower optimizer for two classified lighting shaders, #18 and #19. The engine requires the RX 6000 live-lane and first-lane guards and the regular 196863 shader mask. Only these programs receive a new translation key. Other compute shaders keep their existing settings. If lighting changes, shaders fail to prepare or the driver resets, set `JAXE_RX6000_GATHER_OPT=0` and restart. Keep crash protection on Auto.

To disable this group, set `JAXE_RX6000_RENDER_AUTO=0` in Advanced Switches and remove individual forced values. To disable one option, set `JAXE_RT_PACKED_INDICES=0`, `JAXE_RT_EXACT_PACKED_REUSE=0` or `JAXE_STAGED_UPLOAD_BATCH=0`. Restart after changing switches. The separate `JAXE_RX6000_AUTO` shading control is unchanged.

## RX 7000 defaults

The current launcher enables all three options on supported discrete AMD Radeon RX 7000 cards using Auto or the RX 7000 profile. This includes desktop and mobile RX 7000 models with either Series S or Series X settings. The engine verifies the selected DirectX adapter. A forced profile alone does not qualify another card. Integrated Radeon graphics, RX 9000 and the legacy engine do not get these defaults. RX 6000 has its own hardware check above.

Auto still prefers direct uploads. Joint submissions apply only to eligible staged uploads. For a comparison, add `JAXE_RX7000_AUTO=0` to Advanced Switches and restart. Remove any individual forced values as well. To undo just one option, set `JAXE_RT_PACKED_INDICES=0`, `JAXE_RT_EXACT_PACKED_REUSE=0` or `JAXE_STAGED_UPLOAD_BATCH=0`. Remove the override and restart to restore automatic selection. Look for `RX 7000 rendering options` in the engine log. The flags describe eligibility. Check actual hits or combined submissions separately.

## Read the queue clock

Bench CSV files use `NaN` for unavailable GPU queue measurements. Exclude these values when summarizing load. `submit_stood_ms` is measured separately and remains available. A measured 100% means the queue watchers observed no idle time during the interval. It does not measure shader utilization.

For continuous queue samples, set `JAXE_CARD_CLOCK=1` on both sides of a comparison before launch. The clock adds work to submissions. With only the overlay visible, the two cross-queue wait columns are unavailable. The first interval when sampling resumes is incomplete. RX 6000 automatic VRS returns to native shading on missing readings. Manual VRS choices stay unchanged.

## Revisit a slow area

1. While playing, select **Bookmark this scene**. This records the current world position locally and sends a performance marker. An unreadable player position leaves the previous list intact.
2. Select a saved position on the same page. This selects the area for the next launcher benchmark. Choosing another position replaces the selection.
3. Exit the game and start the launcher benchmark. Both standard and bookmarked routes use a fresh copy of the bundled SARC0015 save. Once the benchmark reaches the world, it consumes the selected position and flies a short fixed loop through the area. Subsequent runs use the normal route.
4. Reopen Quick to see results. A star indicates a custom route. Compare runs with the same route, settings, driver, worker count and cache state. A bookmark does not capture missions, traffic, camera input or RNG state.

Quick also loads the three named picture presets. Its history keeps up to 16 positions and 32 completed, death-free benchmark results. FPS here is the number of frame intervals between the first and last route callbacks divided by elapsed route time. Use the frame log for tails and stalls. Setting `JAXE_DRIVE_SETTLE=0` skips the pre-lap settle, including its input tap.

## Local history

Session time starts when title settings load and includes menus. Lifetime time is saved about every 30 seconds and on normal shutdown. Automated drives do not count toward playtime. A hard exit can lose the last interval.

The offline user provider records completed numeric achievement IDs the title reports, once each, with a timestamp. It ignores partial progress and leaves the existing offline service result unchanged. No account data, requests or controller states are saved. It cannot retroactively discover awards the game never reports. These records live in the active title's local history folder. They do not sync online.

## Settings and transfers

- **Detail** offers independent shadow distance and sun cascade controls. Auto preserves title values. Low reduces extended distance. The count can be limited to 1, 2 or 3. Overrides require the supported 1.0.2.1 build and matching instructions, then take effect at launch.
- **Tools → Portable Profile** transfers supported launcher choices, saved setups, title settings, picture presets, HUD layout, default keyboard and pad bindings and mod order. The launcher backs up replaced files first. Game paths, arbitrary Advanced switches, crash consent, saves, history and mod binaries stay local. Keep a separate copy of custom binding files selected by an override.
- **Tools → Shader Archive** backs up translated shader entries. Restore requires a matching title, engine binary, GPU and driver. The launcher validates the archive before adding missing files. Existing entries and driver pipeline binaries stay untouched. Only restore trusted personal backups. The integrity checks cannot authenticate an archive's origin.
- A RAM notice means Windows reported one populated module or modules with different sizes or configured speeds. Firmware reporting can be incomplete. The notice cannot establish channel mode and does not change settings.

## Read the logs

| Log message | Interpretation |
| --- | --- |
| `top skipped pipeline` | Up to eight leading pipeline and reason pairs per report, with shader identifiers and intentional exclusions. The registry tracks up to 4,096 entries. Check the overflow count. A skipped dispatch alone does not establish a visual defect. |
| `sampled GPU ms` | Top timestamp zones per queue on one recording frame in sixteen. Graphics and compute can overlap. Do not sum queue times as frame time. |
| `memory growth MiB/min` | Signed changes in private resident memory, committed memory, local and shared video memory over recent samples, plus budget headroom. A rising cache during loading can look like growth. Check repeated traversals for sustained pressure. |
| `controller: peak reading age and poll gap` | Peak age of the latest reading at game consumption and the longest polling interval, in microseconds. An idle controller can have an old reading. Neither measures input-to-photon latency. |
| `runtime activity` | Cumulative execution counts and explanations for zeroes. A compatible build with no matching work can remain idle. |

Run the checker against a saved run folder. Use `--require` for a path that should have executed. Older logs can lack the runtime sample. The aggregate `bc7_hits` includes first uploads. Require `mip_hits` to verify streamed BC7 reuse. Barrier producer counters use the `barrier_` prefix.

```powershell
python -B .agents/skills/jaxe-performance/scripts/compare.py --activity $run
python -B .agents/skills/jaxe-performance/scripts/compare.py --activity $run --require gpu_samples
python -B .agents/skills/jaxe-performance/scripts/compare.py --activity $run --require mip_hits --require async_release
python -B .agents/skills/jaxe-performance/scripts/compare.py --activity $run --require barrier_compute
```

## Automatic paths

| Work | Scope and fallback |
| --- | --- |
| BC7 uploads | Cache up to 64 MiB or 512 upload-ready entries for 64 KiB to 4 MiB copies. The key includes committed content, layout and footprints. Set `JAXE_BC7_ROWS=0` to skip this cache. |
| Texture uploads | Prefer shorter jobs within the first eight waiting reads of a frame. Older jobs retain priority. The GPU submission order and drain fallback stay intact. |
| Geometry and descriptors | By default, the engine can reuse a completed static BLAS across submissions when its destination, geometry and immutable sources still match. Changes or uncertain ownership trigger a rebuild. Set `JAXE_STATIC_BLAS_REUSE=0` to disable cross-call reuse. Within a batch, identical vertex and index decodes can still share output. A command list can reuse an identical descriptor group after view checks. |
| Packed BLAS inputs | `JAXE_RT_EXACT_PACKED_REUSE=1` checks the aligned reads of the format 53 index decoder against a snapshot of the original placed upload. This can admit a mesh whose worst-case size estimate exceeds the upload. The check costs CPU time and temporary memory. All cross-call reuse conditions still apply. In a bench build, compare `rt_packed_checks` with `rt_packed_hits` for completed reuse. |
| RT position copies | `JAXE_RT_PACKED_INDICES=1` changes the shader that reads triangle indices for position copies. Keep it fixed when isolating BLAS reuse. |
| Compiler workers | While a pipeline is awaited, reserve up to a quarter of larger pools from speculative work. Requested pipelines still run. |
| AVX-512 | Eligible BC6/7 payloads use 16-lane arithmetic on compatible x86-64 CPUs. `JAXE_BCPACK_AVX512=0` disables the path. |
| GPU decompression | Enabled by default for eligible 256 KiB to 2 MiB BC1 outputs. The CPU decodes entropy and folds long reference chains into checkpoints so GPU reconstruction stays within 64 reads per component. Unsupported streams, queue contention and device errors use the CPU. Set `JAXE_GPU_BCPACK=0` to disable. |
| Compute wave width | Eligible small native wave32 compute programs on compatible AMD hosts request wave32. Existing mandatory wave sizes take precedence. `JAXE_AUTO_WAVE=0` disables automatic selection. The new translator and decoder versions can require rebuilding existing caches. |
| Presentation | The native DXGI chain attempts waitable presentation with a queue depth of 2. `JAXE_FRAMES_IN_FLIGHT=1`, `2` or `3` selects a depth. `JAXE_WAITABLE_PRESENT=0` disables the attempt. Frame generation proxies own their pacing. These settings do not set an FPS limit. |
| Async compute | Eligible RDNA launches allow native compute lists for lighting. Above 16 logical processors the launcher selects five recording workers when no worker override applies. Recording workers are independent of preload workers. The irradiance guard still requires ordered execution. Use `JAXE_ASYNC_COMPUTE=0` for the older RDNA queue policy. |
| GPU timestamps | `JAXE_CARD_TIMES=0` disables profiling. `sample` selects the default sparse capture. `1` enables the heavier full capture. |

For a full rollback, return to the previous engine and launcher together. Keep the original data and caches separate when comparing builds.
