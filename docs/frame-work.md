# Frame scheduling and streaming experiments

This branch builds on the hybrid allocator work in [#487](https://github.com/JaxeMaster/Jaxe/pull/487). The existing frame limit and gameplay HUD stay unchanged. The runtime experiments start automatically on supported paths. Set an individual switch to `0` and restart to disable it. Explicit settings still win. The read-first idle scan and menu entries are always present.

## Renderer

The following group defaults on. Set `JAXE_FRAME_WORK=0` to disable the group. Search for `frame work activity` and `shader barrier producer scope` in an info log. Counts are cumulative. A zero is useful evidence of an unexercised path.

| Area | Eligibility and limits | Evidence |
| --- | --- | --- |
| Shader barriers | Known graphics-only history following a full ordering point allows a draw producer scope. Mixed or unknown history, indirect arguments and other access patterns retain the wider scope. Requires stage tracking. | `draw`, `compute`, `mixed`, `unknown`, `indirect`, `other` |
| RT reconstruction | Eliminate adjacent equivalent static BLAS jobs within one rehydration call. Destination, geometry, flags, transforms and decode inputs must match. A separate [cross-call check](scene-diagnostics.md) requires a completed build and unchanged inputs. | `static_blas` for adjacent jobs, `static_reuse` for completed builds |
| Release | A bounded worker accepts already retired objects. A full queue releases synchronously. | `async_release`, `sync_fallback` |
| BC7 | Cache exclusive single-slice stream reads of 64 KiB to 4 MiB using source bytes, relocated mip offsets and destination footprints. Multi-slice writes retain the direct path. Shares the existing 64 MiB cache. `JAXE_BC7_ROWS=0` disables it. | `mip_hits`, `mip_misses` |
| Memory pressure | Account for cold mirrors pending retirement before requesting another trim. Idle window candidates are checked again after upgrading the lock. | `pressure_credit`, `idle_evictions` |
| Submission | Raise the submission worker priority for a queued command when a caller is draining. Keep the FIFO order. | `urgent` |
| RT scratch | Return exact-size scratch buffers only after list retirement. Limit the idle pool to 32 entries and 32 MiB. | `scratch` |
| No RT | Short-circuit zero-sized dispatches without rays and query work that cannot bind the required structures. Other no-RT binning and gathering passes remain intact. | `empty` |
| Compute names | Add embedded CS symbols or known shader roles to sampled GPU labels. Retain the identifying hash. Unknown programs can use `JAXE_SHADER_NAMES`. | `sampled GPU ms` |

## Independent switches

Each of these also defaults on independently of the group switch. Set one to `0` to isolate its effect. For a full rollback, use the #487 build.

| Switch | Behavior | Check |
| --- | --- | --- |
| `JAXE_POOL_REFILL` | On a miss, prepare up to four lists or two 4 MiB scratch chunks in the background. The normal ReBAR policy chooses card-mapped memory on supported devices, with upload-memory fallback. | `refilled in background` and `rebar` for actual card-mapped refills |
| `JAXE_TEXTURE_QUEUE` | Submit fresh texture-event uploads on a dedicated COPY queue. Order the graphics transition with a GPU fence. Existing textures and mip operations stay on graphics. | `dedicated texture copy` |
| `JAXE_PARALLEL_SUBMIT` | Send a validated prefix while the caller detaches remaining groups. The launcher already enables submit-ahead and send-as-prepared. Direct launches enable both with this feature unless explicitly overridden. The fallback handles unsplittable groups and readback hazards. | `parallel preparation` |
| `JAXE_FRAME_FENCES` | Bound outstanding native frame copies using the configured frames in flight. Failed or timed-out waits disable this throttle. | `first native frame fence` |
| `JAXE_DEFER_PRESENT` | Allow one pending native Present. Join before touching the chain again. Excludes VSync, proxy chains, frame warp and synchronous capture paths. | `first native present deferred` |
| `JAXE_DSP_PREP` | Prepare convolution filters in a bounded worker. Reuse identical immutable spectra while keeping audio histories independent. | `asynchronous DSP initialization` |
| `JAXE_BATCH_REMAP` | Share one physical table acquisition across up to 16 ordered scatter runs. | Search for `scatter` in the log |
| `JAXE_SAMPLER_FEEDBACK` | Track actual draw bindings of streamed views. With view residency enabled (default, disable via `JAXE_VIEW_RESIDENCY=0`), extend the retention deadline for recently bound fine textures. The hardware MinMip test uses a controlled shader. The live policy has no per-pixel GPU readback or automatic eviction of active levels. | `feedback` |
| `JAXE_INSPECT_WIRE` | Prepare inspection variants for eligible depth-tested triangle pipelines. Can increase compilation time and memory. Only the F10 action changes the displayed image. | F10 Quick and `wire` |

## F10 Quick

Confirm **Recording workers** to cycle through Default and 5–8 recording threads for the next launch. An explicit selection takes precedence over launcher worker selection for titles that support it. Default restores normal selection. Shader preloading is independent.

**Ray queries** temporarily substitutes an empty top-level structure and skips heap-only queries while keeping acceleration structures up to date. It requires RT initialized at startup. **Wireframe** changes eligible draws for the current session when selected. A dash means unavailable. These diagnostic modes can change lighting and geometry. Restart to return to normal.

## Drive camera

**Run benchmark** uses a detached camera on the supported 1.0.2.1 build. No mouse or controller input is required. The camera follows the route at the configured height, looks along the direction of travel and turns over a 24 m window on the city route. Short loops use a smaller window. Pitch stays 8 degrees down and vertical FOV stays at 60 degrees. Detached flights disable the game's depth of field so gameplay autofocus cannot blur the route. This applies to the launcher and direct benchmark launches even when Play has depth of field on. It leaves the saved Play choice alone. The first flight can translate the affected shaders again. The camera moves through obstacles and may pass through geometry. Streaming and population focus follow it. The benchmark leaves the character at the starting save without moving them into traffic or changing their collision flags.

During the lap the reporter samples the presented viewport every 100 ms. It compares position, direction and FOV with recent camera requests to allow for presentation latency. Check `tp-log.txt` for the `detached camera v2` marker, a passing viewport check, zero camera mismatches and zero respawns. Position must be within 0.25 m, direction within 2 degrees and FOV within 0.5 degrees of the same recent view. A mismatch, a stalled camera or an unsupported build prevents a scored result. The driver releases the view and streaming override when finished. Normal Play installs no benchmark camera.

The built-in detached drive reads the camera during the Jaxe upscaler dispatch. With Jaxe upscaling off, the launcher and command line stop before loading the game. Use FSR with the default TAA setting and remove any override that disables upscaling.

Compare like camera modes only. The detached route hash includes its version and height. Camera v2 fixes the lens settings. The launcher ignores incomplete CPU comparisons made with the earlier lens. For historical reproduction, `JAXE_DRIVE_CAMERA=0` uses the previous player-warp path with ordinary game physics and chase camera. The two paths can show very different scenes. Camera frame and streaming focus references come from ReVIctory `4c40792`.

## Reproduction and offline tools

These operations need explicit inputs. An ordinary launch never resets caches, moves the player, collects a training profile or changes the gameplay HUD.

- **Street routes.** Supply `JAXE_STREET_ROUTE` as a UTF-8 file of 3–512 world positions, one `x y z` triple per line. Use positions recorded on a continuous street. The drive follows the closed polyline with a 1.5 m offset unless `JAXE_DRIVE_UP` overrides it. The original route and bookmark are preserved. Match the route hash, lap markers, viewport movement and zero respawns. The default camera traverses the waypoints independently of player physics.
- **Memory soak.** Run the isolated drive with `JAXE_DRIVE_LAPS=5` or more. Run `python -B tools/drive_soak.py DRIVE_FOLDER` against its log and single performance CSV. Samples need strictly increasing timestamps and at least two readings in the last five seconds of each lap. The tool compares medians in those windows. Positive trend and over 128 MiB total growth in private RAM or local VRAM flags investigation. Change the thresholds with `--ram` and `--vram`. Cache growth can trigger this signal.
- **Translation.** Use `python -B tools/shader_corpus.py OLD NEW CORPUS --output NEW_FOLDER --inventory EXPECTED.txt`. Supply an independent list of DXIL filenames to find missing outputs shared by both builds. `coverage.json` includes per-input outcomes from builds with the new accounting. Both builds must report coverage and one container summary. Missing or extra input records, inconsistent duplicate counts and incomplete translations on either side fail the check. Only readable, scanned inputs are enumerated.
- **Repeated draws.** The [RenderDoc replay tool](shader-cache-and-frame-analysis.md) now reports matching windows of three adjacent indexed draws across all captures. A match cannot establish identical resource contents or prove that skipping a draw is safe.
- **Warm reset.** With the game and compiler closed, preview `python -B tools/warm_reset.py PIPELINES_FOLDER`. Add `--apply` to move only the listed ranking and manifest files to a new backup. Restore with `--restore BACKUP_FOLDER --apply` before the files regenerate. Existing destinations block restore. Driver blobs, created catalogs and shader translations stay in place.
- **PGO.** From a clean checkout run `pwsh -File tools/build_pgo.ps1 -Phase Instrument -Name city`. Train the printed executable in an isolated compatible install with 24 preload workers and a fresh copy of the active Play save. Exit normally and run `pwsh -File tools/build_pgo.ps1 -Phase Optimize -Name city` with the same revision and compiler. Compare on a held-out route. Keep training profiles and captures private.

## Checks

Run the GPU, HLE and core library suites, `cargo test --locked -p jaxe`, `python -B tools/test_frame_work.py` and `python -B tools/test_frame_lab.py`. For the isolated hardware checks use the following on a supported adapter with DXC available.

```powershell
$env:JAXE_PRELOAD_THREADS='24'
$env:JAXE_MIP_TILES='1'
cargo test --locked -p jaxe-gpu --lib host::feedback_probe:: -- --ignored --nocapture --test-threads=1
```

ReVIctory references include the static rehydrate checks in `fc748cc`, producer scopes in `7b311d2`, read-first eviction in `1859f13`, resource retirement and scheduling in `5ae4a94` and `c2f25cd`, texture transfer work in `4b0b0f3` and `9db4225`, and the sampler feedback experiment in `6f224ed`. These are implementation references. Performance needs separate measurements on Jaxe.

## AMD compiler compatibility

Set `JAXE_AMD_SERIAL_COMPILER=1` in Advanced switches and restart to limit native AMD pipeline workers to one driver call at a time during pipeline creation, root signature creation and cache export. Shader translation stays parallel. This can increase preparation times and frame stalls. It does not apply to RADV. Remove the switch and restart to restore normal concurrency.
