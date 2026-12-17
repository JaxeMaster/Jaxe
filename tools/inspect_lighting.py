"""Summarize sampled lighting changes around Jaxe's low-motion candidates."""
import argparse
import csv
import sys
import json
import re
from collections import defaultdict
from pathlib import Path


def windows(lines, shadow_updates=None, writers=None):
    decoder = json.JSONDecoder()
    rows = defaultdict(dict)
    events = {}
    for line in lines:
        if "lighting_probe:" not in line:
            continue
        if "candidate atlas writer (matching UAV binding)" in line and writers is not None:
            hit = re.search(r'\bhash="?(\w+)"? slot=(\d+) entry=(\d+) frame=(\d+)', line)
            if hit:
                writers.add((hit[1], int(hit[2]), int(hit[3]), int(hit[4])))
        elif "adjacent pixel update counts" in line and shadow_updates is not None:
            hit = re.search(r'\bframe=(\d+) key="?(\S+?)"? even=(\d+) odd=(\d+) pairs=(\d+) possible_stale=(true|false)', line)
            if hit:
                shadow_updates[int(hit[1])][hit[2]] = tuple(hit.groups()[2:])
        elif "candidate context" in line:
            hit = re.search(r"\bmiddle=(\d+) lag=(\d+)", line)
            if hit and "moving=false motion_sampled=true resets=[] failures=[]" in line:
                events[int(hit[1])] = (int(hit[2]), line[:19])
        elif "rolling sample" in line:
            hit = re.search(r"middle=(\d+) frame=(\d+)", line)
            if not hit or int(hit[1]) not in events or "values: {" not in line:
                continue
            try:
                values, _ = decoder.raw_decode(line.split("values: ", 1)[1])
            except ValueError:
                continue
            picture = re.search(r"picture: Some\(([^)]+)\)", line)
            if picture:
                values["picture"] = float(picture[1])
            rows[int(hit[1])][int(hit[2])] = values
    for middle, (lag, timestamp) in events.items():
        w = rows[middle]
        if all(n in w for n in (middle-lag, middle, middle+lag)):
            yield timestamp, middle, w[middle-lag], w[middle], w[middle+lag]


def changes(left, center, right):
    for key in sorted(left.keys() & center.keys() & right.keys()):
        if key not in ("picture", "fsr_in", "fsr_out") and not (
            key.startswith(("reflection_", "fg_atlas_", "fg_spec", "atlas_writer_"))
            and ("_rgb9e5" in key or "_fmt26_" in key)
        ):
            continue
        base = (left[key] + right[key]) / 2
        if base <= 1e-5 or abs(left[key] - right[key]) > base * 0.15:
            continue
        yield key, 100 * (center[key] / base - 1)


def bursts(lines, *, all_rolling=False):
    """Keep the per-frame signals, even if a failed bind vetoes a normal window."""
    decoder = json.JSONDecoder()
    pending = {}
    for line in lines:
        rolling = "AMD lighting: rolling sample" in line
        if not rolling and "AMD probe chain: dark burst" not in line:
            continue
        ids = re.search(r"\bmiddle=(\d+) frame=(\d+)", line)
        if not ids:
            continue
        middle, frame = map(int, ids.groups())
        if abs(frame - middle) > 1 and not (rolling and all_rolling):
            continue
        try:
            if rolling:
                row = {key: decoder.raw_decode(line.split(" " + field + ": ", 1)[1])[0]
                       for key, field in (("recorded", "chain"), ("failed", "failed"),
                                          ("samples", "values"))}
                row["rolling"] = True
                # Rolling samples use Rust Debug formatting. Preserve exact u64
                # digests (first tuple field) and submitted operation order.
                if " commands: {" in line:
                    row["commands"] = decoder.raw_decode(line.split(" commands: ", 1)[1])[0]
                if " light_samples: {" in line:
                    body = line.split(" light_samples: {", 1)[1].split("}", 1)[0]
                    row["fingerprints"] = {
                        name: int(digest) for name, digest in
                        re.findall(r'"([^"]+)": \((\d+), [^()]*\)', body)
                    }
                picture = re.search(r" picture: Some\(([^)]+)\)", line)
                if picture:
                    row["samples"]["picture"] = float(picture[1])
            else:
                row = {field: decoder.raw_decode(line.split(" " + field + "=", 1)[1])[0]
                       for field in ("recorded", "failed", "samples")}
            for key in ("changes", "writes", "commands", "fingerprints"):
                if f" {key}=" in line:
                    row[key] = decoder.raw_decode(line.split(f" {key}=", 1)[1])[0]
        except (ValueError, IndexError):
            continue
        _, rows = pending.setdefault(middle, (line.split(maxsplit=1)[0], {}))
        # Bursts own shared bindings. Merge supplemental rolling data in either
        # arrival order, preserving zero values and all failed binds.
        old = rows.get(frame, {})
        if rolling and old and not old.get("rolling"):
            row, old = old, row
        for key in ("samples", "changes", "writes", "failed", "recorded", "commands", "fingerprints"):
            row[key] = {**old.get(key, {}), **row.get(key, {})}
        rows[frame] = row
    for middle, (stamp, rows) in pending.items():
        yield stamp, middle, rows


def report_path(frame, row):
    values = row["samples"]
    fingerprints = row.get("fingerprints", {})
    last = {}
    commands = sorted(row.get("commands", {}))
    if commands:
        print(f"  Frame {frame} submitted operations")
        for cmd in commands:
            print("   ", cmd)
    # Submission order has priority over the record-time sequence number.
    order = {}
    for i, cmd in enumerate(commands):
        m = re.search(r"_dispatch(\d+)_(?:direct|indirect|out$)", cmd)
        if m:
            order[int(m[1])] = i

    def position(key):
        hit = re.search(r"_dispatch(\d+)_", key)
        if hit:
            seq = int(hit[1])
            return (order.get(seq, seq), seq)
        shader = key.split("_")[2]
        return (next((i for i, c in enumerate(commands) if shader + "_dispatch" in c), -1), 0)

    def stage(key):
        return key.split("_t1+")[0].split("_t0+")[0]

    bindings = []
    for key in values:
        m = re.search(r"_t(\d+)\+(\d+)_(buf\d+_off\d+_len\d+)_word_nonzero_(in|out)$", key)
        if m and key.startswith(("probe_inject_", "probe_filter_", "probe_writer_", "probe_response_", "probe_gather_")):
            bindings.append((key, m))
    watched = {m[3] for key, m in bindings if key.startswith("probe_response_") and m[1] == "1"
               and m[2] in ("1", "2")}
    for key, m in sorted(bindings, key=lambda pair: (position(pair[0]), pair[1][4] == "out")):
        buf = m[3]
        if buf not in watched:
            continue
        value = values[key]
        before = key.removesuffix("_out") + "_before"
        if m[4] == "in":
            if buf in last:
                prev = last[buf]
                exact = (fingerprints[key] != fingerprints[prev]
                         if key in fingerprints and prev in fingerprints else "unknown")
                print(f"  Frame {frame} {buf} {stage(prev)} -> {stage(key)} input "
                      f"{values[prev]:.1%} -> {value:.1%}, fingerprint changed {exact}")
        else:
            if before in values and buf in last and last[buf] in fingerprints and before in fingerprints:
                if fingerprints[before] != fingerprints[last[buf]]:
                    print(f"  Frame {frame} change before {stage(key)} on {buf}")
            if before in fingerprints and key in fingerprints:
                changed = fingerprints[before] != fingerprints[key]
                detail = f" from {values[before]:.1%} to {value:.1%}" if before in values else ""
                print(f"  Frame {frame} {stage(key)} {buf} changed during pass {changed}{detail}")
            last[buf] = key
    for key in (k for k, _ in sorted(bindings, key=lambda pair: position(pair[0]))):
        if not (key.startswith("probe_response_") and key.endswith("_word_nonzero_out")):
            continue
        sources = [k for k, m in bindings if stage(k) == stage(key) and m[4] == "in"
                   and m[1] == "1" and m[2] == "1"]
        if len(sources) == 1:
            print(f"  Frame {frame} {stage(key)} source -> output "
                  f"{values[sources[0]]:.1%} -> {values[key]:.1%}")


def probe_flow(row):
    """Match the two responsiveness dispatches by binding range, independent of recording order."""
    values = row["samples"]
    digests = row.get("fingerprints", {})
    bindings = {}
    for key in values:
        match = re.fullmatch(
            r"probe_(inject_6bb493a39685ddcc|filter_8cb27ccf2d50c606|response_51b2cf55e244b3f5"
            r"|gather_940c2635dc1312f4|gather_2dc364df5d3278b8)(?:_dispatch(\d+))?"
            r"_t(\d+\+\d+)_(buf\d+_off\d+_len\d+)_word_nonzero_(in|out|before)", key)
        if match:
            name, dispatch, view, span, edge = match.groups()
            bindings.setdefault((name, view, edge), []).append((key, span, dispatch))

    def only(name, view, edge, span=None, dispatch=None):
        hits = [b for b in bindings.get((name, view, edge), [])
                if (span is None or b[1] == span) and (dispatch is None or b[2] == dispatch)]
        return hits[0] if len(hits) == 1 else None

    def follows(left, right):
        if not left or not right or left[0] not in digests or right[0] not in digests:
            return None
        return int(left[1] == right[1] and digests[left[0]] == digests[right[0]])

    inject = only("inject_6bb493a39685ddcc", "1+11", "out")
    before = only("filter_8cb27ccf2d50c606", "1+10", "before")
    filtered = only("filter_8cb27ccf2d50c606", "1+10", "out")
    first = second = first_out = second_out = None
    response = "response_51b2cf55e244b3f5"
    if filtered:
        first = only(response, "1+1", "in", span=filtered[1])
    if first and first[2]:
        first_out = only(response, "1+2", "out", dispatch=first[2])
    if first_out:
        second = only(response, "1+1", "in", span=first_out[1])
    if second and second[2] and second[2] != first[2]:
        second_out = only(response, "1+2", "out", dispatch=second[2])
    links = [follows(inject, before), follows(filtered, first), follows(first_out, second),
             follows(second_out, only("gather_2dc364df5d3278b8", "0+46", "in")),
             follows(second_out, only("gather_940c2635dc1312f4", "0+46", "in"))]
    return dict(injected_words=values[inject[0]] if inject else None,
                filtered_words=values[filtered[0]] if filtered else None,
                response1_words=values[first_out[0]] if first_out else None,
                response2_words=values[second_out[0]] if second_out else None,
                buffer_links_checked=sum(x is not None for x in links),
                buffer_link_mismatches=links.count(0))


def history_events(lines, *, dips=False):
    """Deduplicate reports. Optionally select dips independently of GI counters."""
    prefix = "probe_stats_34fb51b8a0312e82_"
    snapshots = {}
    for stamp, middle, group in bursts(lines):
        for frame, row in group.items():
            current = snapshots.get(frame)
            if current is None or (row.get("commands") and not current[1].get("commands")):
                snapshots[frame] = (stamp, row)

    def signal(values, start, end):
        keys = [k for k in values if k.startswith(start) and k.endswith(end)]
        return values[keys[0]] if len(keys) == 1 else None

    def reuse(v):
        active = v.get(prefix+"active")
        count = v.get(prefix+"blended")
        return count / active if active and count is not None and count <= active else None

    def delta(a, b):
        return round(100*(b/a-1), 2) if a and b is not None else None

    for frame, (stamp, row) in sorted(snapshots.items()):
        if frame-1 not in snapshots:
            continue
        a = snapshots[frame-1][1]["samples"]
        b = row["samples"]
        before, now = reuse(a), reuse(b)
        if dips:
            if frame+1 not in snapshots:
                continue
            triplet = [snapshots[i][1] for i in (frame-1, frame, frame+1)]
            if any(r.get("failed") or r["samples"].get("history_reset") != 0
                   or not 0 <= r["samples"].get("motion_px", -1) <= 0.25
                   or not r["samples"].get("fsr_in", 0) > 0 for r in triplet):
                continue
            c = triplet[2]["samples"]
            if b["fsr_in"] > 0.8 * min(a["fsr_in"], c["fsr_in"]):
                continue
        elif before is None or now is None or before < 0.8 or now > 0.35:
            continue
        fg = "fg_diffuse_940c2635dc1312f4_"
        gi = "probe_temporal_34fb51b8a0312e82_t1+22_"
        inj = "probe_inject_6bb493a39685ddcc_t1+14_"
        buf = [k for k in b if k.startswith("probe_filter_8cb27ccf2d50c606_")
               and "_t1+10_" in k and k.endswith("_word_nonzero_out")]
        src = buf[0][:-3] if len(buf) == 1 else ""
        entry = dict(frame=frame, reported_utc=stamp, submission_trace=int(bool(row.get("commands"))),
                     motion_px=b.get("motion_px"), fsr_reset=b.get("history_reset"),
                     reuse_before_pct=round(100*before, 3) if before is not None else None,
                     reuse_pct=round(100*now, 3) if now is not None else None,
                     injection_delta_pct=delta(signal(a, inj, "_out"),signal(b, inj, "_out")),
                     response_before=b.get(src+"before"), response_after=b.get(src+"out"),
                     gather_delta_pct=delta(signal(a,fg,"_out"),signal(b,fg,"_out")),
                     temporal_delta_pct=delta(signal(a,gi,"_out"),signal(b,gi,"_out")),
                     fsr_in_delta_pct=delta(a.get("fsr_in"),b.get("fsr_in")),
                     picture_delta_pct=delta(a.get("picture"),b.get("picture")))
        if dips:
            entry.update(fsr_before=a["fsr_in"], fsr_now=b["fsr_in"], fsr_after=c["fsr_in"],
                         picture_after=c.get("picture"),
                         ray_changes=sum(x[1] for x in row.get("changes", {}).values()
                                         if isinstance(x, list) and len(x) >= 2)
                         if row.get("changes") else None)
        for key in ("active","blended","tested_taps","usable_taps","bad_exposure","zero_cap",
                    "normal_off","normal_low","depth_low","ao_low","rough_ramp_low","rough_scale_low",
                    "material_low","spec_scale_low","short_history","cap_one","confidence_invalid",
                    "parallax_high","rough_enabled","weight_valid","static_candidate","static_guarded"):
            entry[key] = b.get(prefix+key)
        for label, snapshot in (("prior_", snapshots[frame-1][1]), ("", row)):
            entry.update({label+k: value for k, value in probe_flow(snapshot).items()})
        # A match only establishes equality of sampled bytes. Never infer
        # resource identity or a match from two absent readbacks.
        fingerprints = row.get("fingerprints", {})
        temporal = "probe_temporal_34fb51b8a0312e82_t1+6_fmt62_"
        source = signal(fingerprints, temporal, "_in")
        for bucket in (0, 1, 15):
            entry[f"temporal_age_{bucket}"] = signal(b, temporal, f"_in_age_nibble{bucket}")
        for shader in ("940c2635dc1312f4", "2dc364df5d3278b8"):
            label = "fg_" + shader[:4]
            meta = f"fg_no_reservoir_{shader}_t1+11_fmt62_"
            output = signal(fingerprints, meta, "_out")
            entry[label+"_metadata_match"] = (int(source == output)
                if source is not None and output is not None else None)
            entry[label+"_exponent"] = signal(b, "probe_gather_"+shader, "_constants_in_age_exponent")
            for key in ("selected", "age_max", "age_invalid", "age_low"):
                entry[label+"_"+key] = b.get(f"probe_stats_{shader}_{key}")
            for bucket in (0, 1, 15):
                entry[f"{label}_age_{bucket}"] = signal(b, meta, f"_out_age_nibble{bucket}")
        yield entry


def summarize(lines):
    totals = defaultdict(int)
    dips = set()
    worst = 0.0
    times = []
    gpu_times = []
    drops = set()
    guarded = {}
    severe_available = False
    measured = set()
    bound = set()
    tested = set()
    filter_counts = defaultdict(int)
    for line in lines:
        if "AMD temporal GI: history reuse fell" in line:
            f = re.search(r"\bframe=(\d+)", line)
            if f:
                drops.add(f[1])
                n = re.search(r'"probe_stats_34fb51b8a0312e82_static_guarded":\s*([\d.eE+-]+)', line)
                if n:
                    guarded[f[1]] = int(float(n[1]))
        elif "AMD lighting: using instrumented shader" in line:
            m = re.search(r'hash="?(\w{16})', line)
            if m:
                bound.add(m[1])
        elif "AMD reflection filter GPU results" in line:
            for k, v in re.findall(r"\b(samples|ran|candidates|rejected|clamped)=(\d+)", line):
                filter_counts[k] += int(v)
        elif "AMD lighting: sampled frames" in line:
            for k, v in re.findall(r"\b(samples|busy|candidates|severe)=(\d+)", line):
                totals[k] += int(v)
                severe_available |= k == "severe"
            peak = re.search(r"\bworst_dark=([0-9.eE+-]+)", line)
            if peak:
                worst = max(worst, float(peak[1]))
        elif "AMD probe chain: dark burst" in line:
            m = re.search(r"\bmiddle=(\d+)", line)
            if m:
                dips.add(int(m[1]))
                measured.update(re.findall(r'"probe_stats_([\da-f]{16})_', line))
                tested.update(hash_id for hash_id, count in re.findall(
                    r'"probe_exec_([\da-f]{16})_dispatch\d+_cs_invocations":\s*([\d.eE+-]+)', line)
                    if float(count) > 0)
        elif "AMD lighting: shader failures" in line:
            for k, v in re.findall(r"\b(missed|pool_full|irradiance_full|read_failed|no_output)=(\d+)", line):
                totals[k] += int(v)
        elif " fps," in line:
            m = re.search(r"([\d.]+) ms/frame", line)
            if m:
                times.append(float(m[1]))
                gpu = re.search(r"([\d.]+) ms on the GPU", line)
                if gpu and float(gpu[1]) > 0:
                    gpu_times.append(float(gpu[1]))
    samples = totals["samples"]
    if bound:
        print("Instrumented shaders selected", ", ".join(sorted(bound)))
    if drops:
        print("History reuse drops", len(drops), "with guard applied", sum(n > 0 for n in guarded.values()),
              "guarded pixel samples", sum(guarded.values()) if guarded else "unknown")
    if measured:
        print("Paired shader counter snapshots available in bursts", ", ".join(sorted(measured)))
    if tested:
        print("Nonzero compute invocations observed in bursts", ", ".join(sorted(tested)))
    if filter_counts:
        print("Reflection filter totals", dict(filter_counts))
    print("Sampled frames", samples, "busy", totals["busy"], "candidates", totals["candidates"])
    events = totals["severe"] if severe_available else len(dips)
    label = "Severe dark events" if severe_available else "Logged dark bursts"
    rate = f"{1000 * events / samples:.2f}" if samples else "unknown"
    print(label, events, "per 1000 sampled frames", rate)
    if severe_available:
        print(f"Worst dark event peak {worst:.4f}")
    if times:
        print(f"Mean reported frame time {sum(times)/len(times):.2f} ms over {len(times)} reports")
    if gpu_times:
        print(f"Mean reported GPU wait {sum(gpu_times)/len(gpu_times):.2f} ms over {len(gpu_times)} timed reports")
    elif times:
        print("GPU wait unavailable")
    print("Readback counters", {k: totals[k] for k in ("missed", "pool_full", "irradiance_full", "no_output", "read_failed")
                                if k in totals})


def report_signals(n, values, previous):
    # All comparisons are within the same binding and adjacent submission frames.
    if "reflection_filter_ran" in values:
        counts = [values.get("reflection_filter_" + k, "?")
                  for k in ("ran", "candidates", "rejected", "clamped")]
        print(f"  Frame {n} GPU ran/candidates/rejected/clamped", *counts)
    slices = sorted(k for k in values if k.startswith("tile_lights_slice") and k.endswith("_empty"))
    if slices:
        changes = [(values[k] - previous[k], k) for k in slices if k in previous]
        biggest = max(changes, key=lambda x: abs(x[0])) if changes else None
        delta = f"{biggest[1]} {biggest[0]:+.1%}" if biggest else "no matching previous slice"
        print(f"  Frame {n} {len(slices)} light slices, largest empty-tile change {delta}")
    planes = [k for k in values if k.startswith("tile_lights_") and "_out_slice" in k
              and k.endswith("_zero") and k in previous]
    if planes:
        biggest = max(planes, key=lambda k: abs(values[k] - previous[k]))
        print(f"  Frame {n} {len(planes)} planes, largest zero-word change "
              f"{biggest} {values[biggest]-previous[biggest]:+.1%}")
    history = "probe_stats_34fb51b8a0312e82_"
    for hits, total in (("usable_taps", "tested_taps"), ("spec_usable", "spec_tested"),
                        ("blended", "active"), ("half_cleared", "clear_even")):
        denom = values.get(history + total)
        if denom and history + hits in values:
            print(f"  Frame {n} {hits}/{total} {values[history+hits]/denom:.1%}")
    for key, value in values.items():
        if key.endswith("_changed_tiles"):
            changed = [i for i in range(16) if int(value) & (1 << i)]
            print(f"  Frame {n} changed strips in tiles {changed} {key}")
        if key.startswith("reflection_spatial_") and key.endswith("_hits"):
            base = key[:-5]
            print(f"  Frame {n} guide {base} hits {value:.1%} misses {values.get(base+'_misses', '?')} "
                  f"negative {values.get(base+'_negative', '?')} nonfinite {values.get(base+'_nonfinite', '?')}")
        if key.startswith("reflection_spatial_") and "_t1+8_fmt26_" in key and key.endswith("_in"):
            prefix = key.split("_t1+")[0]
            target = next((k for k in values if k.startswith(prefix + "_t1+9_fmt26_") and k.endswith("_out")), None)
            if target and key in previous and target in previous and min(previous[key], previous[target]) > 0:
                print(f"  Frame {n} {prefix} input {value/previous[key]-1:+.1%} "
                      f"output {values[target]/previous[target]-1:+.1%}")
            output_size = re.search(r"_(\d+)x(\d+)_", target or "")
            input_size = re.search(r"_(\d+)x(\d+)_", key)
            if output_size and input_size:
                mode = "full-size" if input_size.groups() == output_size.groups() else "scaled"
                print(f"  Frame {n} {prefix} {mode} spatial input {input_size[0]} output {output_size[0]}")


def report_burst(stamp, middle, rows):
    label = "rolling candidate" if rows.get(middle, {}).get("rolling") else "dark burst"
    print(stamp, label, "at frame", middle, "(previous / event / next)")
    frames = [rows.get(n, {}) for n in range(middle - 1, middle + 2)]
    for n, row in enumerate(frames, middle - 1):
        if not row:
            print(f"  Frame {n} missing")
            continue
        for key, (total, changed, *words) in row.get("changes", {}).items():
            print(f"  Frame {n} ray records changed {changed}/{total} by word {words} {key}")
        for key, changed in row.get("writes", {}).items():
            print(f"  Frame {n} strip changed during dispatch {bool(changed)} {key}")
        values = row["samples"]
        report_signals(n, values, rows.get(n-1, {}).get("samples", {}))
        report_path(n, row)
        for key, value in values.items():
            dispatch = re.match(r"probe_response_.*?_dispatch([0-9]+)_", key)
            if dispatch and key.endswith("_out"):
                before = values.get(key[:-4] + "_before")
                old = "?" if before is None else f"{before:.1%}"
                for strip in range(4):
                    suffix = f"_strip{strip}_set_bits"
                    first, last = values.get(key[:-4]+"_before"+suffix), values.get(key+suffix)
                    if first is not None and last is not None:
                        lanes = [values.get(key+f"_strip{strip}_byte{i}") for i in range(4)]
                        print(f"    dispatch {dispatch[1]} strip {strip} bit density {first:.1%} -> {last:.1%}, mean bytes {lanes}")
                print(f"  Frame {n} response dispatch {dispatch[1]} nonzero words {old} -> {value:.1%} (destination before -> after) {key}")
        if row["failed"]:
            print(f"  Frame {n} failed binds {row['failed']}")
        print(f"  Frame {n} recorded {row['recorded']}")
    samples = [row.get("samples", {}) for row in frames]
    # Strip means at different mips cover different texels. Compare each
    # binding only with itself and never infer identity from equal means.
    for prefix in ("reflection_spatial_63381c3250b287fa_t1+9_fmt26_",
                   "reflection_spatial_ff6fdf23ce0b9048_t1+9_fmt26_",
                   "reflection_resolve_71883e40620a567a_t1+13_fmt26_",
                   "reflection_resolve_71883e40620a567a_t1+16_fmt42_",
                   "atlas_writer_8cb27ccf2d50c606_", "atlas_writer_17e736204a05a105_"):
        for key in sorted(samples[1]):
            if not key.startswith(prefix) or not key.endswith(("_in", "_out")):
                continue
            if key not in samples[0] or key not in samples[2]:
                continue
            base = (samples[0][key] + samples[2][key]) / 2
            if base > 1e-5:
                print(f"  Event vs adjacent mean {100*(samples[1][key]/base-1):+.1f}% {key}")
    for key in sorted(set().union(*samples)):
        if key.startswith("probe_response_") and "_dispatch" in key:
            continue
        if key.endswith("_changed_tiles"):
            continue
        values = [f"{s[key]:.5g}" if key in s else "?" for s in samples]
        note = ""
        if all(key in s for s in samples):
            left, center, right = (s[key] for s in samples)
            base = (left + right) / 2
            if not key.startswith("probe_stats_") and base > 1e-5 and abs(left - right) <= base * 0.15 and center <= base * 0.8:
                note = f"  down {100 * (1 - center / base):.1f}%"
        print(f"  {' / '.join(values)}  {key}{note}")
    if not any("record_nonzero" in k for k in samples[1]):
        print("  No trace record sample for the event frame")


def injection_events(lines):
    """Report low-motion dips. Blank fields mean missing or ambiguous samples."""
    levels = ("inject_in57", "inject_out13", "inject_in89", "inject_in93", "old_uav", "injected", "filter_in",
              "diffuse", "transmission", "temporal", "reuse", "fsr_in", "fsr_out", "picture")
    counts = ("motion_px", "records", "changed", "word0", "word1", "word2", "aux_hash_changed", "aux5_hash_changed")
    rt = tuple(f"rt_view{view}_{field}" for view in range(3)
               for field in ("binds", "same_frame", "older", "unknown", "pinned", "moved"))
    for line in lines:
        if "AMD probe injection: stationary FSR input dip" not in line:
            continue
        frame = re.search(r"\bframe=(\d+)\b", line)
        if not frame:
            continue
        row = dict(reported_utc=line.split(maxsplit=1)[0], frame=int(frame[1]))
        try:
            samples = [json.JSONDecoder().raw_decode(line.split(" " + phase + "=", 1)[1])[0]
                       for phase in ("before", "during", "after")]
        except (IndexError, ValueError):
            continue
        if not all(isinstance(s, dict) for s in samples):
            continue
        for key in levels:
            a, b, c = (s.get(key) for s in samples)
            row[key + "_delta_pct"] = (round(100 * (2 * b / (a + c) - 1), 3)
                                       if all(isinstance(v, (int, float)) for v in (a, b, c))
                                       and a + c > 0 else None)
        for phase, sample in zip(("before", "during", "after"), samples):
            for key in levels + counts + rt:
                row[phase + "_" + key] = sample.get(key)
        yield row


def irradiance_calls(row):
    """Match commands in submission order, even when their record ids decrease."""
    calls = []
    commands = row.get("commands") or {}
    if "overflow" in commands:
        return []
    for command in sorted(commands):
        match = re.search(r"_f607780aa8e502d0_dispatch(\d+)_indirect", command)
        if match:
            calls.append((match[1], command))
    return calls


def irradiance_sources(row):
    """Match exact GPU ranges. Unknown and multiply matched values stay empty."""
    calls = irradiance_calls(row)
    samples = row.get("samples", {})
    commands = sorted(row.get("commands") or ())
    result = {}
    for i, stage in enumerate(("first", "second")):
        fields = dict.fromkeys(("selector", "count", "count_buf", "args_buf", "args_offset",
                                "writer", "writer_x", "writer_changed", "output_changed"))
        if len(calls) == 2 and calls[0][0] != calls[1][0]:
            ident, command = calls[i]
            match = re.search(r"_argsbuf(\d+)_off(\d+)(?:_selector(\d+))?$", command)
            prefix = "probe_irradiance_f607780aa8e502d0_dispatch" + ident
            fp = row.get("fingerprints", {})
            targets = [k for k in fp if k.startswith(prefix + "_t1+6_buf") and k.endswith("_out")]
            if len(targets) == 1 and (before := targets[0][:-3] + "before") in fp:
                fields["output_changed"] = int(fp[targets[0]] != fp[before])
            if match:
                buf, at, selector = match.groups()
                fields.update(args_buf=buf, args_offset=at, selector=selector)
                if selector is not None:
                    counts = [(k, v) for k, v in samples.items()
                              if k.startswith(prefix + "_t1+2_buf") and k.endswith("_in_count" + selector)]
                    if len(counts) == 1:
                        fields["count"] = counts[0][1]
                        fields["count_buf"] = counts[0][0].split("_t1+2_")[1].split("_word")[0]
                tail = f"_buf{buf}_off{at}_len12_word_nonzero_out"
                writers = []
                for key in fp:
                    if not key.startswith("probe_writer_") or not key.endswith(tail):
                        continue
                    writer = re.match(r"probe_writer_(\w+?)_dispatch(\d+)_", key)
                    if not writer:
                        continue
                    order = [k for k in commands if f"_{writer[1]}_dispatch{writer[2]}_" in k
                             and k < command]
                    if len(order) == 1:
                        writers.append((order[0], key, writer[1]))
                # A shader can bind the entire args UAV without updating this
                # particular record. Walk backwards over proven no-ops only.
                # A gap, a competing view or a mismatched consumer breaks the chain.
                x = samples.get(f"probe_args_f607780aa8e502d0_dispatch{ident}_x")
                for order, key, shader in sorted(writers, reverse=True):
                    if sum(w[0] == order for w in writers) != 1:
                        break
                    before = key[:-3] + "before"
                    if before not in fp or x is None or samples.get(key + "_word0") != x:
                        break
                    if fp[key] == fp[before]:
                        continue
                    old = samples.get(before + "_word0")
                    if old is not None and old != x:
                        fields.update(writer=shader, writer_x=x, writer_changed=1)
                    break
        result.update({stage + "_" + k: v for k, v in fields.items()})
    return result


def irradiance_pair(row):
    """Retain submission order. A recording id alone cannot determine it."""
    ids = [ident for ident, _ in irradiance_calls(row)]
    if len(ids) != 2 or ids[0] == ids[1]:
        return None
    samples = row["samples"]
    groups = []
    for ident in ids:
        suffix = "f607780aa8e502d0_dispatch" + ident
        x, y, z = [samples.get("probe_args_" + suffix + "_" + axis) for axis in "xyz"]
        invocations = samples.get("probe_exec_" + suffix + "_cs_invocations")
        if x is None or x < 0 or y != 1 or z != 1 or invocations != 32 * x:
            return None
        groups.append(int(x))
    return tuple(groups)


def allocation_events(stream):
    """Match retired GPU copies by submitted frame and count-table allocation."""
    frames = defaultdict(dict)
    candidates = {}
    alloc = "7f29f243f0128590"
    update = "5ff1c28eb25904c0"
    schedule = "29cb081b31c4db70"
    tag = re.compile(r'\btag="?([a-f0-9]{16})_d(\d+)_(buf\d+_off\d+)_cb_(\w+)')
    for line in stream:
        if "AMD lighting: candidate context" in line:
            fields = dict(re.findall(r"\b(middle|dark|bright)=(\d+)", line))
            if "middle" in fields:
                candidates[int(fields["middle"])] = fields
        if "AMD irradiance allocation" not in line:
            continue
        found = tag.search(line)
        fields = dict(re.findall(r"\b(frame|selected|requests)=(\d+)", line))
        after = re.search(r"\bafter=(\[[0-9, ]+\])", line)
        if not found or len(fields) != 3 or not after:
            continue
        shader, dispatch, table, binding = found.groups()
        counts = [int(x) for x in re.findall(r"\d+", after[1])]
        if shader not in (alloc, update, schedule) or len(counts) != 9:
            continue
        limit = re.search(r"\bsource_limit=Some\((\d+)\)", line)
        frame = int(fields["frame"])
        passes = frames[frame].setdefault(table, {})
        passes[dispatch] = (shader, line.split()[0], int(fields["requests"]),
                            int(fields["selected"]), counts[4], binding,
                            int(limit[1]) if limit else None)

    for frame, tables in sorted(frames.items()):
        for table, passes in tables.items():
            stages = defaultdict(list)
            for info in passes.values():
                stages[info[0]].append(info)
            a, u, s = stages[alloc], stages[update], stages[schedule]
            source = a[0] if len(a) == 1 else None
            target = u[0] if len(u) == 1 else None
            first = target[4] if target else None
            check = "unknown"
            if len(a) > 1 or len(u) > 1:
                check = "ambiguous"
            elif source and target:
                if (source[2], source[3]) != (target[2], target[3]):
                    check = "count table changed"
                elif source[6] is not None and min(source[2], source[6]) != source[3]:
                    check = "allocator differs from source"
                elif source[6] is not None and target[6] is not None and source[6] != target[6]:
                    check = "source limits differ"
                elif first != min(source[2], (source[3] + 31) // 32 * 32):
                    check = "update differs from observed rounding"
                elif source[6] is not None and target[6] is not None:
                    check = "source limits agree"
            yield dict(reported_utc=min(x[1] for x in passes.values()), frame=frame,
                       table=table, allocator_calls=len(a), update_calls=len(u),
                       schedule_calls=len(s), requests=source[2] if source else None,
                       allocator_binding=source[5] if source else None,
                       allocator_limit=source[6] if source else None,
                       selected=source[3] if source else None,
                       update_binding=target[5] if target else None,
                       update_limit=target[6] if target else None, first_after_update=first,
                       schedule_changed_first=(any(row[4] != first for row in s)
                                               if first is not None and s else None),
                       check=check, dark=candidates.get(frame, {}).get("dark"))


def guard_events(stream):
    """Join GPU counters and delayed picture reports by rendered frame.
    Missing counters are unknown. Changed pixels can overlap across channels.
    """
    by_frame = {}
    counts = ("detected", "eligible", "diffuse", "specular", "transmission")
    for line in stream:
        signal = "AMD irradiance guard: split detected" in line
        context = "AMD lighting: candidate context" in line
        if not (signal or context or "AMD lighting: possible flicker in rendered frame" in line):
            continue
        fields = dict(re.findall(r"\b(\w+)=(\d+)\b(?!\.)", line))
        key = "middle" if context else "frame"
        required = ("first", "second", *counts) if signal else ("dark", "bright", "lag")
        if key not in fields or any(k not in fields for k in required):
            continue
        frame = int(fields[key])
        row = by_frame.setdefault(frame, dict(
            reported_utc=line.split()[0], frame=frame, first=None, second=None,
            detected=None, eligible=None, diffuse=None, specular=None, transmission=None,
            dark=None, bright=None, lag=None, motion_sampled=None, moving=None,
            intervention="unknown"))
        if signal:
            for k in counts:
                row[k] = (row[k] or 0) + int(fields[k])
            for k in ("first", "second"):
                value = int(fields[k])
                if row[k] is None:
                    row[k] = value
                elif row[k] != value:
                    row[k] = "multiple"
            row["intervention"] = ("changed" if any(row[k] for k in counts[2:])
                                   else "no change")
        elif context or row["dark"] is None:
            row.update({k: int(fields[k]) for k in required})
            for k in ("motion_sampled", "moving"):
                match = re.search(r"\b" + k + r"=(true|false)\b", line)
                if match:
                    row[k] = match[1]
    for frame in sorted(by_frame):
        yield by_frame[frame]


def regional_events(stream):
    """Use the monitor's actual lag. A missing readback is never a zero."""
    candidates = {}
    for line in stream:
        if "AMD lighting: candidate context" not in line:
            continue
        if "moving=false motion_sampled=true resets=[] failures=[]" not in line:
            continue
        match = re.search(r"\bmiddle=(\d+) lag=(\d+) dark=(\d+) bright=(\d+)", line)
        if not match:
            continue
        frame, lag, dark, bright = map(int, match.groups())
        if dark > 0 and lag > 0:
            candidates[frame, lag] = dict(reported_utc=line.split()[0], frame=frame, lag=lag,
                                          dark=dark, bright=bright)
    if not candidates:
        return
    stream.seek(0)
    windows_by_frame = {n: rows for _, n, rows in bursts(stream, all_rolling=True)}
    for (n, lag), result in sorted(candidates.items()):
        rows = windows_by_frame.get(n, {})
        for phase, index in zip(("before", "during", "after"), (n - lag, n, n + lag)):
            row = rows.get(index, {})
            samples = row.get("samples", {})
            for key in ("motion_px", "picture", "fsr_in"):
                result[phase + "_" + key] = samples.get(key)
            pair = irradiance_pair(row)
            result[phase + "_first"] = pair[0] if pair else None
            result[phase + "_second"] = pair[1] if pair else None
        for key in ("picture", "fsr_in"):
            a, b, c = (result[p + "_" + key] for p in ("before", "during", "after"))
            result[key + "_delta_pct"] = (round(100 * (2 * b / (a + c) - 1), 3)
                                         if None not in (a, b, c) and a + c > 0 else None)
        yield result


def irradiance_writers(stream):
    """Report every sampled frame, including incomplete dispatch or count data."""
    selected = {}
    for stamp, _, frames in bursts(stream, all_rolling=True):
        for frame, row in frames.items():
            if frame not in selected or not row.get("rolling"):
                selected[frame] = (stamp, row)
    for frame, (stamp, row) in sorted(selected.items()):
        pair = irradiance_pair(row)
        values = row["samples"]
        result = dict(reported_utc=stamp, frame=frame, picture=values.get("picture"),
                      fsr_in=values.get("fsr_in"), motion_px=values.get("motion_px"),
                      first_groups=pair[0] if pair else None, second_groups=pair[1] if pair else None)
        result.update(irradiance_sources(row))
        counts = result["first_count"], result["second_count"]
        result["rounded_match"] = None
        if pair and all(n is not None and 0 <= n < 2**24 and int(n) == n for n in counts):
            result["rounded_match"] = int(tuple((int(n) + 31) // 32 for n in counts) == pair)
        yield result


def irradiance_events(stream):
    """Join stationary dips with submitted RT views and available burst samples."""
    observations = list(injection_events(stream))
    dips = [r for r in observations if r["picture_delta_pct"] is not None
            and r["picture_delta_pct"] <= -5]
    wanted = {r["frame"] + offset for r in dips for offset in (-1, 0, 1)}
    if not wanted:
        return
    stream.seek(0)
    args = {}
    dispatches = {}
    sources = {}
    for _, _, frames in bursts(stream, all_rolling=True):
        for frame, row in frames.items():
            if frame not in wanted or (frame in args and row.get("rolling")):
                continue
            args[frame] = irradiance_pair(row)
            dispatches[frame] = len(irradiance_calls(row)) or None
            sources[frame] = irradiance_sources(row)
    for row in dips:
        n = row["frame"]
        a, b, c = (args.get(i) for i in (n-1, n, n+1))
        cols = ("reported_utc", "frame", "picture_delta_pct", "fsr_in_delta_pct",
                "injected_delta_pct", "diffuse_delta_pct", "transmission_delta_pct",
                "before_reuse", "during_reuse", "after_reuse", "during_records", "during_changed")
        result = {k: row[k] for k in cols}
        for key in ("binds", "same_frame", "pinned"):
            views = [row[f"during_rt_view{view}_{key}"] for view in range(3)]
            result["views_" + key] = sum(views) if None not in views else None
        result["dispatches"] = dispatches.get(n)
        result.update(sources.get(n) or irradiance_sources({}))
        for label, pair in zip(("before", "during", "after"), (a, b, c)):
            result[label + "_first"] = pair[0] if pair else None
            result[label + "_second"] = pair[1] if pair else None
            result[label + "_total"] = sum(pair) if pair else None
        result["total_ratio"] = (round(2 * sum(b) / (sum(a) + sum(c)), 5)
                                 if a and b and c and sum(a) + sum(c) else None)
        yield result


def edge_events(lines):
    """Emit one row per sampled event. Missing pass data stays empty."""
    for line in lines:
        if "AMD edges: old-edge residuals" not in line:
            continue
        row = {"reported_utc": line.split(maxsplit=1)[0]}
        for key in ("frame", "candidate", "dip", "drop", "fsr_in", "gi_reuse", "motion",
                    "moving", "invalid_mv", "gi_vector_diff", "invalid_fsr_depth",
                    "reactive", "transparency"):
            m = re.search(r"\b" + key + r"=(?:Some\()?([^\s)]+)", line)
            row[key] = m[1] if m and m[1] != "None" else ""
        if not row["frame"].isdigit():
            continue
        for stage in ("gi", "reflection", "fsr"):
            m = re.search(r"\b" + stage + r"=Some\(Counts \{ ([^{}]+) \}\)", line)
            fields = dict(re.findall(r"(\w+): (\d+)", m[1])) if m else {}
            for name in ("eligible", "bright", "dark", "revealed", "checked_depth",
                         "depth_mismatch", "mask_samples", "reactive", "transparency"):
                row[f"{stage}_{name}"] = fields.get(name, "")
        yield row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--start", help="UTC log timestamp, inclusive")
    parser.add_argument("--end", help="UTC log timestamp, exclusive")
    parser.add_argument("--chain", action="store_true",
                        help="Show three-frame dark bursts including missing data and failed binds")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--dips", action="store_true",
                           help="CSV of sampled low-motion FSR input dips at least 20%% below both neighbors")
    selection.add_argument("--irradiance-limits", action="store_true",
                           help="Compare the allocator, virtual table and both scheduler calls by GPU allocation")
    selection.add_argument("--guard", action="store_true",
                           help="Join observed irradiance interventions to picture candidates by frame")
    selection.add_argument("--regional", action="store_true",
                           help="CSV of regional dark candidates with actual lag, motion and irradiance coverage")
    selection.add_argument("--irradiance-writers", action="store_true",
                           help="CSV of all sampled indirect arguments, writers and selected counts")
    selection.add_argument("--irradiance", action="store_true", help="CSV of sampled picture dips and irradiance-cache dispatch arguments")
    selection.add_argument("--injection", action="store_true", help="CSV of stationary probe and RT inputs around 5%% FSR input dips")
    selection.add_argument("--edges", action="store_true", help="CSV of moving-edge residuals, dips and periodic motion samples")
    selection.add_argument("--history", action="store_true", help="CSV of sampled adjacent frames where GI reuse fell from >=80%% to <=35%%")
    parser.add_argument("--summary", action="store_true", help="Normalize event counts and report frame times")
    args = parser.parse_args()
    shadow_updates = defaultdict(dict)
    writers = set()
    with args.log.open(encoding="utf-8", errors="replace") as stream:
        if args.irradiance_limits or args.guard or args.history or args.dips or args.edges or args.injection or args.irradiance or args.irradiance_writers or args.regional:
            writer = None
            events = (allocation_events(stream) if args.irradiance_limits else
                      guard_events(stream) if args.guard else
                      regional_events(stream) if args.regional else
                      irradiance_writers(stream) if args.irradiance_writers else
                      irradiance_events(stream) if args.irradiance else
                      injection_events(stream) if args.injection else
                      edge_events(stream) if args.edges else history_events(stream, dips=args.dips))
            for event in events:
                stamp = event["reported_utc"]
                if args.start and stamp < args.start or args.end and stamp >= args.end:
                    continue
                if writer is None:
                    writer = csv.DictWriter(sys.stdout, fieldnames=list(event), lineterminator="\n")
                    writer.writeheader()
                writer.writerow(event)
            return
        if args.summary:
            summarize(line for line in stream if (not args.start or line >= args.start)
                      and (not args.end or line < args.end))
            return
        if args.chain:
            for timestamp, frame, rows in bursts(stream):
                if args.start and timestamp < args.start or args.end and timestamp >= args.end:
                    continue
                report_burst(timestamp, frame, rows)
            return
        for timestamp, frame, left, center, right in windows(stream, shadow_updates, writers):
            if args.start and timestamp < args.start or args.end and timestamp >= args.end:
                continue
            delta = dict(changes(left, center, right))
            if delta.get("fsr_in", 0) > -10:
                continue
            print(timestamp, "frame", frame)
            for shader, slot, entry, seen in sorted(writers):
                if seen <= frame:
                    print(f"  Candidate atlas writer {shader} at t{slot}+{entry}, first seen on frame {seen}")
            for n in (frame, frame + 1):
                for key, (even, odd, pairs, stale) in shadow_updates.get(n, {}).items():
                    print(f"  Frame {n} {key} changed even={even} odd={odd} pairs={pairs} possible_stale={stale}")
            for key, value in delta.items():
                print(f"  {value:+7.1f}%  {key}")
            if not any(k.startswith("reflection_") for k in delta):
                print("  No comparable reflection luminance samples")


if __name__ == "__main__":
    main()
