"""Dark tiles per picture, by run in tile-number order. If lists overlap, a set of tiles is dark exactly where
another set is lit, and the two counts add up to the overlap's length.
usage: tiles_pair.py <name>"""
import sys, glob, re
import numpy as np
from PIL import Image
name = sys.argv[1]
files = sorted(glob.glob(f"shots/{name}-*.png"), key=lambda f: int(re.search(r"-(\d+)\.png$", f)[1]) if re.search(r"-(\d+)\.png$", f) else 1e9)
files = [f for f in files if re.search(rf"{name}-\d+\.png$", f)]
W, H, X0, Y0, TW, TH = 40, 23, 0, 60, 48.0, 1080 / 23
pics = []
for f in files:
    a = np.asarray(Image.open(f).convert("L"), dtype=np.float32)
    t = np.zeros((H, W), np.float32)
    for r in range(H):
        for c in range(W):
            y0, y1 = int(Y0 + r * TH) + 6, int(Y0 + (r + 1) * TH) - 6
            x0, x1 = int(X0 + c * TW) + 6, int(X0 + (c + 1) * TW) - 6
            t[r, c] = a[y0:y1, x0:x1].mean()
    pics.append(t.ravel())
p = np.array(pics)
hi = p.max(0)
dark = p < hi * 0.72
flick = dark.any(0)
print(len(files), "pictures;", int(flick.sum()), "tiles change between dark and lit")
for i, d in enumerate(dark):
    print(f"{files[i][-6:-4]}: {int((d & flick).sum()):3d} dark of those:", " ".join(f"{t//W}/{t%W}" for t in np.flatnonzero(d & flick))[:260])
