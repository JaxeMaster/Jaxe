# Shader cache, rendering and frame analysis

The runtime enables these paths automatically. Set an individual switch to `0` to use its fallback. There is no new gameplay HUD.

| Switch | Work done when eligible | Evidence in the runtime activity line |
| --- | --- | --- |
| `JAXE_SHADER_MIGRATE` | Try compatible entries from main and #466 on a new-key miss. | `shader_migrated` |
| `JAXE_PACKED_SHADERS` | Read a memory-mapped snapshot of translated shaders. Build the first snapshot from entries already being read. | `packed_hits` |
| `JAXE_STAGE_BARRIERS` | Limit the producer side of eligible shader barriers to compute after recorded compute-only work. Keep unknown graphics history, mixed stages, indirect ordering and full barriers conservative. | `stage_narrowed` |
| `JAXE_PERSISTENT_TABLES` | Reuse immutable bottom-level address and offset tables while the generation is unchanged. Lists hold resources through retirement. Allocation failure falls back to scratch. | `rt_table_hits`, `rt_table_bytes` |
| `JAXE_UPLOAD_AHEAD` | Send up to eight ready first-use uploads totaling at most 8 MiB while later CPU reads finish. Preserve event order, the graphics queue and submission lifetime. Mip work stays in the combined send. | `ahead_upload_bytes` |
| `JAXE_REFRESH_PAGES` | Match pending shadow refreshes to the 64 KiB pages a known write touches. Flush conservatively for physical aliases, unavailable maps, unknown writes and wide spans. | `refresh_deferred` |
| `JAXE_MINIDUMPS` | Save local Windows minidumps on unhandled exceptions and existing watchdog stack reports. Keep three owned files beside the crash log in `jaxe-dumps`. | Look for a new `.dmp` file. |

A zero means no work counted on that path. The BC7 counters distinguish format, size, disabled mode, misses and repeat hits. BC1 separates size, CPU override, unavailable device, busy engine, unsupported input and failed execution. Lighting counters distinguish direct lists, hardware queue availability and unrecognized shader passes. Direct-list counts cover all dispatches on those lists.

## Cache compatibility

The translation key combines the wire-format version with translator source identities, host limits, wave mode, diagnostics, effective options, per-program rules, variant and original container. The source snapshot under `crates/jaxe-shader/key-sources/37b9d61` lets unchanged programs reuse unsealed translations from main. A second lookup reconstructs the #466 key for the exact revision where a test added a switch name to `lib.rs`. Both lookups use the current per-program rules, including the road and probe passes. A migration requires a successful decode and byte-for-byte re-encode. New records have an integrity digest bound to the cache key. Unknown translator edits still invalidate entries. Bump the format identity before incompatible encoding changes and reconsider the legacy reader at that point.

Play and **Compile Shaders** build the first snapshot from the translations they read. It becomes readable on the next launch. Precompilation leaves an existing snapshot in place and saves new or repaired translations as individual files. Jaxe also reads these files if the snapshot is damaged.

On Windows with MSVC, if the system cannot page in part of the mapped shader snapshot, Jaxe tries the loose cache and then normal translation. The log includes the I/O status. Repacking stops on an I/O failure to preserve the existing snapshot. A cache hit now copies the entry before decoding it.

With the game closed, run `jaxe pack-shaders` to rebuild the snapshot from checksummed entries. Only this command scans the full translation cache. Cleanup of a translation cache should include the snapshot.

For a deeper audit, set `JAXE_SHADER_AUDIT=1` for one run of `jaxe precompile`. It retranslates cache hits and compares encoded program bytes and interfaces. A comparison with no hits fails. This diagnostic intentionally adds work.

For a cross-build comparison of emitted DXIL, give each executable its matching replacement files. Use the same translation settings in both builds. Set the expected count from the reference corpus. Both builds must report per-input coverage and container totals. The script compares input identities and counts, emitted filenames and exact bytes. Supply `--inventory` with an independent list of DXIL filenames to detect expected outputs missing from both builds.

```powershell
python -B tools/shader_corpus.py $oldEngine $newEngine $shaderArchive --output $privateReport --expected 25692
```

## Shader preparation in Play

The menu wait and the later world-loading wait each honor `JAXE_HOLD_MAX_S` (120 seconds by default). Normal Play also releases either wait after 60 seconds without a completed pipeline or translation. Work continues on the same queue. A first draw or dispatch can still wait for a required pipeline. Neither limit interrupts a driver call. Benchmarks and `JAXE_STRICT_SHADERS=1` keep waiting for the queue to drain.

During the opening four seconds the game can submit several batches. Play checks for a quiet queue between batches. Once that opening window has passed, 250 ms with no new jobs is enough to confirm completion. With lazy compute enabled, an unused compute pipeline skipped by the preload filter can translate its shader at first use. Eager preparation and standalone compilation keep their existing coverage.

If a loose cache write fails, the renderer still uses the successful translation. Check free space and folder permissions if the warning repeats across launches. Play keeps a structurally damaged snapshot beside the cache as a `.damaged` file and builds a new one as shaders load. The replacement becomes readable on restart. A busy snapshot falls back to loose entries.

## Replacement shader packs

Use a complete, trusted, extracted `shader-replace` folder. Close the game first. An update does not require replacing the launcher. The commands operate beside the selected executable. The regular bundle stays intact. The active pointer changes only after staging and validation. Explicit `JAXE_SHADER_REPLACE` settings such as a custom profile or separate RX 6000 package take precedence.

```powershell
.\bin\jaxe.exe install-shaders $extractedShaderFolder
.\bin\jaxe.exe rollback-shaders
```

The installer checks required files, DXIL container lengths and the engine's replacement reader for the current configuration. Check other hardware-specific variants on their intended device. The digest identifies local content. It does not establish who supplied it. Rollback swaps the previous and current selections. Old stored copies remain in `shader-packs`.

## Offline frame replay

Use RenderDoc to capture a frame into a local `.rdc` file. Use the same scene, camera and settings for both captures. Close the game before replaying a large frame. The tool uses the [RenderDoc replay API](https://renderdoc.org/docs/python_api/renderdoc/replay.html) through the Python interpreter in qrenderdoc. The optional helper runs separately from the game.

```powershell
python -B tools/gpu_replay.py $captureA --other $captureB --renderdoc $qrenderdoc --first 1 --last 120 --pixel 560 310 --slot 0 --output $newReport
```

The report compares draw arguments and color/depth target contents at mip zero, slice zero and the first sample. It aligns by draw ordinal and ignores marker-only event renumbering. A changed target identifies the earliest observed difference in the selected range. Earlier compute, copies, camera or animation changes may explain it. Shader storage writes without an attached target need separate analysis. A full frame can require thousands of readbacks, so start with a short range. For a single capture omit `--other`.

Pixel history uses the selected attachment at the last replayed draw. Color slots are 0 through 7 and depth is 8. The JSON lists contributing events and primitive IDs, rejection reasons, and before, shader and after values. Availability depends on device and format support. Keep captures, dumps, caches and raw logs private.

## Resume local regression checks

```powershell
python -B tools/regression_batch.py $privateRun --only jaxe-gpu jaxe-shader tools
python -B tools/regression_batch.py $privateRun --only jaxe-gpu jaxe-shader tools --resume
```

The runner stops at the first failure, records attempts and logs, and updates `results.json`, per-step JSON and `report.md` after each step. Resume requires the same source fingerprint, Rust compiler, tracked environment variables and ordered test selection. It reruns incomplete steps and steps with missing logs. Start a new directory for changed inputs. Timing runs remain separate.
