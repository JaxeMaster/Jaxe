# Native draw and compute recording

This experimental path takes the idea of replacing engine draw functions from the [Hustler PC renderer](https://git.gtahub.st/skodar/CoinTosser/src/commit/9defafee4e0b46765a5570410f801e10ba3e9fa3/docs/PC_RENDER.md). It uses Jaxe's D3D12 backend, resource lifetimes and shader caches. It has no dependency on another renderer or its game data.

## Startup and rollback

Play automatically requests the combined D3D12 recorder on compatible systems. It uses ordered workers with callbacks and checks the additional commands before installing them. Set `JAXE_NATIVE_RENDER=0` in the launcher's Advanced switches or in the environment for a direct engine launch, then restart to restore original recording. Remove the override and restart to use the default. The game executable stays unchanged on disk.

| JAXE_NATIVE_RENDER | Engine functions | Recording policy |
|---|---|---|
| Unset | Same as full when supported | Play automatically selects the combined recorder. |
| 0, off, empty or unknown | Original | Jaxe defaults and existing list overrides |
| 1 | Replace 16 entry points | Immediate D3D12 recording for the entire process, including fallbacks. Disables recorded lists and their parallelism. |
| workers | Same 16 replacements | Retain Jaxe's existing ordered stream, compact indexed setting and replay workers. Requires recorded lists to be enabled. |
| workers-callbacks | Same 16 replacements | Previous default. Preserve worker recording and invoke eligible state callbacks synchronously on the title thread. Requires recorded lists. |
| full | 16 draw and dispatch entries, plus 28 commands and 4 shared sites | Play requests the command table with ordered workers and callbacks. The same eligibility checks and individual overrides apply. |

Compare `workers` with `workers-callbacks` on the same binary to isolate callback handling. Both retain command replay. Use `0` for the original baseline. The new default is experimental and its performance varies by workload.

Polaris and other legacy barrier paths keep original recording. The same applies with `JAXE_NOTED_LISTS=0` or when automatic list selection skips workers on systems with fewer than eight available logical processors. No additional mesh experiments are enabled by this default.

## Native worker group

Play enables `JAXE_NATIVE_TRIALS` by default, including `JAXE_NATIVE_BINDINGS`. Set the group to `0` and restart to disable it. Individual switches override the group with `1` or `0`. These paths require native workers, enhanced barriers and mesh pairing off. Diagnostics and Tracy builds skip them.

| Switch | Work affected |
|---|---|
| `JAXE_NATIVE_DRAWS` | Keep draws and dispatches on the native worker path when a list needs acquisition. Convert supported fans and quads into indexed draws. |
| `JAXE_NATIVE_BINDINGS` | Pack adjacent root bindings and supported native draws or dispatches into one worker call. Check live roots separately for graphics and compute. Consume fresh descriptor fills even for a repeated handle. |
| `JAXE_NATIVE_TRANSFERS` | Pack common copies, resolves, full clears and queries while preserving command order. Keep the existing records for large offsets, boxed copies and partial clears. |
| `JAXE_NATIVE_BARRIERS` | Encode buffer scopes for single buffer groups. Join consecutive mip or array transitions only within a single call with identical resource, scope and layout. Preserve original list folding and subresource tracking. |
| `JAXE_NATIVE_GEOMETRY` | Validate up to eight placed inputs together for existing static ray-tracing reuse. Completion, identity and write checks still apply. |
| `JAXE_NATIVE_TILES` | Prefer the smallest free span that fits within existing tiled mip heaps. This does not enable tiled resources or increase the memory budget. |

The recorder uses the original logical word count for worker handoff. Ordinary methods, transfers and list boundaries separate runs of binding updates. The compatibility recorder still handles unsupported cases. Check `native recording trials` for enabled components and changes in `native recording totals` for actual use. `proven` counts grouped input validations and `reused` counts hits among them. Neither measures additional builds saved. Compare output, motion and frame times separately before changing defaults.

### Additional engine commands

Leave `JAXE_NATIVE_RENDER` unset or select `full` in Advanced switches. Play supplies `JAXE_NATIVE_COMMANDS=auto` when the command switch is absent. Set `JAXE_NATIVE_COMMANDS=0` and restart to keep the previous worker path. The explicit `workers` and `workers-callbacks` modes keep their previous behavior and still accept `JAXE_NATIVE_COMMANDS=1` separately. Draws and indirect async dispatches flush pending barriers directly through Jaxe when it owns those commands. Partial groups without the flush entries retain the engine call. Unsupported draws can still fall back before state is consumed.

The command switch is independent of `JAXE_NATIVE_TRIALS`. It needs native workers, recorded lists, enhanced barriers, mesh pairing off and the existing heap, video, view and BVH integrations. Direct mode, diagnostics and Tracy skip it. The master switch `JAXE_NATIVE_RENDER=0` disables the native recorder. The ordinary texture readback implementation remains available in either case.

The scope follows the [PC renderer inventory](https://git.gtahub.st/skodar/CoinTosser/src/branch/main/docs/PC_RENDER.md). The [general](https://git.gtahub.st/skodar/CoinTosser/src/branch/main/crates/hustler-pc/src/render/hooks.rs) and [ray tracing](https://git.gtahub.st/skodar/CoinTosser/src/branch/main/crates/hustler-pc/src/render/hooks_rays.rs) tables distinguish functions replaced outright from those where the engine also runs. Jaxe checks 28 additional function entries. Four sites already have a Jaxe owner. Readback keeps its existing replacement. Heap writes, decoded planes and retired views use their existing hooks with new handling at the point where they would otherwise call the engine. If an integration is missing or an additional entry mismatches, auto keeps the previous worker recorder without changing any additional entry. An explicit `JAXE_NATIVE_COMMANDS=1` still fails the check. Once installation begins, any error stops startup to prevent partial recording.

For visual isolation set `JAXE_NATIVE_COMMAND_GROUP` alongside `JAXE_NATIVE_COMMANDS=1` and restart. Auto always selects the complete group and ignores a group override on its own. Every mode keeps the full image and integration checks. An invalid group stops the requested installation before any command is replaced.

| Value | Replacements | Shared sites | What changes |
|---|---:|---:|---|
| Unset or `all` | 28 | 4 | Same full command set as before. |
| `transfers` | 12 | 4 | Copies, cache operations, transitions, flushes, allocation, frame publication, waits, video, view recycling and the readback counter. |
| `copies` | 10 | 0 | Copy and cache commands, transitions, both flush and submit pairs, and both allocation paths. |
| `publication` | 2 | 4 | Frame and fence waits plus heap write-back, video publication, view return and the existing readback counter. |
| `work` | 16 | 0 | Clears, queries, shading rate state, counting and ray tracing. Internal flushes from clears and ray tracing use the original graphics and async entries. |

The startup line includes the group and both counts. In `transfers` the possible counter positions are 0, 1, 5, 10–20, 23 and 24. The two halves of `transfers` are `copies` (0, 5, 10 through 15, 17 and 18) and `publication` (1, 16, 19, 20, 23 and 24). In `work` they are 2–4, 6–9, 21–22 and 25–31. A zero can also mean the scene never used an installed handler.

Check for `native engine commands active` and compare the `sites` array in successive `native engine commands` reports. The entries count calls, including empty work and nested helpers. A release counts when it returns to the pool. The numbers cannot be summed into unique draws or used to estimate GPU time.

| Positions | Work in order |
|---|---|
| 0–4 | Copy, existing texture readback, clear, begin query, resolve queries |
| 5–9 | Cache action, end segment, start segment, shading rate image, shading rate pattern |
| 10–15 | In-place copy, transition chain, graphics flush and submit, async flush and submit |
| 16–20 | Heap write-back, graphics and async arena requests, video planes, view return |
| 21–24 | End query, frame counter, frame write-back, queue wait |
| 25–31 | Graphics build, compaction and restore, async build, compaction and restore, instance flags |

The context retains shading rate state. Jaxe does not implement the two console shading rate effects. Binding, allocation, transitions and fences still use selected engine helpers. The recorder keeps Jaxe's D3D12 backend, worker order, shader handling and presentation. Matching function locations does not establish equivalent output or speed.

Run the isolated `native_command_barriers_reach_d3d12_worker_and_drain` test on a bench test binary with the matching D3D12 runtime. Set `JAXE_NOTED_LISTS=1`, `JAXE_NATIVE_BARRIERS=1` and `JAXE_NATIVE_SYNC=0`. Run with the command switch off and on in separate processes. Check both queue paths. Gameplay checks should include motion, depth and colour clears, streaming, video, readbacks, shadows and reflections, and returning to the menu. Monitor the new counts, original calls, skipped work, memory and device errors.

### Lists and converted primitives

`JAXE_NATIVE_DRAWS=1` also works independently of the group. Set it to `0` to restore the previous handling of missing lists and converted draws while keeping the other worker experiments. Restart after changing the setting.

- Graphics and compute calls without a list ask the title for one before reading state. Async compute uses its own list. Direct mesh dispatch checks the program after binding and flushing barriers, then requests a list only when still needed.
- Vertex draws with a triangle fan or complete quads use the title's shared index buffers. The temporary binding is visible during the callback and binding step. The worker receives an indexed draw with the original instance count and starting vertex as the signed base. The previous index binding is restored even when the program masks the draw.
- Missing conversion buffers, invalid counts, foreign lists and unsupported callbacks retain the compatible path before consuming bindings. If a mesh dispatch selects another list after the flush, only the final dispatch is sent there.

Check `draws` in `native recording trials`. The `native draw paths` line counts acquisitions before binding, initially missing direct mesh lists, fans and quads. A draw can count in several fields. Some calls are masked or fall back after acquisition. Compare `queued`, `original`, `no_list`, `topology`, `masked` and `skipped` in `native render totals` separately. Inspect actual output, especially converted primitives, subsequent indexed draws, missing geometry and motion.

### Separate follow-up experiments

The worker now adds up binding and transfer counts as it replays a chunk and publishes them before signaling completion. This leaves the handoff threshold unchanged. The following switches are independent of `JAXE_NATIVE_TRIALS` and of each other. Only `JAXE_NATIVE_DYNAMIC` in this table defaults to on. All require the same worker selection as the group above. Set an individual switch to `1` or `0` and restart.

| Switch | Work affected | What to check |
|---|---|---|
| `JAXE_NATIVE_SUBMIT` | On the existing submit-ahead worker, wake the consumer for an empty queue and waiting producers when space opens. Wake a drain when its last outstanding job finishes. | `suppressed_wakes` counts skipped completion notifications observed with a blocked drain. Compare queue delay, late calls and wait at Present. |
| `JAXE_NATIVE_UPLOADS` | Within a graphics copy batch, skip an upload if the immediately following upload overwrites the same texture level at the same origin with the same footprint. Keep both upload buffers alive. | Check `overwritten_mips`, texture preparation time and the first visible frame of newly streamed detail. |
| `JAXE_NATIVE_RECOVER` | Offer completed, exclusively owned immutable structures on explicit free to the existing static BLAS recovery pool. Requires static reuse, static recovery, at least 128 MiB of known headroom and position ranges up to 32 KiB. | The shared pool enforces its slab budget and rechecks the full recipe, allocation identities, completion and ownership before reuse. Compare actual build counts and memory pressure. |
| `JAXE_NATIVE_SYNC` | Skip only an adjacent repeat of one identical symmetric compute or all-shading UAV ordering on the buffer path that translates these scopes to global barriers. Keep both logical records in the handoff budget. | Check `repeated_uav`, barrier timing and output under motion. A changed scope, intervening command or new chunk ends the run. |
| `JAXE_NATIVE_DYNAMIC` | With `JAXE_RT_FAST_TRACE=1`, prefer fast builds for updateable bottom-level structures in size queries, builds and refits. Other policies keep their original preferences. | Check `dynamic_changes` and compare build, refit and subsequent ray-tracing time together. |
| `JAXE_NATIVE_GPU_PROFILE` | In a bench build with GPU timing marks, split barrier and BLAS categories and sum compute shader families before the top-ten cutoff. | Inspect `native GPU categories in ms across marked lists` and `RT GPU time in ms across sampled lists`. |

Use `native follow-up experiments` to check selection and `native follow-up totals` to confirm actual activity. A zero count can also mean the required path was inactive.

For profiling use `JAXE_CARD_TIMES=sample` and keep frame work tracking enabled for shader symbols. The timing report groups translated barriers into global, texture, mixed, empty and legacy calls. Mixed calls stay intact. Empty calls can inherit time from earlier work. Compute categories cover Final Gather, ray-traced visibility, irradiance, volumetrics, batch culling, screen probes and remaining compute labels. A shader without a recognized symbol goes into the remaining labels. BLAS builds separate fixed, dynamic, rehydrated and fallback work from refits. Timing marks can change collection overhead. Use the same settings on both arms and check dropped marks. Queue times overlap and cannot be added to predict frame time.

### D3D12 binding, state, transitions and geometry

Of these five independent switches, only `JAXE_NATIVE_FIXED` defaults to on. Set each to `1` or `0` before launch. They require the same worker mode as the first group. Remove an override and restart to restore the default. Check `native D3D12 paths` at startup and compare successive `native D3D12 totals` reports.

| Switch | Work affected | What to check |
|---|---|---|
| `JAXE_NATIVE_ROOTS` | Prepare the leading ordinary constant and shader resource views when making a pipeline. Use the existing list cache to send matching addresses directly to host root parameters. The general binder resumes at the first missing, stale or special entry. | `direct_roots` counts resolved views in completed worker chunks, including redundant sets suppressed by the host state tracker. Check binding time, stale views after updates and pipeline changes. |
| `JAXE_NATIVE_STATE` | Capture topology, stencil reference, single viewports and scissors, and explicit blend factors in worker packets. Larger arrays and null resets still use the general method. Preserve logical handoff sizes and saved state across cuts. | Check `raster_state`, command recording time, clipping, blending and subsequent draws. Packet counts include raster commands when enabled. |
| `JAXE_NATIVE_TEXTURES` | Combine contiguous mip and array transitions in either order, including complete rows. Keep original ownership, layout tracking and synchronization. Leave split, discard, depth twin, zeroing and legacy paths alone. | `texture_joins` counts all eliminated entries in this mode, including forward joins also possible with `JAXE_NATIVE_BARRIERS`. Compare against `joined` with that earlier switch alone. Check texture readiness and GPU barrier time. |
| `JAXE_NATIVE_RETIRE` | Allow an explicit free to enter the same pool while another owner still holds the record, even if the native recover switch is off. Reuse waits for exclusive ownership. | Compare explicit admissions with `released`, `retirement_candidates`, `low_memory`, `pending_retirements` and `retained`. The `still_busy` and `recovered` counts cover the shared pool, including pager records. |
| `JAXE_NATIVE_FIXED` | With `JAXE_RT_FAST_TRACE=1`, preserve an explicit fast-build request for bottom-level structures without updates or compaction, including qualifying rehydrates. Prebuild and recording use the same policy. | `fixed_build_changes` counts recorded commands affected by the override. Compare construction cost and subsequent tracing cost together. |

In a bench build with `JAXE_NATIVE_GPU_PROFILE=1`, `native ordering candidates` also reports uploads in the graphics batch and adjacent uploads to the same target when the upload trial is active. The synchronization trial counts eligible single UAV barriers and how many immediately follow another qualifying barrier. Compare those counts to the skips in `native follow-up totals`.

On both recording paths the shared blend setter passes four ones to D3D12 for a null reset, preserving the logical reset for the next draw.

### Returning view descriptors on AMD

Play enables `JAXE_NATIVE_SLOTS` by default to spread large groups of ready descriptors over multiple calls. It uses the worker requirements above and is independent of `JAXE_NATIVE_TRIALS`. Set it to `0` and restart to disable batching.

Each ordinary call returns up to 256 slots, with a larger batch if needed to leave at most 3,072 stamped slots behind. The next poll in a later frame drains all ready slots. So does a poll with at least 16,384 queued entries, unknown memory headroom or less than 512 MiB of headroom. The three-frame hold and completion checks still apply. Delayed slots can hold textures longer and shift work onto the thread freeing a view.

Check `native descriptor slot batches requested` for selection and `view slot returns` for activity. Set `JAXE_NATIVE_GPU_PROFILE=1` in a bench build on both sides of a comparison to see the same counters. For each caller, `batches`, `returned` and `return_us` accumulate across nonempty batches. Time covers removing the waiting marks, releasing holds, clearing descriptors and returning slots to the pool. Queue locking and fence stamping are included only in the broader slow submission measurement `slots_us`. The largest batch and longest return since the previous report appear as `peak_slots` and `peak_us`. Both lines repeat the shared totals `splits` and `early`. Check for splits, zero early returns, frame times, memory pressure and correct textures in motion.

## GPU profiles

HV-07 uses one recording path across eligible GPUs. On RX 5000 it feeds the existing mesh emulation path. The three mesh experiments below each require an explicit switch. RX 6000 and RX 7000 use their existing pipeline, shader and resource handling, including the RX 6000 shadow and glass fixes. The RX 7000 memory budget does not select a different recorder. Eligibility alone does not establish performance or visual parity on a particular card.

## Coverage

- Jaxe checks the executable identity, image bounds and all 16 entry points before installation. An unsupported build, mismatched entry, legacy barrier path or incompatible list mode keeps normal behavior. An unexpected installation failure stops startup before any partially installed set can run.
- Direct and indirect vertex, indexed, mesh and compute work, including async compute, use typed arguments. The engine's binding and barrier helpers apply pending state. Jaxe issues work through its existing D3D12 draw state. This skips the usual engine function body. Stock Jaxe already keeps list packet limits at zero to force calls through its method table.
- Unsupported contexts and unsupported callbacks keep their original functions. Converted primitives use the original function unless the draw experiment accepts them. A direct mesh dispatch follows the list selected after the barrier flush. Async indirect buffer work flushes before reading dirty state. Native indirect commands check the signature and buffer types and require a complete argument record in the supplied resource. Unrecognized layouts go through the ordinary list validator.
- With the additional command switch off, copies, clears, queries and ray tracing keep their existing paths. Both settings share resource creation, shader handling and presentation.

## Callback handling

The original direct and worker modes defer calls requiring callbacks to the engine. With `workers-callbacks`, Jaxe checks the registered entry against the supported image's executable section and requires a non-null, aligned counter. It leaves nested callbacks and unsupported registrations with the engine before consuming state. The recorder still relies on the title to supply live objects of the correct type.

The title thread runs the callback with the original context, dirty mask and user data. The shared counter brackets the call. Graphics and compute merge pending state before the callback and reload the affected mask afterwards. The original mask controls propagation across queues. Graphics chooses its binder before merging any new pending bits. Async indirect buffer work validates first, flushes barriers once and samples the mask afterwards. No callback or borrow of title state is deferred to a worker.

## RX 5000 experiments

These switches are independent of native interception. Set a switch to `1` before launch to try it. Unset it and restart to restore the usual path. All three rendering switches require fast mesh emulation on an RX 5000 profile with enhanced barriers.

| Switch | Behavior | What to check |
|---|---|---|
| `JAXE_RDNA1_WIDE_MESH` | On the 256 MiB output tier, try 384 MiB only at pressure level zero with at least 1 GiB available below the memory target. Keep the 64 MiB index budget, the original shader selection and the original slice limits for counted or multi-record calls. Retry the stock sizes on allocation failure. | Look for 402653184 output bytes in `mesh scratch ready`. Allocation is persistent. Follow pressure, hitches and residency through the entire route. |
| `JAXE_RDNA1_MESH_COMMANDS` | Keep the index view on uninterrupted slices of an indexed draw. Skip argument transitions on direct work with no map. Schedule the independent output transition alongside the first indirect transition. | Check `compact_commands`, indexed and empty slots, pixel output, binding resets and device errors. Indirect work keeps all required transitions. |
| `JAXE_RDNA1_BATCH` | In recorded lists with `JAXE_RDNA1_PAIRS` in execute mode, allow up to eight graphics binding updates between two single mesh records in one chunk. The second draw receives its updates after the first. Diagnostics builds keep ordinary recording. | Compare `binding_candidates` with `binding_pairs` and check partial draws, retries and total draw counts. A candidate can still fail the read-only pipeline and resource checks. |
| `JAXE_RDNA1_TIMES` | Diagnostic only. Enable preparation, mesh compute, index conversion and unpack times with up to 16,383 marks. The default card capture samples one frame in sixteen. `JAXE_CARD_TIMES=0` disables the capture. | Check `RX 5000 mesh GPU totals across marked lists`, interval counts and `dropped_marks`. Keep timing diagnostics separate from throughput comparisons. |

Native workers also cache the selected list methods and store ordinary uncounted indirect calls in five words while retaining the original eight-word handoff accounting. Existing paired mesh records use their own packing. A clean pending mask skips redundant writes and still runs any requested callback. Compare the previous and current worker builds with the same mode to isolate these changes.

## Verification

Verify `native engine commands active` with `new_entries=28`, `existing=4` and `group=All` for the combined recorder. Look for `native renderer active` with `entries=16`, `mode=WorkerCallbacks` and `default=true` on a supported launch without an override. Compare successive `native render totals` during gameplay. With `JAXE_NATIVE_RENDER=0`, neither the activation line nor native totals should appear.

| Counter | Meaning |
|---|---|
| vertices, indexed, mesh, groups | Direct calls routed to Jaxe draw state, before final pipeline readiness and any render guards |
| indirect | Native indirect operations accepted by the backend, including predicated work |
| queued | Worker mode calls written to the stream. Delivery requires a later drain. |
| original | Engine fallbacks before a state change. Sum of invalid_input, no_list, unsupported_list, topology and callback. |
| callback | Fallback because the call could require an engine callback. The async buffer entry checks registration before its barrier flush. |
| callbacks_run, callback_sites | Completed callbacks in the new mode, in the order of the 16 entries in `apps/jaxe/src/native_render.rs`. These overlap handled operations. Exclude them from the interception total. |
| other_layout | Direct indirect commands passed to the existing list validator |
| masked | Graphics work suppressed by the engine's missing-program condition |
| skipped | Rejected native indirect commands. Includes bad_range and bad_object. |
| asynchronous | Async compute subset. Overlaps work and rejection counts. |

Check dropped draws, frames and motion separately. Keep cache state, effective frame interval and camera fixed across builds. Compare stock to workers to examine the engine replacements with the usual stream. Compare workers to 1 to examine the cost of switching to immediate recording. A single flyby cannot establish a repeatable gain.

The isolated `native_render::coverage_tests::native_draw_reaches_worker_after_acquisition_and_restores_index` test uses a real device and synthetic title helpers. Run the application test executable with the matching D3D12 runtime beside it, recorded lists on, and `JAXE_NATIVE_DRAWS` set to `0` and `1` in separate processes. Repeat with the group and the individual override. The test checks recording and draining. It does not render a scene.

Run device tests in separate processes because each selects a process-wide mode. Use a disposable shell for the environment variables.

```powershell
cargo test -p jaxe --features bench --bin jaxe native_render::
cargo test -p jaxe-gpu --features bench --lib list::native::tests::
$env:JAXE_NOTED_LISTS = '1'
cargo test -p jaxe-gpu --features bench --lib -- --exact --ignored list::native::device_tests::native_target_uses_live_list_and_rejects_foreign_tables
cargo test -p jaxe-gpu --features bench --lib -- --exact --ignored list::noted::tests::native_workers_record_after_bindings_and_drain_on_submission
cargo test -p jaxe-gpu --features bench --lib -- --exact --ignored list::noted::tests::native_callback_workers_preserve_binding_order_and_drain_on_submission
cargo test -p jaxe-gpu --features bench --lib -- --exact --ignored list::noted::tests::indexed_method_reaches_recording_hook_and_drains_real_list
```
