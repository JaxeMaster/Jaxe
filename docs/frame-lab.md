# Frame diagnostics and recovery

See [Frame scheduling and streaming experiments](frame-work.md) for the optional scheduling paths, F10 inspection controls and offline tools.

The gameplay HUD stays unchanged. Frame diagnostics use the existing log, capture workers and offline tools. The [runtime switch index](runtime-switches.md) links each literal environment variable to its consumers.

## Reading a slow frame

Automatic tracing also captures the first continuous second of 50 to under 100 ms intervals outside the hitch cooldown. This adds at most one window per trace with up to eight preceding samples and three following samples. It leaves the next hitch and manual mark eligible. The intervals alone cannot identify a bottleneck or rule out an intentional frame cap.

The default sampled GPU report now separates RT vertex unpack, instance translation, BLAS builds, BLAS refits, TLAS builds and TLAS updates. Search for `RT GPU time`. Each figure is the sum of timestamps in the sampled lists on one queue. Sampling picks a varying frame in each block of 16. A missing stage means there was no recorded interval for it. It does not imply zero cost.

Search for `hitch attribution` to see the dominant signal, the busiest submission phase and time spent in locks, blocking, texture submission, synchronization, queue and frame waits, residency, and estimated GPU busy time. The existing `streaming` signal uses time spent waiting for residency. The surrounding `frame trace` rows include storage worker time and bytes. Workers overlap, so adding every value exaggerates frame time. Ties and weak signals stay unexplained.

The order of `stages_us` is defined by [submitzones.rs](../crates/jaxe-gpu/src/submitzones.rs). Each reader keeps an independent baseline. These figures represent time charged to a stage during the interval and can span a frame boundary. Setting `JAXE_FRAME_TRACE=1` writes every frame and can produce large logs. The default automatic mode retains context around detected events.

## Debugging and recovery

- Watchdog reports include the last recorded graphics operation, thread ID and counts of pipeline workers waiting, translating and creating pipelines. Several recording threads can update the last operation.
- Controller reports flag long poll gaps or slow phases and show the peaks for device sampling, input processing, publication lock, publishing and callback work. These peaks help identify a suspect phase. Measuring end-to-end latency requires a separate input and display test.
- Set `JAXE_IMPORT_LEDGER=1` for unresolved API names, import slots, execution counts and a first-call stack. The trap/return policy is unchanged. Stack resolution depends on available unwind data and symbols.
- Set `JAXE_FLICKER_DIR` to a private folder for a rolling PNG sequence. Readback is taken before the launcher overlay. The worker keeps up to 12 images or 192 MiB, drops work when busy and writes around a detected flash. Longer detector lags and slow disks can cost context. Allow disk space and keep this off during timed comparisons.
- Set `JAXE_AUDIO_CAPTURE` to a new WAV path in an existing private directory for Windows process-tree loopback. The format is 48 kHz stereo PCM16. A periodically refreshed header limits the tail lost on forced exit. The recorder refuses an existing file.
- For recurring draws, use `python tools/gpu_replay.py first.rdc --other second.rdc --more third.rdc --output review.json`. Inspect `recurring_candidates` for draw numbers with matching programs, bindings and counts. Resource IDs and state can differ across captures. Matching signatures alone cannot prove identical pixels.
- The launcher’s Shaders tools install a trusted extracted folder, check for a release ZIP or restore the previous pack. A published pack needs a `jaxe-shaders-v<number>.zip` asset with size and SHA-256 metadata, a `shader-replace/` root and engine-compatible files. Publishing a pack is separate from installing one.
- Updates keep their previous files until restart succeeds. A compatible new launcher acknowledges its first rendered window within 45 seconds. Older packages support launch errors and immediate nonzero exits only.
- Preview a save-tool ZIP with `python tools/xbox_save.py export.zip`. Add `--new-profile Transfer` to create a fresh launcher identity. The archive must include one `container-index.json` for the supported title and the named blobs. Select the new identity in the launcher after checking its slots. No existing save or profile selection is overwritten.
- During ordinary FSR gameplay, three consistent windows of 300 eligible frames can suggest a 0.05 scale adjustment. The default target is 60 FPS. Change it with `JAXE_FSR_TARGET_FPS` from 24 through 360. Advice goes to the log and, when available, `fsr-recommendation.txt` under the launcher directory. Advice alone never changes settings or imposes a frame limit. The launcher can apply a matching recommendation when you enable adaptive FSR. Drive benchmarks skip recommendations.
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
- Starting with `JAXE_RT=off` selects Medium directional contact lighting (8 depth samples). Set `JAXE_NO_RT_LIGHTING` to `low`, `medium` or `high` for 4, 8 or 16 samples, or `0` for the previous fallback. Missing or incompatible variants fall back automatically. Reflections and indirect lighting keep their existing fallback. Look for `replacement lighting dispatches` to confirm actual use. Queue selection follows the existing scheduler.
- Starting with `JAXE_RT=off` automatically skips selected ray binning, secondary traces and readback. The image and every signature must match before any work is skipped. A temporary RT pause alone leaves these passes intact. Set `JAXE_NO_RT_PRUNE=0` to keep the original passes.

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
- With FSR selected, the launcher automatically applies a matching recommendation on the next ordinary launch. Render scale can change by about five percentage points per step. The default 60 FPS target respects lower base frame caps. Explicit scale overrides, incompatible profiles and benchmarks skip the adjustment. Set `JAXE_ADAPTIVE_FSR=0` to use the ordinary launcher scale. The saved quality preset and frame cap stay unchanged.
- Two FIFO workers process independent convolution streams by default. `JAXE_DSP_WORKERS=1` through `8` select the worker count. Use `JAXE_DSP_WORKERS=0` for synchronous processing. Without a worker override, an explicit legacy `JAXE_DSP_THREAD` or `DSP_THREAD` still selects zero or one worker.
- The DualSense speaker automatically mirrors scanner audio and any existing Pad mix on a live four-channel USB haptics endpoint. Actuator channels are preserved. Bluetooth and DualShock controllers retain their previous reports. Set `JAXE_DUALSENSE_SPEAKER=0` to keep just haptics.

## Offline transfers

Close the game first. Use only your own trusted backups. Shader archives can contain executable driver data. Integrity checks cannot establish who created an archive.

- Launcher shader export includes current sealed translations, pipeline and shader catalogs, usage and warm-order metadata, opening keys and driver blobs. Restore requires the same title, engine, GPU and driver identity. It checks paths, records and the entire digest before publishing any entries. Existing entries win and catalogs stay paired. Use a filesystem that supports hard links. Legacy shader-only backups remain readable.
- Export scans up to 1,000,000 matching paths. Older unsealed translations count toward that scan but take no space in the archive. Export and restore allow up to 500,000 records and 8 GiB of cache data. If export exceeds a limit it stops without publishing a partial backup. Keep the original cache.
- Run `jaxe import-ps5-save FILE` for an already-readable ASAV story save. Use `--slot 1` through `--slot 15` to select an empty manual slot, or omit it for the first free one. When several titles exist, pass `--title` with the local eight-digit hexadecimal directory name. Run `jaxe import-ps5-save --list-slots` to see free manual slots for each profile. Add `--profile "Profile name"` to the import when multiple providers exist. The importer refuses linked profile directories. Encrypted files, unpacked payloads, damaged headers and occupied slots are refused. The importer preserves the story payload. Always keep an independent backup.

## Optional runtime diagnostics

- `JAXE_ROTATE=30,empty,barriers` rotates empty grid and draw skipping and grouped transitions independently. The mask and activation columns follow `overlay,present,wc,empty,barriers`. One full cycle takes four phases for this pair.
- `JAXE_REVERB_BYPASS=1` silences the mono convolution return while preserving the dry mixer and completion tickets.
- `JAXE_PAD_ROUTE=1` adds the controller effects bus while a supported four-channel USB session is active. The main effect mix is the fallback on disconnect. The existing speaker opt-out overrides it.
- Unset these options and restart to restore normal behavior.

### Write-watch contention

ReVIctory 33f1823 parks a thread waiting for ownership of an individual block. In Jaxe, `watch::on_write` takes `guards()` before opening the block or accepting a write already handled by another thread. `locked` falls back from `try_lock` to a blocking mutex and records wait time and waits of at least 100 microseconds in `LOCK_WAITS`. There is no equivalent per-block spin loop to park. Check guard and journal wait totals separately under sustained streaming before considering a different lock design.
