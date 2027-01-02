"""Stage the pinned Windows RADV runtime from reviewed, offline release inputs."""

import argparse
import hashlib
import json
from pathlib import Path


PINS = json.loads(Path(__file__).with_name("radv-windows").joinpath("package.json").read_text())
BUNDLED = Path(__file__).resolve().parents[1] / "release/radv"
EXTERNAL = {"dxgi.dll", "d3d11.dll", "d3d12.dll", "d3d12core.dll"}
SOURCES = "radv-sources.zip"
DRIVERS = {Path(key).name: digest for key, digest in PINS.items() if key.startswith("bin/radv/")}
MANIFEST = "bin/radv/sha256.json"


def verified(path, digest):
    if not path.is_file() or path.is_symlink():
        raise ValueError(f"missing RADV file {path.name}")
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"wrong RADV checksum for {path.name}")
    return data


def check_radv(root, names, sources):
    expected = {"bin/radv/" + name for name in DRIVERS} | {MANIFEST}
    misplaced = {"bin/" + dll for dll in DRIVERS}
    for name in names:
        key = "/".join(part.rstrip(" .").casefold() for part in name.split("/"))
        if key in misplaced:
            raise ValueError(f"RADV driver in native directory: {name}")
        if key.startswith("bin/radv/") and not name.endswith("/") and name not in expected:
            raise ValueError(f"unexpected RADV file {name}")
    for name, digest in PINS.items():
        if name != SOURCES and name not in names:
            raise ValueError(f"missing RADV file {name}")
        verified(sources if name == SOURCES else root / name, digest)
    if MANIFEST not in names or json.loads((root / MANIFEST).read_bytes()) != DRIVERS:
        raise ValueError("missing or incorrect RADV manifest")


def stage(inputs, root):
    # Keep source next to the playable ZIP, outside the installed directory.
    if not (root / "bin/jaxe.exe").is_file() or root.resolve() == inputs.resolve():
        raise ValueError("use a separate release stage containing bin/jaxe.exe")
    for folder in ("bin", "bin/radv", "licenses", "licenses/radv"):
        if (root / folder).resolve() != root.resolve() / folder:
            raise ValueError(f"linked staging directory: {folder}")
    files = {}
    for name, digest in PINS.items():
        leaf = Path(name).name
        if name == SOURCES or leaf in EXTERNAL:
            src = inputs / leaf
        elif name.startswith("licenses/"):
            src = BUNDLED / "licenses" / leaf
        else:
            src = BUNDLED / leaf
        files[name] = verified(src, digest)
    files[MANIFEST] = (json.dumps(DRIVERS, indent=2) + "\n").encode()
    for name, data in files.items():
        target = (root.parent if name == SOURCES else root) / name
        target.parent.mkdir(parents=True, exist_ok=True)
        if target.is_file() and not target.is_symlink() and target.read_bytes() == data:
            continue
        # Never overwrite an unknown file or follow a destination link.
        with target.open("xb") as stream:
            stream.write(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    try:
        stage(args.inputs, args.destination)
    except (OSError, ValueError) as exc:
        parser.exit(1, f"FAIL {exc}\n")
