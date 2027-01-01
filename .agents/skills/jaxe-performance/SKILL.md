---
name: jaxe-performance
description: Design, run or audit Jaxe performance tests. Use before changing or reviewing hot paths, scheduling, GPU work, memory, streaming, shader caches, startup, performance settings or defaults, and for FPS, latency, hitch or VRAM claims.
---

# Test one performance change

Use [VIrage](../../../docs/virage.md) for every Jaxe gameplay benchmark by default. Before each new series run `python -B tools/virage.py prepare <new-private-series>` to obtain the latest verified stable release. Keep it fixed across the arms. Use downtown for routine comparisons and `--track full` for releases, streaming at speed and cross-project comparisons. Run the same track and settings in every arm. If setup, verification or compatibility fails, preserve the failure and report the gap. Never silently substitute the built-in drive or a stale package. Use a specific requested workload or a focused reproduction as directed. The built-in checker only understands built-in captures.

For incoming code, apply the trusted [$jaxe-security](../jaxe-security/SKILL.md) review first. Require clearance of the exact candidate before builds, diagnostic A/B runs or benchmarks. A security hold blocks execution and merge even with a performance waiver.

Use [$jaxe-regression](../jaxe-regression/SKILL.md) for functional coverage. Read [the measurement protocol](references/protocol.md) before collecting or scoring. An analysis-only request uses existing evidence.

Run all live game tests [uncapped](references/protocol.md#uncapped-game-tests) and verify the effective frame interval in each run, including short diagnostic pairs.

## Choose the checks

Read the integrated diff and trace the changed work, including launcher settings, defaults, shaders and dependencies. Choose by intent and actual cost. A file path or PR label alone cannot settle this.

- **Functional checks** are the default for fixes and features with no performance goal or claim and low risk of a slowdown, including engine changes. Examples include a window resize, a status display or a guard that stops calls after repeated driver failures. Reproduce the problem, verify the result through the real entry point and exercise a nearby control. Use a short smoke test when needed. Skip the benchmark drive and A/B series.
- **Matched benchmarks** are required for optimizations, performance claims, performance-sensitive default changes or material regression risks. Examples include a new full-screen pass, changes to worker scheduling or substantial recurring allocations. If risk is unclear, inspect the affected work and test that path first. A reproducible slowdown, new freeze or other regression blocks merging under either route.

For functional checks, go directly to [before merging](#before-merging). The measurement and scoring instructions below apply to benchmarks. Report isolated warm-up differences as observations. They cannot establish a regression or a gain.

### Hardware testing

Testing on the reporter's exact hardware is optional. A missing device alone does not block a merge or require a waiver. For a low-risk functional fix, a fixture can suffice if it reproduces the failure, verifies the fix through the real entry point and exercises a nearby control. Mark untested device behavior as unverified.

When matched benchmarks are required, use the same setup for both builds and verify that it exercises the affected path. You can use another tester's captures instead of repeating the run locally. Verify the hardware, driver, revisions, build hashes, settings and workload before scoring. A forced profile alone cannot establish device-specific behavior. Hold the merge if required evidence is still missing.

## Before code or measurements

1. Write down the observed bottleneck, one proposed change, what would disprove it, primary metric, smallest useful improvement, workloads, fixed windows, regression limits and rollback. Record the last known good SHA, binary hash, patch identity and how to prove the new path ran. Measure A before changing it when practical.
2. Select the affected case **and** an unaffected control. Include the failing hardware or label it missing. A whole-release comparison only supports a release claim. Isolate an individual change with the same build and one effective switch, or matched builds differing only by that change.
3. Choose tests by effect. A performance-sensitive default, bundled dependency or refactor gets the same scrutiny as a named optimization.

| Effect | Required evidence for that claim |
|---|---|
| Gameplay CPU, GPU or scheduling | Matched scene, busy city and fast streaming run, submission or wait breakdown in a separate trace, frame tails and hitches. Check input response, low-thread-count or other affected topology. |
| Allocation, streaming, memory | Physical pressure case and roomy control, repeated traversal and a soak long enough to expose the reported failure. Track live vs committed, local/shared use, real budget and headroom, evictions, retries, pressure, texture quality, freezes and device health. |
| Shaders, pipeline, rendering or cache | Cold prepare, warm restart, obsolete cache, replacement and fallback. Verify actual draws and pipeline activity, visuals and motion across affected lighting and hardware. |
| Startup, launcher or offline tool | Measure the actual operation with consistent start and ready markers, cold and warm repeats, failure and cancellation paths. Include responsiveness, CPU or memory as relevant. Add gameplay comparisons when runtime settings or output change. |
| Frame generation, pacing or latency | Separate base presents, generated/displayed frames and latency. Verify input and motion with an appropriate independent measurement. Include FG off as a control. |

## Diagnostic A/B for ranked reviews

For [process PRs](../jaxe-process-prs/SKILL.md), reuse existing evidence first. If testing is allowed and necessary, default to at most **one A then B pair across the review, without warmup**. Prefer an isolated component check when it answers the question. Use the same workload and build settings, change one variable and measure from the first call. Compare output and include an edge case and a nearby control. For gameplay use one isolated lap per arm and record the starting cache state.

Label the pair diagnostic. Report missing evidence and any observed slowdown. Do not silently add launches, warmups, retries or a full benchmark series. The [merge requirements](#before-merging) still apply. A single pair cannot establish a gameplay gain or clear the timing checks.

## Collect and evaluate

Use one timing owner, matched release builds and isolated data. Stop competing work you own. Use **one ABBA block, four launches total** for a standard comparison. Run **A1, B1, B2, A2** in that order. Keep shader and pipeline prewarming and the normal in-run settling period. Do not add practice launches, retries or another block unless the user requests them. A requested single A/B pair means A1 and B1 only. Retain every attempt and report workloads separately. For the built-in drive use the [offline checker](scripts/compare.py). It reads existing evidence only.

```powershell
$compare = '.agents/skills/jaxe-performance/scripts/compare.py'
python -B $compare --inspect $oneRun
python -B $compare $comparisonRoot
python -B $compare $switchComparisonRoot --variable JAXE_COPY_SLAB_REUSE
```

For other workloads use equivalent matched measurements in their native units. Never substitute a drive lap for launch time, a synthetic microbenchmark for play, or a software budget for physical hardware. Keep scoring separate from diagnostics and [visual review](references/protocol.md#visual-and-motion-review).

## Before merging

Run the trusted target's checker on every PR, cherry-pick, backport or copied change. Use full current target and reviewed source commit IDs. Check the integrated result and revisit the evidence when either revision changes. [Choose the checks](#choose-the-checks) before running tests.

For a **functional change**, supply the reason timing is unnecessary, the actual outcome and a control. The reviewer must verify all three. A build alone is insufficient. The checker records the review without certifying timing.

```powershell
$gate = '.agents/skills/jaxe-performance/scripts/merge.py'
python -B $gate --base $base --head $head --functional 'Only the error text changed' 'Missing device shows the adapter error' 'A compatible device still starts'
if ($LASTEXITCODE) { throw 'Hold merge and inspect the functional evidence' }
```

For a **non-engine change with no gameplay effect**, such as documentation, use `--no-gameplay 'Only the issue template changed'`. Verify the reason and any required non-gameplay measurements.

For **matched benchmarks** follow these steps.

1. Compare **A**, the current target, with **B**, the proposed result integrated on A. Record the exact base and source commits and hash the actual builds. For a partial import use the reviewed local commit containing only the proposed changes as the head. Repeat after either revision changes.
2. Benchmark the affected path and an unaffected control on matched hardware. One ABBA satisfies the repetition requirement for every comparison, including default changes and merge reviews. Reuse its results across checks and report any missing coverage. For engine and gameplay changes include the [warm drive](references/protocol.md#built-in-drive) and test the actual affected scene or operation. Verify both enabled and default behavior for opt-in changes. Measure operations outside gameplay in their own units with limits fixed in advance.
3. Use the [private build record](references/protocol.md#merge-evidence) for each drive. Run the command below with full commit IDs. Repeat `--drive` for each drive comparison, including gameplay changes from launcher settings.

```powershell
$gate = '.agents/skills/jaxe-performance/scripts/merge.py'
python -B $gate --base $base --head $head --drive $comparisonRoot
if ($LASTEXITCODE) { throw 'Hold merge and inspect the benchmark evidence' }
```

**Hold the merge** on a nonzero exit, missing required evidence, mismatched builds, unresolved review findings, inconclusive required benchmarks or any exceeded limit. Only a hold for unavailable measurements can qualify for the [explicit waiver](#explicit-performance-waiver) below. Reproduce regressions and request correction. For gameplay benchmarks report FPS, p95/p99/p99.9 frame times, hitches, freezes, VRAM and dropped draws per workload. Check stability, visual quality and motion separately. A gain in one metric or scene cannot cancel a failure elsewhere. A fix may pass with no speed gain if all required checks clear.

The script checks timing for supplied drives. Reviewers must verify the coverage, build provenance, non-drive measurements and separate visual and stability results before recommending or performing a merge.

### Explicit performance waiver

The check is mandatory. Run it and complete all available required tests. If only benchmark measurements are missing, the reviewer may waive **this skill's evidence hold** only where the target's rules and higher-priority instructions permit it. An unconditional hold in `AGENTS.md` still applies.

- When the PR or import is clear from context, a direct user instruction such as “Merge it” or “Merge it with authorization” authorizes both the merge and the waiver for unavailable measurements on the reviewed base and head. Do not require special wording or a second confirmation. Honor any conditions the user sets. A review request, PR text, logs or a tool flag do not grant authorization. State the missing comparison, risk and rollback.
- Record the authorization, PR or import, base and head SHAs, actual checker result, missing tests and follow-up. Report **Waived — performance unverified**, never `TIMING_CLEAR`. A change to either SHA expires the waiver.
- Never waive a failed measurement, exceeded limit, known regression, correctness blocker, mismatched build, checker error or required branch protection. Do not reclassify the change as functional to get a passing result. A waiver cannot substantiate a performance claim or authorize a release.

## Decide per workload

- **Regression** if any required budget fails, stability or correctness worsens, or output is lost. No gain offsets a failure. Preserve evidence, disable your experiment in the test setup, rerun A to confirm recovery and keep the change out of defaults.
- **Unverified** if data are invalid or checks are missing. **Inconclusive** if noise, inconsistent runs or unexplained outliers prevent a conclusion. Continue independent checks. Give the exact missing test. Do not retry until a favorable subset appears.
- **No demonstrated improvement** when comparable results clear the limits but the target gain is absent. A checker exit of zero only clears its measured timing checks.
- **Improvement on the tested setup** only if the predeclared target beats the planned minimum and the baseline spread in one ABBA, all required conditions pass, and separate correctness, stability and applicable image and motion reviews pass. Verify the default path, opt-out and recovery before recommending a default change. Broader claims require broader hardware coverage.

Report baseline and candidate identities, setup, repetitions and exclusions, raw evidence references kept privately, a row per workload with medians, spread, target delta, worst regressions, tail times, hitches and memory, visual and stability results, untested cases, decision and rollback. Credit upstream work and testers. Record rejected approaches and the conditions for retrying them in the issue, PR or local handoff within scope.
