"""Measure matched SDR crops across a headlight sweep or a static night sequence.

CSV columns: run,lamp,angle,region,x,y,width,height,frames
Use zero-padded frame names and one glob relative to the CSV per row.
Each row describes a stationary region in a single camera pose. Reposition
the regions between poses. Repeat a sweep with a new run name.
"""
import argparse
import csv
from glob import glob
import math
from pathlib import Path
from statistics import fmean, pstdev
import sys

from PIL import Image


def linear(v):
    x = v / 255
    return x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4


LUT = tuple(map(linear, range(256)))


def luminance(image, box):
    if image.mode not in ("RGB", "RGBA", "L") or image.format != "PNG":
        raise ValueError("use SDR sRGB PNG frames")
    if not (0 <= box[0] < box[2] <= image.width and 0 <= box[1] < box[3] <= image.height):
        raise ValueError(f"crop {box} outside {image.size}")
    crop = image.crop(box).convert("RGB")
    pixels = crop.get_flattened_data() if hasattr(crop, "get_flattened_data") else crop.getdata()
    return [0.2126 * LUT[r] + 0.7152 * LUT[g] + 0.0722 * LUT[b] for r, g, b in pixels]


def metrics(paths, box, threshold):
    """Fixed edge mask from frame one. Differences are linear luminance units."""
    if not paths:
        raise ValueError("empty frame sequence")
    w = box[2] - box[0]
    means, areas, edges, flats = [], [], [], []
    previous = None
    for path in paths:
        with Image.open(path) as image:
            values = luminance(image, box)
            if previous is None:
                size = image.size
                edge = set()
                for i, value in enumerate(values):
                    for j in (i - 1 if i % w else i, i - w if i >= w else i):
                        if max(value, values[j]) >= threshold and abs(value - values[j]) >= threshold / 2:
                            edge.update((i, j))
            else:
                if image.size != size:
                    raise ValueError("frame size changed within a sequence")
                differences = [abs(a - b) for a, b in zip(previous, values)]
                if edge:
                    edges.append(fmean(differences[i] for i in edge))
                if len(edge) < len(values):
                    flats.append(fmean(d for i, d in enumerate(differences) if i not in edge))
            means.append(fmean(values))
            areas.append(sum(v >= threshold for v in values))
            previous = values
    return dict(frames=len(paths), mean=fmean(means), sigma=pstdev(means),
                bright_pixels=fmean(areas), edge_delta=fmean(edges) if edges else None,
                flat_delta=fmean(flats) if flats else None,
                parity_delta=abs(fmean(means[::2]) - fmean(means[1::2])) if len(means) >= 2 else None)


def measure(manifest, threshold):
    if not 0 < threshold <= 1:
        raise ValueError("threshold must be in (0, 1]")
    results = {}
    with manifest.open(encoding="utf-8-sig", newline="") as src:
        for row in csv.DictReader(src):
            run, lamp, region = (row[k] for k in ("run", "lamp", "region"))
            angle = float(row["angle"])
            key = (run, lamp, region, angle)
            if not math.isfinite(angle) or key in results:
                raise ValueError(f"invalid or duplicate pose {key}")
            x, y, w, h = (int(row[k]) for k in ("x", "y", "width", "height"))
            paths = sorted(glob(str(manifest.parent / row["frames"])))
            results[key] = metrics(paths, (x, y, x + w, y + h), threshold)
    for (run, lamp, region, angle), summary in results.items():
        head = results.get((run, lamp, region, 0), {}).get("mean")
        yield dict(run=run, lamp=lamp, region=region, angle=angle, **summary,
                   head_on_ratio=summary["mean"] / head if head else None)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("--threshold", type=float, default=0.25, help="linear luminance for bright pixels")
    args = parser.parse_args()
    try:
        results = list(measure(args.manifest, args.threshold))
        if not results:
            raise ValueError("no measurements in manifest")
    except (OSError, KeyError, ValueError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, fieldnames=results[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(results)


if __name__ == "__main__":
    main()
