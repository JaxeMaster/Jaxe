# Why translate more AVX1 instructions at load time?

[Issue #861](https://github.com/JaxeMaster/Jaxe/issues/861) began with two problems on an i7-2700K and an RX 6600. The CPU could encounter instructions it lacked. During driving, textures could also disappear under memory pressure. This experiment targets CPU compatibility and exception traffic. [Memory pressure](https://github.com/JaxeMaster/Jaxe/issues/792) needs a separate comparison.

[Automatic AVX1 support](https://github.com/JaxeMaster/Jaxe/pull/919) already prepares a derived image and handles unsupported operations as they execute. [The software FMA fix](https://github.com/JaxeMaster/Jaxe/pull/1115) preserves fused rounding and quiets signaling NaNs. The question here is how often a busy loop still enters Windows exception dispatch. A correct fallback can run tens of thousands of times per second.

## How the tests changed the design

| Evidence on the i7-2700K | What we learned and tried next |
| --- | --- |
| [Stock launch](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8175229175) and [native renderer disabled](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8178955785) | Startup stopped before the first frame in both configurations. We added title-thread samples and counted handled and declined instructions separately. |
| [Test 5](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8189091793) and [Test 6](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8190207717) | After targeted startup replacements, Test 6 presented a frame in 6.06 seconds. The window stayed black. We extended observation past the first present. |
| [Test 8](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8192998830) through [Test 13](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8198772467) | Loading progressed through long pauses, then [intro videos](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8195341833) and a visible city. Audio still broke up. In one 80.35-second window, code checks took 23.20 of 50.22 cumulative handler seconds across threads. This motivated bounded page queries and translations for recurring worker operations. |
| [Test 17](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8231820039) and [Test 18](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8232777347) | Two configurations still produced about 1.3 presents per second late in Test 17. Fewer exceptions alone could hide cost in ordinary helper calls. Test 18 counted more than 811 million translated single-precision FMA calls over 20.035 seconds. This motivated direct paths for common finite inputs and separate counters for the shared helper. |
| [Test 19](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8237288829) | The player could drive, with frame drops and audio breakup. Two [later runs](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8268306966) also used Test 19, confirmed by executable hash. Their observed intervals still averaged 64,321 and 69,355 handled exceptions per second. A sample on a sound thread cannot establish an audio underrun. |

These were diagnostic runs with changing settings and observation windows. They establish milestones, not a controlled performance comparison.

## Why Test 21 looks outside the function table

[Test 20](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8268306966) recognized more instructions than its function walk reached. Some routines had no Windows runtime function entry. Others had branches around an early return. A linear sweep could interpret data as code, so [Test 21](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8269028589) follows reachable branches in 61 reviewed regions and checks boundaries and bytes again before installation.

| Historical mapping before execution | Distinct locations redirected | Earlier observations at those locations |
| --- | ---: | ---: |
| Test 21 with the extra region pass disabled | 60 / 160 | 2,985 / 3,416 |
| Test 21 with the pass enabled | 128 / 160 | 3,323 / 3,416 |
| AVX2 control | 0 / 160 | 0 / 3,416 |

All 60 earlier redirects survived. Of the 32 remaining sites, 29 are four bytes long. A five-byte call would overwrite the next instruction. Leave them on the fallback until every incoming edge and the combined operation can be checked. Review operand eligibility at the three longer sites first.

The table describes a replay of Test 19 samples against the historical mappings. It cannot predict how many exceptions a new drive will avoid. This branch also keeps the newer software FMA implementation and stack sampling safeguards. It needs its own measurements.

## How this compares with other loaders

| Reference | What carries over to Jaxe |
| --- | --- |
| [SandyPascal](https://github.com/alerthw/SandyPascal/blob/df04f21f52d940f9f6bfe69d2946f5c6b30bf1f4/runtime/crates/larp-loader/native/isa_jit_patch.h#L3179-L3248) | Both inspect code outside the Windows function table and retain a handler. SandyPascal collects targets across the module. Jaxe limits this pass to reviewed regions and replaces one complete instruction at a time there. |
| [PascalVice](https://git.chea.to/cheato/PascalVice/src/commit/f94739bca7f44e42df9a197831a31e709e0af37b/tools/ivb/aot_patch_pe.py#L209-L221) and [PascalVODKA](https://git.chea.to/cheato/PascalVODKA/src/commit/e522d75f833efc339ff9f84e6154c8b7dac4eb24/tools/ivb/ivb_lower.py) | The two projects share the same instruction lowerer at these revisions. Their launcher can select another engine and cache translated images. Jaxe uses one executable, prepares a derived image and installs extra calls in memory before execution. |
| [vodka-ivybridge](https://github.com/Elzu400/vodka-ivybridge/blob/4c73898d5df5e9914f7601df602b05e04e07c2d8/apps/larp/src/ivy_bridge_rewriter.rs#L1-L10) | Its Ivy Bridge baseline assumes F16C. Sandy Bridge lacks it. Jaxe checks for F16C separately and leaves native conversions alone where available. |

A multiply followed by an add can round twice. In binary32, `(1 + 2^-23) × (1 − 2^-23) − 1` is exactly `−2^-46` when fused but can round to zero when split. Compare against native instructions, including the status flags. [Issue #1120](https://github.com/JaxeMaster/Jaxe/issues/1120) showed that a quiet NaN could give the right result bits and still raise a spurious invalid flag. Both translated paths now inspect the original exponent bits before arithmetic.

### Test 22 mapping checks

A separate check mapped an expanded set of 177 locations without executing the title. Automatic AVX1 translation redirected 145. Disabling only the region pass left 77, and disabling all additional translation left zero. AVX2 also left zero. Simulating native BMI1, BMI2, FMA or F16C separately left 72, 130, 113 and 143 redirects respectively, with native sites unchanged. Keep this expanded set separate from the 160-site historical table.

### Test 23 and the remaining fallback sites

[Two Test 22 runs](https://github.com/JaxeMaster/Jaxe/issues/861#issuecomment-8304833193) still averaged 19,481 and 25,907 handled exceptions per observed second after scene entry. The runs used different settings. The earlier mapping check missed 219 distinct locations in these samples.

Test 23 handles register byte blends in two halves, preserves a shared shift count across both halves and checks neighboring instructions before replacing short sequences. It also covers 74 more reviewed regions. A branch into the middle of a sequence or a mismatch in the expected bytes keeps that sequence on fallback.

On the same 219 locations, the Windows mapping check redirected zero with Test 22 and 94 with Test 23. Disabling the region pass left 17. AVX2 and the playback opt-out each redirected zero. The 94 locations accounted for 4,122 of 4,300 retained frequent-site observations. The lists are truncated, so these results cannot predict the reduction in exceptions during gameplay. One location appeared on a sound thread. Audio recovery and frame times still need a matched drive.

## How to verify this draft

1. Check the running executable hash and the CPU probe. With AVX, SSE4.2 and no AVX2, expect automatic compatibility and `translation=true`. Check the installed and skipped counts. On AVX2, expect no legacy translation even if the switch is set.
2. On the i7-2700K, repeat the same 8–10 minute drive at Series S 1080p with FSR Quality, frame generation off from startup and prepared caches. Compare the target branch and draft. Keep the route, driver, save, settings and cache preparation fixed. Record first present, first visible scene and actual driving separately.
3. Restart the draft with `JAXE_LEGACY_GAPS=0` to isolate the region pass. For the broader control use `JAXE_LEGACY_TRANSLATION=0` instead. This retains basic AVX1 support. Remove the override and restart to restore automatic selection. See [CPU controls](cpu.md#experimental-load-time-translation).
4. Compare equal driving windows. Divide summed BMI and vector/scalar deltas by observed seconds. Record declines and shared FMA calls separately. Compare base FPS, frame-time tails, pauses, audio, missing vehicles, texture recovery, VRAM and shutdown. A lower exception count alone is insufficient. Keep the draft open until a matched run shows what the player actually experiences.
