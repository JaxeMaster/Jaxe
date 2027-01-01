"""Prepare the vkd3d-proton source companion. No extraction or execution."""

import argparse
import hashlib
import io
import json
from pathlib import Path
from urllib.request import urlopen
from zipfile import ZipFile, ZipInfo


# v3.2 and its recursive gitlinks, in parent-first extraction order.
PROJECTS = (
    ("vkd3d-proton", "HansKristian-Work/vkd3d-proton", "16ff748bd71a8662ac993fdf66f79370357608c4",
     "."),
    ("Vulkan-Headers", "KhronosGroup/Vulkan-Headers", "ee2ec5fd83dafce291024683b50dc89219333076",
     "khronos/Vulkan-Headers"),
    ("SPIRV-Headers", "KhronosGroup/SPIRV-Headers", "f88a2d766840fc825af1fc065977953ba1fa4a91",
     "khronos/SPIRV-Headers"),
    ("dxil-spirv", "HansKristian-Work/dxil-spirv", "7ce4a2d2aae92fd4a078c10a59178bafa0668af0",
     "subprojects/dxil-spirv"),
    ("dxbc-spirv", "doitsujin/dxbc-spirv", "ffb2ce3d07acbeebcc0599a6de97c6972a5cea4e",
     "subprojects/dxil-spirv/subprojects/dxbc-spirv"),
    ("SPIRV-Cross", "KhronosGroup/SPIRV-Cross", "c8eacd0f807daa80d7c80762eda6343b03f50c9b",
     "subprojects/dxil-spirv/third_party/SPIRV-Cross"),
    ("SPIRV-Tools", "KhronosGroup/SPIRV-Tools", "ce1291d6b94ff29a7421c8bb9a67c3c2bc224f79",
     "subprojects/dxil-spirv/third_party/SPIRV-Tools"),
    ("dxil-headers", "KhronosGroup/SPIRV-Headers", "f6f78c717057ac7f5f3ea021f3f962aaf9d4da7e",
     "subprojects/dxil-spirv/third_party/spirv-headers"),
    ("dxbc-headers", "KhronosGroup/SPIRV-Headers", "c8ad050fcb29e42a2f57d9f59e97488f465c436d",
     "subprojects/dxil-spirv/subprojects/dxbc-spirv/submodules/spirv_headers"),
)
BUILD = """vkd3d-proton 3.2 (LGPL 2.1 or later) and recursive submodules
Extract each source archive into its indicated directory below, in order.
Strip the first path component of each archive. Use the upstream README.md
and package-release.sh in the top directory to build the unmodified library.
Each URL is https://codeload.github.com/<project>/tar.gz/<commit>.

"""


def entry(name):
    # Match the Windows archive metadata on every packaging host.
    info = ZipInfo(name)
    info.create_system = 0
    return info


def prepare(directory):
    notes = BUILD
    data = io.BytesIO()
    with ZipFile(data, "w") as archive:
        for name, project, commit, dest in PROJECTS:
            filename = name + ".tar.gz"
            url = f"https://codeload.github.com/{project}/tar.gz/{commit}"
            with urlopen(url, timeout=120) as response:
                archive.writestr(entry(filename), response.read(32 * 1024 * 1024))
            notes += f"{filename} -> {dest}\n{project} {commit}\n\n"
        archive.writestr(entry("BUILD.txt"), notes.encode())
    pins = json.loads(Path(__file__).with_name("package.json").read_text())
    if hashlib.sha256(data.getvalue()).hexdigest() != pins["radv-sources.zip"]:
        raise ValueError("Source archive differs from reviewed inputs")
    with (directory / "radv-sources.zip").open("xb") as stream:
        stream.write(data.getvalue())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    prepare(parser.parse_args().inputs)
