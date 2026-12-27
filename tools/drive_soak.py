"""Compare RAM and VRAM at matching lap endpoints of a multi-lap Jaxe drive."""
import argparse
import csv
import json
from pathlib import Path
import re
from statistics import median


def measure(log, samples, limits=(128, 128), *, require_settled=False):
    if "DEATH/RESPAWN" in log:
        raise ValueError("Route interrupted by a respawn")
    markers = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
    count = len(markers) // 2
    expected = [(str(i), event) for i in range(1, count + 1) for event in ("start", "end")]
    if count < 3 or [(i, event) for i, event, _ in markers] != expected:
        raise ValueError("Need at least three complete, consecutive laps")
    stops = re.findall(r"settled lap (\d+) start=([\d.]+) end=([\d.]+)", log)
    if require_settled and [int(n) for n, _, _ in stops] != list(range(1, count+1)):
        raise ValueError("Missing or repeated settled window")
    times = [int(row["unix_ms"]) for row in samples]
    if any(b <= a for a, b in zip(times, times[1:])):
        raise ValueError("Sample timestamps must be strictly increasing")
    metrics = {"ram_private_mb": limits[0], "vram_used_mb": limits[1]}
    # Archived CSVs predate the separate process working set column.
    if any("working_set_mb" in row for row in samples):
        metrics["working_set_mb"] = limits[0]
    rows = []
    for i in range(count):
        start, end = [round(float(s) * 1000) for _, _, s in markers[2*i:2*i+2]]
        if end <= start or i and start < rows[-1]["end"] - 1:
            raise ValueError("Invalid lap order")
        sample_end = end
        if require_settled:
            left, sample_end = (round(float(v) * 1000) for v in stops[i][1:])
            if not start <= left <= sample_end - 6000 or not end - 2000 <= sample_end <= end:
                raise ValueError(f"Invalid settled window for lap {i+1}")
        tail = [row for row in samples if max(start, sample_end-5000) < int(row["unix_ms"]) <= sample_end]
        if require_settled and (len(tail) < 4
                or len({int(x["shader_cache_misses"]) for x in tail}) != 1
                or any(int(x["pipelines_making"]) or not float(x["fps"]) > 0 for x in tail)
                or int(tail[-1]["unix_ms"]) - int(tail[0]["unix_ms"]) < 2800):
            raise ValueError(f"Unsettled samples for lap {i+1}")
        if len(tail) < 2 or sample_end - int(tail[-1]["unix_ms"]) > 2000:
            raise ValueError(f"No usable endpoint for lap {i+1}")
        row = dict(lap=i+1, end=end, observed_ms=median(int(x["unix_ms"]) for x in tail))
        for key in metrics:
            values = [int(x[key]) for x in tail]
            if min(values) <= 0:
                raise ValueError(f"Missing memory reading for {key}")
            row[key] = median(values)
        rows.append(row)
    growth = {}
    for key, limit in metrics.items():
        values = [r[key] for r in rows]
        rate = median((v - values[i]) / (j - i) for j, v in enumerate(values) for i in range(j))
        hourly = median((v - values[i]) * 3_600_000 /
                        (rows[j]["observed_ms"] - rows[i]["observed_ms"])
                        for j, v in enumerate(values) for i in range(j))
        growth[key] = dict(mib_per_hour=hourly, percent_per_hour=100*hourly/values[0],
                           observed_seconds=(rows[-1]["observed_ms"]-rows[0]["observed_ms"])/1000,
                           delta=values[-1]-values[0], mib_per_lap=rate,
                           investigate=rate > 0 and values[-1]-values[0] > limit)
    return dict(laps=rows, growth=growth)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("drive", type=Path)
    p.add_argument("--ram", type=int, default=128, help="growth threshold in MiB")
    p.add_argument("--vram", type=int, default=128, help="growth threshold in MiB")
    p.add_argument("--settled", action="store_true", help="Require a verified idle stop each lap")
    args = p.parse_args()
    files = list((args.drive / "logs").glob("perf-*.csv"))
    if len(files) != 1 or (args.drive / "done.txt").read_text().strip() != "drive benchmark done":
        p.error("Expected one completed drive")
    with files[0].open(encoding="utf-8-sig", newline="") as stream:
        result = measure((args.drive / "tp-log.txt").read_text(encoding="utf-8-sig"),
                         list(csv.DictReader(stream)), (args.ram, args.vram), require_settled=args.settled)
    print(json.dumps(result, indent=2))
    raise SystemExit(int(any(v["investigate"] for v in result["growth"].values())))
