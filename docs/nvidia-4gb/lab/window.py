"""Compare time windows of one run: window.py <perf csv> <gpu csv> name=HH:MM:SS-HH:MM:SS ... (local time)"""
import csv, datetime, statistics as st, sys
perf = [r for r in csv.DictReader(open(sys.argv[1], encoding="utf-8"))]
gpu = []
for l in open(sys.argv[2], encoding="utf-8"):
    c = l.strip().split(", ")
    try:
        gpu.append((datetime.datetime.strptime(c[0], "%Y/%m/%d %H:%M:%S.%f"), int(c[1].split()[0]), int(c[3].split()[0]), float(c[4].split()[0]), float(c[5])))
    except (ValueError, IndexError):
        pass
for w in sys.argv[3:]:
    name, span = w.split("=")
    a, b = (datetime.time.fromisoformat(x) for x in span.split("-"))
    rows = [r for r in perf if a <= datetime.datetime.fromtimestamp(int(r["unix_ms"]) / 1000).time() <= b]
    us = sorted(int(x) for r in rows for x in r["present_us"].split())
    g = [x for x in gpu if a <= x[0].time() <= b]
    if not us or not g:
        print(name, "no samples"); continue
    m = lambda i: st.median(x[i] for x in g)
    print(f"{name:14} fps {len(us) / (sum(us) / 1e6):6.2f} p50 {us[len(us) // 2] / 1000:6.1f} ms p95 {us[int(.95 * len(us))] / 1000:6.1f} | gpu_wait {st.mean(float(r['gpu_wait_ms']) for r in rows):5.1f} prep {st.mean(float(r['preparing_ms']) for r in rows):5.1f} cpu {st.mean(float(r['process_cpu_pct']) for r in rows):4.1f}% | util {m(1)}% clock {m(2)} MHz {m(3):.1f} W {m(4):.0f} C vram {rows[-1]['vram_used_mb']}/{rows[-1]['vram_budget_mb']}")
