"""usage: waits.py <run log.err> [from HH:MM:SS]   pipelines a title thread waited for, and the unexplained long frames"""
import collections, re, sys
sys.stdout.reconfigure(encoding="utf-8")
t0 = sys.argv[2] if len(sys.argv) > 2 else ""
wait, sig, frames = {}, collections.Counter(), []
for l in open(sys.argv[1], encoding="utf8", errors="replace"):
    l = re.sub(r"\x1b\[[0-9;]*m", "", l)
    if l[11:19] < t0: continue
    if m := re.search(r"long wait on a title thread frame=(\d+) ms=([\d.]+) pipeline=(\S+)", l):
        k = m[3]; wait[k] = max(wait.get(k, (0, ""))[0], float(m[2])), l[11:19]
    if m := re.search(r"hitch attribution .*interval_us=(\d+) signal=(\S+).*?phase=\"?(\w*)", l):
        sig[m[2], m[3]] += int(m[1]) / 1000; frames.append((int(m[1]) / 1000, l[11:19], m[2], m[3]))
print(f"{len(wait)} pipelines waited for, longest each summed {sum(v[0] for v in wait.values())/1000:.1f} s")
for k, (ms, at) in sorted(wait.items(), key=lambda x: -x[1][0])[:25]: print(f"  {at} {ms:8.0f} ms {k}")
print("hitches, ms by signal and phase:", [(k, round(v)) for k, v in sig.most_common(8)])
for f in sorted(frames, reverse=True)[:12]: print("  ", *f)
