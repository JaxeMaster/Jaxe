"""usage: names.py <regex>   names in the game's shader binaries (created-shaders.bin), with the bytes around the first few"""
import os, re, sys
b = open(os.path.join(os.environ["LOCALAPPDATA"], "jaxe/cache/pipelines/created-shaders.bin"), "rb").read()
want = re.compile(sys.argv[1], re.I)
seen = {}
for m in re.finditer(rb"(?:CS|PS|VS|MS|AS)_[A-Za-z0-9_]{4,120}", b):
    n = m[0].decode()
    if want.search(n): seen.setdefault(n, []).append(m.start())
for n, at in sorted(seen.items()): print(len(at), n, at[:2])
print(len(b), b[:64].hex())
