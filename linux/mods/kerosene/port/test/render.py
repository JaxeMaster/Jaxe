#!/usr/bin/env python3
"""Paints a drawing that mock_host dumped: render.py <dump folder> <step> <out.png> [font.ttf]. Needs Pillow."""
import struct, sys
from PIL import Image, ImageDraw, ImageFont

folder, step, out = sys.argv[1:4]
face = sys.argv[4] if len(sys.argv) > 4 else "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
pic = Image.new("RGBA", (1920, 1080), (70, 95, 110, 255))
clip = []

def paint(draw_on):
    layer = Image.new("RGBA", pic.size)
    draw_on(ImageDraw.Draw(layer), layer)
    if clip:
        x, y, w, h = clip[-1]
        mask = Image.new("L", pic.size)
        ImageDraw.Draw(mask).rectangle([x, y, x + w, y + h], fill=255)
        layer = Image.composite(layer, Image.new("RGBA", pic.size), mask)
    pic.alpha_composite(layer)

col = lambda c: tuple(int(max(0, min(1, float(v))) * 255) for v in c)
for line in open(f"{folder}/{step}.txt", encoding="utf-8"):
    k, _, rest = line.rstrip("\n").partition(" ")
    a = rest.split(" ")
    if k == "rect":
        x, y, w, h = map(float, a[:4])
        if w > 0 and h > 0: paint(lambda d, l: d.rounded_rectangle([x, y, x + w, y + h], float(a[4]), fill=col(a[5:9])))
    elif k == "outline":
        x, y, w, h = map(float, a[:4])
        paint(lambda d, l: d.rounded_rectangle([x, y, x + w, y + h], float(a[4]), outline=col(a[6:10]), width=max(1, int(float(a[5])))))
    elif k == "line":
        paint(lambda d, l: d.line(list(map(float, a[:4])), fill=col(a[5:9]), width=max(1, round(float(a[4])))))
    elif k == "tri":
        paint(lambda d, l: d.polygon(list(map(float, a[:6])), fill=col(a[6:10])))
    elif k == "circle":
        x, y, r = map(float, a[:3])
        paint(lambda d, l: d.ellipse([x - r, y - r, x + r, y + r], fill=col(a[3:7])))
    elif k == "text":
        x, y, s = map(float, a[:3])
        f = ImageFont.truetype(face, max(4, round(17 * s)))
        t = " ".join(a[8:])
        w = f.getlength(t)
        paint(lambda d, l: d.text((x - w * {0: 0, 1: .5, 2: 1}.get(int(a[7]), 0), y), t, font=f, fill=col(a[3:7])))
    elif k in ("image", "canvas"):
        x, y, w, h = map(float, a[:4])
        if k == "image":
            im = Image.open(" ".join(a[8:])).convert("RGBA")
        else:
            raw = open(f"{folder}/canvas{a[8]}.rgba", "rb").read()
            im = Image.frombytes("RGBA", struct.unpack("II", raw[:8]), raw[8:])
        im = im.resize((max(1, round(w)), max(1, round(h))))
        im.putalpha(im.getchannel("A").point(lambda v: int(v * float(a[7]))))
        paint(lambda d, l: l.paste(im, (round(x), round(y))))
    elif k == "clip":
        clip.append(list(map(float, a[:4])))
    elif k == "unclip":
        clip.pop()
pic.convert("RGB").save(out)
