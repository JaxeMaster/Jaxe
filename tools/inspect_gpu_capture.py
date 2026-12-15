"""Inspect a Jaxe GPU crash capture. Run with --help for examples of the inputs."""

import argparse
import re
import struct
import sys
from pathlib import Path

DISPATCH = struct.Struct("<8I")
EVENT = struct.Struct("<6Q")
EVENT_NAMES = {
    1: "CPU write",
    2: "upload issued",
    3: "list submitted",
    4: "descriptor write",
}


def records(path, layout):
    with path.open("rb") as stream:
        while block := stream.read(layout.size * 1024):
            if trailing := len(block) % layout.size:
                if layout is not EVENT:
                    raise ValueError(f"{path.name} ends with an incomplete record")
                block = block[:-trailing]
            yield from layout.iter_unpack(block)


def inspect(log, trace_id, address):
    stamp = re.fullmatch(r"run-(.+)\.log\.err", log.name)
    if not stamp:
        raise ValueError("expected a run-<timestamp>.log.err file")
    stamp = stamp[1]
    capture = log.with_name(f"cull-{stamp}.bin")
    journal = log.with_name(f"journal-{stamp}.bin")
    if journal.exists():
        rows, tail = divmod(journal.stat().st_size, EVENT.size)
        print(f"Journal: {rows} whole records")
        if tail:
            print(f"Warning: truncated journal, ignoring {tail} trailing bytes", file=sys.stderr)
    seen = set()
    sample = None
    inputs_tagged = False
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            for stop in re.split(r"; a list stopped at command ", line)[1:]:
                index = re.match(r"(\d+) of (\d+) \(op (\d+)\)", stop)
                if index:
                    command, count, op = index.groups()
                    if command == "0":
                        continue  # Queued lists have no completed commands.
                    marker = re.search(
                        rf"; command {command} \(op {op}\): ([^;\n]+)", stop
                    )
                    if stop in seen:
                        continue
                    seen.add(stop)
                    print(
                        f"First unfinished command {command}/{count}, op {op}:",
                        marker[1] if marker else "no matching marker",
                    )
            if (
                trace_id is not None
                and "cull record" in line
                and re.search(rf"\bid={trace_id}\b", line)
            ):
                print(line.rstrip())
                match = re.search(r"sample=Some\(\((\d+), (\d+)\)\)", line)
                if match:
                    sample = tuple(map(int, match.groups()))
    if capture.exists():
        started = completed = 0
        for i, (x, y, z, counter, stride, shift, after, before) in enumerate(
            records(capture, DISPATCH)
        ):
            tag = 0xC0110000 ^ i
            started += before == tag
            completed += before == after == tag
            if i == trace_id:
                print(
                    f"Trace {i}: pre-dispatch tag={before == tag}, completion tag={after == tag}"
                )
                inputs_tagged = before == tag
                if inputs_tagged:
                    print(
                        f"Dispatch XYZ={(x, y, z)}, raw count/stride/shift words={(counter, stride, shift)}"
                    )
        print(f"Tagged dispatches: {started} before execution, {completed} completed")
    if inputs_tagged and sample and capture.with_suffix(".inputs").exists():
        index, mask = sample
        with capture.with_suffix(".inputs").open("rb") as stream:
            stream.seek(index * 2848)
            data = stream.read(2848)
        if len(data) != 2848:
            raise ValueError(f"input sample {index} is incomplete")
        if mask & 1:
            print("Table words:", struct.unpack_from("<5I", data))
        if mask & 8:
            for lane, (status, offset, *words) in enumerate(
                DISPATCH.iter_unpack(data[800:])
            ):
                if status:
                    print(
                        f"Group {lane}: status={status}, offset={offset:#x}, words={[hex(w) for w in words]}"
                    )
    if address is not None and journal.exists():
        for seq, frame, kind, start, length, detail in records(journal, EVENT):
            if kind != 3 and start <= address < start + length:
                print(
                    f"Event {seq}, frame {frame}: {EVENT_NAMES.get(kind, kind)} at {start:#x}, length={length}, detail={detail:#x}"
                )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "log", type=Path, help="run-<timestamp>.log.err with capture files beside it"
    )
    parser.add_argument(
        "--trace", type=int, help="show the CPU record and GPU inputs for a trace ID"
    )
    parser.add_argument(
        "--address",
        type=lambda s: int(s, 0),
        help="look up a guest address in the upload journal",
    )
    args = parser.parse_args()
    try:
        inspect(args.log, args.trace, args.address)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
