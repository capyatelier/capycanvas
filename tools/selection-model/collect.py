import json
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from functools import partial
from pathlib import Path

import cv2
import numpy as np

from edge import disc
from kept_out import shows_default_painting
from regions import closed, closed_pockets, grown, large_pieces, opened
from sources import ARTWORKS, CUTOUTS, MAKERS, PRODUCTS, held_out, picture, records

cv2.setNumThreads(1)
SMALLEST_SIDE = 96
PIXEL_ART_SIDE = 40
PRODUCT_SIDE, PAPER, SMALLEST_BODY, SMALLEST_HOLE, MARGIN = 1600, 12, 60, 150, 3
MEASURED_SIDE, ROOM = 512, 24
LEAST_GAPS, LEAST_THIN = {5: 0.003, 18: 0.01}, {5: 0.01, 18: 0.03}


def describe_cutout(job):
    folder, file, variants = job
    image = cv2.imread(str(folder / file), cv2.IMREAD_UNCHANGED)
    if image is None or image.ndim != 3 or image.shape[2] != 4:
        return None
    coverage = image[..., 3]
    ys, xs = np.nonzero(coverage > 20)
    if len(ys) < 60:
        return None
    image = image[ys.min() : ys.max() + 1, xs.min() : xs.max() + 1]
    side, coverage = max(image.shape[:2]), image[..., 3]
    pixel_art = side <= PIXEL_ART_SIDE
    if side < SMALLEST_SIDE and not pixel_art:
        return None
    step = max(1, side // 200)
    small, seen = image[::step, ::step, :3], coverage[::step, ::step]
    colors = np.unique((small[seen > 200] >> 5).astype(np.int32) @ [1, 8, 64], return_counts=True)[1]
    if len(colors) == 0:
        return None
    portion = colors / colors.sum()
    variety = float(np.exp(-(portion * np.log(portion)).sum()))
    filled, soft = float((seen > 127).mean()), float(((seen > 40) & (seen < 215)).sum() / max(1, (seen > 20).sum()))
    pieces = cv2.connectedComponents((seen > 127).astype(np.uint8))[0] - 1
    if filled > 0.95 or filled < 0.08 or soft > 0.25 or variety < 1.8 or pieces > 12:
        return None
    return dict(file=str(file), weight=min(variety, 8) * (0.15 if pixel_art else 1) / variants, pixel_art=pixel_art)


def cutouts(folder, pool):
    kept = []
    for pack, share in (("fluent", 0.6), ("kenney", 0.4)):
        allowed = [record for record in records(CUTOUTS) if record["pack"] == pack and not held_out(CUTOUTS, record)]
        subject = MAKERS[CUTOUTS] if pack == "fluent" else partial(picture, CUTOUTS)
        variants = Counter(map(subject, allowed))
        found = [entry for entry in pool.map(describe_cutout, [(folder, picture(CUTOUTS, record), variants[subject(record)]) for record in allowed], chunksize=64) if entry]
        total = sum(entry["weight"] for entry in found)
        kept += [entry | dict(weight=share * entry["weight"] / total) for entry in found]
    return kept


def cut_out(photo):
    scale = PRODUCT_SIDE / max(photo.shape[:2])
    if scale < 1:
        photo = cv2.resize(photo, None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA)
    ink = 255 - photo.min(-1).astype(np.int16)
    _, labels, boxes, _ = cv2.connectedComponentsWithStats((ink > PAPER).astype(np.uint8), connectivity=8)
    large = boxes[:, cv2.CC_STAT_AREA] >= SMALLEST_BODY
    large[0] = False
    body = large[labels]
    full_ink = cv2.dilate(np.where(body, ink, 0).astype(np.float32), disc(3))
    coverage = np.clip(ink / np.maximum(full_ink, 1), 0, 1) * grown(body, 4)
    coverage[~grown(~body, 2)] = 1
    holes = closed_pockets(coverage > 0.5)
    coverage[holes & ~large_pieces(holes, SMALLEST_HOLE)] = 1
    color = (photo.astype(np.float32) - 255 * (1 - coverage[..., None])) / np.maximum(coverage[..., None], 0.05)
    ys, xs = np.nonzero(body)
    inside = slice(max(0, ys.min() - MARGIN), ys.max() + MARGIN + 1), slice(max(0, xs.min() - MARGIN), xs.max() + MARGIN + 1)
    return np.dstack([color.clip(0, 255), coverage * 255]).round().astype(np.uint8)[inside]


def share_of(part, reach, area):
    part = cv2.morphologyEx(part.astype(np.uint8), cv2.MORPH_OPEN, np.ones((2, 2), np.uint8))
    sizes = cv2.connectedComponentsWithStats(part)[2][1:, cv2.CC_STAT_AREA]
    return sizes[sizes >= reach**2].sum() / area.sum()


def describe_product(folder, file):
    cutout = cut_out(cv2.imread(str(folder / file)))
    file = str(Path(file).with_suffix(".png"))
    cv2.imwrite(str(folder / file), cutout)
    scale = MEASURED_SIDE / max(cutout.shape[:2])
    area = np.pad(cv2.resize(cutout[..., 3], None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA) > 127, ROOM)
    has_gaps = any(share_of(closed(area, reach) & ~area, reach, area) > least for reach, least in LEAST_GAPS.items())
    has_thin = any(share_of(area & ~opened(area, reach), reach, area) > least for reach, least in LEAST_THIN.items())
    return file, has_gaps, has_thin


def products(folder, pool):
    found = list(pool.map(partial(describe_product, folder), [picture(PRODUCTS, record) for record in records(PRODUCTS)], chunksize=8))
    gaps = [file for file, has_gaps, _ in found if has_gaps]
    return {"whole": [file for file, *_ in found], "open gap": gaps, "closed pocket": gaps, "thin": [file for file, _, has_thin in found if has_thin]}


def backdrops(folder):
    files = [picture(ARTWORKS, record) for record in records(ARTWORKS) if record["use"] == "background" and not held_out(ARTWORKS, record)]
    return [file for file in files if (folder / file).exists()]


def outlined(folder):
    pictures = [json.loads(line) for listing in sorted(folder.glob("outlined-*.jsonl")) for line in listing.read_text().splitlines()]
    return [chosen for chosen in pictures if chosen["outlines"]]


def main():
    folder = Path(sys.argv[1])
    with ProcessPoolExecutor(int(sys.argv[2])) as pool:
        index = dict(cutouts=cutouts(folder, pool), backdrops=backdrops(folder), products=products(folder, pool), pictures=outlined(folder))
        used = sorted({folder / file for file in [*index["backdrops"], *(entry["file"] for entry in index["pictures"])]})
        if copies := [str(file) for file, shown in zip(used, pool.map(shows_default_painting, used, chunksize=64)) if shown]:
            sys.exit(f"These pictures show a default painting of the app, which is kept for checking: {', '.join(copies)}")
    (folder / "index.json").write_text(json.dumps(index))
    print({name: len(entries["whole"] if name == "products" else entries) for name, entries in index.items()})


if __name__ == "__main__":
    main()
