# Capture a GPU hang in Jaxe

For a single reproduction, choose **System → Crash data → Next game** and play through the scene. The launcher enables DRED and GPU captures for that game, then resets the setting to **Off** once the process starts. Previews, shader compilation, benchmarks, Auto Tune and failed launches leave the request pending. Choose **On** for repeated captures. **Debug mode** also enables the probes. GPU readback adds barriers and consumes memory, so record which settings were on when comparing runs.

After a GPU failure, the crash dialog offers the same one-game option. Check it and choose **Send report** or **Save logs**. Cancelling leaves the setting unchanged. With automatic reports, a tip points to the System setting.

The first normal AMD launch can enable DRED alone. The launcher records that launch in `logs/dred-once` and respects existing markers. DRED adds command progress and available page fault details to the text log. The three binary capture files require the extra probes. To explicitly disable DRED in the launcher, set `JAXE_D3D12_DRED=0` in Advanced switches. For a direct engine launch, remove the variable entirely because the engine checks its presence.

- With the probes enabled, the engine requests driver breadcrumbs on D3D12 device removal and saves a bounded journal of recent uploads, descriptor writes and command-list submissions under `logs`.
- For the indirect `BatchCullMeshlets` compute shader (`3b471c122be79b3e`), search the run log for `cull record`. Each entry includes a trace ID, frame, command list, argument-buffer ownership and shader bindings. A `GPU passed BatchCullMeshlets` entry confirms that a sampled dispatch reached its GPU completion marker. Samples are bounded and reported periodically.
- After device removal, choose **Tools → Save Logs**. Keep the **full** `jaxe-logs-*.zip` with the matching `.log.err`, `cull-*.bin`, `.inputs` and `journal-*.bin` files. The smaller `jaxe-share-*.zip` and online reports omit binary captures. A clean run records sampled completions in the text log. The binary snapshots are written on device removal.

From the repository, use Python 3 to inspect an extracted capture. Substitute the run timestamp, trace ID and guest address from your report.

```powershell
python tools/inspect_gpu_capture.py logs/run-<timestamp>.log.err
python tools/inspect_gpu_capture.py logs/run-<timestamp>.log.err --trace 58546 --address 0x52a86a0
```

The first command reports the first unfinished operation in each partially executed list and the number of GPU-tagged dispatches. Use a matching breadcrumb's trace ID to inspect its argument values, sampled group records and CPU-side bindings. A missing completion tag alone cannot identify the cause of a hang. Use the same scene and capture settings to compare builds.

For a direct engine launch, set `JAXE_D3D12_DRED=1`, `JAXE_CULL_TRACE` and `JAXE_UPLOAD_JOURNAL`. The latter two take output file paths in an existing directory. Use the launcher's timestamped naming pattern to use the decoder. Other shaders can still appear in the driver breadcrumbs.

## Reading indirect command failures

With DRED enabled, the engine keeps recent submitted marker text so a failure reported on another thread can still name the command. History is bounded to 4,096 lists and a 32 MiB marker budget. A missing or mismatched marker count leaves the command unresolved.

Each physical ExecuteIndirect marker identifies the pipeline, frame, list, source buffer and execution address. Use the guest address in `args` with `--address`. For split dispatches, `part` identifies the individual call and `exec_gpu` points into scratch space. The GPU can change an owned buffer after recording. Only the BatchCull probe captures GPU argument values.

The first unfinished command narrows the search. Check adjacent commands between the same barriers because their execution can overlap. A journal contains only the latest 262,144 events. The decoder warns about incomplete trailing data and reads the whole records that remain. A missing event cannot rule out an earlier write.
