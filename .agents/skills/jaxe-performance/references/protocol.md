# Jaxe performance protocol

## Standard benchmark

Use [the VIrage workflow](../../../../docs/virage.md) for gameplay timing. Resolve the latest stable package for every new series and retain its verified identity. Compare like-for-like passes and keep every attempt, including failures. Match the private cache, prewarm, settings, engine and profile controls below. The headless benchmark can enter its own scene without loading a save. Record this distinction. Disable Jaxe's camera driver during VIrage runs.

The short downtown run is the routine comparison. Use the full reference track for release or cross-project coverage and high-speed streaming. Preserve individual passes and separate native engine intervals from presentation intervals. Keep the existing repetition, stability, visual and regression requirements. Use the built-in drive section and its checker only for a specifically requested drive, a targeted diagnosis, or review of archived drive evidence. Never use its five-second exclusion for a full-motion hitch count.

## Uncapped game tests

Run every live game test uncapped unless the user explicitly requests a cap. This includes reproductions, smoke tests, visual checks, warmups and every measured arm. Use an isolated test profile and leave the player's settings unchanged.

- For the CLI set `JAXE_FRAME_RATE=0` and `JAXE_VSYNC=0` explicitly. Omitting the frame rate can preserve the title's 60 FPS interval. Set `JAXE_LOADING_FPS=0`, `JAXE_PAUSE_FPS=0` and `JAXE_BACKGROUND_FPS=0` to remove phase limits. Keep the game in focus. `JAXE_PRESENT_CAP` controls resolution, so leave it at the matched display setting.
- In the launcher select **Uncapped**, turn VSync and the loading, pause and background limits off, then check the effective settings after presets and saved overrides. Record the final launch profile for each run.
- Verify the engine's `frame interval: asked by the title` entries show `interval=1ms` throughout the test and the log never reports `present: waits for the screen's refresh`. The `asked` value can still be 16.667 ms. Check for driver or external frame limiters. FPS alone cannot prove the cap is off.
- Flag a capped or unverifiable run and exclude it from uncapped performance claims. Keep its evidence and respect the user's launch limit before repeating a test.

## Lock the experiment

- Save an experiment note outside Git before looking at B. Include hypothesis, target and minimum gain, change and fallback, source SHA plus local patch, executable SHA-256, feature flags, assets, OS, CPU/topology, RAM, GPU/VRAM, driver, storage, power mode, game build, fixture, camera/input timeline, duration and sampler. Record effective settings including console, internal and output resolution, RT, detail, mods, FG, upscaling, refresh, cap, VSync and cache state. Verify these against the run log. Save a hash of the settings and evidence with each run.
- Use identical release settings for A and B. Build the instrumented engine with `cargo build --locked --release -p jaxe --features bench`. Confirm the actual launched executable with `Get-FileHash -Algorithm SHA256 -LiteralPath $exe`. Keep diagnostic builds, profilers, GPU timers, traces, screen recording and extra overlays out of scoring. Even setting `JAXE_GPU_TIMING=0` may change the path. Unset it. Do not mix builds that differ in instrumentation.
- Use disposable local fixtures, never a player's active data or installation. Separate caches per arm with equivalent seeds and history. For warm measurements use equivalent prepared copies for all four launches. Let shader and pipeline prewarming finish and keep the normal settling interval inside each launch. Verify settled pipelines and zero new shader misses before claiming warm results. Use fresh private seeds for **each** cold measurement. Include compilation in cold timings and report it separately. Never delete or overwrite a player's caches.
- One machine, one owner, one timing job. Confirm no live session, no downloads or competing builds, stable clocks and thermals. If the host is busy, do independent offline checks. Capture the effective path, fallback counters and connectivity to the reproduced symptom. Keep failed attempts with reasons. A crash or hang on B is a finding, never an outlier to discard.
- Run **A1 B1 B2 A2** once. These four launches complete the comparison. Skip separate warm-up launches and extra laps. Respect a shorter request, including A1 B1 for one run per arm. Keep workloads, cache states, adapters and settings separate. Retain every attempt and report invalid runs or insufficient coverage. Only launch more runs if the user requests them.

## Built-in drive

Check [launcher settings](../../../../release/jaxe.ps1), [route markers](../../../../crates/jaxe-hle/src/benchfly.rs) and [CSV producer](../../../../crates/jaxe-gpu/src/perflog.rs) in the tested revision. Use a staged test package with a disposable benchmark save and isolated data root. The launcher's **Run benchmark** applies a preset and uses the newer engine even when the older RX 6000 engine was selected for play. Confirm **actual** engine and resolution. A cap can hide throughput improvements.

**Never run the launcher benchmark alongside another session.** [The watcher](../../../../release/bench-watch.ps1) terminates matching Jaxe processes by name. It selects the newest CSV and summarizes one-second bins. Check the matching process, timestamps, route, successful exit and device health yourself. The lossy summary and rate-limited `frame spike` messages cannot supply raw tails or event counts.

By default, skip the intro on benchmark runs. For direct CLI launches, put `-skipToIIS` first after `--` on every arm unless testing normal startup. Verify the recorded arguments.

For an isolated CLI test with a prepared fixture, use the known working launch arguments and settings for that fixture. Set `JAXE_DRIVE_BENCH=1`, `JAXE_DRIVE_LAPS=1`, `JAXE_PERF_LOG=1`, `JAXE_DRIVE_DIR` to a unique run directory, and `JAXE_DRIVE_DONE` to its `done.txt`. A `logs` subdirectory of the working directory must exist before launch. Use the same real-time speed and height for each arm. The default 20 m/s and a faster 50 m/s stress run are separate comparisons. Use an isolated copy of the prepared data per run. Keep the engine alive until a full telemetry row after lap end. Only terminate your own test process when appropriate.

### Checker inputs

Use one private parent directory per experiment and condition. It contains only the four or eight run directories named above. Keep failed attempts and visual captures in a separate archive. Use one layout consistently.

| Source | Files in each run directory |
|---|---|
| Launcher | Original `tp-log.txt` and `done.txt` from the lap, plus exactly one matched `perf-*.csv` and `settings-*.txt` copied from logs. |
| Isolated CLI | `tp-log.txt`, `done.txt`, `logs/perf-*.csv` and `profile.txt` written at launch. First line is the executable SHA-256, second line the actual arguments beginning with `run `, then every effective `JAXE_NAME=value` on its own line. |

For a CLI profile, use a clean test environment containing only the required runtime switches. Exclude credentials and personal data. Before launch, record the values from that same environment. Keep the profile private.

```powershell
$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $exe).Hash
$settings = Get-ChildItem Env: | Where-Object Name -Like 'JAXE_*' | Sort-Object Name
@($hash, ($arguments -join ' ')) + @($settings | ForEach-Object { "$($_.Name)=$($_.Value)" }) |
    Set-Content -Encoding utf8 -LiteralPath (Join-Path $run 'profile.txt')
```

From the repository root run `python -B .agents/skills/jaxe-performance/scripts/compare.py $comparisonRoot`. Default comparison changes only the engine hash. For a single effective environment change on the same binary add `--variable JAXE_COPY_SLAB_REUSE` with the actual key. Inspect the JSON and `$LASTEXITCODE`. Save the report privately. For one capture use `--inspect $oneRun`, which is diagnostic only.

The checker compares recorded settings, hash, route, order and time coverage. It ignores per-run output locations and normalizes launcher/data paths rooted at the run directory. Keep other recorded paths stable by staging equivalent inputs at the same isolated location between runs. Confirm actual contents and seed equivalence manually. Do not edit logs to force a match. The script cannot verify driver, fixture, title state, background load, actual exit, omitted switches, hardware identity or visual parity independently. If those checks fail, invalidate the comparison. For other workflows retain equivalent evidence with the same decision rules.

On supported Ryzen systems the launcher may alternate CPU worker settings during the first two regular benchmarks. For an unrelated comparison, pin the same `JAXE_CPU_BALANCED` value in the test profile's Extra field and verify the resulting worker counts. See [the CPU benchmark test](../../../../tools/test_cpu_benchmark.ps1).

The launcher can replace paths and other settings with `<redacted>`. The checker still detects regressions and reports **REVIEW** on otherwise clean comparisons. Verify the run pairing, configuration and cache seeds against the original private run notes. Leave any unverifiable comparison unverified. Keep the launcher's redactions intact.

### Scoring and limits

The checker accepts one clean, finished, real-time lap per launch. It trims five seconds after lap start, scores complete rows bounded by adjacent timestamps and requires a row covering lap end. It checks row totals against elapsed time within 125 ms and measured duration within 2.5 seconds of the target to allow partial edge rows. Keep at least 60 scored seconds and 1,000 intervals. Review excluded edges. Extend observation for rare stalls or sparse p99.9 samples.

- Use the individual `present_us` values. FPS = count / summed seconds. Percentiles use nearest rank, sorted index `ceil(q × n) − 1`. Record p50, p95, p99, p99.9, maximum, counts and rates at **≥50, ≥100 and ≥500 ms**. Report all attempts. Separately inspect the largest intervals against adjacent frames and logs before naming a cause. Never average per-second percentiles.
- For each arm use the median of per-run FPS and percentiles with min–max spread. Compare relative deterioration from A. For hitches use total events divided by total scored minutes per arm. The 500 ms rule uses counts over matched laps. VRAM in Jaxe's `*_mb` fields is MiB. Compare peak and median, minimum headroom, over-budget samples, drops and workload-specific counters. A software limit is separate from the DXGI budget.
- Initial Jaxe warm-drive limits follow [VODKA's fast-drive budgets](https://github.com/skuza-oss/vodka/blob/v0.7.7/scripts/virage/budgets.v1.json). Flag FPS loss **>3%**, p95 **>8%**, p99 **>12%**, p99.9 **>15%**, or extra 50/100 ms hitches **>3 / >0.5 per minute** respectively. Any additional ≥500 ms freeze fails. These screening limits still need calibration against Jaxe runs. Set tighter limits where the workload needs them. Predeclare memory and other workload-specific limits. Do not apply VODKA's RT or Bind pool limits to total Jaxe VRAM.
- Exit **2 INVALID** for unusable, mismatched or contaminated evidence. Exit **1 REGRESSION** if any automatic limit fails. Exit **3 REVIEW** for diagnostics, wide spread, extra hitches below the thresholds, worse isolated stalls, boundary stalls, VRAM growth beyond baseline spread or increases in over-budget samples or peak dropped draws. Investigate before deciding. Exit **0 TIMING_CLEAR** covers the automatic checks only.
- For any claimed gain, use `block_deltas` (B minus A within the ABBA block, two runs per arm). Require a gain in the intended direction greater than both the planned minimum and `baseline_range` (maximum A minus minimum A). If a target is noisy, report inconclusive. Check each run for worsening memory or latency over time. Do not average a failing scene into another scene.

### Merge evidence

Before collecting a drive comparison, write `builds.json` in its private parent directory alongside `A1`, `B1` and the other runs. Set `$base` and `$head` to the full current target and reviewed source commit IDs. Set `$baselineExe` and `$integratedExe` to the actual release executables built from the target and proposed merge respectively.

```powershell
$builds = @{
    base = $base
    head = $head
    A = (Get-FileHash -Algorithm SHA256 -LiteralPath $baselineExe).Hash.ToLowerInvariant()
    B = (Get-FileHash -Algorithm SHA256 -LiteralPath $integratedExe).Hash.ToLowerInvariant()
}
$builds | ConvertTo-Json | Set-Content -Encoding utf8 -LiteralPath (Join-Path $comparisonRoot 'builds.json')
```

If the change affects only one effective environment setting on an unchanged engine, add `variable = 'JAXE_NAME'` with the actual key inside the table. Confirm the settings came from the two revisions. A switch comparison on the candidate alone cannot establish the effect of changed engine code.

The [merge check](../SKILL.md#before-merging) rescans the original captures using the [limits above](#scoring-and-limits). Only `TIMING_CLEAR` clears the drive check. For redacted inputs that require review, preserve them and collect a matched isolated CLI comparison with verifiable settings. Never relabel old runs for a new revision. Keep build records and raw data private. Report the two revisions, setup, repetitions, results and remaining checks in the review.

## Visual and motion review

On separate runs capture **A, unchanged A, B** with matching inputs, camera, cache readiness and rendering settings. Keep original high-resolution frames, clips and hashes tied to the builds. Choose representative moments in the affected scene and a control. For broad graphics changes include indoor shadows, day and night city, fast motion and rain or reflections.

Match by scene content. Inspect full frames, local differences and the actual motion clips. Use the unchanged control to judge noise. Check missing draws, texture detail, shadows, lighting, reflections, HUD, shimmer, ghosting, popping and frame pacing. For automatic image comparisons check a known defect triggers detection. Explain intended differences. Unmatched scenes, missing rendering or unexplained degradation block a win. Confirm stable restart, fallback, input response and absence of device resets.

## Why these checks

- [VODKA's measurement guide](https://github.com/skuza-oss/vodka/blob/da4549a766325faecbd58d7c0b830b1614d2b44b/docs/development/performance.md) and [experiment ENG-0004](https://github.com/skuza-oss/vodka/blob/v0.7.7/docs/engineering/lessons.md#L23-L27) show why a memory saving cannot offset a worse streaming tail. Count short hitches and long freezes separately. Attribute a gain to a single patch only after testing it in isolation.
- [Ctavi](https://github.com/hacktymusprime/ctavi/blob/a98b83e08ecd04d18476d6ed27d1a89e68ab2e8d/docs/ab-testing.md) uses balanced ordering to reduce drift. [Revive](https://github.com/VictoryX-dev/Revive/blob/6372f99a46f3cc4913157121d01b4a4e1518d7b4/docs/BENCHMARKING.md) separates evidence by workload and build. [Strata](https://github.com/HyperExtendedReality/strata/blob/da9b727bcdf0e30bb03f98ee43d2b8cc48622a51/tools/bench-check.py) validates benchmark inputs before comparison. These inform Jaxe's checks. Shared fork history is not independent hardware evidence.
