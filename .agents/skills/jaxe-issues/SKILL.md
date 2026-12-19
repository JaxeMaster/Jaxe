---
name: jaxe-issues
description: Investigate, deduplicate, draft, file, update or retest Jaxe GitHub issues, including bugs reported in community chats.
---

# Jaxe issues

The default tracker is `JaxeMaster/Jaxe`. Verify the target and current release. If the user names another target, check its templates. Searching, investigating and drafting stay read-only on the tracker. Follow [AGENTS.md](../../../AGENTS.md) and the user's publication scope. For reports from chat, distinguish permission to file an issue from permission to reply in the channel.

## Determine what is new

1. Preserve the source ID privately. Identify the player-visible symptom, first bad and last good builds if known, engine actually loaded, profile, toggles, mods, GPU/driver, OS and reproduction frequency. Include CPU, RAM, VRAM and storage for stalls. Separate the reporter's observation from local reproduction and suspected cause.
2. Search issues **and** PRs, open and closed, with player wording, technical terms, hardware and distinctive log text. Read matching bodies, comments, linked fixes and release notes. Check the actual branch/release containing the fix. Adapt the PowerShell searches below to the symptom and set `$number` to a matching issue.

   ```powershell
   $repo = 'JaxeMaster/Jaxe'
   gh release view -R $repo --json tagName,publishedAt,url
   gh issue list -R $repo --state all --search '"textures" in:title,body,comments' --limit 100
   gh pr list -R $repo --state all --search 'streaming in:title,body,comments' --limit 100
   gh issue view $number -R $repo --json title,body,state,comments,url
   ```

   Vary narrow queries. Check pagination if a list hits its limit. Record gaps if lookup fails.
3. Match by trigger, affected path and failure signature. A common error code or GPU alone is weak evidence. Separate short hitches, long freezes, crashes and visual loss unless evidence connects them. Use [$jaxe-regression](../jaxe-regression/SKILL.md) for reproduction and [$jaxe-performance](../jaxe-performance/SKILL.md) for measured claims. Keep unknown fields explicit. Never turn a player's FPS estimate into a benchmark.
4. Choose one action per distinct problem.

| Finding | Action within scope |
|---|---|
| Same issue and no new facts | Reuse its link. Skip a redundant comment. |
| Same issue, new hardware, reproduction, workaround or successful retest | Add the delta once with exact build and limitations. |
| Existing fix only in a PR or on main | Link it, state where it is available and check whether the original report needs tracking. |
| Same symptom on a release containing the fix | Verify build and trigger. Record the recurrence and link the old issue. Reopen only when authorized and appropriate. |
| Distinct uncovered bug or feature | Draft or file one focused issue. Mark incomplete evidence as reported. For a feature give the use case, current limitation and acceptance test. |

## Write for a maintainer

Use sentence case and describe the symptom and condition, as in **Textures load late after restarting on RX 6700 XT**. Include hardware only when it narrows the case. For uncertain cases use **Investigate …**. Avoid guesses about cause, internal IDs, user names and claims of a regression without a known comparison.

- **Observed and expected** — what happened, frequency, impact, what should happen.
- **Reproduction** — minimal numbered path, starting state and nearest working control.
- **Environment** — build/engine and relevant settings, hardware, driver and cache state.
- **Evidence** — short sanitized observations with units, verified public links and attribution, what changed since a previous report, workaround and its cost.
- **Verification** — a concrete pass condition, the negative case and the smallest missing detail.

For an update include only useful new sections. Do not copy private messages, raw artifacts, signed links or personal paths. Keep original identifiers in the private handoff. A workaround or merged PR alone cannot establish resolution.

Before a requested write, recheck the last comments and duplicates, target, identity and final text. Prefer `--body-file` with a reviewed UTF-8 draft. Read back the URL, state and body or comment ID. If the outcome is uncertain, reconcile history before retrying. Changing labels, closing, reopening and messaging people are separate actions. Report verified links, skipped duplicates and remaining uncertainties.
