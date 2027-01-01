"""Summarize one or more Jaxe Save Logs sessions without extracting any files."""
import argparse
import collections
import datetime as dt
import json
from pathlib import Path
import re
import zipfile


ANSI = re.compile(r"\x1b\[[0-9;]*m")
STAMP = re.compile(r"^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z)\s")
RUN = re.compile(r"run-(\d{8}-\d{6})\.log\.err")
SIDE = re.compile(r"(?:timeline|settings)-(\d{8}-\d{6})\.txt")
# Only include known settings with bounded, public values. Never echo switches,
# comments, paths or arbitrary text from a player's settings file.
CHOICES = {
    "game: lod_scale": {"0.25", "0.5", "0.75", "1", "1.5", "2", "4"},
    "game: texture_detail": {"full", "1 level down", "2 levels down"},
    "game: texture_streaming_quality": {"low", "medium", "high"},
    "game: frame_generation": {"off", "2x"},
    "JAXE_UPSCALER": {"off", "fsr", "xess", "dlss"},
    "JAXE_XESS_FG": {"2", "3", "4", "5", "6"},
}
NUMBER = re.compile(r"\b([a-z0-9_]+)=(\d+(?:\.\d+)?)(?=\s|$)")
LOCAL = re.compile(r"own memory in use (\d+) of a budget of (\d+)")
LIMIT = 128 << 20


def timestamp(line):
    match = STAMP.match(line)
    if match:
        return dt.datetime.fromisoformat(match[1][:-1])


def record_count(config, line, field, key):
    value = dict(NUMBER.findall(line)).get(field)
    if value and value.isdigit():
        config[key] = int(value)


def launch_choices(lines):
    choices = {}
    for line in lines:
        key, sep, value = line.partition("=")
        key, value = key.strip(), value.strip()
        if sep and key in CHOICES and value in CHOICES[key]:
            choices[key] = value
        elif key in ("JAXE_CROWD_DENSITY", "JAXE_TRAFFIC_DENSITY") and re.fullmatch(r"[0-9]{1,3}", value):
            if int(value) <= 150:
                choices[key] = int(value)
    return choices


def summarize(timeline, log):
    start = next((timestamp(line) for line in timeline if "boot first_scene" in line), None)
    if start is None:
        raise ValueError("A full timeline with first_scene is required")
    counts = collections.Counter()
    memory = []
    config = {}
    emergency = None
    samples = []
    for line in log:
        line = ANSI.sub("", line)
        if "upscaler: the title made its FidelityFX context" in line:
            context = re.search(r'\bupscaler="(FSR|XeSS|DLSS)"', line)
            if context:
                config["last_upscaler_context"] = context[1]
        if "stream scheduling" in line:
            config.update(re.findall(r"\b(guard|cooperate|fifo)=(true|false)\b", line))
        if "dstorage: workers " in line:
            record_count(config, line, "workers", "workers")
        if "audio decoder: commands run" in line:
            record_count(config, line, "asked", "apu_requested")
            record_count(config, line, "started", "apu_started")
        if "audio convolution pool" in line:
            record_count(config, line, "workers", "dsp_started")
        if "support pack texture pools" in line:
            active = re.search(r"\bactive=(true|false)\b", line)
            if active:
                config["texture_trial"] = active[1] == "true"
        if "support pack RAM: adaptive idle mip buffer release" in line:
            config["ram_trial"] = True
        if "support pack RAM: idle mip retention" in line:
            state = re.search(r"\bpaused=(true|false)\b", line)
            if state:
                counts["pauses" if state[1] == "true" else "resumes"] += 1
                released = dict(NUMBER.findall(line)).get("released")
                if released and released.isdigit():
                    counts["retired"] += int(released)
        block = re.search(r"5 size-segregated pools \(top block (\d+) MB", line)
        if block:
            config["compact_top_mib"] = int(block[1])
        stamp = timestamp(line)
        if stamp is None or stamp < start:
            continue
        if "XeSS frame generation: status" in line:
            enabled = re.search(r"\breported_enabled=([01])\b", line)
            if enabled:
                counts["fg_on" if enabled[1] == "1" else "fg_off"] += 1
        if "storage waits reads=" in line:
            fields = dict(NUMBER.findall(line))
            if not {"reads", "over_100ms", "over_250ms"} <= fields.keys():
                raise ValueError("Incomplete storage summary")
            for key in ("reads", "over_100ms", "over_250ms"):
                counts[key] += int(fields[key])
            counts["reports"] += 1
        elif "slow storage request " in line:
            fields = dict(NUMBER.findall(line))
            if "queue_ms" in fields and "total_ms" in fields:
                samples.append(float(fields["queue_ms"]) > float(fields["total_ms"]) / 2)
        elif "automatic memory pressure changed" in line and re.search(r"\blevel=4\b", line):
            if emergency is None:
                emergency = round((stamp - start).total_seconds(), 3)
        elif "own memory in use" in line:
            match = LOCAL.search(line)
            if match and int(match[2]) > 0:
                memory.append((int(match[1]), int(match[2])))
    n = counts["reads"]
    return {
        "settings": config,
        "xefg_enabled_reports": counts.get("fg_on"),
        "xefg_disabled_reports": counts.get("fg_off"),
        "ram_pauses_session": counts.get("pauses"),
        "ram_resumes_session": counts.get("resumes"),
        "ram_bytes_released_at_transitions": counts.get("retired"),
        "storage_reports": counts["reports"],
        "status_completions": n,
        "over_100ms": counts["over_100ms"] if n else None,
        "over_250ms": counts["over_250ms"] if n else None,
        "over_250ms_percent": round(100 * counts["over_250ms"] / n, 2) if n else None,
        "slow_examples": len(samples),
        "queue_dominated_examples": sum(samples) if samples else None,
        "local_samples": len(memory),
        "over_budget_samples": sum(u > b for u, b in memory) if memory else None,
        "peak_local_mib": max((u for u, _ in memory), default=None),
        "first_emergency_event_s": emergency,
    }


def reports(source):
    """Read only matching text members. Do not copy raw lines into output."""
    with zipfile.ZipFile(source) as archive:
        files = {}
        total = 0
        for member in archive.infolist():
            name = member.filename
            if not (RUN.fullmatch(name) or SIDE.fullmatch(name)):
                continue
            total += member.file_size
            if name in files or total > LIMIT or member.flag_bits & 1:
                raise ValueError("Ambiguous, oversized or encrypted logs")
            files[name] = member

        def lines(name):
            if name not in files:
                raise ValueError("Matching timeline missing")
            data = archive.read(files[name])
            return data.decode("utf-8-sig", errors="replace").splitlines()

        sessions = {}
        for name in sorted(files):
            match = RUN.fullmatch(name)
            if match:
                key = match[1]
                sessions[key] = summarize(lines(f"timeline-{key}.txt"), lines(name))
                settings = f"settings-{key}.txt"
                if settings in files:
                    sessions[key]["launch"] = launch_choices(lines(settings))
        if not sessions:
            raise ValueError("No matching Jaxe sessions")
        return sessions


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    try:
        print(json.dumps(reports(parser.parse_args().archive), indent=2))
    except (ValueError, OSError, zipfile.BadZipFile, RuntimeError) as error:
        parser.error(str(error))
