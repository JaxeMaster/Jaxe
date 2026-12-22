# Benchmark session and export acknowledgement

The host prepares a session for `jaxe benchmark`, from the command line or the
launcher. One title process makes one run and ends. The default local state is
`$XDG_STATE_HOME/Jaxe/benchmark-session.json`. A configured
`dev.script.benchmark_session` overrides that location. The host gives the
title process the resolved path through that setting. XDG defaults follow
Jaxe's path helpers.

## Local session file

The host atomically replaces the whole JSON object. It includes
`session_id`, `route_path` and `runs`. An empty `route_path` selects the
benchmark lap. `--route FILE` supplies the path of an authored route. The
local object also includes `system` and
`settings` using the export's sanitized provenance and launch snapshot.
The session file contains local paths and is for local use.

Run IDs take the form `<session_id>-<positive decimal index>`, starting
at one. A `session_id` is 32 lowercase hexadecimal digits. Each element
of `runs` has the following fields.

| Key | Value |
| --- | --- |
| `run_id` | ID of the matching flight and export. |
| `state` | `saving` after the run opens, then `saved` or `failed`. |
| `path` | Local export path for `saved`, otherwise null. |
| `summary` | Export statistics when available, otherwise null. |

## Publication order

Evidence and transport loss are tracked per run ID. The child closes GPU timing at `MeasureClosed`, drains the samples at the
bounded deadline or `FlightFinished`, then sends a terminal flush. The
host writes the schema-5 JSON report atomically at
`$XDG_DATA_HOME/Jaxe/benchmarks/<run-id>.json`, publishes the terminal
session state, emits the benchmark `ended` event with the run ID and
nullable path, then acknowledges the run with `saved` only when both the
export and the local session file were written, and `failed` otherwise.
The child waits up to 30 seconds for the acknowledgement before the
title ends. A failed export or session write publishes
`failed` with a null path before the acknowledgement. On `failed` or a
broken channel the title ends and the `jaxe` process exits non-zero;
the title process's own status is not the signal. After a finished lap the host
writes its score as a line of text, and the launcher opens the run.

If the title crashes or is cancelled before a terminal flush, the host
finalizes the active attempt once after the child channel closes. If no
attempt opened, an explicit benchmark gets one synthetic attempt. Both
paths record an incomplete flush. Interactive
play without an active benchmark creates no report on exit.
