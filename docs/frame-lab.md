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
- During ordinary FSR gameplay, three consistent windows of 300 eligible frames can suggest a 0.05 scale adjustment. The default target is 60 FPS. Change it with `JAXE_FSR_TARGET_FPS` from 24 through 360. Advice goes to the log and, when available, `fsr-recommendation.txt` under the launcher directory. Advice does not change settings or impose a frame limit. Drive benchmarks skip recommendations.
- Regenerate [runtime-switches.md](runtime-switches.md) with `python tools/switch_index.py` and check for drift with `python tools/switch_index.py --check`.

## Experimental texture allocation

See [physical allocation for incomplete mip chains](hybrid-mip-allocation.md) for the opt-in allocator, memory counters and device checks.

## Verifying the tools

Run `python -B tools/test_frame_lab.py` for archive validation and draw matching. With a release build and its matching extracted shader directory, run `pwsh -NoProfile -STA -File tools/test_launcher_shaders.ps1 -Engine target/release/jaxe.exe -Pack <path-to-shader-replace>`. The test copies the engine and shaders into a disposable folder, simulates a release download and checks the actual active pack after installation, rollback and a bad digest. The restart tests in `tools/test_launcher_releases.ps1` also use disposable fixtures.

Use capture options only for diagnosis. Recording frames can add GPU transfers and disk writes. Opening the audio client in the game process can also change timer behavior. Leave both unset for timing runs.
