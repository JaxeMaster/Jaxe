# Renderer trials

The lighting and scheduling features below run automatically when their prerequisites are met. Leave the switches unset for Auto. To compare one feature, set its switch to `0` and restart, then remove the override and restart for Auto. Keep the hardware and other settings identical. Screen lighting, capture and replay remain manual. No gameplay speedup has been established.

## Lighting and ray tracing

Use the [standby and lighting guide](screen-light-and-standby.md) to set up each control run.

| Trial | Prerequisite | What changes |
|---|---|---|
| `JAXE_STANDBY_CHAINS=1` | RT enabled and paused with mixed standby or start-paused | Retire an updateable geometry build together with its in-place updates in the same batch. The next fresh update must rebuild. One-shot geometry, required postbuild output and compaction stay live. |
| `JAXE_WORLD_LIGHTING=1` | RT Off with a compatible Radeon gather pair at any screen lighting tier, including Off | Only a missing specular probe uses the fallback. Material normals and roughness split the weight between sky and bounded local irradiance. Bent-normal visibility and sky coverage estimate enclosure. An eight-sample sky integral fades into short-range probe scattering over the last 12 m. This cannot identify rooms exactly, recover hidden geometry or model shadows inside a volume. Look for `selected RT-off world sky` in the log. An incomplete pair or `JAXE_WORLD_LIGHTING=0` falls back to the standard RT Off repair when available. |
| `JAXE_RETAIN_GEOMETRY=1` | RT standby | Retain up to 256 updateable triangle layouts with at most 64 geometries each. Resume reuses matching descriptions once and requires fresh validated addresses. Retirement clears the entry. |
| `JAXE_PRUNE_EMPTY_RESOLVES=1` | RT Off with lighting pruning | Skip known additional lighting programs only for a zero grid dimension or zero maximum. A positive maximum still requires the regular dependency checks. |
| `JAXE_PRUNE_LIGHTING=1` | RT Off with empty gathers enabled | Check additional known reflection and volume shaders for empty grids or unavailable ray bindings. Positive work that can bind still runs, including writes that clear history. |

Check the same camera at night and in daylight. Move across the shoreline, turn past headlights, enter an interior, then pause and resume RT during streaming. Compare exposure, reflections, movement and the first frame after resume separately.

## Scheduling and streaming

| Trial | Prerequisite | What changes |
|---|---|---|
| `JAXE_TRANSLATE_DEMAND=1` | Recorded lists with worker translation | During a submitted-list drain, unrelated workers yield at the next chunk boundary. Overlapping drains can make progress together. |
| `JAXE_PREPARE_AHEAD=1` | Submit ahead active | A helper indexes copies and writes for the next detached batch. The ordered worker still checks dependencies, waits and submits. Held lists and late tails use ordinary planning. |
| `JAXE_TRANSFER_LANES=1` | Large host copies | CPU staging can use one helper per direction at 4 MiB or more. Both halves finish before the original operation returns. GPU queue selection and mandatory copy budgets stay unchanged. |
| `JAXE_PAUSE_SPECULATION=1` | Recorded lists and translation demand | Pause speculative chunks during a blocked submission or a large refresh. Required streams can still drain. |
| `JAXE_PREPARE_CONFLICTS=1` | Detached batch preparation and late copies | Index overlapping destinations and later reads before submission. Live writes, ownership and fences are checked at submission. Dense or oversized batches use the usual scan. |
| `JAXE_RELAY_COPY_QUEUE=1` | Asynchronous card readback and separate queues | Use a dedicated buffer COPY list between graphics signals and waits. Later compute waits for completion. Single-queue mode or failed initialization keeps the graphics list. Uploads and texture moves keep their existing ordering. |
| `JAXE_MIP_SAMPLE_SHADER=wide` or `JAXE_MIP_SAMPLE_SHADER=<hashes>` | An eligible translated pixel shader and view residency | Auto and `wide` target four validated programs. Use `df939974040ca239` for the previous single program, one to eight comma-separated 16-digit hex hashes for a local override or `0` to disable. Disabling sampler feedback or view residency, or keeping all mip bands, disables the counters. Look for `counting explicit-LOD pixel samples`. Executed unguarded 2D reads requesting LOD below 1 increment a private per-heap counter. A recent hit grants three base grace windows for a fine texture, compared with two for a recent descriptor alone. The usual cap and pressure trim apply. |

Counters report requests before sampler filtering. They cannot establish the exact physical mip fetched. Missing observations never force eviction. The counters cost four bytes per title slot per view heap plus CPU tracking and may introduce atomic contention. Check frame times and memory pressure with the same route and prepared caches.

## Replay one screen lighting pass

With a supported SDR screen lighting tier active, set `JAXE_CAPTURE_LIGHT_AT` to a presentation frame number and `JAXE_CAPTURE_LIGHT` to a new local file. The file is created only if the lighting pass runs on that frame. Existing files are never replaced. Wait for `screen lighting capture saved`, then run `jaxe replay-light <file>`.

The capture holds scene pixels, depth, camera parameters and expected output before separate interface planes. Replay runs the built-in shader on D3D12 and checks every output byte. The first mismatch reports pixel coordinates and channel. Use the same device and shader revision for exact comparisons. Add `--restore-depth` to run the built-in depth-plane draw before dispatch. It consumes normalized depth and checks the restored depth bits against the capture. This reconstructs the receiver depth from the saved plane. Arbitrary scene draw lists, materials and shader bindings are outside the file format.

## Choose a saved route

Before launching, place UTF-8 `.txt` files in the `routes` subdirectory of the active history directory. Use one `x y z` waypoint per line. Blank lines and lines starting with `#` are ignored. Use 3–512 distinct consecutive points in world bounds, files up to 64 KiB and names up to 26 characters before the extension. F10 Quick lists up to 16 valid routes from the first 256 directory entries after the built-in forward and reverse loops. Selecting a route stores a snapshot for the next benchmark. An explicit `JAXE_STREET_ROUTE` takes precedence.

## Limit automated test steps

Run `python -B tools/regression_batch.py <directory> --timeout 900` for a 15-minute limit per suite. The default is 1,800 seconds. On timeout, inspect the log, then repeat with `--resume` and a longer limit to retry the interrupted step and retain successful steps.
