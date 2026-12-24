"""usage: fpsline.py <run log.err> [from HH:MM:SS]   the 5-second fps values, slow stretches with what the frame waited on"""
import re, sys
sys.stdout.reconfigure(encoding="utf-8")
t0 = sys.argv[2] if len(sys.argv) > 2 else ""
rows = []
for l in open(sys.argv[1], encoding="utf8", errors="replace"):
    l = re.sub(r"\x1b\[[0-9;]*m", "", l)
    if " fps, " in l and l[11:19] >= t0:
        m = re.search(r"host: ([\d.]+) fps, ([\d.]+) ms/frame \(([\d.]+) ms preparing.*?; ([\d.]+) ms waiting for the GPU", l)
        if m: rows.append((l[11:19], *map(float, m.groups()), l))
print(" ".join(f"{r[1]:.0f}" for r in rows))
for r in rows:
    if r[1] < 16: print(r[0], f"{r[1]} fps  prep {r[3]} ms  gpu wait {r[4]} ms ", re.sub(r".*?draws/frame; ", "", r[5]).strip()[:420])
