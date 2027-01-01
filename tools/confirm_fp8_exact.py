"""Pin a separately reviewed RX 9000 FSR 4.1.2 upscaler for an offline Jaxe install.

No executable is loaded. A trusted whole-file digest is mandatory because the
published shader checksums alone cannot authenticate the rest of the DLL.
"""
import argparse
import hashlib
from pathlib import Path
import re
import stat
import struct
import sys

# Upstream #57, revision 470b6c3c, windows/rdna4/check/4.1.2.sha256, default build.
MANIFEST_SHA256 = "b489b96a78dd113566b3a663ad96ee3abb274e213cebc4579e82cee9fe608864"
STOCK_SHA256 = "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace"
UPSCALER = "amd_fidelityfx_upscaler_dx12.dll"
COMPANIONS = ("amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll")


def linked(path):
    return path.is_symlink() or getattr(path.lstat(), "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT


def check_file(path, limit):
    if linked(path) or not path.is_file() or not 0 < path.stat().st_size <= limit:
        raise ValueError(f"Missing, linked or unexpected file size for {path.name}")
    return path.read_bytes()


def shader_hashes(data):
    for match in re.finditer(b"DXBC", data):
        pos = match.start()
        if pos + 32 > len(data):
            continue
        size = struct.unpack_from("<I", data, pos + 24)[0]
        if 32 <= size <= 16 * 1024 * 1024 and pos + size <= len(data):
            yield hashlib.sha256(memoryview(data)[pos:pos + size]).hexdigest()


def confirm(root, manifest, trusted):
    stock = root / "bin" / "fsr"
    folder = root / "bin" / "fsr-exact" / "rx9000"
    for path in (root / "bin", stock, folder.parent, folder):
        if not path.is_dir() or linked(path):
            raise ValueError(f"Expected a regular directory at {path}")
    if {p.name for p in folder.iterdir()} != {UPSCALER, *COMPANIONS}:
        raise ValueError("The RX 9000 folder must contain only the three FSR DLLs")
    limit = 128 * 1024 * 1024
    for name in COMPANIONS:
        if check_file(folder / name, limit) != check_file(stock / name, limit):
            raise ValueError(f"Stock companion mismatch for {name}")
    if hashlib.sha256(check_file(stock / UPSCALER, limit)).hexdigest() != STOCK_SHA256:
        raise ValueError("Expected the original AMD 4.1.2.4555 upscaler in bin/fsr")
    data = check_file(folder / UPSCALER, limit)
    digest = hashlib.sha256(data).hexdigest()
    if digest != trusted.lower() or digest == STOCK_SHA256:
        raise ValueError("The upscaler does not match the reviewed FP8 DLL")
    raw = check_file(manifest, 65536).replace(b"\r\n", b"\n")
    if hashlib.sha256(raw).hexdigest() != MANIFEST_SHA256:
        raise ValueError("Expected the upstream #57 default 4.1.2 checksum list")
    expected = {line.split()[0].decode("ascii") for line in raw.splitlines()}
    if len(expected) != 156 or not expected.issubset(set(shader_hashes(data))):
        raise ValueError("Missing or mismatched FP8 Exact shaders")
    # Exclusive creation also rejects an existing symlink or an unrelated pin.
    with (root / "fp8-exact.sha256").open("x", encoding="ascii") as output:
        output.write(digest + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="Jaxe folder containing bin")
    parser.add_argument("manifest", type=Path, help="Upstream 4.1.2.sha256")
    parser.add_argument("--approved-sha256", required=True, help="Independent digest of the reviewed DLL")
    args = parser.parse_args()
    try:
        confirm(args.root, args.manifest, args.approved_sha256)
    except (OSError, ValueError) as error:
        sys.exit(f"FP8 approval failed. {error}")
    print("Verified 156 shaders and pinned the reviewed DLL. Select FSR 4 FP8 Exact and restart.")


if __name__ == "__main__":
    main()
