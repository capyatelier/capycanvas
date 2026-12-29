import argparse
import json
import math
import zlib
from concurrent.futures import ProcessPoolExecutor
from functools import partial
from pathlib import Path

import cv2
import numpy as np
import torch

from model import SelectionModel
from selecting import PaintedSelection, outline_map
from sources import LISTS, records
from strokes import REFERENCE_SIZE, next_stroke

LARGEST = 1000
STROKES = 3
BRUSH = 0.55
GOOD = 0.95
MOSTLY_FIXED = 0.25
SMALLEST_PART, SMALLEST_BLOB = 300, 200
SEARCHED, FOUND = 16, 1.5


def find(folder, outline):
    kept = LISTS / "test-outlines" / Path(outline).name
    return kept if kept.exists() else folder / outline


def read(folder, test):
    image = cv2.imread(str(folder / test["picture"]))[..., ::-1]
    scale = min(1, LARGEST / max(image.shape))
    image = np.ascontiguousarray(cv2.resize(image, None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA))
    return image, *(cv2.resize(cv2.imread(str(find(folder, test[name])), cv2.IMREAD_GRAYSCALE), image.shape[1::-1], interpolation=cv2.INTER_LINEAR) > 127 for name in ("outline", "whole") if test[name])


def overlap(selected, wanted):
    return float((selected & wanted).sum() / max(1, (selected | wanted).sum()))


def outline_match(selected, wanted):
    rims = [area & ~cv2.erode(area.astype(np.uint8), np.ones((3, 3), np.uint8), borderValue=1).astype(bool) for area in (selected, wanted)]
    if not (rims[0].any() and rims[1].any()):
        return 0.0
    reach = 2 * max(1, max(wanted.shape) / REFERENCE_SIZE)
    near = [cv2.distanceTransform((~rim).astype(np.uint8), cv2.DIST_L2, 5) <= reach for rim in rims]
    exact, complete = near[1][rims[0]].mean(), near[0][rims[1]].mean()
    return float(2 * exact * complete / max(1e-9, exact + complete))


def outline_found(lines, wanted):
    height, width = lines.shape
    depth = cv2.resize(wanted.astype(np.float32), (width, height), interpolation=cv2.INTER_AREA)
    rings, _ = cv2.findContours((depth > 0.5).astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    rim = np.concatenate(rings)[:, 0].astype(np.float32)
    smooth = cv2.GaussianBlur(depth, (0, 0), 3)
    slope = np.stack([cv2.Sobel(smooth, cv2.CV_32F, 1, 0), cv2.Sobel(smooth, cv2.CV_32F, 0, 1)], -1)[rim[:, 1].astype(int), rim[:, 0].astype(int)]
    length = np.hypot(*slope.T)
    rim, across = rim[length > 1e-4], (slope / np.maximum(length, 1e-4)[:, None])[length > 1e-4]
    away = np.arange(-SEARCHED, SEARCHED + 0.5, 0.5, np.float32)
    x, y = (rim[:, axis, None] + across[:, axis, None] * away for axis in (0, 1))
    seen = cv2.remap(lines, x, y, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE)
    return float((np.abs(away[seen.argmax(1)] + 0.5) <= FOUND).mean())


def brushes(name):
    return np.random.default_rng(zlib.crc32(name.encode()))


def on_page(folder, test, larger, image, *areas):
    if larger == 1:
        return image, *areas
    height, width = image.shape[:2]
    others = [other for other in records("test") if other["set"] == test["set"]]
    around = read(folder, others[brushes(test["picture"]).integers(len(others))])[0]
    page = cv2.resize(around, (round(width * larger), round(height * larger)), interpolation=cv2.INTER_LINEAR)
    top, left = (page.shape[0] - height) // 2, (page.shape[1] - width) // 2
    page[top : top + height, left : left + width] = image
    rest = (top, page.shape[0] - height - top), (left, page.shape[1] - width - left)
    return page, *(np.pad(area, rest) for area in areas)


def select_from_nothing(folder, model, size, larger, test):
    image, wanted = read(folder, test)
    found = outline_found(outline_map(model(), image, size), wanted) if model().outline_decoder and larger == 1 else None
    image, wanted = on_page(folder, test, larger, image, wanted)
    selection, rng, scores = PaintedSelection(model(), image), brushes(test["outline"]), []
    for _ in range(STROKES):
        stroke = next_stroke(selection.selected, wanted, np.zeros_like(wanted), rng, BRUSH)
        if stroke:
            selection.paint(stroke)
        scores.append((overlap(selection.selected, wanted), outline_match(selection.selected, wanted)))
    return dict(kind=test["kind"], outline_of=test["outline"], overlap=[score[0] for score in scores], outline=[score[1] for score in scores], found=found)


def blob_at_outline(wanted, rng):
    ys, xs = np.nonzero(wanted & ~cv2.erode(wanted.astype(np.uint8), np.ones((3, 3), np.uint8)).astype(bool))
    middle = rng.integers(len(ys))
    radius, turn, stretch = math.sqrt(wanted.sum()) * rng.uniform(0.12, 0.3), rng.uniform(0, math.pi), rng.uniform(1, 1.6)
    y, x = np.mgrid[: wanted.shape[0], : wanted.shape[1]]
    along = (x - xs[middle]) * math.cos(turn) + (y - ys[middle]) * math.sin(turn)
    across = (y - ys[middle]) * math.cos(turn) - (x - xs[middle]) * math.sin(turn)
    return (along / stretch) ** 2 + across**2 < radius**2


def mistake_to_fix(folder, kind, test, rng):
    image, wanted, *whole = read(folder, test)
    if whole:
        whole, part = whole[0], wanted & whole[0]
        enough = min(part.sum(), (whole & ~part).sum()) >= SMALLEST_PART
        return (image, whole, whole & ~part) if kind == "take a part off" else (image, whole & ~part, whole), enough
    blob = blob_at_outline(wanted, rng) & (wanted if kind == "fill a gap" else ~wanted)
    return (image, wanted ^ blob, wanted), blob.sum() >= SMALLEST_BLOB


def correct(folder, model, larger, job):
    kind, test = job
    rng = brushes(kind + test["outline"])
    (image, start, wanted), enough = mistake_to_fix(folder, kind, test, rng)
    if not enough:
        return None
    image, start, wanted = on_page(folder, test, larger, image, start, wanted)
    selection, left = PaintedSelection(model(), image), []
    selection.coverage = start.astype(np.float32)
    for _ in range(STROKES):
        stroke = next_stroke(selection.selected, wanted, np.zeros_like(wanted), rng, BRUSH)
        if stroke:
            selection.paint(stroke)
        left.append(float((selection.selected ^ wanted).sum() / (start ^ wanted).sum()))
    return dict(kind=kind, outline_of=test["outline"], left=left)


class Loaded:
    models = {}

    def __init__(self, path):
        self.path = path

    def __call__(self):
        if self.path not in self.models:
            torch.set_num_threads(1)
            cv2.setNumThreads(1)
            model = SelectionModel()
            model.load(self.path)
            self.models[self.path] = model.eval()
        return self.models[self.path]


def corrections(tests):
    return [(kind, test) for test in tests for kind in (("take a part off", "add a part") if test["whole"] else ("take a spill off", "fill a gap"))]


def report(selected, corrected):
    lines = [f"{'From nothing':<20}{'pictures':>9}{'1 stroke':>10}{'3 strokes':>10}{'outline':>10}{'95 % by 3':>11}{'map finds it':>14}"]
    for kind in sorted({row["kind"] for row in selected}):
        rows = [row for row in selected if row["kind"] == kind]
        found = [row["found"] for row in rows if row["found"] is not None]
        after = [np.mean([row[score][strokes - 1] for row in rows]) for score, strokes in (("overlap", 1), ("overlap", 3), ("outline", 3))]
        lines.append(f"{kind:<20}{len(rows):>9}{after[0]:>10.3f}{after[1]:>10.3f}{after[2]:>10.3f}{np.mean([row['overlap'][2] >= GOOD for row in rows]):>11.0%}" + (f"{np.mean(found):>14.0%}" if found else ""))
    lines.append(f"\n{'Corrections':<20}{'pictures':>9}{'fixed by 1':>11}{'made worse':>11}{'error left after 1, 2, 3':>26}")
    for kind in sorted({row["kind"] for row in corrected}):
        left = np.array([row["left"] for row in corrected if row["kind"] == kind])
        lines.append(f"{kind:<20}{len(left):>9}{(left[:, 0] < MOSTLY_FIXED).mean():>11.0%}{(left[:, 0] > 1).mean():>11.0%}{'  '.join(f'{value:.2f}' for value in np.median(left, 0)):>26}")
    return "\n".join(lines)


def main():
    asked = argparse.ArgumentParser()
    asked.add_argument("weights")
    asked.add_argument("result")
    asked.add_argument("--set", choices=("tuning", "final"), default="tuning")
    asked.add_argument("--page", type=float, default=1, help="how many times wider and higher than the picture the page is")
    asked.add_argument("--workers", type=int, default=4)
    asked = asked.parse_args()
    recipe = json.loads(Path("outline-recipe.json").read_text())
    folder, model, tests = Path(recipe["pictures"]), Loaded(asked.weights), [test for test in records("test") if test["set"] == asked.set]
    with ProcessPoolExecutor(asked.workers) as workers:
        selected = list(workers.map(partial(select_from_nothing, folder, model, recipe["size"], asked.page), [test for test in tests if not test["whole"]]))
        corrected = [row for row in workers.map(partial(correct, folder, model, asked.page), corrections(tests)) if row]
    Path(asked.result).write_text(json.dumps(dict(selected=selected, corrected=corrected)))
    print(report(selected, corrected))


if __name__ == "__main__":
    main()
