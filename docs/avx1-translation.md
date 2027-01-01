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

## How to verify this draft

1. Check the running executable hash and the CPU probe. With AVX, SSE4.2 and no AVX2, expect automatic compatibility and `translation=true`. Check the installed and skipped counts. On AVX2, expect no legacy translation even if the switch is set.
2. On the i7-2700K, repeat the same 8–10 minute drive at Series S 1080p with FSR Quality, frame generation off from startup and prepared caches. Compare the target branch and draft. Keep the route, driver, save, settings and cache preparation fixed. Record first present, first visible scene and actual driving separately.
3. Restart the draft with `JAXE_LEGACY_GAPS=0` to isolate the region pass. For the broader control use `JAXE_LEGACY_TRANSLATION=0` instead. This retains basic AVX1 support. Remove the override and restart to restore automatic selection. See [CPU controls](cpu.md#experimental-load-time-translation).
4. Compare equal driving windows. Divide summed BMI and vector/scalar deltas by observed seconds. Record declines and shared FMA calls separately. Compare base FPS, frame-time tails, pauses, audio, missing vehicles, texture recovery, VRAM and shutdown. A lower exception count alone is insufficient. Keep the draft open until a matched run shows what the player actually experiences.
