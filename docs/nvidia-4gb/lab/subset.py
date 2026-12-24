"""A second cache folder whose pipeline list holds only the pipelines with one shader stage, sharing the
real blob and shader folders by junction, so what it compiles lands in the real cache. usage: subset.py <cache> <subset> <stage name>"""
import collections, os, shutil, struct, subprocess, sys
real, sub, stage = sys.argv[1:4]
STAGES = ["vertex", "pixel", "domain", "hull", "geometry", "compute", "amplification", "mesh"]
data = open(f"{real}/pipelines/created-pipelines.bin", "rb").read()
at, out, kinds = 8, [data[:8]], collections.Counter()
while at + 4 <= len(data):
    n = struct.unpack_from("<I", data, at)[0]
    body = data[at + 4:at + 4 + n]
    if len(body) < n:
        break
    names = tuple(body[1 + 9 * i] for i in range(body[0]))
    kinds[names] += 1
    if STAGES.index(stage) in names:
        out.append(data[at:at + 4 + n])
    at += 4 + n
os.makedirs(f"{sub}/pipelines", exist_ok=True)
open(f"{sub}/pipelines/created-pipelines.bin", "wb").write(b"".join(out))
shutil.copyfile(f"{real}/pipelines/created-shaders.bin", f"{sub}/pipelines/created-shaders.bin")
for name in ("used-pipelines.txt", "drawn-pipelines.txt"):
    shutil.copyfile(f"{real}/pipelines/{name}", f"{sub}/pipelines/{name}")
for link, to in ((f"{sub}/pipelines/blobs", f"{real}/pipelines/blobs"), (f"{sub}/shaders", f"{real}/shaders")):
    if not os.path.exists(link):
        subprocess.run(["cmd", "/c", "mklink", "/J", os.path.normpath(link), os.path.normpath(to)], check=True, stdout=subprocess.DEVNULL)
print("stage bytes in the list", dict(kinds), "| kept", len(out) - 1)
