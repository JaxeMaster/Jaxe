---
name: jaxe-performance
description: Design, run or audit Jaxe performance tests. Use before changing or reviewing hot paths, scheduling, GPU work, memory, streaming, shader caches, startup, performance settings or defaults, and for FPS, latency, hitch or VRAM claims.
---

# Test one performance change

Use [$jaxe-regression](../jaxe-regression/SKILL.md) for functional coverage. Read [the measurement protocol](references/protocol.md) before collecting or scoring. An analysis-only request uses existing evidence.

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

## Collect and evaluate

Use one timing owner, matched release builds and isolated data. Stop competing work you own. Run two balanced A B B A blocks per scored condition, retain every attempt and compare independently per workload. For the built-in drive use the [offline checker](scripts/compare.py). It reads existing evidence only.

```powershell
$compare = '.agents/skills/jaxe-performance/scripts/compare.py'
python -B $compare --inspect $oneRun
python -B $compare $comparisonRoot
python -B $compare $switchComparisonRoot --variable JAXE_COPY_SLAB_REUSE
```

For other workloads use equivalent matched measurements in their native units. Never substitute a drive lap for launch time, a synthetic microbenchmark for play, or a software budget for physical hardware. Keep scoring separate from diagnostics and [visual review](references/protocol.md#visual-and-motion-review).

## Decide per workload

- **Regression** if any required budget fails, stability or correctness worsens, or output is lost. No gain offsets a failure. Preserve evidence, disable your experiment in the test setup, rerun A to confirm recovery and keep the change out of defaults.
- **Unverified** if data are invalid or checks are missing. **Inconclusive** if noise, disagreement between blocks or unexplained outliers prevent a conclusion. Continue independent checks. Give the exact missing test. Do not retry until a favorable subset appears.
- **No demonstrated improvement** when comparable results clear the limits but the target gain is absent. A checker exit of zero only clears its measured timing checks.
- **Improvement on the tested setup** only if the predeclared target beats noise in both blocks, all required conditions pass, and separate correctness, stability and applicable image and motion reviews pass. Verify the default path, opt-out and recovery before recommending a default change. Broader claims require broader hardware coverage.

Report baseline and candidate identities, setup, repetitions and exclusions, raw evidence references kept privately, a row per workload with medians, spread, target delta, worst regressions, tail times, hitches and memory, visual and stability results, untested cases, decision and rollback. Credit upstream work and testers. Record rejected approaches and the conditions for retrying them in the issue, PR or local handoff within scope.
