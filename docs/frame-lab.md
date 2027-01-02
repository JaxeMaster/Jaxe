# Frame diagnostics and recovery

See [Frame scheduling and streaming experiments](frame-work.md) for the optional scheduling paths, F10 inspection controls and offline tools.

The gameplay HUD stays unchanged. Frame diagnostics use the existing log, capture workers and offline tools. The [runtime switch index](runtime-switches.md) links each literal environment variable to its consumers.

## Check the presentation window

With normal hardware logging, look for `presentation window` after startup and on changes. Compare the client and monitor origins and sizes in physical pixels, DPI and `covers_monitor`. Move the window between screens with different scale settings, then use Alt+Enter to check each screen. Fullscreen and Borderless share the monitor-sized path. The No Signal workaround deliberately leaves one pixel uncovered. The Windows launcher theme follows app colours and keeps the game overlays dark.

The benchmark CSV records `window_foreground` once per second. A visible, non-minimized game window in front records 1, another window records 0 and an unavailable reading is blank. The launcher and unattended runner leave laps with lost or unknown focus unscored. Brief changes between samples can be missed. The offline comparison script also checks this column when present. Older captures require separate focus evidence.

To measure presentation mode, use a separate diagnostic run with the [PresentMon console](https://github.com/GameTechDev/PresentMon/blob/main/README-ConsoleApplication.md). Supply the running game PID and a new CSV path. Keep the game in front during capture. Omit `--presentmon` to read an existing trace.

```powershell
python -B tools/present_modes.py trace.csv --pid 1234 --presentmon .\PresentMon.exe --seconds 30
```

The report counts presents by swap chain and the mode Windows reported. Look for Independent Flip or Composed Flip on the game chain. Neither full monitor coverage nor tearing support proves the presentation mode.

## Reading a slow frame

Automatic tracing also captures the first continuous second of 50 to under 100 ms intervals outside the hitch cooldown. This adds at most one window per trace with up to eight preceding samples and three following samples. It leaves the next hitch and manual mark eligible. The intervals alone cannot identify a bottleneck or rule out an intentional frame cap.

The default sampled GPU report now separates RT vertex unpack, instance translation, BLAS builds, BLAS refits, TLAS builds and TLAS updates. Search for `RT GPU time`. Each figure is the sum of timestamps in the sampled lists on one queue. Sampling picks a varying frame in each block of 16. A missing stage means there was no recorded interval for it. It does not imply zero cost.

Search for `hitch attribution` to see the dominant signal, the busiest submission phase and time spent in locks, blocking, texture submission, synchronization, queue and frame waits, residency, and estimated GPU busy time. The existing `streaming` signal uses time spent waiting for residency. The surrounding `frame trace` rows include storage worker time and bytes. Workers overlap, so adding every value exaggerates frame time. Ties and weak signals stay unexplained.

The order of `stages_us` is defined by [submitzones.rs](../crates/jaxe-gpu/src/submitzones.rs). Each reader keeps an independent baseline. These figures represent time charged to a stage during the interval and can span a frame boundary. Setting `JAXE_FRAME_TRACE=1` writes every frame and can produce large logs. The default automatic mode retains context around detected events.

## Capture the queue around a hitch

Set `JAXE_QUEUE_TRACE=1` in Advanced switches, leave frame tracing on automatic and restart. This is off by default and works in a normal release. Press **Ctrl+F1** just after a hitch for a manual capture. Remove the switch and restart after recording. `JAXE_FRAME_TRACE=0` or disabling info logging also disables these captures.

Search the normal log for `queue history` and the matching `queue event` rows. The recorder keeps up to 256 recent events and captures them on a presentation interval over 50 ms, including during loading. Automatic captures are at least five seconds apart. A manual mark bypasses the cooldown. Capture stops after 32 snapshots per process. These limits apply only to queue history. No extra trace file is created.

- `before_us` is how long before the meter timestamp the event ended. Add `duration_us` to locate the start. Use timestamps to order events from different threads. Points have zero duration. Spans under 500 µs are omitted.
- Compare `present_enter`, `host_enter` and the previous `present_exit`. On threads that have submitted work or presented, `title_wait` covers single-object waits and `sleep` covers calls to Sleep. Other sites include submission stages, storage, residency and DXGI. Work can overlap.
- Match `seq` on `enqueue`, `await_enqueue`, `receive`, `worker_run`, `drain_done` and the corresponding drain. The first wait ends at enqueue. The second covers the remaining receive time, including preparation. A completion marker precedes notification. Graphics and compute registration and wait events use their own fence values for `seq`.
- `tid` identifies the reporting thread. `evicted` counts older events displaced by new ones. `dropped` counts attempts that could not acquire the history lock. The frame writer can also skip rows when full. A gap alone cannot identify the cause of a hitch. Keep this option off for benchmark scoring.

## Debugging and recovery

- Watchdog reports include the last recorded graphics operation, thread ID and counts of pipeline workers waiting, translating and creating pipelines. Several recording threads can update the last operation.
- Controller reports flag long poll gaps or slow phases and show the peaks for device sampling, input processing, publication lock, publishing and callback work. These peaks help identify a suspect phase. Measuring end-to-end latency requires a separate input and display test.
- Set `JAXE_IMPORT_LEDGER=1` for unresolved API names, import slots, execution counts and a first-call stack. The trap/return policy is unchanged. Stack resolution depends on available unwind data and symbols.
- Set `JAXE_FLICKER_DIR` to a private folder for a rolling PNG sequence. Readback is taken before the launcher overlay. The worker keeps up to 12 images or 192 MiB, drops work when busy and writes around a detected flash. Longer detector lags and slow disks can cost context. Allow disk space and keep this off during timed comparisons.
- To investigate a growing green patch (Borg) on Radeon, use the [Borg trace](#borg-trace).
- For a suspected green or magenta flash on Radeon, use `JAXE_LIGHTING_MONITOR=1` and `JAXE_LIGHTING_COLOR=1`. The log reports sudden increases in tinted samples on the existing picture strips. Check the images since loading screens and vegetation can also trigger a report. With `JAXE_FLICKER_DIR` set, a color trigger also requests the rolling sequence.
- To compare both sides of FSR, add `JAXE_LIGHTING_PROBES=1` and `JAXE_PROBE_CHAIN=1`. `JAXE_PROBE_WRITERS=1` uses GPU address ranges when known and labels fallback matches by title address. `JAXE_ALIAS_BUFFER_GUARD=audit` reports host buffer overlaps larger than the shared guest page count without changing placement. Tracing adds GPU work and can change timing. Leave these options unset when measuring performance.
- To test flashes at spawn, keep `JAXE_ALIAS_SHARE=1` and compare the same save with the default byte limit and with `JAXE_ALIAS_OVERLAP_LIMIT=0` to restore the previous layout. Restart between runs. The limit caps how many bytes each pair of placed resources can share, based on the fraction of memory they share in the title. Look for `host overlap limited by shared guest bytes` and the restricted pair count. This can increase memory use. Setting `JAXE_ALIAS_SHARE=0` bypasses placement entirely.
- Set `JAXE_AUDIO_CAPTURE` to a new WAV path in an existing private directory for Windows process-tree loopback. The format is 48 kHz stereo PCM16. A periodically refreshed header limits the tail lost on forced exit. The recorder refuses an existing file.
- For recurring draws, use `python tools/gpu_replay.py first.rdc --other second.rdc --more third.rdc --output review.json`. Inspect `recurring_candidates` for draw numbers with matching programs, bindings and counts. Resource IDs and state can differ across captures. Matching signatures alone cannot prove identical pixels.
- The launcher’s Shaders tools install a trusted extracted folder, check for a release ZIP or restore the previous pack. A published pack needs a `jaxe-shaders-v<number>.zip` asset with size and SHA-256 metadata, a `shader-replace/` root and engine-compatible files. Publishing a pack is separate from installing one.
- Updates keep their previous files until restart succeeds. A compatible new launcher acknowledges its first rendered window within 45 seconds. Older packages support launch errors and immediate nonzero exits only.
- Preview a save-tool ZIP with `python tools/xbox_save.py export.zip`. Add `--new-profile Transfer` to create a fresh launcher identity. The archive must include one `container-index.json` for the supported title and the named blobs. Select the new identity in the launcher after checking its slots. No existing save or profile selection is overwritten.
- During ordinary FSR gameplay, three consistent windows of 300 eligible frames can suggest a 0.05 scale adjustment. The default target is 60 FPS. Change it with `JAXE_FSR_TARGET_FPS` from 24 through 360. Advice goes to the log and, when available, `fsr-recommendation.txt` under the launcher directory. Advice alone never changes settings or imposes a frame limit. The launcher applies matching recommendations by default within the preset limits below. Drive benchmarks skip recommendations.
- Regenerate [runtime-switches.md](runtime-switches.md) with `python tools/switch_index.py` and check for drift with `python tools/switch_index.py --check`.

## Experimental texture allocation

See [physical allocation for incomplete mip chains](hybrid-mip-allocation.md) for the opt-in allocator, memory counters and device checks.

## Verifying the tools

Run `python -B tools/test_frame_lab.py` for archive validation and draw matching. With a release build and its matching extracted shader directory, run `pwsh -NoProfile -STA -File tools/test_launcher_shaders.ps1 -Engine target/release/jaxe.exe -Pack <path-to-shader-replace>`. The test copies the engine and shaders into a disposable folder, simulates a release download and checks the actual active pack after installation, rollback and a bad digest. The restart tests in `tools/test_launcher_releases.ps1` also use disposable fixtures.

Use capture options only for diagnosis. Recording frames can add GPU transfers and disk writes. Opening the audio client in the game process can also change timer behavior. Leave both unset for timing runs.

## Streaming, presentation and frame time

The implementation adapts ideas from ReVIctory dev `97a29c8`. The timing, controller audio and readable-save conversion use its A/B, mixer and PS5 save references under GPL-3.0-or-later. Settings below are environment variables. Leave experiments unset to use the normal launch path.

- `JAXE_STORAGE_LANES` retains its existing default. Per-queue publishers detach reads and status updates, reserve one sequence range and order the batch before taking the scheduler lock. Publication, cancellation, credits and fairness still coordinate with the scheduler. Set it to `0` for the older path.
- `JAXE_COPY_FIRST_USE` tracks individual textures inside fresh COPY batches when the texture queue is in use. All subresources of a texture move together. The uploader keeps the same physical COPY fence and allocator until all dependent flights retire. Reading one texture can still wait for that fence. The other textures keep their deferred transitions until use, refresh or a bounded fallback.
- Split presentation is on by default for native frames with a visible panel, overlapping overlay preparation and a reusable presentation slot. The first DIRECT submission sends the whole-frame copy. The second handles the overlay, screenshot and final transition. Its fence covers both allocators. Other frames keep the ordinary path. Set `JAXE_SPLIT_PRESENT=0` to use a single submission.
- Hitch reports include `accounted_us` and `unexplained_us`. The recorder clips completed submission, pipeline-wait, residency and presentation spans to the frame, then counts their union. It excludes unrelated background IO. Shorter than 50 microseconds, missed, still-running or excess spans can increase the residual. Each interval holds up to 512 spans. A high residual alone cannot identify the cause.
- `JAXE_ROTATE=30,overlay,present,wc` cycles through eight combinations, starting with all listed choices off. Use one name for a pair. The duration is 2 to 3600 seconds per phase. The first second is excluded from mean and p99. Look for the activation counts in the log. The overlay needs a visible panel, split presentation requires that preparation, and write-combined writes need an eligible registered mapping. A zero count means the phase did not exercise the feature. Rotation is for diagnosis. Separate launches are still needed to evaluate startup, caches and scheduling defaults.

## Ray tracing and variable refresh

Standby, pass pruning, contact lighting and VRR pacing start automatically when eligible. Your ray tracing setting stays in effect. Restart after changing an override.

- Automatic VRR pacing targets 3 FPS below the current refresh rate on a native tearing-enabled swap chain. Jaxe checks the game window's display at startup and when you switch displays or change modes. It looks for a FreeSync or HDMI Forum variable refresh range advertised by the monitor. This cannot tell whether VRR is enabled in the driver. Unknown ranges and cloned displays get no automatic limit.
- Set `JAXE_VRR_HZ=0` to disable pacing, or specify the upper rate manually. For example, `JAXE_VRR_HZ=144` requests 141 FPS. Leave it unset or use `auto` for detection. VSync, proxy swap chains, generated frames, drive benchmarks and timed A/B runs bypass this limiter, including a manual value.
- Pausing rays automatically suspends eligible dynamic updates and top-level builds. Fresh inputs rebuild missing structures on resume. One-shot geometry, mixed batches, compaction and queries keep running. Set `JAXE_RT_STANDBY=0` to keep all builds running during a pause.
- Starting with `JAXE_RT=off` selects Medium directional contact lighting (8 depth samples). Set `JAXE_NO_RT_LIGHTING` to `low`, `medium` or `high` for 4, 8 or 16 samples, or `0` for the previous fallback. Missing or incompatible variants fall back automatically. Reflections and indirect lighting keep their existing fallback. Look for `replacement lighting dispatches` to confirm actual use. When `JAXE_LIGHTING_SCHEDULE=0` disables wait folding, Auto can still retain native compute lists for active contact lighting. Manual worker counts, queue restrictions and `JAXE_GPU_WORK_REDUCTION=0` take precedence.
- Starting with `JAXE_RT=off` skips selected screen probe work and empty material loops. Water reflections keep their post-SSR passes, hit readback and ray binning so that sky and shoreline reflections survive with host RT off. The image and every signature must match before any work is skipped. A temporary RT pause alone leaves these passes intact. Set `JAXE_NO_RT_PRUNE=0` to keep the original passes.

## Camera stops and unattended runs

Set `JAXE_CHECKPOINTS` to a UTF-8 text file on a detached camera drive. Each line contains a one-based waypoint number, yaw in degrees, pitch in degrees and hold time in milliseconds. Use increasing points. Yaw is -360 to 360, pitch -89 to 89 and hold time 100 to 600000 ms. The two example stops look in different directions for one and three seconds respectively.

```text
1 90 -8 1000
3 -45 5 3000
```

The driver waits for a new matching presented view before starting each hold. A mismatch restarts the hold and a timeout fails the drive. The route fingerprint includes the stops. Each completed stop produces a numbered verification entry.

Use Python 3.10 or later and PowerShell 7. Start from the launcher environment JSON, a copy of the active data folder including its title-specific saves, a prepared cache snapshot and a street route file with three space-separated coordinates per line. Use a fresh output directory outside the repository and seed directories. Keep source snapshots unchanged. Use absolute paths for external runtime dependencies. The driver creates separate writable data, cache, history and log folders. It requests 24 pipeline workers, preserves pipeline preparation, skips extra warmup launches and rejects missing worker or uncapped-rate confirmation.

```powershell
python -B tools/gameplay_runs.py soak --engine $Engine --game $Game --config $EnvJson --seed-data $Data --seed-cache $Cache --work $SoakFolder --route $City --laps 10 --idle 15
python -B tools/gameplay_runs.py pgo --name city --game $Game --config $EnvJson --seed-data $Data --seed-cache $Cache --work $PgoFolder --route $Training --eval-route $Evaluation
```

The soak accepts 3 to 100 laps and optional `--checkpoints`. A final stationary stop on each lap waits for the benchmark pipeline readiness check and an empty pending upload queue for 6 to 180 seconds. The analyser requires at least four distinct samples spanning 2.8 seconds in the final five seconds, positive FPS, no active pipeline builds and no increase in translation misses. It flags a positive trend with total growth above 128 MiB. The report includes working set on new logs, plus median pairwise growth in MiB/hour and percent/hour using the endpoint timestamps. Check observed_seconds before interpreting short runs. Cache growth can also cause that result. Recheck with `python -B tools/drive_soak.py $DriveFolder --settled`.

PGO needs a clean checkout, the Rust toolchain's matching llvm-profdata (or `--profdata`) and space for three independent copies. The instrumented executable flushes LLVM counters at shutdown after suspension. The driver refuses a missing flush or an incomplete suspension. Baseline and optimized builds run on a held-out route with unseen waypoints, one lap each. Inspect `results.json` for sampled present times, compile activity, hitches and hashes. The run is exploratory and does not verify motion, focus, image quality or statistical repeatability. A timeout reports the isolated PID and leaves it running to avoid interrupting a save.

## Settings and controller audio

- In F10 Quick, depth of field and vignette are separate live choices. A different depth-of-field pipeline may compile on first use. Detached benchmarks keep their fixed focus policy. Both sticks and triggers pass through Quick for movement, camera, acceleration and braking. Digital buttons stay with the menu. Use the d-pad to navigate. The default shortcut is LB+RB+View. Set `JAXE_QUICK_CHORD=View+RB` or combine at least two of LB, RB, View, Menu, A, B, X and Y. View+Menu remains reserved for the main menu.
- With FSR selected, the launcher automatically applies a matching recommendation on the next ordinary launch. Automatic recommendations can lower the selected preset by at most five percentage points in total, even across restarts. The minimum scale is 0.72 for Ultra Quality, 0.62 for Quality, 0.53 for Balanced, 0.45 for Performance and 0.33 for Ultra Performance. Choosing a lower preset or a manual scale still allows a smaller image. The default 60 FPS target respects lower base frame caps. The Native quality, explicit scale overrides, incompatible profiles and benchmarks skip the adjustment. Set `JAXE_ADAPTIVE_FSR=0` to use the ordinary launcher scale. The saved quality preset and frame cap stay unchanged.
- Two FIFO workers process independent convolution streams by default. `JAXE_DSP_WORKERS=1` through `8` select the worker count. Use `JAXE_DSP_WORKERS=0` for synchronous processing. Without a worker override, an explicit legacy `JAXE_DSP_THREAD` or `DSP_THREAD` still selects zero or one worker.
- The DualSense speaker automatically mirrors scanner audio and any existing Pad mix on a live four-channel USB haptics endpoint. Actuator channels are preserved. Bluetooth and DualShock controllers retain their previous reports. Set `JAXE_DUALSENSE_SPEAKER=0` to keep just haptics.

## Offline transfers

Close the game first. Use only your own trusted backups. Shader archives can contain executable driver data. Integrity checks cannot establish who created an archive.

- Launcher shader export includes current sealed translations, pipeline and shader catalogs, usage and warm-order metadata, opening keys and driver blobs. Restore requires the same title, engine, GPU and driver identity. It checks paths, records and the entire digest before publishing any entries. Existing entries win and catalogs stay paired. Use a filesystem that supports hard links. Legacy shader-only backups remain readable.
- Export scans up to 1,000,000 matching paths. Older unsealed translations count toward that scan but take no space in the archive. Export and restore allow up to 500,000 records and 8 GiB of cache data. If export exceeds a limit it stops without publishing a partial backup. Keep the original cache.
- Run `jaxe import-ps5-save FILE` for an already-readable ASAV story save. Use `--slot 1` through `--slot 15` to select an empty manual slot, or omit it for the first free one. When several titles exist, pass `--title` with the local eight-digit hexadecimal directory name. Run `jaxe import-ps5-save --list-slots` to see free manual slots for each profile. Add `--profile "Profile name"` to the import when multiple providers exist. The importer refuses linked profile directories. Encrypted files, unpacked payloads, damaged headers and occupied slots are refused. The importer preserves the story payload. Always keep an independent backup.

## Optional runtime diagnostics

- `JAXE_ROTATE=30,empty,barriers` rotates empty grid and draw skipping and grouped transitions independently. The mask and activation columns follow `overlay,present,wc,empty,barriers,worker,queue`. One full cycle takes four phases for this pair.
- Auto lets the worker retain up to 8 MiB (`JAXE_HOT_RAM_MB=0` disables pinning) of frequently reused BC7 allocations (64 MiB maximum). Every fourth hit can queue an allocation. Lock only whole interior pages, starting with the prefix when the whole range does not fit. Count the full allocation against the retention budget even for a partial lock. Limit total locked pages to the smaller of this budget and half the current process working-set minimum. Leave the working-set quota and privileges unchanged.
- The worker checks once per second and releases idle or evicted rows. It drops pins at 80% memory load, below 2 GiB free beyond its budget or when the working-set minimum cannot be read. A lock refusal pauses attempts until the next check. A quota error halves the next request down to one page and limits further probes for ten seconds.
- With `JAXE_LOG=info,jaxe_gpu::texevents::hot_pages=debug`, inspect `hot CPU texture pages`. Compare current `bytes` with `retained_bytes`, `limit_bytes` and `ws_min_bytes`. The counters `acquired`, `partial` and `refused` are cumulative. Check `ws_error` for the working-set query and `last_error` plus `last_refused_bytes` for the latest lock refusal. Windows can still deny a request.
- `JAXE_REVERB_BYPASS=1` silences the mono convolution return while preserving the dry mixer and completion tickets.
- `JAXE_PAD_ROUTE=1` adds the controller effects bus while a supported four-channel USB session is active. The main effect mix is the fallback on disconnect. The existing speaker opt-out overrides it.
- Unset these options and restart to restore normal behavior.

### Write-watch contention

ReVIctory 33f1823 parks a thread waiting for ownership of an individual block. In Jaxe, `watch::on_write` takes `guards()` before opening the block or accepting a write already handled by another thread. `locked` falls back from `try_lock` to a blocking mutex and records wait time and waits of at least 100 microseconds in `LOCK_WAITS`. There is no equivalent per-block spin loop to park. Check guard and journal wait totals separately under sustained streaming before considering a different lock design.

## Presentation, routes and native replay

- Set `JAXE_PRESENT_CSV` to a new file. Rows report call sequence, frame, base or generated, deferred status, microseconds since the log opened, call duration in microseconds and signed HRESULT. Writes are synchronous and can affect timing. This measures API returns, not scanout.
- In F10 → Quick pick the full loop → or ←. Both start at the same point. The next benchmark consumes the file once. A street route takes priority. Bookmarks still select a short loop.
- `JAXE_ROTATE=30,worker,queue` varies the late-read yield and eligibility for dedicated texture copies. Existing capability checks and fences still apply. Counters track yields and dedicated signals. No pools are resized.
- Point `JAXE_CAPTURE_BC1` at a new private file. The first successful GPU BCPack BC1 dispatch records its inputs and an output digest. Keep captures local because they can contain texture data.
- Run `jaxe replay-bc1 <file>` on a D3D12 host. The fixed decoder validates the size and both history chains, uploads the records, dispatches and compares the bytes read back. No executable code or handles come from the file. This covers one dispatch type only.
- Set `JAXE_CAPTURE_PLANES_AT` to a frame number and `JAXE_CAPTURE_PLANES` to a new private file. The synchronous capture stores the inputs, constants and command order for the final presentation planes. It records a digest after each copy, draw, HDR composite or alpha blend, before the debug panel. It bypasses deferred presentation for that frame. Frame warp, unsupported formats, multisampling, more than eight planes and captures over 384 MiB are excluded.
- Run `jaxe replay-frame <file> --pixel 12,8` to execute the recorded commands on D3D12 and see the raw bytes at that pixel after each command. Omit the pixel for digest comparison only. A mismatch stops the report at the first differing command. This replays final composition from captured textures. Earlier scene draws still require a RenderDoc capture.

Unset the switches to stop recording and rotating. Existing files are never replaced.

## Borg trace

1. On Radeon, enter `JAXE_BORG_TRACE=1` in Advanced switches and restart. Leave the automatic lighting monitor on. The trace works independently of the other probes and filters. It is off by default and adds GPU copies and CPU work.
2. Play normally. If the green patch appears, keep it in view for a few seconds. Note the time or make a short clip. Use **Tools → Save Logs** before the next launch and share the smaller ZIP with the clip. This diagnostic writes numbers to the play log. It saves no pictures.
3. Remove the switch or set it to `0` and restart to stop tracing. Values other than `1` leave it off. `JAXE_LIGHTING_MONITOR=0` disables the underlying monitor.

Look for `Borg trace coverage` to check that pictures and strips were read. `Borg trace green candidate` marks a rise in bright green samples in one cell of an 8 × 4 grid, numbered left to right from 0. Real lights and menus can also trigger it. The detector waits at least 40 frames between alerts and 120 for the same cell.

After 25 more presents, look for the matching `middle` frame and `area`. Each stage reports a 15-frame window starting at `max(0, middle - 7)`. In the `sampled` and `green` bit masks, bit 0 represents the oldest frame. Missing stages or unset sample bits mean no coverage. `invalid` counts non-finite samples in the area. The first sampled hit includes its frame, first pixel, brightest green pixel and RGB at that peak, texture dimensions, row phase and DXGI format.

Compare current and previous diffuse, reflection and translucent lighting, the bound outputs after temporal lighting, both sides of FSR when active, and the presented picture. Four rows per lighting surface rotate over 32 positions. Widths above 4096 use a centered strip. Presentation reuses existing fixed rows. History uses its own texture coordinates, without motion correction. A bound output can still contain unwritten pixels. Sampling can miss an onset, and a hit alone cannot prove which stage caused it.
