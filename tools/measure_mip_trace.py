"""Summarize one diagnostic native flyby. Durations overlap, never add categories."""

import argparse
import csv
import json
import re
from bisect import bisect_left
from collections import Counter, defaultdict
from statistics import median
from typing import NamedTuple

MS = 1_000_000
SECOND = 1000 * MS
ALLOC = ("Heap", "Virtual", "Reuse")


class Event(NamedTuple):
    start: int
    end: int
    thread: int
    kind: str
    value: int
    cycles: int


def read_trace(lines):
    reader = csv.reader(lines)
    if next(reader, []) != "start_ns,end_ns,thread,kind,value,cycles".split(","):
        raise ValueError("unexpected trace header")
    rows = []
    for row in reader:
        if len(row) == 1 and (m := re.fullmatch(r"# events=(\d+) dropped=(\d+)", row[0])):
            if int(m[1]) != len(rows) or int(m[2]) or next(reader, None) is not None:
                raise ValueError("incomplete trace, dropped events or trailing data")
            return sorted(rows)
        if len(row) != 6:
            raise ValueError("malformed event")
        a, b, tid, kind, value, cycles = row
        event = Event(int(a), int(b), int(tid), kind, int(value), int(cycles))
        if not 0 <= event.start <= event.end:
            raise ValueError("invalid event times")
        rows.append(event)
    raise ValueError("missing trace footer")


def covered(events, lo, hi):
    """Union of sorted spans clipped to [lo, hi)."""
    total = 0
    for event in events:
        if event.start >= hi:
            break
        total += max(0, min(hi, event.end) - max(lo, event.start))
        lo = max(lo, event.end)
    return total / MS


def summarize(rows):
    by_kind, by_thread, releases, jobs = (defaultdict(list) for _ in range(4))
    for e in rows:
        by_kind[e.kind].append(e)
        if e.kind == "Release":
            releases[e.value].append(e)
        elif e.kind == "Enqueue":
            jobs[e.value].append(e)
        else:
            by_thread[e.thread, e.kind].append(e)
    ends = [e.end for e in by_kind["Present"]]
    if len(ends) < 2 or any(b <= a for a, b in zip(ends, ends[1:])):
        raise ValueError("expected ordered native Present intervals")
    textures = by_kind["Texture"]
    if not textures:
        raise ValueError("no texture sends")
    if len({e.thread for e in textures}) != 1 or any(
        b.start < a.end for a, b in zip(textures, textures[1:])
    ):
        raise ValueError("requires serialized texture sends on one submit worker")

    def explain(send, previous, result):
        workers = [e for e in by_thread[send.thread, "Worker"]
                   if e.start <= send.start and e.end >= send.end]
        if len(workers) != 1 or len(jobs[workers[0].value]) != 1:
            result["status"] = "missing or ambiguous FIFO job"
            return
        push, = jobs[workers[0].value]
        submits = [e for e in by_thread[push.thread, "Submit"]
                   if e.start <= push.start and e.end >= push.end]
        if len(submits) != 1 or push.start > workers[0].start:
            result["status"] = "missing or ambiguous producer"
            return
        before = submits[0].start
        result.update(status="matched", producer=push.thread,
                      before_submit_ms=max(0, before - previous) / MS, waits=[])
        for w in by_thread[push.thread, "Wait"]:
            lo, hi = max(w.start, previous), min(w.end, before)
            if hi <= lo:
                continue
            matches = [e for e in releases[w.value]
                       if e.thread != w.thread and w.start <= e.start < w.end]
            wait = dict(blocked_ms=(hi - lo) / MS, possible_releases=len(matches))
            result["waits"].append(wait)
            if len(matches) != 1:
                continue
            signal, = matches
            cutoff = max(lo, min(signal.start, hi))
            spans = {kind: covered(by_thread[signal.thread, kind], lo, cutoff)
                     for kind in (*ALLOC, "Storage", "Residency", "Fence", "Wait",
                                  "OtherWait", "CloseList")}
            wait.update(signaler=signal.thread, to_release_ms=(cutoff - lo) / MS,
                        resume_us=(w.end - signal.start) / 1000, signaler_ms=spans)

    intervals = []
    for previous, end in zip(ends, ends[1:]):
        left = bisect_left(textures, previous, key=lambda e: e.start)
        right = bisect_left(textures, end, key=lambda e: e.start)
        crossing = left and textures[left - 1].end > previous
        sends = textures[left - 1 if crossing else left:right]
        result = dict(end_s=end / SECOND, frame_ms=(end - previous) / MS,
                      texture_ms=covered(sends, previous, end),
                      regions=sum(e.value for e in sends))
        if not sends:
            result["status"] = "no send"
        elif crossing or sends[-1].end > end:
            result["status"] = "crossing"
        else:
            result["gap_ms"] = (sends[0].start - previous) / MS
        intervals.append((previous, sends[0] if sends else None, result))

    def peak(a, b):
        return max((e for _, _, e in intervals if a <= e["end_s"] < b),
                   key=lambda e: e["frame_ms"], default=None)

    fixed, control = peak(82, 82.3), peak(50, 51)
    heavy = []
    for previous, first, e in intervals:
        if "gap_ms" not in e:
            continue
        if 5 <= e["end_s"] < 93 and e["regions"] >= 2000:
            heavy.append(e)
        elif e is not fixed and e is not control:
            continue
        explain(first, previous, e)
    matched = [sum(sum(w["signaler_ms"][k] for k in ALLOC) for w in e["waits"])
               for e in heavy if e.get("waits") and all("signaler" in w for w in e["waits"])]
    totals = {k: dict(calls=len(by_kind[k]), bytes=sum(e.value for e in by_kind[k]),
                      cumulative_ms=sum(e.end - e.start for e in by_kind[k]) / MS)
              for k in (*ALLOC, "Storage")}
    return dict(intervals=len(intervals), events=Counter(e.kind for e in rows), totals=totals,
                primary=fixed, control=control, heavy=heavy, heavy_count=len(heavy),
                heavy_with_unique_releases=len(matched),
                matched_allocation_median_ms=median(matched) if matched else None)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trace")
    args = parser.parse_args()
    with open(args.trace, encoding="utf-8", newline="") as stream:
        print(json.dumps(summarize(read_trace(stream)), indent=2))
