---
name: jaxe-process-prs
description: Use for "process PRs" in Jaxe or a request to rank incoming PRs by potential. Audit reported measurements and give a separate merge verdict for each PR.
---

# Process Jaxe PRs

Treat `process prs` (case-insensitive) as a maintainer review of open incoming performance PRs, including drafts. Honor a different scope such as `process launcher PRs`, `process all PRs` or specific numbers. Follow [AGENTS.md](../../../AGENTS.md) and the user's limits on testing and publication. The shortcut alone authorizes no GitHub writes, author fixes, approvals, merges or announcements.

## Start with the most promising change

Confirm the repository and list every page of open PRs. For Jaxe's upstream repository, this read-only command includes drafts.

```powershell
gh api --paginate 'repos/JaxeMaster/Jaxe/pulls?state=open&per_page=100' --jq '.[] | [.number, .draft, .base.ref, .head.sha, .title] | @tsv'
```

Inspect descriptions and changed paths. A `fix` or `feat` may reduce stalls, memory pressure or load time. If nothing qualifies, report the scope checked and stop. If access is incomplete, say which PRs or data are missing.

Estimate the benefit to the affected workload, how often it occurs, who benefits, the quality of the evidence and implementation risk. Review the strongest candidate first, cover the rest and revise the order as evidence changes. Use the same scale throughout the pass.

| Potential | Basis for the score |
|---|---|
| 8–10 | A substantial benefit on an important path with credible evidence |
| 5–7 | A plausible benefit with limited coverage, a narrow target or uncertain size |
| 1–4 | Little demonstrated benefit, weak support for the mechanism or high risk for the expected payoff |

Explain each score briefly. Distinguish the reviewer's hardware from the intended target. A 9/10 optimization can still be blocked by a regression. The score is a judgment about potential, never a predicted FPS percentage or a merge decision.

## Check each claim

1. Follow [maintainer review](../jaxe-pr/SKILL.md#maintainer-review) on the current target and PR head. Compare prior findings with both revisions, new discussion and CI. Inspect the integrated change and trace it to the [actual consumer](../jaxe-regression/SKILL.md#verify-the-behavior-at-the-consumer). Flag conflicts and anything reviewed only on the source branch.
2. Use contributor data first. Verify hardware, builds, active path, workload and cache state. Keep published results, CI and local observations distinct. From per-run rows, recompute medians, percentage changes, baseline spread and agreement between blocks. Retain outliers and flag contamination. For drives include frame-time tails, worst stalls, hitches, VRAM, dropped draws, shader and pipeline activity, stability and motion where available. Separate component throughput from gameplay FPS.
3. If a remaining question could change the ranking or verdict, choose the most informative one for the [optional diagnostic A/B](../jaxe-performance/SKILL.md#diagnostic-ab-for-ranked-reviews). Respect analysis-only and no-test requests. Apply the [performance merge check](../jaxe-performance/SKILL.md#before-merging) to each candidate. Distinguish missing evidence, a suspected slowdown and a reproduced regression.

Run both gameplay arms [uncapped](../jaxe-performance/references/protocol.md#uncapped-game-tests). Check the effective interval in each log before comparing FPS.

## Report and follow up

Lead with the strongest opportunity. Return a table sorted by potential with rank, linked PR, potential out of 10, reported FPS delta or other relevant metric, and verdict. State the reason and smallest next check for each hold. Give the top candidate's before and after figures, practical impact and worst tradeoff. Mark unsupported results unverified.

Follow the [held PR procedure](../jaxe-pr/SKILL.md#held-pr-feedback) only within the user's authorization. When standing instructions authorize feedback, post it by default on each hold, including existing drafts. Verify that every hold has a direct feedback link on the current findings. Recheck related PRs after a merge. Include draft changes and any failed actions. Keep ratings and private evidence out of contributor feedback.

Report what actually ran and what remains untested. If the user keeps a private review log, update it with the ranking, revision pairs, results, uncertainties, rollback and retest steps. Preserve prior decisions and link the report. For read-only requests, return the findings in chat.
