"""Unattended detached-camera endurance and PGO runs. See docs/frame-lab.md."""
import argparse
import csv
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

from drive_soak import measure

ROOT = Path(__file__).resolve().parents[1]


def route_points(path):
    if path.stat().st_size > 65536:
        raise ValueError("Oversized route")
    points = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        p = tuple(float(v) for v in line.split())
        if len(p) != 3 or not all(map(math.isfinite, p)) or (points and math.dist(points[-1], p) < .1):
            raise ValueError("Invalid route point")
        points.append(p)
    if not 3 <= len(points) <= 512:
        raise ValueError("Expected 3..512 route points")
    return points


def independent(a, b):
    # Reordering, reversing or formatting the same waypoints is insufficient.
    def key(points):
        return {tuple(round(v, 1) for v in point) for point in points}
    return bool(key(b) - key(a))


def timing(log, rows, laps):
    if ("detached=true camera mismatches=0" not in log
            or not re.search(r"viewport check pass tracked=[1-9]\d* samples=[1-9]\d* missing=0 stalled=false", log)
            or "DEATH/RESPAWN" in log):
        raise ValueError("Unverified viewport or route")
    markers = re.findall(r"lap (\d+) (start|end) unix=([\d.]+)", log)
    if [(i, s) for i, s, _ in markers] != [(str(i+1), s) for i in range(laps) for s in ("start", "end")]:
        raise ValueError("Unexpected lap sequence")
    bounds = [round(float(s)*1000) for _, _, s in markers]
    if any(b < a or i % 2 == 0 and b == a for i, (a, b) in enumerate(zip(bounds, bounds[1:]))):
        raise ValueError("Invalid route duration")
    stamps = [int(r["unix_ms"]) for r in rows]
    if any(b <= a for a, b in zip(stamps, stamps[1:])):
        raise ValueError("Duplicate or reordered samples")
    focus = [r.get("window_foreground") for t, r in zip(stamps, rows) if bounds[0] <= t <= bounds[-1]]
    if not focus or any(value != "1" for value in focus):
        raise ValueError(f"Game window focus lost or unverified in {len(focus)-focus.count('1')} of {len(focus)} samples")
    # Perflog emits all intervals for the previous second. Exclude boundary
    # buckets so that loading and shutdown frames stay out of the report.
    scored = [r for t, r in zip(stamps, rows) if bounds[0] + 1000 <= t <= bounds[-1]]
    times = [int(r["unix_ms"]) for r in scored]
    if (len(times) < 3 or times[0]-bounds[0] > 2500 or bounds[-1]-times[-1] > 2000
            or any(b-a > 2200 for a, b in zip(times, times[1:]))):
        raise ValueError("Incomplete performance sample coverage")
    frames = sorted(int(us) for r in scored for us in r["present_us"].split())
    if not frames or frames[0] <= 0 or any(not r["present_us"].strip() for r in scored):
        raise ValueError("Missing or invalid frame intervals")
    def percentile(q):
        return frames[math.ceil(q*len(frames))-1]/1000
    return dict(foreground_samples=len(focus), frames=len(frames), fps=1e6*len(frames)/sum(frames),
                p95_ms=percentile(.95), p99_ms=percentile(.99), worst_ms=frames[-1]/1000,
                hitches_100ms=sum(v >= 100000 for v in frames),
                hitches_500ms=sum(v >= 500000 for v in frames),
                shader_misses=int(scored[-1]["shader_cache_misses"])-int(scored[0]["shader_cache_misses"]),
                active_compilation_samples=sum(int(r["pipelines_making"]) > 0 for r in scored))


def read_run(folder, laps, training=False, soak=False):
    if (folder/"done.txt").read_text().strip() != "drive benchmark done":
        raise ValueError("Drive failed")
    stderr = (folder/"stderr.log").read_text(encoding="utf-8", errors="replace")
    if "title: ending (suspended)" not in stderr or "did not finish suspending" in stderr:
        raise ValueError("Missing clean suspension")
    intervals = re.findall(r"frame interval: asked by the title [^\n]*?interval=(\S+)", stderr)
    if (not re.search(r"frame rate: .*kind=SimRate rate=1000\b", stderr)
            or set(intervals) != {"1ms"} or "present: waits for the screen's refresh" in stderr):
        raise ValueError("Uncapped frame interval was not confirmed")
    if not re.search(r"host pipeline workers: started workers=24 requested=24\b", stderr):
        raise ValueError("The engine did not confirm 24 pipeline workers")
    if training and "training profile flushed" not in stderr:
        raise ValueError("Training profile was not flushed")
    log = (folder/"tp-log.txt").read_text(encoding="utf-8-sig")
    files = list((folder/"logs").glob("perf-*.csv"))
    if len(files) != 1:
        raise ValueError("Expected a single performance log")
    with files[0].open(encoding="utf-8-sig", newline="") as stream:
        samples = list(csv.DictReader(stream))
    report = timing(log, samples, laps)
    if soak:
        report.update(measure(log, samples, require_settled=True))
    return report


def environment(settings, folder, route, game, laps, soak_seconds):
    env = {k: v for k, v in os.environ.items()
           if not k.upper().startswith(("JAXE_", "LLVM_PROFILE_"))}
    for key, value in settings.items():
        if not re.fullmatch("JAXE_[A-Z0-9_]+", key):
            raise ValueError("Use a launcher environment JSON with JAXE_* keys only")
        if not key.startswith("JAXE_DRIVE_") and key not in {
                "JAXE_ROTATE", "JAXE_CHECKPOINTS", "JAXE_RELAUNCHED_FROM", "JAXE_NEXT_ROUTE",
                "JAXE_FSR_LEARN_PROFILE", "JAXE_STARTUP_PROFILE", "JAXE_REPLAY_SCENE"}:
            env[key] = str(value)
    env.update(JAXE_LOG="info", JAXE_DRIVE_CAMERA="1", JAXE_DRIVE_BENCH="1",
               JAXE_DRIVE_DONE=str(folder/"done.txt"), JAXE_DRIVE_DIR=str(folder),
               JAXE_DRIVE_LAPS=str(laps), JAXE_DRIVE_AUTO_EXIT="1", JAXE_DRIVE_SETTLE="0",
               JAXE_DRIVE_UP=str(settings.get("JAXE_DRIVE_UP", "6")),
               JAXE_DRIVE_SPEED=str(settings.get("JAXE_DRIVE_SPEED", "20")),
               JAXE_GAME_DIR=str(game.parent), JAXE_HISTORY_DIR=str(folder/"history"),
               JAXE_DATA_DIR=str(folder/"data"), JAXE_CACHE_DIR=str(folder/"cache"),
               JAXE_LAUNCHER_DIR=str(folder), JAXE_STREET_ROUTE=str(route),
               JAXE_PERF_LOG="1", JAXE_CARD_CLOCK="1", JAXE_FRAME_RATE="0", JAXE_FRAME_INTERVAL_MS="0",
               JAXE_VSYNC="0", JAXE_BACKGROUND_FPS="0", JAXE_LOADING_FPS="0", JAXE_PAUSE_FPS="0",
               JAXE_PRELOAD_THREADS="24")
    if any(env.get(k) == "0" for k in ("JAXE_PRELOAD", "JAXE_PREWARM")):
        raise ValueError("Use the normal prepared profile with prewarming enabled")
    if soak_seconds:
        env["JAXE_DRIVE_SETTLED"] = str(soak_seconds)
    return env


def run(args, engine, folder, route, *, training=False, soak=False):
    laps = args.laps if training or soak else 1
    env = environment(args.settings, folder, route, args.game, laps, args.idle if soak else 0)
    if args.checkpoints and soak:
        env["JAXE_CHECKPOINTS"] = str(args.checkpoints)
    command = [str(engine), "run", str(args.game), "--execute", "--console", args.console, "--", "-skipToIIS"]
    with (folder/"stdout.log").open("xb") as out, (folder/"stderr.log").open("xb") as err:
        proc = subprocess.Popen(command, cwd=folder, env=env, stdout=out, stderr=err,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            status = proc.wait(timeout=args.timeout)
        except subprocess.TimeoutExpired as exc:
            # Do not stop a title in the middle of a save or score an incomplete run.
            raise RuntimeError(f"Drive timed out. Isolated PID {proc.pid} needs attention") from exc
        if status:
            raise RuntimeError(f"Drive exited with code {status}")
    report = read_run(folder, laps, training, soak)
    report["engine_sha256"] = hashlib.sha256(engine.read_bytes()).hexdigest()
    report["route_sha256"] = hashlib.sha256(route.read_bytes()).hexdigest()
    (folder/"report.json").write_text(json.dumps(report, indent=2))
    return report


def check_profdata(supplied):
    if supplied is None:
        sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        supplied = Path(sysroot)/"lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-profdata.exe"
    if not supplied.is_file():
        raise ValueError("Supply --profdata or install matching Rust llvm-tools-preview before training")
    rust = subprocess.check_output(["rustc", "-vV"], text=True)
    expected = re.search(r"LLVM version: (\d+\.\d+)", rust)
    actual = subprocess.check_output([str(supplied), "--version"], text=True)
    if not expected or f"LLVM version {expected[1]}." not in actual:
        raise ValueError("Compiler and llvm-profdata versions differ")
    return supplied


def build(phase, name, profdata):
    command = ["pwsh", "-NoProfile", "-File", str(ROOT/"tools/build_pgo.ps1"),
               "-Phase", phase, "-Name", name]
    if profdata:
        command += ["-Profdata", str(profdata)]
    subprocess.run(command, cwd=ROOT, check=True)
    root = ROOT/"target"/"pgo"/name
    info = json.loads((root/(phase+".json")).read_text(encoding="utf-8-sig"))
    engine = Path(info["engine"])
    if hashlib.sha256(engine.read_bytes()).hexdigest() != info["hash"].lower():
        raise ValueError("Build changed")
    return engine


def prepare(folder, data, cache):
    folder.mkdir()
    (folder/"logs").mkdir()
    (folder/"history").mkdir()
    shutil.copytree(data, folder/"data")
    shutil.copytree(cache, folder/"cache")


def execute(args):
    args.settings = json.loads(args.config.read_text(encoding="utf-8-sig"))
    if not isinstance(args.settings, dict) or not args.game.is_file() or not args.seed_cache.is_dir():
        raise ValueError("Need launcher settings, game executable and prepared cache")
    if not any(path.is_file() for folder in args.seed_data.glob("*/saves") for path in folder.rglob("*")):
        raise ValueError("Use a seeded data folder with a save")
    if any(args.work.is_relative_to(path) for path in (args.seed_cache, args.seed_data, ROOT)):
        raise ValueError("Keep the run outside the repository and seed folders")
    points = route_points(args.route)
    if args.mode == "pgo":
        if not independent(points, route_points(args.eval_route)):
            raise ValueError("Evaluation must include unseen waypoints")
        if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_-]{0,48}", args.name):
            raise ValueError("Invalid PGO name")
        args.profdata = check_profdata(args.profdata)
    args.work.mkdir(parents=True)
    route = Path(shutil.copyfile(args.route, args.work/"route.txt"))
    if args.mode == "soak":
        folder = args.work/"soak"
        prepare(folder, args.seed_data, args.seed_cache)
        return run(args, args.engine, folder, route, soak=True)
    evaluation = Path(shutil.copyfile(args.eval_route, args.work/"evaluation.txt"))
    training = build("Instrument", args.name, args.profdata)
    for name in ("training", "baseline", "optimized"):
        prepare(args.work/name, args.seed_data, args.seed_cache)
    results = {"training": run(args, training, args.work/"training", route, training=True)}
    baseline = build("Baseline", args.name, args.profdata)
    optimized = build("Optimize", args.name, args.profdata)
    for name, engine in (("baseline", baseline), ("optimized", optimized)):
        results[name] = run(args, engine, args.work/name, evaluation)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    for mode in ("soak", "pgo"):
        sub = modes.add_parser(mode)
        for option in ("config", "game", "seed-data", "seed-cache", "work", "route"):
            sub.add_argument("--"+option, type=Path, required=True)
        sub.add_argument("--console", choices=["series-x", "series-s", "ps5-pro"], default="series-x")
        sub.add_argument("--laps", type=int, default=10 if mode == "soak" else 1)
        sub.add_argument("--timeout", type=int, default=14400, help="seconds per launch")
        if mode == "soak":
            sub.add_argument("--engine", type=Path, required=True)
            sub.add_argument("--idle", type=int, default=15)
            sub.add_argument("--checkpoints", type=Path)
        else:
            sub.add_argument("--name", required=True)
            sub.add_argument("--eval-route", type=Path, required=True)
            sub.add_argument("--profdata", type=Path)
    args = parser.parse_args()
    if not (3 if args.mode == "soak" else 1) <= args.laps <= 100 or args.timeout <= 0:
        parser.error("Invalid lap count or timeout")
    if args.mode == "soak" and not 6 <= args.idle <= 180:
        parser.error("Expected 6..180 settled seconds")
    for key, value in vars(args).items():
        if isinstance(value, Path):
            setattr(args, key, value.resolve())
    results = execute(args)
    output = json.dumps(results, indent=2)
    (args.work/"results.json").write_text(output)
    print(output)
    return int(any(v["investigate"] for v in results.get("growth", {}).values()))


if __name__ == "__main__":
    sys.exit(main())
