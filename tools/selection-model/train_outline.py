import json
import math
import sys
import time
from pathlib import Path

import cv2
import numpy as np
import torch
import torch.nn.functional as F

from edge import SURE_WEIGHT, settle_outline
from examples import LARGEST_SHARE, MOST_TRIES, NO_SUBJECT, PADDING, SMALLEST_SHARE, SOLID, Library, composite, finish, outlined_picture, to_pixels
from model import OutlineDecoder, SelectionModel
from selecting import MEAN, STD
from train import save

LINE = 0.8
ON_LINE, BESIDE_LINE = 1.5, 14
INSIDE_WEIGHT, OUTSIDE_WEIGHT = 0.5, 0.2
MARGIN = 3
NOWHERE = 999


def distance_inside(area):
    area = area.astype(np.uint8)
    if not area.any() or area.all():
        return np.full(area.shape, -NOWHERE, np.float32)
    inner, outer = (cv2.distanceTransform(part, cv2.DIST_L2, 5) for part in (area, 1 - area))
    return np.where(area, inner - 0.5, 0.5 - outer).astype(np.float32)


def on_color_step(area, pixels, moves):
    certainty = SURE_WEIGHT * np.clip(distance_inside(area), -moves, moves)
    return settle_outline(pixels, area, certainty, np.zeros((2, *area.shape), bool), moves) > SOLID


def outline_example(library, size, moves, rng):
    for _ in range(MOST_TRIES):
        composed = rng.random() < library.composed_share
        example = (composite if composed else outlined_picture)(library, size, rng)
        if example is None or not SMALLEST_SHARE < (example[1] > SOLID).mean() < LARGEST_SHARE:
            continue
        image, target, _, earlier = example
        height, width = image.shape[:2]
        areas = [area[:height, :width] > SOLID for area in (target, earlier) if (area > SOLID).any()]
        depths = [distance_inside(on_color_step(area, to_pixels(image), moves) if moves and not composed else area) for area in areas]
        picture = np.full((size, size, 3), PADDING, np.uint8)
        picture[:height, :width] = finish(image, rng)
        away, inside, known = np.full((size, size), NOWHERE, np.float32), np.zeros((size, size), bool), np.zeros((size, size), bool)
        away[:height, :width] = np.abs(depths).min(0)
        inside[:height, :width] = np.max(depths, 0) > 0
        known[MARGIN : height - MARGIN, MARGIN : width - MARGIN] = True
        return picture, away, inside, known, composed
    raise ValueError(NO_SUBJECT)


class OutlineExamples(torch.utils.data.IterableDataset):
    def __init__(self, recipe):
        self.recipe = recipe

    def __iter__(self):
        torch.set_num_threads(1)
        worker = torch.utils.data.get_worker_info()
        library, rng = Library(self.recipe["pictures"], self.recipe["mix"]), np.random.default_rng([self.recipe["seed"], worker.id if worker else 0])
        while True:
            yield tuple(torch.as_tensor(part) for part in outline_example(library, self.recipe["size"], self.recipe["rough_moves"], rng))


def outline_cost(guess, away, inside, known, trust):
    wrong = F.binary_cross_entropy_with_logits(guess, torch.exp(-((away / LINE) ** 2) / 2), reduction="none")
    far = known & (away >= BESIDE_LINE)
    parts = [(known & (away < ON_LINE), 1), (known & (away >= ON_LINE) & (away < BESIDE_LINE), 1), (far & inside, INSIDE_WEIGHT), (far & ~inside, OUTSIDE_WEIGHT)]
    return (trust * sum(weight * (wrong * part).sum((1, 2)) / part.sum((1, 2)).clamp(min=50) for part, weight in parts)).mean()


def main():
    recipe = json.loads(Path(sys.argv[1]).read_text()) | json.loads(sys.argv[2] if len(sys.argv) > 2 else "{}")
    if Path(recipe["start"]).resolve() == Path(recipe["result"]).resolve():
        sys.exit("start and result are the same file")
    print(recipe, flush=True)
    torch.set_num_threads(1)
    torch.manual_seed(recipe["seed"])
    model = SelectionModel()
    model.load(recipe["start"])
    model.outline_decoder = OutlineDecoder()
    model = model.cuda().eval().requires_grad_(False)
    decoder = model.outline_decoder.requires_grad_(True)
    torch.nn.init.constant_(decoder.cells.bias, -3)
    optimizer = torch.optim.AdamW(decoder.parameters(), lr=0, weight_decay=1e-3)
    batches = iter(torch.utils.data.DataLoader(OutlineExamples(recipe), batch_size=recipe["batch"], num_workers=recipe["workers"], pin_memory=True, prefetch_factor=2))
    started, costs = time.time(), []
    for step in range(1, recipe["steps"] + 1):
        for group in optimizer.param_groups:
            group["lr"] = recipe["rate"] * (min(1, step / 100) * (0.5 + 0.5 * math.cos(math.pi * step / recipe["steps"])) + 0.01)
        image, away, inside, known, composed = (part.cuda(non_blocking=True) for part in next(batches))
        pixels = (image.permute(0, 3, 1, 2).float() - MEAN.cuda()) / STD.cuda()
        with torch.autocast("cuda", torch.bfloat16):
            with torch.no_grad():
                reading = model.image_encoder(pixels)
            guess = decoder(reading)
        cost = outline_cost(guess.float(), away, inside, known, torch.where(composed, 1.0, recipe["rough"]))
        optimizer.zero_grad(set_to_none=True)
        cost.backward()
        torch.nn.utils.clip_grad_norm_(decoder.parameters(), 5.0)
        optimizer.step()
        costs.append(cost.item())
        if step % recipe["report_every"] == 0:
            print(f"{step} of {recipe['steps']} {step * recipe['batch'] / (time.time() - started):.1f}/s cost {np.mean(costs[-recipe['report_every'] :]):.3f}", flush=True)
        if step % 1000 == 0 or step == recipe["steps"]:
            save(model, recipe, step)
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
