"""Check one warm, one-lap Jaxe comparison offline. Never launch, modify or upload."""

import argparse
import csv
import hashlib
import io
import json
import math
import re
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
        engine = re.fullmatch(r"engine=.+ sha256=([0-9a-fA-F]{64}) (.*)", lines[2])
        require(engine and "BENCHMARK RUN" in lines[1], "missing launcher benchmark or engine identity")
        result = {
            "machine": lines[0],
            "preset": lines[1],
            "engine": engine[1].lower(),
            "engineOptions": engine[2],
        }
        rest = lines[3:]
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
    result = score(read_one(folder / "logs" if cli else folder, "perf*.csv", hashes), start, end)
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
    if len(runs) < 8:
        review.append("one ABBA block only")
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
    args = parser.parse_args()
    try:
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
