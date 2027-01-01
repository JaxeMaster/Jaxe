"""Check one warm, one-lap Jaxe comparison offline. Never launch, modify or upload."""

import argparse
import csv
import hashlib
import io
import json
import math
import re
from collections import Counter
from datetime import datetime
from pathlib import Path
from statistics import median

ORDER = ("A1", "B1", "B2", "A2", "A3", "B3", "B4", "A4")
EXIT = {"TIMING_CLEAR": 0, "REGRESSION": 1, "INVALID": 2, "REVIEW": 3}
# Relative deterioration in percent. Hitches use extra events per minute.
LIMITS = {"fps": 3, "p95_ms": 8, "p99_ms": 12, "p999_ms": 15}
HITCHES = {"h50": 3, "h100": 0.5, "h500": 0}
COLUMNS = {
    "unix_ms",
    "present_us",
    "present_max_ms",
    "shader_cache_misses",
    "pipelines_making",
    "vram_used_mb",
    "vram_budget_mb",
    "dropped",
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_one(folder, pattern, hashes):
    paths = list(folder.glob(pattern))
    require(len(paths) == 1, f"need exactly one {pattern}")
    data = paths[0].read_bytes()
    hashes[pattern] = hashlib.sha256(data).hexdigest()
    encoding = "utf-16" if data.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig"
    return data.decode(encoding)


def settings(text, cli=False):
    lines = text.splitlines()
    require(len(lines) > 5, "incomplete settings")
    if cli:
        require(
            re.fullmatch(r"[a-fA-F0-9]{64}", lines[0]) and lines[1].startswith("run "),
            "missing engine identity or CLI arguments",
        )
        result = {"engine": lines[0].lower(), "command": lines[1]}
        rest = lines[2:]
    else:
        # The launcher may write extra lines (such as cpuPolicy=) before the engine.
        # They stay in rest, so both arms must still match on them.
        at = next((i for i, line in enumerate(lines[2:6], 2) if line.startswith("engine=")), None)
        engine = at and re.fullmatch(r"engine=.+ sha256=([0-9a-fA-F]{64}) (.*)", lines[at])
        require(engine and "BENCHMARK RUN" in lines[1], "missing launcher benchmark or engine identity")
        result = {
            "machine": lines[0],
            "preset": lines[1],
            "engine": engine[1].lower(),
            "engineOptions": engine[2],
        }
        rest = lines[2:at] + lines[at + 1 :]
    for line in rest:
        if line.startswith(("JAXE_", "game: ", "shaderDirectory=")):
            key, eq, value = line.partition("=")
            key = key.strip()
            require(eq and key not in result, "malformed or duplicate setting")
            result[key] = value.strip()
        elif line.strip():
            result[line] = True
    for key in ("JAXE_DRIVE_BENCH", "JAXE_PERF_LOG", "JAXE_DRIVE_LAPS"):
        require(result.get(key) == "1", f"expected {key}=1")
    if not cli:
        require(
            any(k.startswith("game: ") for k in result) and any(k.startswith("command:") for k in result),
            "missing game or command settings",
        )
    directory = result.pop("JAXE_DRIVE_DIR", "")
    done = result.pop("JAXE_DRIVE_DONE", "")
    # Protect-ReportSecrets replaces both launcher paths with the same marker.
    # Retain timestamp and settings checks, but require a manual pairing check.
    if not cli and directory == done == "<redacted>":
        return result, None
    require(
        directory and directory != "<redacted>" and done == directory + "\\done.txt",
        "missing or inconsistent drive output paths",
    )
    for key in ("JAXE_LAUNCHER_DIR", "JAXE_DATA_DIR"):
        if result.get(key) in (directory, directory + "\\data"):
            result[key] = "<run>" + result[key][len(directory) :]
    return result, directory


def lap(text, done):
    require(done.strip() == "drive benchmark done", "bad done marker")
    if "viewport check" in text:
        require(text.count("viewport check pass ") == 1 and "viewport check invalid" not in text,
                "missing or failed drive viewport check")
    require(
        "DEATH/RESPAWN" not in text
        and "STOP:" not in text
        and re.findall(r"fly deaths/respawns seen (\d+)", text) == ["0"],
        "missing clean death/respawn check",
    )
    routes = re.findall(r"route: \d+ points, [\d.]+ m a lap, 1 laps, speed=[\d.]+, up [-\d.]+ m", text)
    require(len(routes) == 1, "expected one real-time lap")
    marks = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)([^\r\n]*)", text)
    require(
        [(n, k) for n, k, _, _ in marks] == [("1", "start"), ("1", "end")]
        and marks[1][3].rstrip().endswith("(finished)")
        and "fly: finished:" in text,
        "missing or incomplete lap",
    )
    start, end = [round(1000 * float(m[2])) for m in marks]
    distance, speed = map(float, re.search(r"([\d.]+) m a lap, 1 laps, speed=([\d.]+)", routes[0]).groups())
    require(
        0.1 <= speed <= 200 and abs((end - start) / 1000 - distance / speed) <= 2,
        "route length, time and speed disagree",
    )
    return start, end, routes[0]


def metrics(samples):
    ordered = sorted(samples)
    n = len(ordered)
    seconds = sum(ordered) / 1e6
    require(n >= 1000 and seconds >= 60, "need 60 seconds and 1000 intervals for tail checks")
    result = {"frames": n, "seconds": seconds, "fps": n / seconds, "max_ms": ordered[-1] / 1000}
    for name, permille in (("p50", 500), ("p95", 950), ("p99", 990), ("p999", 999)):
        result[name + "_ms"] = ordered[(permille * n - 1) // 1000] / 1000
    for key in HITCHES:
        result[key] = sum(t >= int(key[1:]) * 1000 for t in ordered)
        result[key + "_per_min"] = result[key] * 60 / seconds
    return result


def score(text, start, end):
    rows = csv.DictReader(io.StringIO(text), strict=True)
    fields = rows.fieldnames or []
    require(
        len(set(fields)) == len(fields) and COLUMNS <= set(fields),
        "need original perf CSV with raw present_us and telemetry",
    )
    previous = before_misses = None
    samples, usage, budgets, drops = [], [], [], []
    begin = start + 5000
    boundary_max = new_misses = making = 0
    for row in rows:
        require(None not in row and None not in row.values(), "incomplete CSV row")
        now = int(row["unix_ms"])
        if start <= now <= end and "window_foreground" in fields:
            require(row["window_foreground"] == "1", "game window focus lost or unverified")
        misses = int(row["shader_cache_misses"])
        require(misses >= 0 and now > 0, "invalid telemetry")
        if previous is None:
            require(now <= start, "CSV starts after lap")
        else:
            require(now > previous, "non-monotonic timestamps")
            if now > begin and previous < end:
                values = [int(x) for x in row["present_us"].split()]
                require(values and min(values) > 0 and max(values) <= 4294967295, "invalid interval")
                require(
                    abs(sum(values) / 1000 - (now - previous)) <= 125,
                    "missing rows or interval/time mismatch",
                )
                require(
                    abs(max(values) / 1000 - float(row["present_max_ms"])) < 0.006,
                    "inconsistent present_max_ms",
                )
                active = int(row["pipelines_making"])
                require(misses >= before_misses and active >= 0, "invalid shader counters")
                new_misses += misses - before_misses
                making = max(making, active)
                if previous >= begin and now <= end:
                    samples.extend(values)
                    usage.append(int(row["vram_used_mb"]))
                    budgets.append(int(row["vram_budget_mb"]))
                    drops.append(float(row["dropped"]))
                else:
                    boundary_max = max(boundary_max, max(values))
        previous, before_misses = now, misses
    require(previous is not None and previous >= end, "CSV does not cover lap end")
    result = metrics(samples)
    require(abs(result["seconds"] - (end - begin) / 1000) <= 2.5, "incomplete lap coverage")
    require(
        min(usage) > 0 and min(budgets) > 0 and all(math.isfinite(x) and x >= 0 for x in drops),
        "unavailable VRAM or dropped-draw telemetry",
    )
    result.update(
        vram_peak_mib=max(usage),
        vram_median_mib=median(usage),
        min_headroom_mib=min(b - u for u, b in zip(usage, budgets)),
        over_budget_rows=sum(u > b for u, b in zip(usage, budgets)),
        rows=len(usage),
        dropped_peak=max(drops),
        boundary_max_ms=boundary_max / 1000,
        shader_misses=new_misses,
        pipelines_peak=making,
    )
    return result


COUNTERS = ("texture_allocations", "decode_deferrals", "strip_bytes", "idle_ready",
            "shader_retries", "manifest_queued", "classified_drops")


RUNTIME_COUNTERS = ("avx512_strips", "idle", "decode", "manifest", "gpu_samples", "reserved",
                    "bc7_hits", "upload_schedule", "geometry", "groups", "lighting", "waitable", "gpu_decode")


CACHE_COUNTERS = ("rt_table_hits", "rt_table_bytes", "stage_narrowed", "refresh_deferred",
                  "ahead_upload_bytes", "packed_hits", "shader_migrated")
FRAME_COUNTERS = ("static_blas", "async_release", "sync_fallback", "mip_hits", "mip_misses",
                  "idle_evictions", "rebar", "pressure_credit", "urgent", "scratch", "empty",
                  "feedback", "wire", "rt_paused")
BARRIER_FIELDS = ("draw", "compute", "mixed", "unknown", "indirect", "other")
BARRIER_COUNTERS = tuple("barrier_" + key for key in BARRIER_FIELDS)
GATES = {
    "bc7_hits": ("bc7_other_format", "bc7_size", "bc7_off", "bc7_misses"),
    "gpu_decode": ("bc1_size", "bc1_off", "bc1_device", "bc1_busy", "bc1_input", "bc1_error"),
    "lighting": ("lighting_direct_list", "lighting_queue_off", "lighting_unrecognized"),
}
REJECTIONS = tuple(key for keys in GATES.values() for key in keys)
DETAIL_GATES = {
    "static_reuse": ("static_source", "static_ineligible", "static_cold", "static_inflight",
                     "static_changed", "static_dirty"),
    "gpu_decode": ("bc1_depth",),
    "ahead_upload_bytes": ("ahead_single", "ahead_blocked", "ahead_no_wait", "ahead_conflict"),
}
DETAIL_REJECTIONS = tuple(key for keys in DETAIL_GATES.values() for key in keys)
DETAIL_COUNTERS = ("static_checks", "static_reuse", "bc1_checkpoints", "ahead_mixed", "ahead_mip_only")
DETAIL_FIELDS = DETAIL_REJECTIONS + DETAIL_COUNTERS
LAP_FIELDS = frozenset(COUNTERS + RUNTIME_COUNTERS + CACHE_COUNTERS + REJECTIONS
                       + DETAIL_FIELDS + FRAME_COUNTERS)


def activation(text):
    """Cumulative engine work, including startup. Never infer activity from a requested setting."""
    latest, runtime, reasons, decisions = {}, {}, {}, {}
    frame, detail = {}, {}
    for line in text.splitlines():
        if "frame work activity" in line or "shader barrier producer scope" in line:
            barrier = "shader barrier producer scope" in line
            keys = BARRIER_FIELDS if barrier else FRAME_COUNTERS
            plain = re.sub(r"\x1b\[[\d;]*m", "", line)
            fields = dict(re.findall(r"\b(\w+)=(\d+)\b", plain))
            require(all(k in fields for k in keys), "incomplete frame work sample")
            for key in keys:
                name = "barrier_" + key if barrier else key
                value = int(fields[key])
                require(value >= frame.get(name, 0), f"{name} counter reset or mixed logs")
                frame[name] = value
        if "runtime activity" in line:
            plain = re.sub(r"\x1b\[[\d;]*m", "", line)
            fields = dict(re.findall(r"\b(\w+)=(\d+)\b", plain))
            require(all(k in fields for k in RUNTIME_COUNTERS), "incomplete runtime sample")
            extended = CACHE_COUNTERS + REJECTIONS
            if any(k in fields for k in DETAIL_FIELDS) or detail:
                require(all(k in fields for k in DETAIL_FIELDS + extended), "incomplete runtime detail")
                require(not runtime or detail, "mixed runtime detail versions")
                update = {k: int(fields[k]) for k in DETAIL_COUNTERS}
                require(all(update[k] >= detail.get(k, 0) for k in update), "runtime detail reset")
                detail = update
            current = {k: int(fields[k]) for k in RUNTIME_COUNTERS}
            if any(k in fields for k in extended):
                require(all(k in fields for k in extended), "incomplete cache counters")
                current.update({k: int(fields[k]) for k in CACHE_COUNTERS})
                keys = REJECTIONS + (DETAIL_REJECTIONS if detail else ())
                new = {k: int(fields[k]) for k in keys}
                require(all(new[k] >= decisions.get(k, 0) for k in new), "decision counters reset")
                decisions = new
            if runtime:
                require(current.keys() == runtime.keys(), "mixed runtime counter versions")
            require(all(current[k] >= runtime.get(k, 0) for k in current), "runtime counters reset")
            runtime = current
            reasons = {k: v for k, v in re.findall(r"\b(\w+) \(([^()]+)\)", plain)
                       if runtime.get(k) == 0}
        if "optimization work" not in line:
            continue
        plain = re.sub(r"\x1b\[[\d;]*m", "", line)
        fields = dict(re.findall(r"\b(\w+)=(\d+)\b", plain))
        require(all(k in fields for k in COUNTERS), "incomplete optimization sample")
        current = {k: int(fields[k]) for k in COUNTERS}
        require(all(current[k] >= latest.get(k, 0) for k in COUNTERS), "counter reset or mixed logs")
        latest = current
    # Older builds do not emit runtime samples. Missing is distinct from zero.
    if latest and runtime:
        latest.update(runtime)
    if decisions:
        for path in GATES.keys() | (DETAIL_GATES.keys() if detail else set()):
            if latest.get(path, detail.get(path)) == 0:
                keys = GATES.get(path, ()) + (DETAIL_GATES.get(path, ()) if detail else ())
                observed = [f"{k}={decisions[k]}" for k in keys if decisions[k]]
                reasons[path] = ", ".join(observed) if observed else "no calls reached this check"
        if not runtime["packed_hits"]:
            reasons["packed_hits"] = "no matching snapshot hit, check the next launch"
        if not detail and not runtime["ahead_upload_bytes"]:
            reasons["ahead_upload_bytes"] = "no ready first-use prefix overlapping unread uploads or disabled"
    # Extra counters include manual inspection, misses and fallback paths.
    # Require them explicitly, never penalize a run for zero fallback events.
    inactive = [k for k, n in latest.items() if not n]
    if latest:
        latest.update(frame)
        latest.update(detail)
    return {"totals": latest, "inactive": inactive,
            "reasons": reasons, "decisions": decisions}


def lap_activity(text, start, end):
    """Report only observed changes inside the lap. Keep the opening partial report separate."""
    first, last, samples = {}, {}, Counter()
    excluded = other = boundary_other = overflow = reports = 0
    labels = Counter()
    include_rows = False
    for line in text.splitlines():
        if not any(s in line for s in ("pipeline skips in interval", "top skipped pipeline",
                                       "runtime activity", "frame work activity", "optimization work")):
            continue
        plain = re.sub(r"\x1b\[[\d;]*m", "", line)
        try:
            date = datetime.fromisoformat(plain.split()[0].replace("Z", "+00:00"))
        except ValueError:
            continue
        if date.tzinfo is None or not start < date.timestamp() * 1000 <= end:
            continue
        fields = {k: int(v) for k, v in re.findall(r"\b(\w+)=(\d+)(?=\s|$)", plain)}
        if "pipeline skips in interval" in plain:
            require({"excluded", "other", "overflow_keys"} <= fields.keys(), "incomplete skip report")
            include_rows = reports > 0
            reports += 1
            overflow = max(overflow, fields["overflow_keys"])
            if include_rows:
                excluded += fields["excluded"]
                other += fields["other"]
            else:
                boundary_other = fields["other"]
        elif "top skipped pipeline" in plain:
            # Only the top eight are printed. Never use their sum as the interval total.
            match = re.search(r'exclusion="([^"]+)"', plain)
            if include_rows and match and match[1] != "none" and 'reason="refused"' in plain:
                require("count" in fields, "missing excluded pipeline count")
                labels[match[1]] += fields["count"]
        else:
            for name, value in fields.items():
                if name not in LAP_FIELDS:
                    continue
                require(value >= last.get(name, 0), f"{name} counter reset inside lap")
                first.setdefault(name, value)
                last[name] = value
                samples[name] += 1
    skips = None
    if reports > 1:
        skips = dict(intervals=reports - 1, excluded=excluded, other=other,
                     boundary_other=boundary_other, overflow_keys=overflow,
                     top_exclusions=dict(labels.most_common(8)))
    return {"skips": skips, "deltas": {k: last[k] - v for k, v in first.items() if samples[k] > 1}}


def activity_log(folder, hashes, window=None):
    paths = [p for p in (folder / "stderr.log", folder / "stdout.log") if p.is_file()]
    paths.extend(folder.glob("run-*.log"))
    paths.extend(folder.glob("run-*.log.err"))
    found = []
    for path in paths:
        data = path.read_bytes()
        if b"optimization work" in data:
            hashes[path.name] = hashlib.sha256(data).hexdigest()
            text = data.decode("utf-8-sig", errors="replace")
            work = activation(text)
            if window:
                work["lap"] = lap_activity(text, *window)
            found.append(work)
    require(len(found) <= 1, "ambiguous optimization logs")
    return found[0] if found else activation("")


def load_run(folder):
    hashes = {}
    cli = (folder / "profile.txt").is_file()
    require(not (cli and list(folder.glob("settings*.txt"))), "ambiguous settings files")
    config, output = settings(read_one(folder, "profile.txt" if cli else "settings*.txt", hashes), cli)
    start, end, config["route"] = lap(
        read_one(folder, "tp-log.txt", hashes), read_one(folder, "done.txt", hashes)
    )
    speed, height = re.search(r"speed=([\d.]+), up ([-\d.]+)", config["route"]).groups()
    require(
        math.isclose(float(speed), float(config.get("JAXE_DRIVE_SPEED", 20)), rel_tol=1e-6)
        and math.isclose(float(height), float(config.get("JAXE_DRIVE_UP", 6)), rel_tol=1e-6),
        "recorded route differs from effective settings",
    )
    perf_dir = folder / "logs" if cli and (folder / "logs").is_dir() else folder
    result = score(read_one(perf_dir, "perf*.csv", hashes), start, end)
    work = activity_log(folder, hashes, (start, end))
    blockers = [
        key
        for key in (
            "JAXE_GPU_TIMING",
            "JAXE_CARD_TIMES",
            "JAXE_STACKS",
            "JAXE_CULL_TRACE",
            "JAXE_UPLOAD_JOURNAL",
            "JAXE_VRAM_TRACE",
            "JAXE_EMIT_DUMP",
            "JAXE_DRIVE_STEP",
        )
        if key in config
    ]
    if result["shader_misses"] or result["pipelines_peak"]:
        blockers.append("shader activity during warm measurement")
    if "DEBUG MODE" in config.get("preset", ""):
        blockers.append("debug mode")
    return (
        config,
        output,
        {
            "start_ms": start,
            "end_ms": end,
            "sha256": hashes,
            "metrics": result,
            "activity": work,
            "blockers": blockers,
            "redacted": output is None or "<redacted>" in config.values(),
        },
    )


def differences(a, b):
    return {k for k in a.keys() | b.keys() if a.get(k) != b.get(k)}


def assess(runs):
    arms = [[v["metrics"] for k, v in runs.items() if k.startswith(side)] for side in "AB"]
    summary = {}
    failures, review = [], []
    for name, run in runs.items():
        work = run.get("activity")
        if name.startswith("B") and work:
            if not work["totals"]:
                review.append(f"{name} missing optimization counters")
            elif inactive := [k for k in work["inactive"] if k != "classified_drops"]:
                review.append(f"{name} inactive paths: {', '.join(inactive)}")
    if any(run.get("redacted") for run in runs.values()):
        review.append("redacted settings or paths require independent verification of run pairing and setup")
    for key in arms[0][0]:
        a, b = [[x[key] for x in arm] for arm in arms]
        groups = [a, b]
        summary[key] = {
            side: {"median": median(group), "min": min(group), "max": max(group)}
            for side, group in zip("AB", groups)
        }
        block_deltas = [median(b[i : i + 2]) - median(a[i : i + 2]) for i in range(0, len(a), 2)]
        summary[key].update(block_deltas=block_deltas, baseline_range=max(a) - min(a))
    for key, limit in LIMITS.items():
        a, b = [summary[key][s]["median"] for s in "AB"]
        loss = 100 * (b - a) / a * (-1 if key == "fps" else 1)
        summary[key]["loss_pct"] = loss
        if loss > limit + 1e-9:
            failures.append(key)
        elif any(
            100 * (max(x[key] for x in arm) - min(x[key] for x in arm)) > limit * median(x[key] for x in arm)
            for arm in arms
        ):
            review.append(f"wide spread in {key}")
    for key, limit in HITCHES.items():
        totals = [sum(x[key] for x in arm) for arm in arms]
        rates = [60 * total / sum(x["seconds"] for x in arm) for total, arm in zip(totals, arms)]
        summary[key].update(
            total_A=totals[0],
            total_B=totals[1],
            rate_A=rates[0],
            rate_B=rates[1],
            extra_per_min=rates[1] - rates[0],
        )
        breached = totals[1] > totals[0] if key == "h500" else rates[1] - rates[0] > limit + 1e-9
        if breached:
            failures.append(key)
        elif totals[1] > totals[0]:
            review.append(f"additional {key} events within budget")
    for key in ("over_budget_rows", "dropped_peak"):
        if summary[key]["B"]["max"] > summary[key]["A"]["max"]:
            review.append(f"increased {key}")
    for key in ("vram_peak_mib", "vram_median_mib"):
        row = summary[key]
        if row["B"]["median"] - row["A"]["median"] > row["baseline_range"]:
            review.append(f"increased {key} beyond baseline spread")
    if summary["max_ms"]["B"]["max"] > max(100, 1.15 * summary["max_ms"]["A"]["max"]):
        review.append("worse single stall")
    if any(summary["boundary_max_ms"][s]["max"] >= 100 for s in "AB"):
        review.append("stall in a boundary row")
    status = "REGRESSION" if failures else "REVIEW" if review else "TIMING_CLEAR"
    return {"status": status, "failures": failures, "review": review, "summary": summary, "runs": runs}


def compare(root, variable):
    require(variable == "engine" or re.fullmatch(r"JAXE_[A-Z0-9_]+", variable), "invalid variable")
    entries = {p.name for p in root.iterdir() if p.is_dir()}
    require(
        entries in (set(ORDER), set(ORDER[:4])), "expected exactly A1,B1,B2,A2 and optionally A3,B3,B4,A4"
    )
    configs, outputs, runs = {}, set(), {}
    last = 0
    for name in ORDER[: len(entries)]:
        try:
            config, output, run = load_run(root / name)
            require(not run["blockers"], ", ".join(run["blockers"]))
            require(
                run["start_ms"] > last and output not in outputs,
                "overlap, reused run or incorrect ABBA order",
            )
            last = run["end_ms"]
            if output is not None:
                outputs.add(output)
            side = name[0]
            require(not differences(configs.setdefault(side, config), config), "settings changed within arm")
            runs[name] = run
        except (ValueError, OSError, csv.Error, OverflowError) as exc:
            raise ValueError(f"{name}: {exc}") from exc
    require(
        differences(configs["A"], configs["B"]) == {variable}, "expected only the declared change across arms"
    )
    return dict(
        variable=variable,
        route=configs["A"]["route"],
        engines={k: v["engine"] for k, v in configs.items()},
        **assess(runs),
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path)
    parser.add_argument("--variable", default="engine", help="engine or one effective JAXE_* switch")
    parser.add_argument(
        "--inspect", action="store_true", help="diagnostics for one run, always requires review"
    )
    parser.add_argument("--activity", action="store_true", help="check execution counters in one run folder")
    keys = COUNTERS + RUNTIME_COUNTERS + CACHE_COUNTERS + FRAME_COUNTERS + BARRIER_COUNTERS + DETAIL_COUNTERS
    parser.add_argument("--require", action="append", choices=keys, default=[])
    args = parser.parse_args()
    try:
        if args.activity:
            work = activity_log(args.root, {})
            require(work["totals"], "missing optimization counters")
            for key in args.require:
                require(key in work["totals"], f"{key} was not measured")
                require(work["totals"][key] > 0, work["reasons"].get(key, f"{key} was inactive"))
            print(json.dumps(work, indent=2))
            return 0
        require(not args.require, "--require needs --activity")
        if args.inspect:
            config, _, run = load_run(args.root)
            report = dict(status="REVIEW", engine=config["engine"], route=config["route"], **run)
        else:
            report = compare(args.root, args.variable)
    except (ValueError, OSError, csv.Error, OverflowError) as exc:
        report = {"status": "INVALID", "reason": str(exc)}
    print(json.dumps(report, indent=2, allow_nan=False))
    return EXIT[report["status"]]


if __name__ == "__main__":
    raise SystemExit(main())
