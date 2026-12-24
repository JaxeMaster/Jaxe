"""usage: critpath.py <run log.err> [from HH:MM:SS] [to HH:MM:SS]   where a frame's time goes, per thread, in ms a frame (means over the seconds of the span)"""
import re, statistics as st, sys
sys.stdout.reconfigure(encoding="utf-8")
t0 = sys.argv[2] if len(sys.argv) > 2 else ""; t1 = sys.argv[3] if len(sys.argv) > 3 else "99"
num = r"([\d.]+)"
S = {k: [] for k in ("frame", "gpuwait", "prep", "draws", "take", "present", "run", "delay", "runlists", "recwait", "calls", "own", "land", "exec", "tex", "small", "card", "pieces", "sweep", "queue", "joinmost", "joinn", "joinms", "proc", "sys", "ghz")}
def put(**kw):
    for k, v in kw.items(): S[k].append(float(v))
for l in open(sys.argv[1], encoding="utf8", errors="replace"):
    l = re.sub(r"\x1b\[[0-9;]*m", "", l)
    if not t0 <= l[11:19] <= t1: continue
    if m := re.search(rf"host: {num} fps, {num} ms/frame \({num} ms preparing.*?; {num} ms waiting for the GPU.*?\), (\d+) draws", l):
        put(frame=m[2], prep=m[3], gpuwait=m[4], draws=m[5])
    elif m := re.search(rf"submit ahead .*?a frame over (\d+) frames: {num} title submissions \({num} lists\).*?title's threads {num} ms taking the lists, {num} ms waiting at present.*?jaxe-submit-ahead {num} ms running them, begun {num} ms", l):
        put(runlists=m[3], take=m[4], present=m[5], run=m[6], delay=m[7])
    elif m := re.search(rf"noted lists .*?a frame: (\d+) calls.*?, {num} streams made by the submitting thread, {num} ms", l):
        put(calls=m[1], own=m[2], recwait=m[3])
    elif m := re.search(rf"cpu profile ms/frame: .*?blocked/sweep {num} .*?pieces {num} tex {num} small {num} card {num} exec {num} .*?queue {num} join/most {num} land {num}", l):
        put(sweep=m[1], pieces=m[2], tex=m[3], small=m[4], card=m[5], exec=m[6], queue=m[7], joinmost=m[8], land=m[9])
    elif m := re.search(rf"joins ended (\d+), over 12 ms \d+, mean {num} ms", l):
        put(joinn=m[1], joinms=m[2])
    elif m := re.search(rf"process_cpu_pct=(\d+) system_cpu_pct=(\d+) cpu_est_ghz={num}", l):
        put(proc=m[1], sys=m[2], ghz=m[3])
a = {k: (st.mean(v) if v else float("nan")) for k, v in S.items()}
joins = sum(n * ms for n, ms in zip(S["joinn"], S["joinms"])); secs = 5.0 * len(S["joinn"])
print(f"frame {a['frame']:.1f} ms ({1000/a['frame']:.1f} fps), {a['draws']:.0f} draws, {a['calls']:.0f} list calls, {a['runlists']:.0f} submissions; PC {a['sys']:.0f} % busy, game {a['proc']:.0f} %, {a['ghz']:.2f} GHz")
print(f"title main thread: in task-graph joins {joins/secs*a['frame']/1000:.1f} ms ({sum(S['joinn'])/secs*a['frame']/1000:.0f} joins)" if joins else "title main thread: no join line")
print(f"title submit thread: waiting for recorded lists {a['recwait']:.1f} ({a['own']:.1f} lists a frame made by itself), detaching lists {a['take']:.1f}, waiting at present for jaxe-submit-ahead {a['present']:.1f}")
print(f"jaxe-submit-ahead: running {a['run']:.1f}, of it waiting for the card {a['gpuwait']:.1f}; a call begins {a['delay']:.1f} after it is queued")
print(f"  its stages: execute {a['exec']:.1f}, textures {a['tex']:.1f}, pieces {a['pieces']:.1f}, small {a['small']:.1f}, card before {a['card']:.1f}, sweep {a['sweep']:.1f}, queue {a['queue']:.1f}")
print(f"landing thread {a['land']:.1f} (own thread)")
