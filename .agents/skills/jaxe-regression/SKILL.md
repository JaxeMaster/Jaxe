---
name: jaxe-regression
description: Plan and run Jaxe regression tests for changes to Rust, graphics, the launcher, configuration, localization or tooling. Reproduce a bug, verify a fix, narrow a regression or assess test coverage.
---

# Verify a Jaxe change

## Before editing

1. Read [AGENTS.md](../../../AGENTS.md). Record the baseline SHA, local changes, target build, trigger, expected result and closest unaffected case. Identify how to tell the changed path actually ran. Check related issues, tests and earlier attempts. For a suspected regression establish a last-good / first-bad boundary with the **same** fixture. If bisecting, use a separate clean checkout, skip untestable revisions and confirm the boundary on both sides.
2. Trace the relevant paths from launcher, config or CLI through the runtime and back to the visible result. If timing, memory, hot paths, graphics, cache behavior or defaults could change, use [$jaxe-performance](../jaxe-performance/SKILL.md) now to define the comparison.
3. Reproduce first. Add a focused test that fails for the intended reason on the baseline, passes after the fix and protects the negative case. Run the new test against both versions, applying only the test to the old code if necessary. If a live reproduction is unsafe or unavailable, use a disposable fixture, label its limits and retain exact manual steps. Do not equate an unrelated build failure with a reproduced bug.

## Verify the behavior at the consumer

Start at the entry point the reporter used. Identify what would still pass if the last connection to the consumer were missing. Add a check that would fail in that situation. Keep the same inputs on base and head and change only the variable under test.

- **Settings and launcher** — Exercise the real selection, save, reload and launch functions. Inspect the emitted file and environment, then the effective value and route chosen by the engine. For changed choices, cover every added value, fresh and upgraded profiles, stale overrides, Auto, reset and the reverse path from F10 where applicable. Switch back to a known working choice.
- **Hooks and rendering** — Find the installer and its actual caller. Confirm the callback runs at the required time, changes the output and preserves the disabled or unsupported path. Distinguish startup from per-frame work. If gameplay is unavailable, exercise the real boundary with a fixture and identify exactly what remains unobserved.
- **Other changes** — Test the public operation and its effect, including a failure or fallback. For tooling, try a plausible bad input and a valid control. For documentation, check the instructions against the actual commands and defaults.

Stub only dependencies outside the behavior being tested. A test that bypasses the changed mapping, calls an otherwise unreachable handler directly or checks only a getter can pass with the feature disconnected.

## Select and run checks

Use [uncapped game settings](../jaxe-performance/references/protocol.md#uncapped-game-tests) for every live reproduction, smoke test and control.

From the repository root, use the read-only planner. No arguments covers local staged, unstaged and untracked changes. Use `--base origin/main` for the whole branch after verifying that ref, or pass explicit paths to isolate one task.

```powershell
python -B .agents/skills/jaxe-regression/scripts/plan.py crates/jaxe-gpu/src/heaps.rs release/jaxe.ps1
```

The plan suggests suites. Inspect nearby tests and actually run the relevant ones. For one Rust case discover its full name with `cargo test --locked -p jaxe-gpu --lib -- --list`, then use `cargo test --locked -p jaxe-gpu --lib -- $fullName --exact` with that name. Require a named pass, exactly one for an exact filter. Report ignored or unavailable device tests. Run the affected library suite and consumers as needed. Verify the app builds with `cargo build --locked --release -p jaxe` for engine changes. Use the pinned toolchain and separate build targets for independent checkouts.

| Surface | Closest checks and controls |
|---|---|
| GPU memory, queues or threading | Allocation failure, in-flight reuse, zeroing, alignment, cancellation and shutdown. Use deterministic synchronization and verify on the affected device. |
| Translation, pipeline or shader replacement | Run shader and GPU suites. Compare cold creation, warm restart, old cache and fallback. Inspect `.gitattributes`, `key_sources.rs` and `shader_cache.rs` before editing keys. Keep frozen sources intact. Verify translated output and driver acceptance separately from the rendered picture. |
| Launcher profile, workers or streaming | `test_rx6000_auto.ps1`, `test_shader_workers.ps1`, `test_stream_policy.ps1`, `test_auto_tune.ps1`, `test_rebar_launcher.ps1`. Check Auto, explicit override, unsupported hardware and restart. |
| Visual and rendering settings | `test_flare_launcher.ps1`, `test_lens_effects.ps1` with built engine, `test_lighting_launcher.ps1 -Package $stagedPackage`, `test-xefg.ps1`. Use `python -B tools/test_measure_optics.py` with Pillow or `python -B tools/test_inspect_lighting.py` where relevant. Check the user-visible effect and disabled path. |
| Saves, updates and reports | `test_launcher_saves.ps1`, `test_launcher_releases.ps1`, `test_crash_prompt.ps1`, `test_report_bundle.ps1`. Inject interrupted writes and failed downloads using disposable fixtures. Check recovery and redaction. |
| UI, input and translations | Check focus, event order, text fit, locale keys, prompt versus emitted action, restart and the next action. Use real UI or matched screenshots for layout claims. |
| Skills or tools | Run `python -B -m unittest discover -s .agents/tests` for agent helpers. For other tools exercise both valid and malformed input. Check documented commands and links. |

Find additional suites with `Get-ChildItem tools -Filter 'test*.ps1'`. Inspect prerequisites and run each relevant script in a fresh process, for example `powershell.exe -NoProfile -STA -File tools/test_launcher_saves.ps1`. Check the exit code and assertions before continuing. Use a disposable package for installation or save tests. Never run a blanket script glob.

## Decide and hand off

Run `git diff --check`, `git diff --cached --check` and `git status --short`. Review new files separately. Record the tested SHA and local patch identity, fixture and steps, observed before → after, negative control, commands, passed/failed/ignored counts, skipped hardware and remaining risk. Keep a reproducible test for recurrent or consequential failures.

A failed required check blocks a verified result. Classify pre-existing failures by reproducing on the baseline. For a flaky result keep all attempts and investigate the source of variability. Report **unverified** for missing evidence and name the next discriminating check. Rerun affected checks after the final edit.
