"""Flicker of a still scene: how many 16x16-pixel tiles of the render jump in brightness and back between pictures.
usage: flicker.py <name> [name...]   reads shots/<name>-<n>.png, writes shots/<name>-heat.png"""
import glob, os, sys
import numpy as np
from PIL import Image
here = os.path.dirname(os.path.abspath(__file__))


def measure(pics, tile=48):
    """pics: n x h x w brightness 0..255. A tile flickers where its mean jumps by over 6 and comes back by over half of that."""
    n, h, w = pics.shape
    m = pics[:, : h // tile * tile, : w // tile * tile].reshape(n, h // tile, tile, w // tile, tile).mean((2, 4))
    d = np.diff(m, axis=0)
    back = (np.abs(d[:-1]) > 6) & (d[:-1] * d[1:] < 0) & (np.abs(d[1:]) > np.abs(d[:-1]) / 2)
    return back.any(0), np.abs(d).max(0), float(np.abs(np.diff(pics.astype(np.float32), axis=0)).mean())


if sys.argv[1:] == ["test"]:
    a = np.full((6, 96, 96), 100.0); b = a.copy(); b[::2, :48, :48] = 140; c = a.copy(); c[3:, :48, :48] = 140
    assert measure(a)[0].sum() == 0 and measure(b)[0].sum() == 1 and measure(c)[0].sum() == 0
    print("ok"); sys.exit()
for name in sys.argv[1:]:
    files = sorted(glob.glob(f"{here}/shots/{name}-[0-9]*.png"), key=lambda p: int(p.rsplit("-", 1)[1][:-4]))
    pics = np.stack([np.asarray(Image.open(f).convert("L"), dtype=np.float32)[60:1140] for f in files])
    keep = [0] + [i for i in range(1, len(pics)) if np.abs(pics[i] - pics[i - 1]).mean() > 0.02]  # the same frame twice
    bad, jump, noise = measure(pics[keep])
    Image.fromarray(np.kron(np.clip(jump * 6, 0, 255).astype(np.uint8), np.ones((12, 12), np.uint8))).save(f"{here}/shots/{name}-heat.png")
    print(f"{name}: {bad.sum()} of {bad.size} tiles flicker, largest tile jump {jump.max():.0f}, frame-to-frame change {noise:.2f}, {len(keep)} distinct pictures")
