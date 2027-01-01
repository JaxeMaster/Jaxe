# VIrage benchmarks for Jaxe

Use [VIrage](https://github.com/VIrage-bench/VIrage) for gameplay comparisons. The short track measures downtown in daylight and at night. Use the full reference track for releases, high-speed streaming and cross-project comparisons. It includes separate 150 and 220 km/h camera passes. Keep a targeted Jaxe drive for a specific reproduction, an explicit request or comparison with archived drive results.

## Start a series

Use Windows, Python 3.11 or newer and GitHub CLI with access to public releases. Work outside the source checkout and the player's install. Run these commands from the trusted Jaxe repository. The example uses PowerShell and a new private directory.

```powershell
$series = Join-Path $env:LOCALAPPDATA ("JaxeBench\" + [guid]::NewGuid())
python -B tools/virage.py prepare $series
if ($LASTEXITCODE) { throw 'VIrage preparation failed' }
```

Add `--track full` to the preparation command for the seven-pass reference. Each new series checks the [latest stable release](https://github.com/VIrage-bench/VIrage/releases/latest), verifies the headless archive and checksum list against GitHub's digests, checks the published archive checksum and verifies the ASI against the release notes. The tool records the release, track and individual file hashes in `series.json`. Every arm checks the pinned release again. Do not mix versions within a series. A missing checksum, changed package, unsupported layout or network failure stops the run. Resolve it before benchmarking. Keep third-party binaries, private configurations, caches and results out of Git.

## Run one arm

Use a fresh direct child of the series directory for every measured run. Prepare the following private copies using the [performance protocol](../.agents/skills/jaxe-performance/references/protocol.md).

| Location under each arm | Contents |
| --- | --- |
| `bin/` | The trusted release bench executable `jaxe.exe`, matching runtime files, shaders and libraries |
| `cache/` | A separate prepared cache copy with a recorded seed |
| `data/` | A fresh copy of the active Play data with matched, uncapped settings |
| `settings.json` | A trusted JSON object of Jaxe environment strings, such as `{"JAXE_PIECES_DIRECT":"0"}`. Use `{}` when relying on the staged settings. |

Leave `local`, both mod directories and `results` absent. Remove all `JAXE_DRIVE_*` entries. No other mod may control the camera. The runner sets the private data and cache paths, 24 startup workers, uncapped presentation, performance logging and a private local app data path. It loads the verified headless ASI from the arm, enables a single automatic measured run with the custom preset, disables the overlay and skips an extra practice run. Shader prewarming and VIrage's preparation still run. Headless direct boot may bypass save loading. Record the observed startup path.

```powershell
$arm = Join-Path $series 'A1'
python -B tools/virage.py run $series $arm --game $gameExecutable
if ($LASTEXITCODE) { throw 'Inspect the private run logs before continuing' }
python -B tools/virage.py inspect $series $arm
```

Use the absolute path to the local game executable in `$gameExecutable`. VIrage writes its report and frames to `mods/VIrage/results/` inside the arm. The plugin owns normal exit after measurement. If a launch stalls, inspect the logs and use Windows Close on the verified test window. Keep failures. Do not overwrite or reuse an arm.

## Trace CPU work in a diagnostic run

With the `bench` feature, add `"JAXE_PRODUCER_TRACE": "1"` to one arm's `settings.json`.
Use the normal info log and leave automatic frame tracing enabled.
Leave this off for timing comparisons. The trace adds work and can use up to 1 GiB.
The engine creates `producer-trace.csv` in the arm directory and refuses to overwrite an existing trace.
Keep it private. Check coverage through the last measured frame and reject incomplete data, including any `dropped` events or a `# truncated` marker.

Use the header's QPC origin and frequency in Hz to align `end_us` with the measured window.
Each row gives the site, Windows thread ID, end time in microseconds, duration in nanoseconds,
site-specific value, optional thread cycle counter and cumulative dropped event count.
For grouped callbacks, `total_` rows give the duration and call count per thread and category
after 512 calls or at the first call at least 5 ms into the batch. Individual spans of 50 µs
or longer are already included in those totals. Do not sum nested or concurrent spans.
For `pipeline_skip`, values 1, 2 and 3 indicate compute, mesh and other graphics respectively.
Wait and signal labels are only useful within the run and may be reused.

Use `"JAXE_PRODUCER_TRACE": "2"` for a detailed list and texture timeline instead.
This mode omits batch totals and most per-draw events. It emits `frame` at the same
boundary used for Jaxe's presentation intervals, with the frame number in `value`.
`list_submit` covers the caller's whole submission of recorded lists. `list_local`
and `list_worker` cover claimed streams, including partial work on a yielded stream.
`list_wait` covers a condition-variable wait, including mutex reacquisition.
Match the opaque list label only during an overlap. A matched worker need not be
the only worker that contributed. List, texture and recycling detail spans shorter
than 100 µs are omitted. `storage_done` counts successful destination bytes at
completion, including cache hits. Keep worker durations separate from caller time.

For a closer look at long waits, use `"JAXE_PRODUCER_TRACE": "3"`. This keeps
the timeline and completed storage bytes but omits separate read, decode and
storage-request callbacks. It times each operation, so use it only for attribution.

- `list_chunk` measures replay of one chunk and `value` counts calls. Nested
  `list_packet` and `list_callback` distinguish native packets and ordinary
  callbacks on the same thread. Short spans below 100 µs are omitted.
  `list_paused` replaces `list_worker` when a worker yields to demand between chunks.
- `list_queued` measures time from job insertion until a worker takes the job.
  It is emitted only with a measured `list_worker` or `list_paused` span on
  that thread, with the same label. Drained jobs and claims under 100 µs are
  omitted. Sort by timestamps, since the queue row is written at claim completion.
  `worker_park` runs from the first sleep
  until selection, including lock reacquisition. Its value counts nanoseconds
  in waits that **began** with queued but ineligible jobs. Both start at 500 µs.
- After publication, `texture_release` covers scope exit, then `texture_clear`
  covers scratch cleanup. `texture_linger`, `texture_collect`, `texture_retire`
  and `texture_mirror` report unbind, upload, buffer and descriptor counts.
  For these six stages and `list_chunk`, `cycles` is a thread cycle delta.
  Zero means no measured cycles. Do not convert counts to elapsed time.
  A long span with few cycles warrants a separate check for blocking or preemption.

## Read results

The offline inspection checks completion, cap, worker count, renderer errors and measured native-frame documents. Keep the report, JSON, CSV, launch manifest and logs together. Check settings, route identity, coverage, cold-cache warnings and visual quality before comparing matched passes. Verify two unchanged arms on the target setup before relying on a new integration. A successful inspection alone establishes neither performance nor visual parity. A custom run does not qualify as a sealed leaderboard result.

[VIrage's measured engine frames](https://github.com/VIrage-bench/VIrage/blob/v1.1.2/docs/results.md) exclude generated frames. For every pass keep FPS, p95, p99, p99.9, maximum, 50 and 100 ms hitch counts, streaming pauses and VRAM. Keep native frame data separate from presentation intervals and camera gaps. Never pool short and full tracks. For a strict presentation target use independent Jaxe presentation evidence aligned to the measured window. The built-in drive checker expects a different format. Keep the usual matched repetitions and regression limits for performance claims.
