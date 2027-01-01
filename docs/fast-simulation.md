# Fast simulation

**Work batches is the single-player default.** Choose **Detail → Textures and world → Fast simulation** and restart the game. Saved choices, including **Off**, still apply. Compare **Background updates** on its own before trying **Combined**. A gain in gameplay has yet to be verified.

| Launcher choice | `JAXE_FAST_SIM` | What changes |
|---|---|---|
| Off | `0` | Original scheduling. |
| Work batches | Unset or `jobs` | Each worker can claim two to eight updates from a busy queue and invoke their original callbacks directly. The original worker handles the short tail and any remaining entries it needs to process. |
| Background updates | `background` | Distant, off-screen entries on the checked list may move to the next slower update interval. Other lists stay unchanged. Vehicle scheduling on this path is unverified. |
| Combined | `1` | Both changes. |

The background option leaves population counts, global time, player input and audio scheduling alone. It considers people at least 48 m away and vehicles at least 80 m away. It checks visibility, player targets, pedestrian groups and combat at each assignment. It requests at most four frames between updates, with a projected limit of about 67 ms at the current frame rate. The game's own scheduler makes the final decision. Existing slower intervals can still occur.

The scheduler can flag pedestrians outside the picture. For the combinations seen on the street route, Jaxe checks two consecutive camera views from the upscaler. A flagged pedestrian must be beyond the padded picture in both views. The cameras must be stable, within 12 m of the player and at most 80 ms old. A missing view, rapid turn, zoom or camera cut leaves those flagged entries alone. Without usable camera samples only entries with clear flags can qualify. Unrecognized flag combinations and flagged vehicles keep their native schedule. The simulation thread never waits for a camera sample.

Some pedestrians lack the optional record used by the player. These pedestrians require both camera checks even with clear flags. Jaxe checks for explicit empty slots in the component table and honors the native state exclusion when active. If either additional component is present, Jaxe leaves the interval unchanged to avoid taking locks during scheduling. Missing context or an unexpected table layout also keeps the original interval.

The launcher excludes multiplayer, the older engine and the standard benchmark. The engine also checks for co-op, including standby. Advanced switches override the launcher selection before the launcher applies its exclusions. To restore normal behavior, select **Off**, remove any `JAXE_FAST_SIM` override and restart. Try this if people or cars move unevenly or interactions are delayed. A code mismatch leaves the requested group off. A failed write stops startup.

Work batches keep the existing world clock, job order within a batch and frame barriers. A worker checks the table and callback before direct dispatch. If a check fails, the original code resumes at the first unprocessed entry. Background updates skip the player lookup when all entries are protected or have no eligible slower interval.

## Diagnose CPU cost

For a separate diagnostic run, use a build with the `bench` feature, select a simulation mode and set `JAXE_FAST_SIM_TRACE=1`. Standard builds omit the sampler. Exclude diagnostic runs from performance comparisons.

The worker trace samples about one in 64 private batches. It gives cumulative pairs of call count and thread cycles by entity kind, plus an empty measurement for clock overhead. Counts exclude the shared tail and native fallback work. A callback can include rendering work. Its cycles cannot be attributed entirely to simulation. The assignment trace samples about one pass in 16 and separates the additional checks from native scheduling. Counters are approximate during concurrent updates. Avoid converting cycle counts to elapsed time. Remove the trace override before timing a run.

The same diagnostic switch logs `background schedule` totals per assignment thread. `distant` groups candidates by flag byte. `protected` counts exclusions for missing data, groups, active deadlines and combat in that order. `requested` counts score changes. After the native sort, `accepted` counts matching target intervals and `applied` counts those whose effective interval also matches. `periods` is indexed by the applied frame interval. `missing` counts unavailable readbacks. These are repeated assignments, not counts of distinct people or executed callbacks.

## Verify the experiment

- Check the log for `fast simulation: installed` and the selected mode. `first work batch dispatched` confirms a whole batch used direct callbacks. `native batch suffix` indicates fallback. `first background priorities adjusted` confirms a score change. These messages alone cannot establish a speedup.
- Compare the same crowded intersection at street level with the same save, time, traffic settings and prepared caches. Disable frame generation and frame caps. Include a lower GPU load and normal graphics settings. Track frame times and hitches on a fast drive as well. A detached camera changes distances to the player.
- Watch for delayed reactions when turning quickly, aiming, approaching a group or hitting a vehicle. Check sound onset, a long pause, reloading and returning to normal settings. A problem in any of these checks rules out enabling the experiment by default.

The design draws on [PengVIn's simulation work](https://git.gtahub.st/joshdude/PengVIn/src/commit/868b0c824a88fde6517187d9b02a0397a2e3ffbc/apps/pengvin/src/title/native_jobs) and the [Darner Native experiment](https://git.gtahub.st/TrustNo1/Darner/pulls/1246). Jaxe uses its own implementation and keeps the original worker callbacks and update intervals.
