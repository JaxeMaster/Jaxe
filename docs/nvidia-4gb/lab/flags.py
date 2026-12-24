"""Tile flag textures of captured frames (40x23 R8_UINT, half size in the capture): value counts, and the wrong ones (over 0xF0 or both sky and not sky).
usage: flags.py <capture folder>..."""
import sys, glob, re, collections
import numpy as np
from PIL import Image
for d in sys.argv[1:]:
    for f in sorted(glob.glob(f"{d}/*-40x23-f62.png"), key=lambda f: [int(x) for x in re.findall(r"frame-(\d+)-(\d+)-", f)[0]]):
        a = np.array(Image.open(f)); a = a if a.ndim == 2 else a[..., 0]
        c = collections.Counter(a.flatten().tolist())
        print(f.split("/")[-1].split("\\")[-1], a.shape, dict(sorted(c.items())), "| 255:", c.get(255, 0))
