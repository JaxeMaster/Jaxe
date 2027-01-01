"""Run with the path to a built jaxe.exe. Never pass a game to the command."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(exe, root, bench="1", camera=None, upscaler="off", execute=True, blocked=False):
    env = {k: v for k, v in os.environ.items() if not k.startswith("JAXE_")}
    env.update(JAXE_NO_MODS="1", JAXE_DRIVE_BENCH=bench, JAXE_UPSCALER=upscaler,
               JAXE_DATA_DIR=str(root / "data"), JAXE_CACHE_DIR=str(root / "cache"))
    if camera is not None:
        env["JAXE_DRIVE_CAMERA"] = camera
    command = [exe, "run", root / "missing.exe"]
    if execute:
        command.append("--execute")
    result = subprocess.run(command, env=env, cwd=root, capture_output=True, timeout=30)
    expected = b"detached drive" if blocked else b"reading "
    if result.returncode == 0 or expected not in result.stderr:
        raise AssertionError((bench, camera, upscaler, execute, result.stderr))


if __name__ == "__main__":
    binary = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        check(binary, folder, blocked=True)
        check(binary, folder, camera="1", upscaler=" OFF ", blocked=True)
        check(binary, folder, bench="0")
        check(binary, folder, camera="0")
        check(binary, folder, upscaler="fsr")
        check(binary, folder, execute=False)
    print("Detached drive preflight and four launch controls passed")
