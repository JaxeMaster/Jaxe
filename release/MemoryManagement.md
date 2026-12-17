# Automatic memory management

In **Graphics → Memory and stability → Memory management**, choose **Auto** (default) or **Off** and restart. Auto uses the active D3D12 adapter. It accepts a 256 MiB reporting tolerance and skips unified memory, unknown architectures and other capacities. It leaves render resolution, ray tracing, frame generation and variable rate shading alone.

| Dedicated memory | Target share of current Windows budget | Streaming pool |
| --- | ---: | --- |
| 6 GiB (experimental) | 88% | Fixed at startup, capped at 1,536–2,048 MiB |
| 8 GiB | 88% | Fixed at startup with the existing small-card cap |
| 10 GiB | 90% | Managed, with slower growth than shrinkage |
| 12 GiB | 92% | Managed, with more room before cleanup |

The target is a soft limit. Required resources can exceed it. The managed pool starts at up to 3,600 MiB on Series X or 2,000 MiB on Series S. Series X can step down to 3,000 MiB under sustained pressure. Existing pool ceilings still apply. Explicit pool sizes and the original game pool remain selectable.

### 6 GiB cards

Start with Series S and frame generation off if the game struggles to stay within budget. Auto leaves both choices to the player. The streaming cap is one third of the smaller of dedicated capacity and the Windows budget, bounded between 1,536 and 2,048 MiB. A smaller requested pool still wins. For example, a 5,226 MiB Windows budget gives a 1,742 MiB cap.

The Low end preset already requests one level less texture detail. The 6 GiB profile can request a second level at mid-distance under Critical pressure and nearby under Emergency pressure. It restores the requested detail as pressure subsides. This cannot guarantee that a game scene fits in memory.

## What changes during play

During submission the controller samples at most once per second. Cleanup waits for a safe submission boundary. The controller reads local and shared DXGI usage, free physical RAM, process and system commit headroom, streaming refusals and slow GPU waits. While the managed pool qualifies for growth, hitting its current size limit alone does not lower texture detail. Refusals due to a lack of memory still count. Fixed pools, manual limits and pools at their ceiling continue to count both kinds of refusal. Before growing texture heaps, Jaxe also accounts for copies admitted since the last Windows usage sample. A slow GPU wait is an indirect signal. Emergency escalation from waits requires two consecutive samples with both memory pressure and a GPU wait of at least 100 ms. Shared memory alone contributes only when local usage reaches 75% of its budget and shared usage reaches 95% of its own. Low physical RAM and commit headroom are independent signals.

| Overlay state | Response |
| --- | --- |
| Normal | Keep the requested texture detail. |
| Elevated | Pause optional growth and reclaim cold empty heaps. |
| High | Reduce distant textures and trim unused scratch and cached mips. |
| Critical | Include mid-distance textures and keep a smaller scratch reserve. |
| Emergency | Allow nearby streamed textures to drop one level (up to two on 6 GiB) and release idle reserves sooner. |

Manual texture reductions and automatic reductions use the greater of the two. Recovery takes at least eight healthy samples per step. Quick relapses extend this to 16 or 32 samples. Streaming pauses interrupt consecutive samples. The expanded performance overlay shows the profile, pressure and cumulative empty-heap and scratch bytes released. That counter measures releases over the session. A later allocation can reuse the same capacity.

## Overrides and validation

- JAXE_MEMORY_AUTO=0 disables the capacity profile. Existing manual streaming and reclaim switches remain independent.
- JAXE_VRAM_TARGET_PCT sets a manual target within the existing safety margin. JAXE_STREAM_AUTO=0 disables pool management. JAXE_STREAM_FLOOR_MB sets a custom floor and JAXE_STREAM_PRESSURE_MB explicitly controls the lower floor.
- JAXE_TEST_VRAM_GB=6, 8, 10 or 12 selects a test policy on a discrete GPU. Pair it with --card-budget in MiB to simulate a smaller process budget. Neither setting changes the physical GPU.
- Run cargo test -p jaxe-gpu --lib and the two PowerShell checks in tools/test_stream_policy.ps1 and tools/test_rx6000_auto.ps1. Run cargo test -p jaxe-gpu --lib live_memory_profile -- --ignored --nocapture separately to check a real device.

For gameplay validation compare identical routes with Auto and Off on each capacity. Capture p99 frame time, time over budget, shared usage, commit headroom, refusals and pressure transitions. Repeat with fast travel, background memory load, pause and reload. Watch for missing roads, texture oscillation, repeated heap recreation and device loss. The thresholds are initial tuning values pending measurements on the target cards.
