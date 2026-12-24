"""Average the engine's sampled GPU zones: gpuprof.py <run .log.err> [from HH:MM:SS UTC] [to] [top N]"""
import collections, re, sys
path, a, b, top = sys.argv[1], *(sys.argv[2:] + ["00:00:00", "99", "26"][len(sys.argv) - 2:])
sys.stdout.reconfigure(encoding="utf-8")
z, n = collections.defaultdict(float), collections.Counter()
for l in open(path, encoding="utf8", errors="replace"):
    l = re.sub(r"\x1b\[[0-9;]*m", "", l)
    if "sampled GPU ms" not in l or not a <= l[11:19] <= b:
        continue
    q = (re.search(r"queue=(\w+)", l) or [0, "?"])[1]
    body = l.split("top zones: ", 1)[-1]
    n[q] += 1
    for name, ms in re.findall(r"(?:^|, )((?:title|layer|draws|compute|indirect|dispatch|copy)[^,]*?(?:\[[^\]]*\])?) ([\d.]+)(?=,|\s|$)", body):
        z[q, name] += float(ms)
print("samples per queue", dict(n))
for (q, name), ms in sorted(z.items(), key=lambda x: -x[1] / n[x[0][0]])[:int(top)]:
    print(f"q{q} {ms / n[q]:7.2f} ms  {name}")
