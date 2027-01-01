"""Run official VIrage headless tracks in isolated Jaxe benchmark arms."""
import argparse
import csv
import hashlib
import io
import json
import math
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import zipfile

REPO = "VIrage-bench/VIrage"
TRACKS = {"short": "portwatch-short", "full": "virage-reference"}
TAG = re.compile(r"v[0-9]+\.[0-9]+\.[0-9]+")
SHA = r"[0-9a-f]{64}"
MIB = 1024 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(blob):
    return hashlib.sha256(blob).hexdigest()


def gh(*args):
    return subprocess.check_output(["gh", *args], timeout=120)


def latest():
    return json.loads(gh("api", f"repos/{REPO}/releases/latest"))


def package(release):
    tag = release["tag_name"]
    require(TAG.fullmatch(tag) and not release["draft"] and not release["prerelease"],
            "Expected an official stable release")
    name = f"virage-{tag}-headless-win-x64.zip"
    artifacts = {}
    for key in ("SHA256SUMS", name):
        asset, = [a for a in release["assets"] if a["name"] == key]
        require(0 < asset["size"] <= (64 * 1024 if key == "SHA256SUMS" else 64 * MIB),
                f"Unexpected size for {key}")
        blob = gh("release", "download", tag, "--repo", REPO, "--pattern", key, "--output", "-")
        require(len(blob) == asset["size"] and asset["digest"] == "sha256:" + digest(blob),
                f"Release digest mismatch for {key}")
        artifacts[key] = blob
    archive = artifacts[name]
    rows = artifacts["SHA256SUMS"].decode("ascii").splitlines()
    require([row.split() for row in rows if row.split()[-1:] == [name]] == [[digest(archive), name]],
            "Published checksum mismatch")
    plugin_hash, = re.findall(r"(?im)^\|\s*VIrage\.asi\s*\|[^|\n]*\|\s*(" + SHA + r")\s*\|",
                              release["body"].replace(chr(96), ""))
    return archive, plugin_hash.lower()


def payload(archive, tag, plugin_hash, track):
    """Use only the official ASI, INI and track data. Never extract paths from the archive."""
    require(TAG.fullmatch(tag) and track in TRACKS, "Unknown version or track")
    prefix = f"virage-{tag}-headless-win-x64/mods/"
    files = {}
    with zipfile.ZipFile(io.BytesIO(archive)) as bundle:
        require(len(bundle.infolist()) <= 512, "Unexpected archive layout")
        total = 0
        for item in bundle.infolist():
            if item.is_dir() or not item.filename.startswith(prefix):
                continue
            key = item.filename[len(prefix):]
            if key not in ("VIrage.asi", "VIrage.ini"):
                if not key.startswith("tracks/"):
                    continue
                require(re.fullmatch(r"tracks/(?:zones/)?[a-z0-9_-]+\.toml", key), "Unexpected track")
            total += item.file_size
            require(key not in files and total <= 32 * MIB and not stat.S_ISLNK(item.external_attr >> 16),
                    "Unexpected, duplicate or oversized member")
            files[key] = bundle.read(item)
    require("VIrage.ini" in files and f"tracks/{TRACKS[track]}.toml" in files, "Missing track or INI")
    require("VIrage.asi" in files and digest(files["VIrage.asi"]) == plugin_hash, "ASI checksum mismatch")
    return files


def write_json(path, obj):
    with path.open("x", encoding="utf-8") as file:
        json.dump(obj, file, indent=2, sort_keys=True)


def read_json(path):
    return json.loads(path.read_bytes())


def prepare(series, track):
    require(not series.exists(), "Use a fresh series directory. Never update between arms.")
    release = latest()
    tag = release["tag_name"]
    archive, plugin_hash = package(release)
    files = payload(archive, tag, plugin_hash, track)
    meta = dict(repository=REPO, tag=tag, release=release["id"], track=track, archive=digest(archive),
                files={k: digest(v) for k, v in files.items()})
    series.mkdir(parents=True)
    (series / "headless.zip").write_bytes(archive)
    write_json(series / "series.json", meta)
    print(f"Verified {REPO} {tag} {TRACKS[track]} {meta['archive']}")


def load_series(series):
    meta = read_json(series / "series.json")
    archive = (series / "headless.zip").read_bytes()
    require(meta["repository"] == REPO and digest(archive) == meta["archive"], "Series changed")
    files = payload(archive, meta["tag"], meta["files"]["VIrage.asi"], meta["track"])
    require({k: digest(v) for k, v in files.items()} == meta["files"], "Track or runtime changed")
    return meta, files


def settings(arm, config, track):
    require(all(re.fullmatch(r"JAXE_[A-Z0-9_]+", k) and isinstance(v, str) for k, v in config.items()),
            "Expected a JSON map of JAXE_* strings")
    require(not any(k.startswith("JAXE_DRIVE_") for k in config), "Remove the built-in camera driver")
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith(("JAXE_", "VIRAGE_", "BENCHFLIGHT_", "RUST_LOG"))
           and not re.search("TOKEN|SECRET|PASSWORD|API_KEY|PRIVATE_KEY|CREDENTIAL", k, re.I)}
    params = dict(JAXE_CACHE_DIR=str(arm / "cache"), JAXE_DATA_DIR=str(arm / "data"),
                  JAXE_NO_MODS="0", JAXE_PERF_LOG="1", JAXE_PRELOAD_THREADS="24",
                  JAXE_VSYNC="0", JAXE_FRAME_RATE="0", JAXE_BACKGROUND_FPS="0",
                  JAXE_PAUSE_FPS="0", JAXE_LOADING_FPS="0")
    for key, value in params.items():
        require(config.get(key, value) == value, f"Conflicting value for {key}")
    env.update(config)
    env.update(params)
    env.update(LOCALAPPDATA=str(arm / "local"), VIRAGE_AUTO="1", VIRAGE_EXIT="1",
               VIRAGE_RUNS="1", VIRAGE_WARMUP_RUNS="0", VIRAGE_PRESET="custom",
               VIRAGE_OVERLAY="off", VIRAGE_ROUTE="tracks\\" + TRACKS[track] + ".toml")
    return env


def run(series, arm, game):
    meta, files = load_series(series)
    # Validate the local lock against the pinned upstream release before loading native code.
    release_id = meta["release"]
    require(type(release_id) is int and release_id > 0, "Invalid release id")
    official = json.loads(gh("api", f"repos/{REPO}/releases/{release_id}"))
    name = f"virage-{meta['tag']}-headless-win-x64.zip"
    expected, = [a["digest"] for a in official["assets"] if a["name"] == name]
    require(official["tag_name"] == meta["tag"] and not official["draft"] and not official["prerelease"]
            and expected == "sha256:" + meta["archive"], "Pinned release could not be verified")
    exe = arm / "bin/jaxe.exe"
    require(game.is_file() and exe.is_file(), "Missing game or staged jaxe.exe")
    require(arm.parent == series and not (arm / "results").exists(), "Use a fresh arm under this series")
    for folder in [arm / "bin", arm / "cache", arm / "data", exe]:
        require(folder.resolve(strict=True) == folder, f"Expected a private copy at {folder}")
    require(all(any((arm / d).iterdir()) for d in ("cache", "data")), "Seed private cache and data first")
    for path in (arm / "mods", arm / "bin/mods", arm / "local"):
        require(not os.path.lexists(path), f"Unexpected existing path {path}")
    env = settings(arm, read_json(arm / "settings.json"), meta["track"])
    (arm / "local").mkdir()
    (arm / "mods").mkdir()
    for key, content in files.items():
        dest = arm / "mods" / key
        dest.parent.mkdir(parents=True, exist_ok=True)
        with dest.open("xb") as file:
            file.write(content)
        require(digest(dest.read_bytes()) == meta["files"][key], "Staging verification failed")
    with exe.open("rb") as f:
        engine = hashlib.file_digest(f, "sha256").hexdigest()
    write_json(arm / "launch.json", dict(series=meta, engine=engine,
               settings={k: v for k, v in env.items() if k.startswith(("JAXE_", "VIRAGE_"))}))
    command = [str(exe), "run", str(game), "--execute", "--console", "series-x", "--", "-skipToIIS"]
    with (arm / "stdout.log").open("xb") as out, (arm / "engine.log").open("xb") as err:
        proc = subprocess.Popen(command, cwd=arm, env=env, stdin=subprocess.DEVNULL,
                                stdout=out, stderr=err, creationflags=subprocess.CREATE_NO_WINDOW)
        (arm / "launch.pid").write_text(str(proc.pid), encoding="ascii")
        print(f"VIrage {meta['tag']} {meta['track']} started, pid {proc.pid}", flush=True)
        status = proc.wait()
    write_json(arm / "exit.json", {"returncode": status})
    require(status == 0, f"Jaxe exited with status {status}. Inspect private logs.")
    inspect_arm(series, arm)


def check_evidence(path, doc, launch):
    meta = launch["series"]
    checks = doc["integrity"]
    raw = path.with_suffix(".csv").read_bytes()
    require(doc["mod"]["version"] == meta["tag"][1:] and checks["mod_sha256"] == meta["files"]["VIrage.asi"]
            and checks["port_binary_sha256"] == launch["engine"], "Engine or plugin mismatch")
    require(digest(raw) == checks["csv_sha256"], "Frame data checksum mismatch")
    route, = path.parent.glob("*.flight")
    require(digest(route.read_bytes()) == doc["route"]["sha256"] == checks["route_sha256"],
            "Route checksum mismatch")
    if meta["track"] == "short":
        require(doc["route"]["name"] == "vice-city-downtown-1-day-night", "Unexpected downtown pass")
    data = csv.DictReader(line for line in raw.decode("utf-8-sig").splitlines() if not line.startswith("#"))
    times = []
    for i, row in enumerate(data):
        require(int(row["frame_idx"]) == i, "Missing frame")
        ms = float(row["dt_ms"])
        require(math.isfinite(ms) and ms > 0, "Invalid frame time")
        times.append(ms)
    require(times and len(times) == doc["frames"] and abs(max(times) - doc["worst_ms"]) < .001
            and abs(sum(times) / 1000 - doc["duration_s"]) < .01
            and abs(1000 * len(times) / sum(times) - doc["avg_fps"]) < .01,
            "Frame summary mismatch")
    for limit in (50, 100):
        # A recorded 50.0000 ms value may have rounded down to the boundary.
        require(sum(t > limit for t in times) <= doc[f"hitches_{limit}ms"] <= sum(t >= limit for t in times),
                "Hitch count mismatch")
    cfg = doc["settings"]
    require(cfg["status"] == cfg["end_status"] == "ok" and not cfg["changed_during_run"]
            and cfg["fingerprint"], "Missing or unstable settings")
    require(doc["story_intro"] == "not_running", "Intro active or unverified")


def inspect_arm(series, arm):
    """Validate native-frame results. The Jaxe drive checker uses a different time base."""
    meta = read_json(series / "series.json")
    launch = read_json(arm / "launch.json")
    require(launch["series"] == meta, "Wrong series, package or track")
    require(read_json(arm / "exit.json")["returncode"] == 0, "Abnormal exit")
    log = (arm / "engine.log").read_text(encoding="utf-8", errors="replace")
    require("host pipeline workers: started workers=24" in log, "Unverified startup workers")
    intervals = re.findall(r"frame interval: asked by the title[^\n]*? interval=([\d.]+)ms", log)
    require(intervals and all(float(v) == 1 for v in intervals)
            and "present: waits for the screen" not in log, "Unverified uncapped settings")
    require(not re.search(r"DXGI_ERROR_DEVICE_(HUNG|REMOVED|RESET)|0x887a000[567]|panicked at", log, re.I),
            "Renderer error during capture")
    docs = sorted((arm / "mods/VIrage/results").rglob("run_01.json"))
    expected = {"short": 1, "full": 7}[meta["track"]]
    require(len(docs) == expected, f"Expected {expected} measured passes, found {len(docs)}")
    rows = []
    for path in docs:
        doc = read_json(path)
        require(doc["schema"] == "virage.run" and doc["schema_version"] == 1, "Unsupported result")
        require(doc["valid"] is True and doc["is_warmup_run"] is False,
                f"Invalid or warmup result in {path.parent.name}")
        source = doc["measurement"]
        require(source["frame_source"] == "native_engine_frames"
                and source["frame_generation_counted"] is False, "Unexpected frame source")
        check_evidence(path, doc, launch)
        keys = ("frames", "duration_s", "avg_fps", "p95_ms", "p99_ms", "p99_9_ms", "worst_ms",
                "hitches_50ms", "hitches_100ms", "streaming_pauses")
        require(all(math.isfinite(doc[k]) and doc[k] >= 0 for k in keys), "Invalid timing")
        rows.append(dict(route=doc["route"]["name"], route_hash=doc["route"]["sha256"],
                         settings=doc["settings"]["fingerprint_short"], vram_mb=doc["vram_peak_mb"],
                         background=doc["background"]["system_cleanliness"],
                         frame_generation=doc["frame_generation"]["fg_detected"],
                         possible_cap=doc["suspected_fps_cap"],
                         cold=doc["suspected_cold_cache"], **{k: doc[k] for k in keys}))
    require(len({row["route_hash"] for row in rows}) == expected, "Duplicate measured pass")
    require(len({row["settings"] for row in rows}) == 1, "Settings changed between passes")
    for row in rows:
        if row["background"] != "CLEAN" or row["cold"] or row["possible_cap"]:
            print(f"Review {row['route']} before comparing scores. Check load, cache and cap flags.",
                  file=sys.stderr)
    print(json.dumps(rows, indent=2))
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="action", required=True)
    start = subs.add_parser("prepare", help="Resolve and verify the latest stable VIrage once per series")
    start.add_argument("series", type=Path)
    start.add_argument("--track", choices=TRACKS, default="short")
    arm = subs.add_parser("run", help="Run a prepared private arm in the locked series")
    arm.add_argument("series", type=Path)
    arm.add_argument("arm", type=Path)
    arm.add_argument("--game", type=Path, required=True)
    check = subs.add_parser("inspect", help="Validate and summarize a finished private arm offline")
    check.add_argument("series", type=Path)
    check.add_argument("arm", type=Path)
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(args.series.resolve(), args.track)
    elif args.action == "inspect":
        inspect_arm(args.series, args.arm)
    else:
        run(args.series.resolve(strict=True), args.arm.resolve(strict=True), args.game.resolve(strict=True))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError, zipfile.BadZipFile) as exc:
        sys.exit(f"VIrage stopped. {exc}")
