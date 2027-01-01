# Gameplay script fixes

**Enabled automatically in single-player.** Jaxe selects 71 gameplay
corrections and 42 timing corrections. No setting is required. To override
the selection, set `JAXE_SCRIPT_FIXES` in the launcher's Extra field or
the engine environment and restart. The launcher disables these fixes for
multiplayer. Engine co-op, including standby, always disables them.
This option is independent of input playback and texture preparation.

**Use a separate copy of your save.** Changes apply in memory as each script
loads. Progress saved afterwards can persist even after you turn the feature
off. To disable the fixes, set `JAXE_SCRIPT_FIXES=0`, restart, and restore
the untouched save if needed. Removing the setting restores the automatic
single-player selection.

| Value | Behavior |
|---|---|
| Unset or `1` | Try 71 logic corrections and 42 timing corrections. All other rows stay off. |
| `0` or `off` | Leave the script loader and interpreter untouched. |
| `audit` | Check all 165 rows as scripts load. Log matches and mismatches without editing scripts or installing timing handlers. |
| `minigame_controls` | Try only vertical aiming and firing. |
| `1,-script_time` | Try the 71 logic corrections alone. |
| `1,mission_mixups` | Explicitly include the additional mission correction. |

Use comma-separated names to select individual groups. A leading `1` starts
with the default set. Prefix a name with `-` to remove it. The
`fix_` prefix from EngineHook is optional. Unknown names disable the whole
selection. Use `audit` alone.

## Default groups

| Name | Intended effect |
|---|---|
| `stunt_jumps` | Restore jumps after leaving a mission car early. |
| `lost_lines` | Restore missing dialogue or stop unwanted repeats. |
| `mission_mixups` | Send orders to the intended character, vehicle or lift. Naming this group explicitly enables all 18 rows. The standard set includes the 17 shared with Mandy. |
| `minigame_controls` | Allow straight up and down aim and fire in the twin-stick arcade game. |
| `full_picks` | Include the last option in certain random selections. |
| `stuck_moments` | Restore trains after a mission and let a summoned partner arrive. |
| `script_time` | Adjust selected prompts, waits and reactions using the simulation timestep. |

## Other groups

These changes can alter intentional behavior. Enable one at a time for testing.
**The middle lift change can prevent a mission from finishing.**

| Name | Intended effect or risk |
|---|---|
| `sleep_scene` | Allow an alternate alarm scene. |
| `soft_triggers` | Accept less than full trigger travel during meditation. |
| `hideout_remark` | Allow an extra remark that may overlap a reminder. |
| `middle_lift` | Change which lift waits. It could stay open indefinitely. |
| `third_mood` | Allow a different conversation mood. |
| `water_level` | Include normal water level in a random choice. |
| `moved_furniture` | Remove the old furniture sooner. Another set may remain. |
| `tv_call` | Resume TV immediately after a call. |
| `wanted_limit` | Restore the five-star cap after selected missions. |
| `hideout_talks` | Allow occasional dialogue at six hideouts. |
| `second_group` | Include a second encounter group. |
| `own_dispute` | Allow separate disputes to finish independently. |
| `unsure_timing` | Adjust other timers whose update frequency is uncertain. May prolong waits. |
| `tiring_prompt` | Reset difficulty for repeated fight prompts. |

## Checking results

Search the engine log for `gameplay scripts`. Each selected row reports its
first result and later changes. The summary after a normal return counts
waiting, matched and rejected rows per group. Waiting means the relevant
script has not loaded. A match confirms identity, not the outcome of a mission.
In audit mode a match leaves the program intact.

The loader verifies the script length, whole function BLAKE3 and a digest of
the original bytes at each row's edit locations before writing. A different
function, including one changed by a mod, skips that row. Unsupported images
and conflicting hook sites disable installation before any writes. A failure
while writing hooks stops startup. Disable the option and restart to recover.

For a gameplay check, try vertical and diagonal shots with the option off,
then in audit mode and with only `minigame_controls`. Compare a timed prompt
with and without `script_time`, recording actual simulation updates and
elapsed time. Check pause and resume. Generated frames do not tick the script
clock. The script clock leaves the global simulation rate unchanged.

## Credit

The script correction data, interpreter handlers and timing rules are adapted
from the [EngineHook authors](https://git.gtahub.st/system/EngineHook-archive),
GPL-3.0-or-later, commit `dfd0ad8ef48d512ccb2f67bd3d5d20b14c5ddcca`.
Jaxe rounds waits to the closer of the two measured durations around the
target. This keeps a one-second wait at 40 updates when 60 Hz and 30 Hz
alternate, even if the latest update was the longer one.
[Mandy](https://git.gtahub.st/Mandy/Mandy/releases/tag/v2.2.6) informed
the 71-row selection and reporting. [Vertex](https://git.gtahub.st/proneon/Vertex)
also has per-group overrides and the 42 standard timing corrections.
[Tequila Sunrise](https://github.com/nglsummercool/tequila-sunrise)
includes the 72 logic corrections alone. Both check the original edit
locations. Jaxe checks them with a digest and adds an audit mode.
No external runtime or downloaded table is required.
