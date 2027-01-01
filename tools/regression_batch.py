"""Run local Jaxe regression suites with resumable, per-step reports."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
SUITES = {
    name: ["cargo", "test", "--locked", "-p", name]
    for name in ("jaxe-pipeline", "jaxe-shader", "jaxe-gpu", "jaxe-loader", "jaxe")
}
SUITES["release"] = ["cargo", "build", "--locked", "--release", "-p", "jaxe"]
SUITES["tools"] = [sys.executable, "-B", "tools/test_regression_batch.py"]


def fingerprint():
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, stderr=subprocess.PIPE)
    digest = hashlib.sha256(git("rev-parse", "HEAD"))
    digest.update(git("diff", "--binary", "HEAD"))
    for path in sorted(git("ls-files", "-o", "--exclude-standard", "-z").split(b"\0")):
        if path:
            digest.update(path + b"\0")
            digest.update(hashlib.sha256((ROOT / os.fsdecode(path)).read_bytes()).digest())
    digest.update(subprocess.check_output(["rustc", "-Vv"], cwd=ROOT))
    for key, value in sorted(os.environ.items()):
        if key.startswith(("JAXE_", "RUST", "CARGO_")):
            digest.update((key + "=" + value + "\0").encode())
    return digest.hexdigest()


def write(path, data):
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(data, encoding="utf-8")
    tmp.replace(path)


def execute(command, out, timeout):
    with subprocess.Popen(command, cwd=ROOT, stdout=out, stderr=subprocess.STDOUT,
                          start_new_session=os.name != "nt") as child:
        try:
            return child.wait(timeout=timeout)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            # Include compilers or test binaries launched by this suite.
            if child.poll() is None:
                try:
                    if os.name == "nt":
                        tool = Path(os.environ["SystemRoot"]) / "System32" / "taskkill.exe"
                        subprocess.run([tool, "/T", "/F", "/PID", str(child.pid)],
                                       stdout=out, stderr=subprocess.STDOUT, timeout=10)
                    else:
                        os.killpg(child.pid, signal.SIGKILL)
                except (OSError, subprocess.TimeoutExpired) as error:
                    print(error, file=sys.stderr)
                finally:
                    child.kill()
            raise


def run(directory, suites, revision, resume, timeout=1800):
    if not 0 < timeout <= 86400:
        raise ValueError("Choose a step timeout above zero and at most 86400 seconds.")
    directory.mkdir(parents=True, exist_ok=True)
    state = directory / "results.json"
    plan = {"revision": revision, "suites": suites}
    if state.exists():
        if not resume:
            raise ValueError("Results already exist. Use --resume or choose another output directory.")
        data = json.loads(state.read_text(encoding="utf-8"))
        if data["plan"] != plan or list(data["plan"]["suites"]) != list(suites):
            raise ValueError("Inputs changed. Choose a new output directory.")
    else:
        data = {"plan": plan, "steps": {}}

    def save():
        write(state, json.dumps(data, indent=2))
        lines = ["# Jaxe regression run", "", "Source fingerprint " + revision, "",
                 "| Step | Result | Seconds | Attempts | Log |", "|---|---|---:|---:|---|"]
        for name in suites:
            tries = data["steps"].get(name, [])
            if tries:
                row = tries[-1]
                lines.append("| {} | {} | {:.2f} | {} | [log]({}) |".format(
                    name, row["status"], row["seconds"], len(tries), row["log"]))
                write(directory / (name + ".json"), json.dumps(tries, indent=2))
            else:
                lines.append("| {} | pending | | | |".format(name))
        write(directory / "report.md", "\n".join(lines) + "\n")

    for name, command in suites.items():
        tries = data["steps"].setdefault(name, [])
        if tries and tries[-1]["status"] == "passed" and (directory / tries[-1]["log"]).exists():
            continue
        if tries and tries[-1]["status"] == "running":
            tries[-1]["status"] = "interrupted"
        log = "{}-{}.log".format(name, len(tries) + 1)
        row = dict(status="running", log=log, seconds=0, timeout=timeout)
        tries.append(row)
        save()
        start = time.monotonic()
        try:
            with (directory / log).open("wb") as out:
                row["code"] = execute(command, out, timeout)
            row["status"] = "passed" if row["code"] == 0 else "failed"
        except subprocess.TimeoutExpired:
            row["status"] = "timeout"
        except OSError as error:
            row.update(status="failed", error=str(error))
        except KeyboardInterrupt:
            row["status"] = "interrupted"
            raise
        finally:
            row["seconds"] = time.monotonic() - start
            save()
        if row["status"] != "passed":
            return 1
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="private output outside the checkout")
    parser.add_argument("--resume", action="store_true")
    parser.add_argument("--only", choices=SUITES, nargs="+")
    parser.add_argument("--timeout", type=int, default=1800, help="seconds per suite (default 1800)")
    args = parser.parse_args()
    if args.directory.resolve().is_relative_to(ROOT):
        parser.error("keep results outside the checkout")
    try:
        sys.exit(run(args.directory, {k: SUITES[k] for k in args.only or SUITES},
                     fingerprint(), args.resume, args.timeout))
    except ValueError as error:
        parser.error(str(error))
