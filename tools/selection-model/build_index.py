import json
import sys
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import cv2
import numpy as np

from sources import ARTWORKS, CUTOUTS, MAKERS, PHOTOS, outlines, picture, records, split

cv2.setNumThreads(1)
SMALLEST_SIDE = 96
PIXEL_ART_SIDE = 40
SMALLEST_SUBJECT, LEAST_AGREEMENT = 0.01, 0.85
INSIDE, PIECE = 0.9, 0.7
APART = 0.02
WORN_OR_ATTACHED = set(
    "Suit,Dress,Jeans,Clothing,Shirt,Hat,Boot,Trousers,Shorts,Wheel,Bicycle wheel,Tire,Footwear,Sandal,High heels,Glove,Boxing glove,Tie,Scarf,Skirt,Miniskirt,Coat,Jacket,Swimwear,"
    "Brassiere,Sock,Belt,Glasses,Sunglasses,Goggles,Watch,Necklace,Earrings,Crown,Tiara,Helmet,Bicycle helmet,Football helmet,Fedora,Sombrero,Cowboy hat,Sun hat,Swim cap,Fashion accessory,"
    "Human hair,Human head,Human face,Human eye,Human ear,Human nose,Human mouth,Human arm,Human hand,Human foot,Human leg,Human beard,Vehicle registration plate,Handbag,Backpack,Picture frame".split(",")
)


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


def picture_of_cutout(record):
    return picture(CUTOUTS, record)


def cutouts(folder, workers, part):
    kept = []
    for pack, share in (("fluent", 0.6), ("kenney", 0.4)):
        allowed = [record for record in split(CUTOUTS, part) if record["pack"] == pack]
        subject = MAKERS[CUTOUTS] if pack == "fluent" else picture_of_cutout
        variants = Counter(map(subject, allowed))
        jobs = [(folder, picture(CUTOUTS, record), variants[subject(record)]) for record in allowed]
        with ProcessPoolExecutor(workers) as pool:
            found = [entry for entry in pool.map(describe_cutout, jobs, chunksize=64) if entry]
        total = sum(entry["weight"] for entry in found)
        kept += [entry | dict(weight=share * entry["weight"] / total) for entry in found]
        print(pack, "kept", len(found), "of", len(jobs))
    return kept


def subjects_and_pieces(job):
    folder, file, found = job
    masks = [cv2.resize(cv2.imread(str(folder / outline["mask"]), cv2.IMREAD_GRAYSCALE), (256, 256), interpolation=cv2.INTER_AREA) > 127 for outline in found]
    subjects, pieces = [], []
    for outline, mask in zip(found, masks):
        around = [other for other, whole in zip(found, masks) if whole is not mask and (whole & mask).sum() > INSIDE * mask.sum() and mask.sum() < PIECE * whole.sum()]
        if around:
            pieces.append(dict(file=file, mask=outline["mask"], whole=max(around, key=lambda other: other["share"])["mask"], share=outline["share"]))
        elif not outline.get("attached"):
            apart = [other["mask"] for other, elsewhere in zip(found, masks) if elsewhere is not mask and not other.get("attached") and (elsewhere & mask).sum() < APART * min(mask.sum(), elsewhere.sum())]
            subjects.append(dict(file=file, mask=outline["mask"], beside=apart, share=outline["share"]))
    return subjects, pieces


def outlined(folder, workers, part):
    allowed = {picture(source, record) for source in (PHOTOS, ARTWORKS) for record in split(source, part)}
    kinds = {outline["file"]: outline["kind"] for record in records(PHOTOS) for outline in outlines(record)}
    pictures, wholes = {}, {}
    for job in ("photos", "paintings"):
        for entry in map(json.loads, (folder / f"{job}.jsonl").read_text().splitlines()):
            good = [outline | dict(attached=kinds.get(outline["mask"]) in WORN_OR_ATTACHED) for outline in entry["outlines"] if outline["share"] > SMALLEST_SUBJECT and outline.get("agreement", 1) > LEAST_AGREEMENT]
            if good and entry["file"] in allowed:
                pictures.setdefault(job, []).append((folder, entry["file"], good))
                wholes[entry["file"]] = max(good, key=lambda outline: outline["share"])["mask"]
    groups = dict(photos=[], paintings=[], pieces=[])
    with ProcessPoolExecutor(workers) as pool:
        for job, entries in pictures.items():
            for subjects, pieces in pool.map(subjects_and_pieces, entries, chunksize=32):
                groups[job] += subjects
                groups["pieces"] += pieces
    for entry in map(json.loads, (folder / "parts.jsonl").read_text().splitlines()):
        groups["pieces"] += [dict(file=entry["file"], mask=outline["mask"], whole=wholes[entry["file"]], share=outline["share"]) for outline in entry["outlines"] if entry["file"] in wholes]
    kept = []
    for group, entries in groups.items():
        kept += [dict(file=entry["file"], mask=entry["mask"], whole=entry.get("whole"), beside=entry.get("beside", []), group=group, weight=entry["share"] ** 0.5) for entry in entries]
        print(group, len(entries))
    return kept


def backdrops(folder, part):
    files = [picture(ARTWORKS, record) for record in split(ARTWORKS, part) if record["use"] == "background"]
    return [file for file in files if (folder / file).exists()]


def main():
    folder, workers = Path(sys.argv[1]), int(sys.argv[2])
    for part, file in enumerate(("index.json", "held-out.json")):
        index = dict(cutouts=cutouts(folder, workers, part), outlined=outlined(folder, workers, part), backdrops=backdrops(folder, part))
        (folder / file).write_text(json.dumps(index))
        print(file, {name: len(entries) for name, entries in index.items()})


if __name__ == "__main__":
    main()
