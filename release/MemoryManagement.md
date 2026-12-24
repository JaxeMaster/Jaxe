# Automatic memory management

In **Graphics → Memory and stability → Memory management**, choose **Auto** (default) or **Off** and restart. Auto applies to every discrete D3D12 adapter that reports a nonzero dedicated capacity. It rounds shortfalls up to 256 MiB to the next whole GiB and otherwise uses the lower whole GiB tier, with a minimum of 1 GiB. Unified memory and unknown architectures keep their existing behavior. It leaves render resolution, ray tracing, frame generation and variable rate shading alone.

| Dedicated memory | Target share of current Windows budget | Streaming pool |
| --- | ---: | --- |
| Below 6 GiB | 88% | Starts capped at up to one third of VRAM (NVIDIA: the launcher fixes it at 2,000 MiB), keeps the lighter starting texture detail |
| 6 GiB (experimental) | 88% | Starts with a 1,536–2,048 MiB cap, adjusts up to 2,048 MiB |
| 7–9 GiB | 88% | Starts with the small-card cap, adjusts up to one third of VRAM |
| 10–11 GiB | 90% | Managed, with slower growth than shrinkage |
| 12–13 GiB | 92% | Managed, with more room before cleanup |
| 14 GiB and above | 92% | Starts at the game's original size and can shrink under pressure |

The target is a soft limit. Required resources can exceed it. On 10–13 GiB cards, the managed pool starts at up to 3,600 MiB on Series X or 2,000 MiB on Series S. Series X can step down to 3,000 MiB under sustained pressure. Existing pool ceilings still apply. Explicit pool sizes and the original game pool remain selectable.

### 6 GiB cards

If the game struggles to stay within budget, choose **Play → Series S without frame generation**. This saves both choices. You can change them individually under **Graphics** and **Frame generation**. Automatic memory management leaves both choices to the player. The initial streaming cap is one third of the smaller of dedicated capacity and the Windows budget, bounded between 1,536 and 2,048 MiB. A smaller requested pool still wins. For example, a 5,226 MiB Windows budget gives a 1,742 MiB cap.

## Testing adaptive VRAM

In this test build, **Memory management → Auto** uses the adaptive policy on all detected discrete cards. No advanced switch is needed. Use the matching launcher and **Engine → Newest**. For automatic pool sizing and texture detail, choose **Streaming memory → Auto** and **Detail → Textures → Profile**, then restart. **Memory management → Off** disables the entire automatic profile. For a comparison with previous behavior, use the previous launcher and engine with Auto enabled.

- On 6 GiB and larger cards, the launcher removes the Low end preset's fixed texture reduction when Textures is set to Profile. Under pressure, Jaxe reduces distant textures first. Profiles up to 6 GiB can reduce mid-distance textures by two levels at Critical pressure and nearby textures by two levels at Emergency pressure. Detail recovers as pressure subsides. Manual choices in the launcher and F10 still apply. The separate Texture streaming and World detail choices stay as configured.
- On cards below 10 GiB, the 88% target and starting cap stay in place. Five consecutive samples with streaming demand and at least 640 MiB spare below target allow up to 128 MiB of growth. The streaming pool can grow by at most 512 MiB and stays within both one third of physical VRAM and the game’s original budget. The AMD launcher keeps the original total for required loads such as the map and adjusts the larger categories only. A 3,600 MiB floor request still respects the starting cap.
- On these smaller cards, two tight samples remove up to one step of extra allowance. Growth then waits 16 valid samples before counting demand again. Explicit pool sizes and **Game's own** disable this resizing.
- When Jaxe detects active FSR, DLSS or XeSS frame generation, it requires another 256 MiB of headroom for growth and optional GPU copies. It starts reclaiming idle copies 128 MiB below the target, plus that reserve. Settings resets use live memory usage unless you explicitly request the previous grace period with `JAXE_PLACE_AT_RESET=1`.
- A CPU wait of 50 ms for texture residency signals the next submission. At or above target, Jaxe requests an early release of empty GPU buffer heaps at a safe sweep. It still waits for the texture to become resident. This check is based on [VODKA-RDNA's paging policy](https://github.com/VGLALALA/vodka-rdna/blob/v1.4.2/crates/larp-gpu/src/cardmem.rs#L402-L460).

Check the log for `adaptive=true` on the automatic memory profile. The smaller cards log `adaptive VRAM: bounded streaming categories`. Cards with at least 10 GiB log `the pool budget follows the card's memory` when the streaming worker starts. Repeat the same drive in both builds, including a second pass after the world loads. Check nearby asphalt, buildings, the map and phone, frame times and memory in the expanded overlay. Higher detail can increase memory use and hitching. This experiment needs validation across GPU capacities, especially on physical 6 and 8 GiB cards.

## What changes during play

The controller takes its regular sample at most once per second during submission. Cleanup waits for a safe submission boundary. The controller reads local and shared DXGI usage, free physical RAM, process and system commit headroom, streaming refusals and slow GPU waits. While the managed pool qualifies for growth, hitting its current size limit alone does not lower texture detail. Refusals due to a lack of memory still count. Fixed pools, manual limits and pools at their ceiling continue to count both kinds of refusal. Before growing texture heaps, Jaxe also accounts for copies admitted since the last Windows usage sample. A slow GPU wait is an indirect signal. Emergency escalation from waits requires two consecutive samples with memory pressure and a GPU wait of at least 100 ms or a qualifying adaptive paging delay in each sample. Shared memory alone contributes only when local usage reaches 75% of its budget and shared usage reaches 95% of its own. Low physical RAM and commit headroom are independent signals.

| Overlay state | Response |
| --- | --- |
| Normal | Keep the requested texture detail. |
| Elevated | Pause optional growth and reclaim cold empty heaps. |
| High | Reduce distant textures and trim unused scratch and cached mips. |
| Critical | Include mid-distance textures and keep a smaller scratch reserve. |
| Emergency | Allow nearby streamed textures to drop one level (up to two on 6 GiB and smaller cards) and release idle reserves sooner. |

Manual texture reductions and automatic reductions use the greater of the two. Recovery takes at least eight healthy samples per step. Quick relapses extend this to 16 or 32 samples. Streaming pauses interrupt consecutive samples. The expanded performance overlay shows the profile, pressure and cumulative empty-heap and scratch bytes released. That counter measures releases over the session. A later allocation can reuse the same capacity.

## Overrides and validation

- `JAXE_MEMORY_AUTO=1` selects Auto and `JAXE_MEMORY_AUTO=0` selects Off. Existing manual streaming and reclaim switches remain independent.
- JAXE_VRAM_TARGET_PCT sets a manual target within the existing safety margin. JAXE_STREAM_AUTO=0 disables pool management. JAXE_STREAM_FLOOR_MB sets a custom floor and JAXE_STREAM_PRESSURE_MB explicitly controls the lower floor.
- JAXE_TEST_VRAM_GB selects a test capacity from 1 to 255 GiB on a discrete GPU. Pair it with --card-budget in MiB to simulate a smaller process budget. Neither setting changes the physical GPU.
- Run cargo test -p jaxe-gpu --lib and the two PowerShell checks in tools/test_stream_policy.ps1 and tools/test_rx6000_auto.ps1. Run cargo test -p jaxe-gpu --lib live_memory_profile -- --ignored --nocapture separately to check a real device.

For gameplay validation, compare identical routes with Auto in the previous and test builds on each capacity. Check Off separately. Capture p99 frame time, time over budget, shared usage, commit headroom, refusals and pressure transitions. Repeat with fast travel, background memory load, pause and reload. Watch for missing roads, texture oscillation, repeated heap recreation and device loss. The thresholds are initial tuning values pending measurements on the target cards.
