"""Check isolated optical edits with a local, user-supplied set of shader containers."""
import argparse
import csv
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile


def digests(folder):
    result = {}
    for file in folder.glob("*.dxil"):
        key = re.search(r"__([a-f0-9]{16})__", file.name)
        if key:
            result[key[1]] = hashlib.sha256(file.read_bytes()).digest()
    return result


def translate(args, work, name, **flags):
    out = work / name
    out.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("JAXE_")}
    env.update(JAXE_EMIT_DUMP=str(out), JAXE_SHADER_REPLACE=str(work / "empty"))
    env.update({"JAXE_" + key: str(value) for key, value in flags.items()})
    run = subprocess.run([args.exe, "translate", "--validate", "--list", args.samples],
                         env=env, text=True, capture_output=True)
    data = digests(out)
    if run.returncode or not data or run.stdout.count("  validated") != len(data):
        raise RuntimeError(f"{name} validation failed\n{run.stderr}\n{run.stdout[:1800]}")
    return data


def check_legacy(dxc, folder, keys):
    # Find the optimized DXIL chain for (a == 0 || b == 0) ? 0 : a*b.
    # This proves that a zero operand still wins even when the product is NaN.
    for key in keys:
        path = next(folder.glob(f"*__{key}__*.dxil"))
        asm = subprocess.check_output([dxc, "-dumpbin", path], text=True)
        checks = dict(re.findall(r"(%\d+) = fcmp (?:fast )?oeq float (%\d+), 0\.000000e\+00", asm))
        pairs = {v: {checks.get(a), checks.get(b)} for v, a, b in
                 re.findall(r"(%\d+) = or i1 (%\d+), (%\d+)", asm)}
        products = {v: {a, b} for v, a, b in
                    re.findall(r"(%\d+) = fmul (?:fast )?float (%\d+), (%\d+)", asm)}
        guards = re.findall(r"select i1 (%\d+), float 0\.000000e\+00, float (%\d+)", asm)
        if not any(c in pairs and pairs[c] == products.get(m) for c, m in guards):
            raise AssertionError(f"{key} lacks a guarded product under {folder.name}")


def check_focus(dxc, folder, keys, ghosts):
    """Check the compiled sample coordinates and RGB consumers, not just changed digests."""
    def assembly(key):
        path = next(folder.glob(f"*__{key}__*.dxil"))
        return subprocess.check_output([dxc, "-dumpbin", path], text=True)

    for key in keys:
        asm = assembly(key)
        taps = re.findall(r"(%\d+) = call .*?@dx.op.sampleLevel.f32\(i32 62, %dx.types.Handle "
                          r"(%\d+), %dx.types.Handle %\d+, float (%\d+), float (%\d+),", asm)
        if len(taps) != 1:
            raise AssertionError(f"{key} expected one streak sampling loop")
        sample, texture, u, v = taps[0]
        if f"@dx.op.getDimensions(i32 72, %dx.types.Handle {texture}," not in asm:
            raise AssertionError(f"{key} aspect ratio missing")
        # Follow SSA inputs of the common multiplier applied to all three
        # channels. A vignette at the output pixel would fail this check.
        defs = dict(re.findall(r"^  (%\d+) = (.+)$", asm, re.M))
        products = {a: b for a, b in re.findall(r"fmul (?:fast )?float (%\d+), (%\d+)", asm)}
        rgb = [name for name, expr in defs.items()
               if re.match(rf"extractvalue %dx.types.ResRet.f32 {sample}, [012]$", expr)]
        factors = {products.get(x) for x in rgb}
        if len(rgb) != 3 or len(factors) != 1 or None in factors:
            raise AssertionError(f"{key} expected one weight for all sampled RGB")
        seen, pending = set(), list(factors)
        while pending:
            name = pending.pop()
            if name in seen:
                continue
            seen.add(name)
            if name not in (u, v, texture):
                pending.extend(re.findall(r"%\d+", defs.get(name, "")))
        if not {u, v, texture} <= seen:
            raise AssertionError(f"{key} streak weight must use that tap's own UV and dimensions")
    for key in ghosts:
        asm = assembly(key)
        for channel in range(3):
            if f"@dx.op.storeOutput.f32(i32 5, i32 0, i32 0, i8 {channel}, float 0.000000e+00)" not in asm:
                raise AssertionError(f"{key} nonzero ghost channel {channel}")


def check_bloom(args):
    """Test the loader, interface and validator across both independent choices."""
    for vignette in (False, True):
        for look, flags in (("", {"JAXE_FOCUSED_FLARES": "0"}),
                            ("soft-bloom", {"JAXE_SOFT_BLOOM": "1"}),
                            ("focused", {}), ("focused", {"JAXE_FOCUSED_FLARES": "1"})):
            root = args.replacements.resolve()
            variant = root / ("vignette" if vignette else "") / look
            path = variant / "7c649c422f6208e4.pixel.dxil"
            env = {k: v for k, v in os.environ.items() if not k.startswith("JAXE_") or k == "JAXE_DXIL"}
            env.update(JAXE_VIGNETTE=str(int(vignette)), JAXE_SHADER_REPLACE=str(root), **flags)
            sample = args.samples / "7c649c422f6208e4.dxbc"
            run = subprocess.run([args.exe, "translate", "--validate", "--list",
                                  sample if sample.exists() else args.samples],
                                 env=env, text=True, capture_output=True)
            lines = [line for line in run.stdout.splitlines() if "#7c649c422f6208e4" in line]
            if not any(f"replaced by {path}" in line for line in lines) or not any(
                    line.endswith(" validated") for line in lines):
                raise AssertionError(f"{path} failed to load or validate. Check JAXE_DXIL. {lines[-3:]}")
            print("validated", path.relative_to(root))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("samples", type=Path)
    parser.add_argument("--exe", type=Path, default=Path("target/release/jaxe.exe"))
    parser.add_argument("--reference", type=Path, help="Pre-change JAXE_EMIT_DUMP folder")
    parser.add_argument("--dxc", type=Path, help="Also inspect legacy zero guards in optimized DXIL")
    parser.add_argument("--replacements", type=Path, help="Validate all six final picture variants")
    args = parser.parse_args()
    inventory = Path(__file__).resolve().parents[1] / "docs/lighting/shader-map.csv"
    with inventory.open(encoding="utf-8-sig") as src:
        entries = {row["Container BLAKE3 prefix"][2:]: row["Program"] for row in csv.DictReader(src)}

    def find(*prefixes):
        return {key for key, name in entries.items() if name.startswith(prefixes)}

    masked = find("PS_MaskedGlareBlurPass_")
    unmasked = find("PS_GlareBlurPass_")
    ghosts = find("PS_CalculateGhosts_")
    bloom = find("PS_DownSampleBloomFilter_")
    fog = find("CS_GenerateRayCoords_")
    cases = [
        ("guard-off", dict(FOG_TILE_BOUNDS=0, FOCUSED_FLARES=0), fog),
        ("native", dict(STARBURST=100, LENS_GHOSTS=100), set()),
        ("masked", dict(MASKED_GLARE=0), masked),
        ("unmasked", dict(UNMASKED_GLARE=0), unmasked),
        ("ghosts", dict(LENS_GHOSTS=0), ghosts),
        ("starburst", dict(STARBURST=65), masked | unmasked),
        ("default", {}, masked | unmasked | ghosts),
        ("focused", dict(FOCUSED_FLARES=1), masked | unmasked | ghosts),
        ("focused-no-stars", dict(FOCUSED_FLARES=1, STARBURST=0), masked | unmasked | ghosts),
        ("focused-off", dict(FOCUSED_FLARES=0), set()),
        ("jitter", dict(GLARE_PRECISION=1, FOCUSED_FLARES=0), unmasked),
        ("reciprocal", dict(BLOOM_PRECISION=1, FOCUSED_FLARES=0), bloom),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        (work / "empty").mkdir()
        base = translate(args, work, "baseline", FOCUSED_FLARES=0)
        if not entries.keys() <= base.keys():
            raise AssertionError(f"Missing samples {entries.keys() - base.keys()}")
        if args.reference:
            old = digests(args.reference)
            if set(old) != set(base) or {k for k in old if old[k] != base[k]} != fog:
                raise AssertionError("Unexpected baseline change")
        for name, flags, expected in cases:
            result = translate(args, work, name, **flags)
            if name == "guard-off" and args.reference and result != old:
                raise AssertionError("Disabling fog correction did not restore original output")
            if name == "default":
                default = result
                if args.dxc:
                    check_focus(args.dxc, work / name, masked | unmasked, ghosts)
            if name == "focused" and result != default:
                raise AssertionError("Default launch and explicit Focused differ")
            delta = {k for k in base if base[k] != result.get(k)}
            print(name, len(result), "validated,", len(delta), "changed")
            if delta != expected or set(result) != set(base):
                raise AssertionError(f"{name} unexpected {delta - expected}, missing {expected - delta}")
        if args.replacements:
            check_bloom(args)
        if args.dxc:
            keys = find("CS_BloomDownsampleKaris", "PS_corona_cca")
            for mask in ("196863", "200959", "16716031"):
                translate(args, work, mask, SHADER_OPT=mask)
                check_legacy(args.dxc, work / mask, keys)
                print(mask, "legacy zero guards verified in", len(keys), "shaders")


if __name__ == "__main__":
    main()
