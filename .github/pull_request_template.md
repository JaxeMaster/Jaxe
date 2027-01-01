<!-- Use type(scope): action and effect for the title, e.g. fix(launcher): restore the saved frame cap -->

## Problem

<!-- What went wrong or was missing? Link the relevant issue or discussion. -->

## Change

<!-- Explain the fix, affected systems and any changes to defaults. Credit upstream work here.
     If you used someone else’s work or ideas, update THANKS.md in this PR with the original
     author or team, a source link and what Jaxe used. Keep the original notices. -->

## Verification

<!-- Review the full diff against the original report before submitting. Try a case that
     would expose a disconnected change even with passing unit tests. Fix and retest.
     Replace this comment with the real evidence, using one outcome per claim.

     Tested `<head SHA>` against `<base SHA>` with <command or reproduction steps>.
     - Outcome #N — <before and after at the point of use>
     - Control — <nearby case and observed result>

     Give each issue this PR closes its own outcome. Omit #N for other outcomes.
     Use Refs for partial work. Name any untested paths and the remaining check. -->

## Performance

<!-- Required before merging engine, rendering, CPU, GPU, memory, streaming or scheduling
     changes, including fixes. Compare the current target and integrated result. Give both
     revisions, build hashes, hardware, settings, workloads and run counts. Report FPS,
     p95/p99/p99.9 frame times, hitches, freezes, VRAM, dropped draws, stability and
     visual checks. Identify missing measurements and hold the merge until verified.
     See .agents/skills/jaxe-performance/SKILL.md#before-merging. Omit if unrelated. -->

## Risks and rollback

<!-- Who might be affected? How can they recover or revert? -->

<!-- Maintainers and review agents can find the pre-merge checklist in AGENTS.md
     under "Before merging or importing code". Recheck each claim independently
     on the target branch, including when taking only part of this PR. -->
