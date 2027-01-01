"""Report actual Windows presentation modes from a separate PresentMon diagnostic."""
import argparse
from collections import Counter, defaultdict
import csv
import json
from pathlib import Path
import subprocess
import uuid


def summarize(path, pid):
    chains = defaultdict(Counter)
    with path.open(encoding="utf-8-sig", newline="") as stream:
        rows = csv.DictReader(stream, strict=True)
        if not {"ProcessID", "SwapChainAddress", "PresentMode"} <= set(rows.fieldnames or ()):
            raise ValueError("Expected a PresentMon CSV with display tracking enabled")
        for row in rows:
            if None in row or None in row.values():
                raise ValueError("Incomplete PresentMon row")
            if int(row["ProcessID"]) != pid:
                continue
            address = row["SwapChainAddress"].strip()
            mode = row["PresentMode"].strip()
            if not address or not mode:
                raise ValueError("Missing swap chain or presentation mode")
            chains[address][mode] += 1
    if not chains:
        raise ValueError("No presentations for the requested process")
    return {"pid": pid, "presents_by_chain_and_mode": dict(chains)}


def capture(exe, path, pid, seconds):
    if path.exists():
        raise FileExistsError(path)
    subprocess.run([str(exe.resolve(strict=True)), "--process_id", str(pid),
                    "--session_name", "Jaxe-" + uuid.uuid4().hex,
                    "--timed", str(seconds), "--terminate_after_timed",
                    "--terminate_on_proc_exit", "--output_file", str(path.resolve())],
                   check=True, stdout=subprocess.DEVNULL)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--pid", type=int, required=True)
    parser.add_argument("--presentmon", type=Path, help="PresentMon console executable for a new trace")
    parser.add_argument("--seconds", type=int, default=30)
    args = parser.parse_args()
    if args.pid <= 0 or args.seconds <= 0:
        parser.error("PID and duration must be positive")
    try:
        if args.presentmon:
            capture(args.presentmon, args.csv, args.pid, args.seconds)
            if not args.csv.is_file():
                parser.error("PresentMon wrote no CSV. Verify the PID is presenting frames and ETW is available.")
        print(json.dumps(summarize(args.csv, args.pid), indent=2))
    except (OSError, ValueError, csv.Error, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
