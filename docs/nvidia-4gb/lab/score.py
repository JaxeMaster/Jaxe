"""Score one bench folder from raw present intervals inside the lap window. usage: score.py <bench dir> <perf csv> [gpu csv]"""
import csv, datetime, math, re, statistics, sys


def pct(v, q):  # nearest rank, as the repo's protocol asks
    return v[max(0, math.ceil(q * len(v)) - 1)]


def summarize(rows):
    us = sorted(int(x) for r in rows for x in r["present_us"].split())
    if not us:
        return None
    secs = sum(us) / 1e6
    ms = [x / 1000 for x in us]
    f = lambda k: [float(r[k]) for r in rows if r[k] not in ("", "NaN")]
    mean = lambda v: sum(v) / len(v) if v else float("nan")
    return {
        "frames": len(us), "secs": round(secs, 1), "fps": round(len(us) / secs, 2),
        "bench_avg_fps": round(mean(f("fps")), 2),
        "p50": pct(ms, .5), "p95": pct(ms, .95), "p99": pct(ms, .99), "p999": pct(ms, .999), "max": ms[-1],
        "over34ms_%": round(100 * sum(m > 34.4 for m in ms) / len(ms), 1),
        ">=50": sum(m >= 50 for m in ms), ">=100": sum(m >= 100 for m in ms), ">=500": sum(m >= 500 for m in ms),
        "prep": round(mean(f("preparing_ms")), 1), "gpu_wait": round(mean(f("gpu_wait_ms")), 1),
        "busy%": round(mean(f("card_busy_pct")), 1), "cpu%": round(mean(f("process_cpu_pct")), 1),
        "vram": f"{max(f('vram_used_mb')):.0f}/{min(f('vram_budget_mb')):.0f}", "shared": max(f("shared_used_mb")),
        "ram_free": min(f("pc_free_mb")), "draws": round(mean(f("draws"))), "dropped_max": max(f("dropped")),
        "misses": float(rows[-1]["shader_cache_misses"]) - float(rows[0]["shader_cache_misses"]),
    }


# nvidia-smi's clocks_event_reasons.active bits that slow the card.
REASONS = {0x4: "power cap", 0x8: "hw slowdown", 0x20: "sw thermal", 0x40: "hw thermal", 0x80: "power brake"}


def card(path, a, b):
    g = []
    for l in open(path, encoding="utf-8"):
        c = l.strip().split(", ")
        try:
            at = datetime.datetime.strptime(c[0], "%Y/%m/%d %H:%M:%S.%f").timestamp()
            g.append((at, int(c[1].split()[0]), int(c[3].split()[0]), float(c[4].split()[0]), float(c[5]), int(c[6], 16)))
        except (ValueError, IndexError):
            continue
    g = [x for x in g if a <= x[0] <= b]
    if not g:
        return "no card samples"
    m = lambda i: statistics.median(x[i] for x in g)
    why = {n: f"{100 * sum(bool(x[5] & k) for x in g) // len(g)}%" for k, n in REASONS.items() if any(x[5] & k for x in g)}
    return f"card: util {m(1)}% clock {m(2)} MHz (max {max(x[2] for x in g)}) power {m(3):.1f} W temp {m(4):.0f} C slowed by {why}"


def cpu(path, a, b):
    r = [x for x in csv.DictReader(open(path, encoding="utf-8")) if a <= datetime.datetime.fromisoformat(x["time"]).timestamp() <= b]
    if not r:
        return "no power samples"
    m = lambda k: statistics.median(float(x[k]) for x in r)
    return (f"cpu: {m('cpu_w'):.0f} W {m('cpu_ghz'):.2f} GHz busy {m('cpu_pct'):.0f}% | battery drain {m('discharge_w'):.1f} W, "
            f"{float(r[0]['remaining_wh']) - float(r[-1]['remaining_wh']):.2f} Wh lost")


def main(folder, path, smi=None, power=None):
    tp = open(f"{folder}/tp-log.txt", encoding="utf-8", errors="replace").read()
    start = re.search(r"lap 1 start(?:ed)? unix=([\d.]+)", tp)
    end = re.findall(r"(?:finished|stopped|failed).*unix=([\d.]+)", tp)
    rows = list(csv.DictReader(open(path, encoding="utf-8")))
    if not start:
        print("LAP NEVER STARTED"); print(tp[-1500:]); return
    a, b = float(start[1]) + 5, float(end[-1]) if end else math.inf
    s = summarize([r for r in rows if a <= float(r["unix_ms"]) / 1000 <= b])
    print("INCOMPLETE LAP" if not end else "lap ok", "|", " | ".join(f"{k} {v}" for k, v in (s or {}).items()))
    if smi:
        print("|", card(smi, a, b))
    if power:
        print("|", cpu(power, a, b))


if __name__ == "__main__":
    if sys.argv[1:] == ["test"]:
        base = dict.fromkeys(("fps preparing_ms gpu_wait_ms card_busy_pct process_cpu_pct vram_used_mb vram_budget_mb "
                              "shared_used_mb pc_free_mb draws dropped shader_cache_misses").split(), "1")
        s = summarize([{**base, "fps": "20", "present_us": "50000 " * 20}, {**base, "fps": "40", "present_us": "25000 " * 40}])
        assert s["fps"] == 30 and s["bench_avg_fps"] == 30 and s["p50"] == 25 and s["p95"] == 50 and s[">=50"] == 20, s
        print("ok")
    else:
        main(*sys.argv[1:5])
