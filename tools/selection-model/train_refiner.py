import json
import math
import sys
import time
from functools import partial
from pathlib import Path

import cv2
import numpy as np
import torch
import torch.nn.functional as F
from safetensors.torch import save_file

from edge import disc
from examples import SOLID, Library, blend_in, change_light, composite, finish, read_cutout, read_rgb, resized, shapes, to_pixels
from refiner import SIDE, Refiner, look_closely
from teacher import INPUT, Teacher, crops, overlap
from train import widest

PRODUCTS_BELOW, COMPOSITES_BELOW, WITH_GAPS = 0.75, 0.93, 0.5
SMALLEST_BACKDROP, SMALLEST_SUBJECT = 640, 40
SMALLEST_WINDOW, NARROW, FEWEST_NARROW = 96, 0.03, 20
SAME_THING, NARROW_SIDE = 0.5, 19
AT_EDGE, WRONG, IN_NARROW, DICE = 4, 4, 4, 0.3
LEAST_RATE = 2e-6


def product_scene(library, rng):
    files = library.products["open gap" if rng.random() < WITH_GAPS else "whole"]
    cutout = read_cutout(library.folder / files[rng.integers(len(files))])
    image = read_rgb(library.folder / library.backdrops[rng.integers(len(library.backdrops))])
    enlarge = SMALLEST_BACKDROP / min(image.shape[:2])
    if enlarge > 1:
        image = cv2.resize(image, None, fx=enlarge, fy=enlarge, interpolation=cv2.INTER_CUBIC).clip(0, 1)
    height, width = image.shape[:2]
    cutout = resized(cutout, min(rng.uniform(0.5, 0.92) * height / cutout.shape[0], 0.9 * width / cutout.shape[1], 1))
    if rng.random() < 0.5:
        cutout = cutout[:, ::-1]
    corner = [rng.integers(0, whole - length + 1) for whole, length in zip(image.shape, cutout.shape[:2])]
    image, target = blend_in(np.ascontiguousarray(image), change_light(cutout[..., :3].copy(), rng), cutout[..., 3], corner, rng)
    image = image + rng.standard_normal((height, width, 1), np.float32) * rng.uniform(0, 0.02)
    return to_pixels(image.clip(0, 1).astype(np.float32)), target


def exact_scene(library, rng):
    kind = rng.random()
    if kind < PRODUCTS_BELOW:
        return product_scene(library, rng)
    made = composite(library, 900, rng) if kind < COMPOSITES_BELOW else shapes("whole", rng)
    return made and (finish(made[0], rng), made[1])


def filling_view(image, target):
    scale = INPUT / max(target.shape)
    shape = round(target.shape[1] * scale), round(target.shape[0] * scale)
    image, target = cv2.resize(image, shape, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_CUBIC), cv2.resize(target, shape, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_LINEAR)
    room = (0, INPUT - shape[1]), (0, INPUT - shape[0])
    return np.pad(image, (*room, (0, 0))), np.pad(target, room), shape[::-1]


def narrow_rims(target, shape, reach):
    solid, near = (target > SOLID).astype(np.uint8), np.ones((3, 3), np.uint8)
    rim = np.zeros_like(solid)
    rim[: shape[0], : shape[1]] = cv2.morphologyEx(solid[: shape[0], : shape[1]], cv2.MORPH_GRADIENT, near)
    gaps = cv2.morphologyEx(solid, cv2.MORPH_CLOSE, disc(reach)) & (1 - cv2.dilate(solid, near))
    tips = solid & (1 - cv2.morphologyEx(solid, cv2.MORPH_OPEN, disc(reach)))
    return [np.argwhere(area) for area in (rim, cv2.dilate(gaps, np.ones((5, 5), np.uint8)) & rim, cv2.dilate(tips, near) & rim)]


def windows_at(places, longest, rng):
    windows = []
    for y, x in places:
        side = int(np.clip(longest * 1.24 * math.exp(rng.uniform(math.log(0.22), math.log(0.7))), SMALLEST_WINDOW, INPUT))
        left, top = (int(np.clip(at + rng.uniform(-0.35, 0.35) * side - side / 2, 0, INPUT - side)) for at in (x, y))
        windows.append([left, top, left + side, top + side])
    return windows


def refiner_example(library, count, rng):
    while True:
        made = exact_scene(library, rng)
        if made is None or not 0.01 < (made[1] > SOLID).mean() < 0.8:
            continue
        image, target, shape = filling_view(*made)
        ys, xs = np.nonzero(target > SOLID)
        box = [xs.min(), ys.min(), xs.max() + 1, ys.max() + 1]
        sides = box[2] - box[0], box[3] - box[1]
        if min(sides) < SMALLEST_SUBJECT:
            continue
        rim, *narrow = narrow_rims(target, shape, max(3, round(NARROW * max(sides))))
        places = rim[rng.integers(len(rim), size=count)]
        for number, found in enumerate(narrow):
            if len(found) > FEWEST_NARROW:
                places[number] = found[rng.integers(len(found))]
        return image, target, np.float32(box), np.array(windows_at(places, max(sides), rng))


class RefinerExamples(torch.utils.data.IterableDataset):
    def __init__(self, recipe):
        self.recipe = recipe

    def __iter__(self):
        torch.set_num_threads(1)
        library, rng = Library(self.recipe["pictures"]), np.random.default_rng([self.recipe["seed"], torch.utils.data.get_worker_info().id])
        while True:
            yield refiner_example(library, self.recipe["windows"], rng)


def windows_of(layers, windows, side):
    return torch.cat([crops(layer[None], squares, side) for layer, squares in zip(layers, windows)])


def views_around(boxes, room):
    views = []
    for left, top, right, bottom in boxes.tolist():
        side = int(min(INPUT, max(64, max(right - left, bottom - top) * (1 + 2 * room))))
        x, y = (int(np.clip(middle - side / 2, 0, INPUT - side)) for middle in ((left + right) / 2, (top + bottom) / 2))
        views.append([x, y, x + side, y + side])
    return views


@torch.no_grad()
def first_answers(teacher, images, boxes, views):
    corners = torch.tensor(views)
    prompts = (boxes - corners[:, [0, 1, 0, 1]]) / (corners[:, 2] - corners[:, 0])[:, None].float() * INPUT
    looks = torch.cat([teacher.views(image[None], [view]) for image, view in zip(images, views)])
    answers, ratings = teacher.answer(teacher.read(looks), input_boxes=prompts[:, None].cuda())
    outlines = torch.zeros_like(images[:, :1])
    for number, (left, top, right, bottom) in enumerate(views):
        best = answers[number, 0, ratings[number, 0].argmax()]
        outlines[number, 0, top:bottom, left:right] = F.interpolate(best.sigmoid()[None, None], (bottom - top, right - left), mode="bilinear")[0, 0]
    return outlines


def narrow_places(solid):
    around, grow = F.pad(solid, (NARROW_SIDE - 1,) * 4, mode="replicate"), partial(F.max_pool2d, kernel_size=NARROW_SIDE, stride=1)
    closed, opened = 1 - grow(1 - grow(around)), grow(1 - grow(1 - around))
    return ((closed > solid) | (opened < solid)).float()


def refiner_cost(answer, outline, target):
    solid = (target > 0.5).float()
    rim, wrong = widest(solid, 7) + widest(-solid, 7), ((outline > 0.5) != (solid > 0)).float()
    weight = 1 + AT_EDGE * rim + WRONG * widest(wrong, 5) + IN_NARROW * narrow_places(solid)
    pointwise = (F.binary_cross_entropy_with_logits(answer, target, reduction="none") * weight).sum((1, 2, 3)) / weight.sum((1, 2, 3))
    likely = answer.sigmoid()
    dice = 1 - 2 * (likely * target).sum((1, 2, 3)) / (likely.sum((1, 2, 3)) + target.sum((1, 2, 3)) + 1)
    return pointwise + DICE * dice


def refine_and_score(teacher, refiner, batch, rng):
    images, targets, boxes, windows = batch
    images, targets, windows = images.cuda(non_blocking=True).permute(0, 3, 1, 2).float() / 255, targets.cuda(non_blocking=True)[:, None], windows.tolist()
    outlines = first_answers(teacher, images, boxes, views_around(boxes, rng.uniform(0.05, 0.25)))
    same = overlap(outlines[:, 0] > 0.5, targets[:, 0] > 0.5) > SAME_THING
    counted = same.repeat_interleave(len(windows[0]))
    views = torch.cat([teacher.views(image[None], squares) for image, squares in zip(images, windows)])
    reading, small, outline, closer = look_closely(teacher, views, partial(windows_of, outlines, windows))
    inverted = torch.rand(len(views), 1, 1, 1).cuda() < 0.5
    outline, closer, target = (torch.where(inverted, 1 - layer, layer) for layer in (outline, closer, windows_of(targets, windows, SIDE)))
    with torch.autocast("cuda", torch.bfloat16):
        answer = refiner(reading, small, outline, closer)
    costs = refiner_cost(answer.float(), outline, target)
    wrong = [((guess > limit) != (target > 0.5)).float().mean((1, 2, 3)) for guess, limit in ((outline, 0.5), (answer, 0))]
    return [(values * counted).sum() / counted.sum().clamp(min=1) for values in (costs, *wrong)]


def main():
    recipe = json.loads(Path(sys.argv[1]).read_text()) | json.loads(sys.argv[2] if len(sys.argv) > 2 else "{}")
    print(recipe, flush=True)
    torch.set_num_threads(1)
    torch.manual_seed(recipe["seed"])
    rng = np.random.default_rng(recipe["seed"])
    refiner, teacher = Refiner().cuda(), Teacher()
    optimizer = torch.optim.AdamW(refiner.parameters(), lr=0, weight_decay=0.01, betas=(0.9, 0.98))
    batches = iter(torch.utils.data.DataLoader(RefinerExamples(recipe), batch_size=recipe["batch"], num_workers=recipe["workers"], pin_memory=True, prefetch_factor=2))
    started, scores = time.time(), []
    for step in range(1, recipe["steps"] + 1):
        for group in optimizer.param_groups:
            group["lr"] = recipe["rate"] * min(1, step / 200) * (0.5 + 0.5 * math.cos(math.pi * (step / recipe["steps"]))) + LEAST_RATE
        cost, *wrong = refine_and_score(teacher, refiner, next(batches), rng)
        optimizer.zero_grad(set_to_none=True)
        cost.backward()
        torch.nn.utils.clip_grad_norm_(refiner.parameters(), 1.0)
        optimizer.step()
        scores.append([cost.item(), *(share.item() for share in wrong)])
        if step % recipe["report_every"] == 0:
            mean = np.mean(scores[-2 * recipe["report_every"] :], 0)
            print(f"{step} of {recipe['steps']} {step * recipe['batch'] * recipe['windows'] / (time.time() - started):.1f} windows/s cost {mean[0]:.4f} teacher wrong {mean[1]:.4f} refined wrong {mean[2]:.4f}", flush=True)
    save_file({name: tensor.contiguous().cpu() for name, tensor in refiner.state_dict().items()}, recipe["result"])
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
