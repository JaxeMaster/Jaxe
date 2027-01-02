# Graphics performance experiments

See [Driving and rendering trials](driving-trials.md) for the default texture, lighting, scheduling and GPU recovery settings and how to switch them off.

Play enables `JAXE_FED_HEAP_HIGH`, `JAXE_GROUP_BARRIER_LISTS` and `JAXE_RECENT_PIPELINES` by default. The other two switches in the table remain off. Set an individual switch to `0` and restart to disable it. The group setting in [streaming and submission experiments](stream-work.md) remains independent. A gameplay benefit has yet to be verified.

Play also enables `JAXE_BATCH_SIGNALS`, which batches signals and disables adaptive signaling. Set it to `0` to allow adaptive signaling where supported. `JAXE_SMEM_VEC` combines eligible shader memory reads in Play, precompilation and translation. Set it to `0` consistently across commands to disable it. The shader cache tracks the selected value.

The profiler measures work. Leave it off when timing the other experiments. The feed heap trial needs confirmation under physical memory pressure. Prior barrier grouping runs found no folded inputs on the test route. Recent pipeline hints and Windows priority showed regressions in some trials. Use separate comparisons to evaluate their impact.

| Switch | Effect and verification |
|---|---|
| `JAXE_FED_HEAP_HIGH` | Request HIGH for the dedicated graphics feed heap on both the directly mapped and staged paths. Other heaps keep their priorities. Check the last `graphics heap residency request` before the selected upload path. The log gives bytes, D3D12 heap type, requested priority and the API outcome. A successful call cannot guarantee residency. `JAXE_RESIDENCY_PRIORITY=0` still takes precedence. |
| `JAXE_UAV_OS_PRIORITY` | Keep the OS priority on the dedicated committed UAV buffers made by `Host::uav_buffer` and committed UAV textures without render-target or depth flags in the title texture path. Placed objects, the graphics feed and target priorities are unchanged. Compare independently under physical pressure and check texture arrival and displaced allocations. |
| `JAXE_NOTED_PROFILE` | With recorded lists, report per-frame counts and bytes for indexed draws, direct compute dispatches and all chunks. Time the submitting thread in successful replay attempts, condition-variable waits including lock reacquisition, and everything else inside submission draining. Workers overlap these measurements. Keep this instrumentation out of scored runs. |
| `JAXE_GROUP_BARRIER_LISTS` | In automatic barrier folding, adjacent eligible barrier-only lists of the same kind can share a prelude even when their barriers stay separate. Existing transition and full-wait rules still apply. The report counts folded inputs and preludes containing title barriers. Keep `JAXE_BARRIER_BATCHES` enabled, leave `JAXE_FOLD_BARRIER_LISTS` unset and check DRED and capture exclusions. |
| `JAXE_RECENT_PIPELINES` | Record up to 2,048 ready pipeline samples, once per pipeline per 120 frames, in the cache writer. On the next Play, `recent-order-v1.txt` breaks ties among adjacent peers with the same warm, resident, usage and compute classification. Graphics waits still take precedence. An invalid file or absent key leaves the original order intact. `JAXE_WARM_MANIFEST=0` disables the experiment. No cache deletion is necessary. |

The existing `JAXE_COMPACT_INDEXED` setting stays on by default with recorded lists. Direct indexed draws occupy 40 bytes, or 56 bytes with `JAXE_COMPACT_INDEXED=0`. Keep this choice fixed between runs. The warm state tool includes the optional recent history file when isolating or restoring pipeline state.

## PS5 Pro detail defaults

Select **Graphics → Console profile → PS5 Pro** and restart. Enhanced detail
turns on automatically for eligible desktops. Leaving the console on **Profile**
keeps the normal automatic selection. Series X and Series S keep their own
settings. To keep PS5 Pro with its standard detail, enter `JAXE_PRO_DETAIL=0`
in Advanced variables and restart. Remove the entry to restore automatic detail.

The launcher checks for at least 16 GB dedicated video memory and 24 GB installed
RAM (23 GB reported) on recognized RX 6000, 7000 and 9000, GeForce RTX and Intel Arc
desktops. It skips enhanced detail on unknown adapters, with RT off, in generic
or benchmark mode and with the fallback engine. Setting `JAXE_PRO_DETAIL=1`
still requires a compatible desktop and an explicit PS5 Pro selection.

Enhanced detail combines High volumetrics and texture streaming with Ultra car
paint reflections and High GI. It also sets the people and prop texture limits
to Ultra, the weapon limit to High and variable rate shading to Off.
Explicit choices take priority. Selecting Low or Medium GI prevents automatic
Ultra reflections. An explicit Ultra pick still requires High GI. Glass and
water retain their separate controls. This uses Jaxe's existing filters.

Compare the same wet road, moving lights and busy streets after a restart.
Check frame times, memory pressure, texture arrival and motion artifacts.
The [Vodka quality preset](https://git.gtahub.st/github/git.vodka.build--skuza--vodka/src/tag/v0.9.1/CHANGELOG.md)
motivated this comparison. Its costs and image quality in Jaxe are unverified.

## Headlights on concrete

Upscaler texture bias and concrete protection are **on by default**. Leave the launcher's Advanced field empty for this feature. The earlier explicit settings `JAXE_UPSCALER_BIAS=1` and `JAXE_ROAD_GRADIENTS=protected` give the same result.

The road shader calculates texture gradients before the material branches and skips extra sharpening on four concrete normal maps. It keeps the primary bias and leaves colour, masks and detail on their original sampler. A full heap falls back to the original sampler. A replacement pixel shader controls its own sampling.

| Comparison | Advanced field |
|---|---|
| Current default | Remove both overrides |
| Sharpening with the earlier AMD gradient pass | `JAXE_ROAD_GRADIENTS=auto` |
| Earlier rendering defaults | `JAXE_UPSCALER_BIAS=0;JAXE_ROAD_GRADIENTS=auto` |

Restart after each change. `JAXE_UPSCALER_BIAS=0` alone drops the secondary bias across materials. `JAXE_ROAD_GRADIENTS=0` disables the entire road pass. The legacy value `1` keeps the same AMD-only behaviour as `auto`.

Compare on the same dry bridge at night. Park under a streetlamp, move slowly and stop again. Look for repeating curved bands, dark specks, softened markings and crawling reflections. Extra sharpening can increase shimmer or gloss on asphalt, wet surfaces and skin.

For a separate shadow check, `JAXE_D16_BIAS=1` rescales nonzero constant depth bias when hosting 16-bit depth with stencil in 24 bits. Native depth formats, slope and clamp stay unchanged. Compare contact shadows on several surfaces and check for visible gaps between objects and their shadows. Remove this switch and restart to restore the original bias.

The road trial draws on the [Vodka bridge report](https://git.gtahub.st/github/skuza-oss--vodka/issues/4431) and [Prosecco's separate road sampler](https://git.gtahub.st/prosseco/Prosecco/releases/tag/v7.5.0). [LARP More Better](https://github.com/larp-more-better/larp-more-better/releases/tag/v0.8.1) credits Beer for the shadow correction.

## Offline route analysis

Run `python -B tools/flyby_legs.py CAPTURE legs.csv` with Python 3.11 or later. Use a completed one-lap, constant-speed, detached six-waypoint route. The capture directory must contain `tp-log.txt`, `foreground.csv` with `unix,active` samples, `logs/engine.log` and exactly one `logs/perf-*.csv` with per-frame `present_us` intervals. The output path must be new.

Each leg includes complete telemetry intervals assigned by midpoint. The final `interior` row combines those intervals, excluding partial rows at lap boundaries. Leg boundaries are approximate. FPS, percentiles and hitch counts use the captured frame times. Focus counts and submission helpers use their own timestamps. Check coverage, camera motion, compiler activity, effective cap and clock data separately before interpreting a comparison.

## Checks

Use the same build and effective settings across a comparison. Check the real upload route and physical memory budget. Separate diagnostics from timings, compare full routes and dense scenes, and inspect motion and dropped draws. For pipeline ordering compare resuming the same save and entering a different region. Confirm that the cache writer produced a valid file before measuring the next startup.

Run `cargo test --locked -p jaxe-gpu --lib` first. The additional tests below require a fresh process for each configuration. Use the full case name with `cargo test --locked -p jaxe-gpu --lib -- --ignored --exact <case>`.

| Case | Configurations |
|---|---|
| `residency::tests::driver_accepts_dedicated_heap_and_keeps_unrelated_objects_separate` | D3D12 with normal priorities, HIGH, HIGH with the global override off, and the OS priority trial alone |
| `list::noted::tests::indexed_method_reaches_recording_hook_and_drains_real_list` | D3D12 with recorded lists on. Try both profiler values with compact draws unset, off and on. |
| `host::fold_barrier_tests::automatic_folding_keeps_ordinary_closes_and_requires_a_boundary` | D3D12 with automatic folding, grouping off and on |
| `pipeline::warm::sampled_windows_survive_writer_flush_and_respect_manifest_disable` | Both settings unset, then recent pipelines on with and without the warm manifest |

The residency experiment was motivated by [Baphomet’s dedicated heap change in Darner](https://git.gtahub.st/TrustNo1/Darner/commit/f53993eb34c1686741852e162f8040ba3357820a). The command recording and recent-use comparisons draw on [Hustler’s renderer notes](https://git.gtahub.st/skodar/CoinTosser/src/commit/9defafee4e0b46765a5570410f801e10ba3e9fa3/docs/PC_RENDER.md). All switches operate within Jaxe’s existing renderer.

## GPU work reduction

All five GPU work reductions run by default when eligible. Set `JAXE_GPU_WORK_REDUCTION=0` and restart to disable the group. Individual settings take precedence. Set one to `0` to disable just that feature, or to `1` with the group off to test it alone. Remove overrides and restart to restore the defaults. The selected RT mode, resolution, sample counts and frame limit stay unchanged. Gameplay performance and visual parity remain unverified.

| Switch | Work affected | Limits and controls |
| --- | --- | --- |
| `JAXE_BATCH_STATIC_BLAS` | Check the latest build for each destination within a rehydration batch. Reuse an identical immutable triangle recipe across unrelated jobs. Also request the existing packed-index bounds check. | Requires frame work and static reuse. Updates and top-level jobs break the matching window. The existing allocation, write and completion checks still apply to cross-call reuse. Explicit `JAXE_RT_EXACT_PACKED_REUSE` takes precedence. |
| `JAXE_GROUP_TRANSITIONS` | Merge matching ordered groups of two to eight texture transitions through COMMON. Avoid duplicate UAV barriers after decoding RT inputs and between independent instance writes. | Keep repeated array writes, split barriers, global scopes, incompatible groups, device guards and explicit RT serialization ordered. Texture joins require barrier folding. |
| `JAXE_VOLUME_WORK` | Short-circuit definite tile classifications and reduce integer extrema within 32-lane waves in four water volume programs. | Requires the matching bundled shader variants. Keep the selected shader when the DXIL digest or resource bindings differ. The tiled local-light shader consumes the tile lists and retains its full lighting algorithm. |
| `JAXE_EMPTY_GRIDS` | Skip direct compute and mesh grids with zero work and draws with no vertices, indices or instances before binding. | Preserve graphics queries and capture boundaries. Never infer GPU-generated indirect counts. |
| `JAXE_LIGHTING_SCHEDULE` | Keep the native five recording threads when Auto would expand the pool and hardware compute is enabled. Combine two dependencies on the same compute fence at the stronger value. | With this switch at `0`, active RT Off contact lighting can still retain native lists on Auto if the group is enabled. Manual recording counts and queue restrictions win. Pipeline compilation workers are separate. A profile already using native recording may see no scheduling change. |

### Adaptive upload signals

Hardware compute uses adaptive upload signals by default once the compute queue has started. Eligible uploads share the next graphics signal. Mixed uploads still execute separately. When compute actually waits on a shared signal, the next eight eligible submissions signal their uploads earlier. Title waits, copy dependencies and resource checks still apply.

Set `JAXE_DYNAMIC_ASYNC=0` and restart to restore the previous signal policy. Remove the override and restart to restore the default. This policy requires `JAXE_LIGHTING_SCHEDULE`, folded uploads and layer coalescing. A single queue, legacy barriers or explicit signal batching disables it. Dedicated card checks retain their original ordering.

Compare `fold_candidates`, `upload_signals_saved`, `shared_upload_waits` and `early_uploads` over the same interval. Only `shared_upload_waits` triggers the eight-submission response. The broader `upload_waits` count includes waits on dedicated upload signals. Fewer signals alone do not establish lower GPU load.

Search the info log for **GPU work reduction totals**. Counters are cumulative. Compare deltas over the same gameplay interval. `packed_inputs` reports policy. `volume_dispatches` counts recorded dispatches using the selected variant. `coalesced_waits` counts combined dependency requests, including fences that might already have completed. A zero delta gives no evidence that the route exercised that change.

For a performance comparison keep both arms uncapped, match RT and resolution, and collect GPU time per frame with valid clock coverage. Check moving reflections, water, shadows and missing geometry separately. A reduction in sustained utilization requires comparing at the same delivered frame rate. A higher uncapped frame rate alone cannot establish that reduction.

## Diagnosing GPU eligibility

Set `JAXE_GPU_WORK_TRACE=1` before launch for cumulative **GPU eligibility totals**. Leave it unset for timing runs. Use deltas within a single gameplay interval. These counters measure decisions and requests. They cannot establish GPU time saved.

- **Barriers**. `BARRIER_COMMANDS` counts calls that arrive after a list has become ineligible. Other recording gates identify global barriers, single textures, unsupported sizes, scope or layout restrictions, duplicate resources and disabled folding. Compare `BARRIER_GROUP` with `GROUP_FOLDED` to see which groups reach the submission prelude. Recording and submission counts can differ on replay. A group can still fail if its neighbor has a different size or global scope, or if any ordered transition fails to match. `group_transitions` counts textures joined. Stage narrowing is independent.
- **BLAS**. `BLAS_NO_DEST` means no current destination. `BLAS_NO_RECIPE` means a mapping exists with no usable retained record. Neither proves redundant work. Check `static_saved` and `static_restored` in the GPU work report for recovery activity. Restores also count toward `static_reuse`.
- **Admission and eviction**. Compare `static_saved` with `static_restored`. Stale inputs, a busy registry, a busy cache or insufficient headroom increment the corresponding `BLAS_RETIRE_*` counter. `BLAS_SLAB_SWITCH` counts admissions that displaced slabs and `BLAS_SLAB_EVICTED` counts their victims. `BLAS_CAPACITY` counts FIFO evictions. `BLAS_PRESSURE_EVICTED` counts records trimmed on a budget drop.
- **Recovery**. Missing inputs, a different recipe on the same inputs, a pending owner or an unavailable cache increment `BLAS_NOT_RETAINED`, `BLAS_DIFFERENT_RECIPE`, `BLAS_HELD` or `BLAS_LOOKUP_LOCKED`. For missing inputs only, `BLAS_SEEN_INPUTS` and its subset `BLAS_SEEN_RECIPE` estimate earlier matches from best-effort fingerprints. Trace history resets every 16,384 recorded admissions. Fingerprints never authorize reuse.
- **Reuse distance**. `BLAS_MISS_LT64`, `BLAS_MISS_LT128`, `BLAS_MISS_LT512` and `BLAS_MISS_OLDER` partition those recipe matches by 0–63, 64–127, 128–511 and 512+ intervening admissions. A previous copy may already have been consumed. `BLAS_HISTORY_BUSY` counts skipped observations.
- **Policy replay**. In a bench build with recovery and tracing enabled, `JAXE_LOG=info,jaxe_blas_replay=debug` adds per-admission and matching lookup events. The tag is the first matching admission number in the current history window. Reset the model when the sequence restarts. Replay estimates which recipes would remain available. It cannot check ownership, completion or GPU correctness. Leave this verbose filter off for timings.
- **Submission**. `BARRIER_FLAGS` and `BARRIER_NARROW` divide scope rejections by flags or sync masks. `BARRIER_COMMON_MISSING` overlaps these when a texture lacks a common layout. `MIP_STAGED_BYTES` counts detiled row bytes including pitch padding. `MIP_REGIONS` counts recorded upload regions. Neither indicates an early event upload or completed GPU work.
- **BC7**. Compare `ROW_EVICTED`, `ROW_PROMOTED`, `ROW_PROTECTED_HITS` and `ROW_RACED` with existing hits and misses. A raced insertion found its key already present after decoding. Protected hits overlap total hits.
- **Uploads**. `AHEAD_EVENTS` counts drains with event textures. `AHEAD_MIPS_ALONE` means only the mip path had upload work. `AHEAD_EMPTY` includes drains containing only copies or view changes. `ahead_upload_bytes` excludes mip bytes even when `ahead_mip_only` records overlap. Sending a ready event prefix requires a later pending read.
- **Queue waits**. A shared dependency and a higher unreported texture dependency on the same compute fence produce `BOTH_STRONGER`. A weaker second dependency produces `BOTH_COVERED`. Compare with `SHARED_ONLY` and `UNTOLD_ONLY`. Host ordering requests split into `WAIT_ZERO`, `WAIT_COVERED`, `WAIT_COMPLETE` and `WAIT_ISSUED`. Copy-queue writer waits have their own counters.

### GPU reuse defaults

All four optimizations below default on when eligible. Set an individual switch to `0` before launch to disable it. Remove the override and restart to restore the default. Diagnostic tracing stays off unless you set `JAXE_GPU_WORK_TRACE=1`. Gameplay gains remain unverified.

| Switch | Scope | What to verify |
| --- | --- | --- |
| `JAXE_STATIC_BLAS_PAIR` | Validate both placed inputs together. On contention, classify decoder slots outside the lock and try once more without waiting. | Compare `PAIR_BUSY` and `PAIR_RECOVERED` with `PAIR_VALID`, `PAIR_REJECTED` and recorded builds. |
| `JAXE_STATIC_BLAS_RECOVER` | Recover completed immutable geometry at a vacant destination with matching inputs and full recipe, exclusive ownership and no pending compaction reference. Keep up to 128 records within 2 MiB of position ranges, at most 32 KiB each across up to 64 position chunks. On slab turnover, prefer sparse older slabs and expire that preference after 128 admissions. Allow one 4 MiB slab per 64 MiB of reported headroom, capped at 16 slabs. Unknown headroom allows one slab. Backing costs can exceed live range sizes. | Repeat traversal and compare recorded builds, memory pressure, image quality and GPU health. |
| `JAXE_BC7_PROTECT` | Protect reused rows from one-pass traffic within the existing 64 MiB and 512-entry cache. At most half the bytes and entries get protection. | Compare total misses, detile time, upload cost and image detail under pressure. |
| `JAXE_COPY_WRITER_DEDUP` | Avoid a repeated copy-queue wait only after a successful wait for that exact host fence at the same or a higher value. Direct graphics uploads bypass this path. | Compare `WRITER_WAITS`, `WRITER_REPEATS` and `WRITER_SKIPPED` on a copy workload. Check cross-queue ordering and device health. |

## Texture command list memory

If closing a combined graphics list runs out of memory, Jaxe automatically tries once more with 64 operations per list and a different allocator. It skips this retry when work has already gone to the copy queue or a tiled texture may need a one-time clear. Persistent memory exhaustion can still end Play.

If Play reports a texture submission error with `0x8007000E`, try `JAXE_TEXTURE_SMALL_LISTS=1` in Advanced switches and restart. This starts a new graphics command list every 256 mip operations or graphics uploads. Each operation can include multiple subresources. The lists still submit together. This may help if one list ran out of command storage, but additional allocators may increase total memory use. Remove the switch and restart to restore combined recording.
