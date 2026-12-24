"""Contact sheet: python sheet.py out.png WIDTH COLS a.png b.png ...   (black bars at the top and bottom cut off)"""
import sys
from PIL import Image
out, w, cols, files = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4:]
pics = []
for f in files:
    p = Image.open(f).convert("RGB")
    p = p.crop((0, 60, p.width, p.height - 60)) if p.size == (1920, 1200) else p
    pics.append(p.resize((w, round(p.height * w / p.width)), Image.LANCZOS))
h = max(p.height for p in pics); rows = -(-len(pics) // cols)
s = Image.new("RGB", (w * cols, h * rows))
for i, p in enumerate(pics): s.paste(p, (i % cols * w, i // cols * h))
s.save(out); print(s.size)
