import copy
import hashlib
import json
import math
import os
import sys
import time
from collections import deque
from pathlib import Path

import cv2
import numpy as np
import torch
import torch.nn.functional as F
from safetensors import safe_open
from safetensors.torch import load_file, save_file

from checker import EdgeChecker
from examples import Library, make_example
from model import NOT_A_POINT, SelectionModel
from regions import narrow_parts
from selecting import MEAN, MOST_POINTS, PAINTED_SHARE, STD, as_hint, in_picture, keep_points, scored, stroke_change
from shrink import round_weights, settled
from strokes import LONG_BRUSH, Stroke, loose_stroke, next_stroke, painted_area

OUTLINE_POINTS, SCATTERED_POINTS, NARROW_POINTS = 6000, 2000, 1000
NARROW, FEWEST_NARROW = 0.04, 0.0002
STARTS_SELECTED = 0.15
LATER_STROKES = 0.5
SPELLED_OUT = 0.42
UNFINISHED = 0.6, 0.25
CHECKED_REACH, SAME_THING, CHECKED_FROM = 0.012, 0.6, 384
AT_EDGE, WRONG, FILLED_IN, WORN_AWAY = 4, 4, 4, 6
NOTICE = "Apache License 2.0. MobileSAM, changed by Capy Canvas: see LICENSE-MobileSAM."


def points_in(area, count, rng):
    ys, xs = np.nonzero(area)
    chosen = rng.integers(len(ys), size=count)
    return (np.stack([xs[chosen], ys[chosen]], -1) + rng.random((count, 2))) / len(area) * 2 - 1


def points_to_check(target, trusted, rng):
    small, small_trusted = (cv2.resize(layer, None, fx=0.5, fy=0.5, interpolation=cv2.INTER_AREA) > 0.5 for layer in (target, trusted))
    solid, reach = (target > 0.5).astype(np.uint8), np.ones((9, 9), np.uint8)
    outline = (cv2.dilate(solid, reach) != cv2.erode(solid, reach)) & (trusted > 0.5)
    everywhere = np.ones_like(outline)
    narrow = [part & small_trusted for part in narrow_parts(small, *[round(NARROW * len(small))] * 2).values()]
    narrow = [part for part in narrow if part.mean() > FEWEST_NARROW]
    chosen = [points_in(part, NARROW_POINTS, rng) for part in narrow]
    chosen.append(points_in(outline if outline.any() else everywhere, OUTLINE_POINTS - NARROW_POINTS * len(narrow), rng))
    chosen.append(points_in(everywhere, SCATTERED_POINTS, rng))
    return np.concatenate(chosen).astype(np.float32)


class Examples(torch.utils.data.IterableDataset):
    def __init__(self, recipe):
        self.recipe = recipe

    def __iter__(self):
        torch.set_num_threads(1)
        worker = torch.utils.data.get_worker_info()
        library, rng = Library(self.recipe["pictures"]), np.random.default_rng([self.recipe["seed"], worker.id if worker else 0])
        views = self.recipe["views"]
        while True:
            view = views[rng.choice(len(views), p=[view["odds"] for view in views])]
            for _ in range(self.recipe["batch"]):
                *layers, beyond, needs_a_long_stroke = make_example(library, view["scored"], view["input"], rng, view.get("page", False))
                yield *(torch.from_numpy(layer.copy()) for layer in (*layers, points_to_check(*layers[1:3], rng))), beyond, needs_a_long_stroke, view["input"]


def look_up(maps, points):
    return F.grid_sample(maps, points[:, None], align_corners=False)[:, :, 0]


def score_guesses(guesses, ratings, target, trusted, points, beyond):
    weight = look_up(trusted[:, None], points)
    truth = look_up((target * trusted)[:, None], points) / weight.clamp(min=1e-3)
    weight = torch.cat([weight[..., :OUTLINE_POINTS], weight[..., OUTLINE_POINTS:] * 0.4], -1)
    pointwise = F.binary_cross_entropy_with_logits(look_up(guesses, points), truth.expand(-1, guesses.shape[1], -1), reduction="none")
    near = (pointwise * weight).sum(-1) / weight.sum(-1).clamp(min=1)
    side = guesses.shape[-1]
    trust = F.adaptive_avg_pool2d(trusted[:, None], side)
    truth = F.adaptive_avg_pool2d((target * trusted)[:, None], side) / trust.clamp(min=1e-3)
    likely = guesses.sigmoid()
    miss = F.binary_cross_entropy_with_logits(guesses, truth.expand_as(guesses), reduction="none") * (likely - truth).abs() ** 2
    focal = (miss * trust).sum((2, 3)) / trust.sum((2, 3)).clamp(min=1)
    dice = 1 - (2 * (likely * truth * trust).sum((2, 3)) + 1) / ((likely * trust).sum((2, 3)) + (truth * trust).sum((2, 3)) + 1)
    chosen = (guesses > 0).float()
    quality = (torch.minimum(chosen, truth) * trust).sum((2, 3)) / ((torch.maximum(chosen, truth) * trust).sum((2, 3)) + beyond[:, None] * side**2).clamp(min=1)
    return 20 * focal + dice + near, (ratings - quality) ** 2, quality


def widest(layer, side):
    return F.max_pool2d(F.pad(layer, (side // 2,) * 4, mode="replicate"), side, 1)


def score_check(checked, guess, target, trusted):
    solid = (target > 0.5).float()
    rough = F.interpolate(guess, solid.shape[-2:], mode="bilinear") > 0
    both, either = (rough & (solid > 0)).sum((1, 2, 3)), (rough | (solid > 0)).sum((1, 2, 3)).clamp(min=1)
    side = 2 * round(solid.shape[-1] * CHECKED_REACH) + 1
    closed, opened = -widest(-widest(solid, side), side), widest(-widest(-solid, side), side)
    edge, wrong = widest(solid, 9) + widest(-solid, 9), widest((rough != (solid > 0)).float(), 5)
    weight = (1 + AT_EDGE * edge + WRONG * wrong + FILLED_IN * (closed > solid).float() + WORN_AWAY * (opened < solid).float()) * trusted
    weight = weight * (both / either > SAME_THING).float()[:, None, None, None]
    return (F.binary_cross_entropy_with_logits(checked, target * trusted, reduction="none") * weight).sum() / weight.sum().clamp(min=1)


class Painter:
    def __init__(self, target, trusted, earlier, needs_a_long_stroke, size, rng):
        self.side, self.rng = size // 4, rng
        counted, trust, earlier = (F.adaptive_avg_pool2d(layer[:, None], self.side)[:, 0] for layer in (target * trusted, trusted, earlier))
        self.wanted = (counted / trust.clamp(min=1e-3)).cpu().numpy() > 0.5
        self.ignored = trust.cpu().numpy() < 0.3
        earlier = earlier.cpu().numpy() > 0.5
        self.selected = np.stack([given if given.any() else self.earlier_selection(wanted) for given, wanted in zip(earlier, self.wanted)])
        self.painted = np.zeros((len(target), 2, self.side, self.side), np.float32)
        self.points, self.strokes = [[] for _ in target], [None for _ in target]
        self.needs_a_long_stroke = needs_a_long_stroke.cpu().numpy()

    def earlier_selection(self, wanted):
        if self.rng.random() > STARTS_SELECTED:
            return np.zeros_like(wanted)
        blobs = cv2.resize(self.rng.random((7, 7)).astype(np.float32), wanted.shape, interpolation=cv2.INTER_CUBIC) > self.rng.uniform(0.6, 0.85)
        return wanted ^ blobs

    def paint(self):
        active = []
        for number, points in enumerate(self.points):
            layers = self.selected[number], self.wanted[number], self.ignored[number]
            long = not self.selected[number].any() and (self.needs_a_long_stroke[number] or self.rng.random() < SPELLED_OUT)
            stroke = next_stroke(*layers, self.rng, float(self.rng.uniform(*LONG_BRUSH))) if long else loose_stroke(*layers, self.rng)
            if stroke is None:
                continue
            if not long and self.rng.random() < UNFINISHED[bool(points)] and len(stroke.path) > 2:
                stroke = Stroke(stroke.path[: max(1, round(len(stroke.path) * self.rng.uniform(0.05, 1)))], stroke.radius, stroke.adding)
            active.append(number)
            area = painted_area(stroke, (self.side, self.side), PAINTED_SHARE)
            self.strokes[number] = area, stroke.adding
            self.painted[number, 0 if stroke.adding else 1][area] = 1
            self.painted[number, 1 if stroke.adding else 0][area] = 0
            self.points[number] = keep_points(points, stroke, area)
        return active

    def prompt(self, active):
        recent = [self.points[number][-MOST_POINTS:] for number in active]
        prompt = np.zeros((len(active), max(map(len, recent)) + 1, 3), np.float32)
        prompt[..., 2] = NOT_A_POINT
        for row, points in enumerate(recent):
            prompt[row, : len(points)] = points
        padding = np.arange(prompt.shape[1]) > np.array([[len(points)] for points in recent])
        return dict(
            points=torch.from_numpy(in_picture(prompt[..., :2], 4)).cuda(),
            kinds=torch.from_numpy(prompt[..., 2]).long().cuda(),
            previous=as_hint(self.selected[active]).cuda(),
            painted=torch.from_numpy(self.painted[active]).cuda(),
            padding=torch.from_numpy(padding).cuda(),
        )

    def settle(self, active, guesses):
        for number, guess in zip(active, guesses):
            self.selected[number] ^= stroke_change(self.selected[number], guess, *self.strokes[number], self.painted[number])


def paint_and_score(model, checker, batch, recipe, rng):
    image, target, trusted, earlier, points, beyond, needs_a_long_stroke, sizes = (part.cuda(non_blocking=True) for part in batch)
    size = int(sizes[0])
    painter = Painter(target, trusted, earlier, needs_a_long_stroke, size, rng)
    pixels = ((image.permute(0, 3, 1, 2).float() - MEAN.cuda()) / STD.cuda()).to(memory_format=torch.channels_last)
    reading = model.image_encoder(pixels if size == pixels.shape[-1] else F.interpolate(pixels, (size, size), mode="bilinear", antialias=True))
    weights = [1.0] + [LATER_STROKES] * int(rng.integers(0, recipe["strokes"]))
    checked = int(rng.integers(len(weights))) if size >= CHECKED_FROM else None
    loss, qualities, check = 0, [], None
    for number, weight in enumerate(weights):
        active = painter.paint()
        if not active:
            break
        rows = torch.tensor(active, device="cuda")
        prompt = painter.prompt(active)
        guesses, ratings = model.decode([part[rows] for part in reading], size=size, **prompt)
        guesses, ratings = guesses.float(), ratings.float()
        costs, rating_costs, quality = score_guesses(guesses, ratings, target[rows], trusted[rows], points[rows], beyond[rows] * (number == 0))
        loss = loss + weight * (costs[:, 0] * 0.5 + costs[:, 1:].amin(1) + rating_costs.mean(1)).sum() / sum(weights) / len(target)
        every, best = torch.arange(len(rows), device="cuda"), scored(guesses.detach(), ratings.detach(), prompt["painted"]).argmax(1)
        painter.settle(active, (guesses[every, best] > 0).cpu().numpy())
        qualities.append((number, quality[every, best].mean()))
        if number == checked:
            guess = guesses[every, best][:, None].detach()
            answer = checker(pixels[rows], model.mask_decoder.cells, reading[1][rows], guess).float()
            check = score_check(answer, guess, target[rows][:, None], trusted[rows][:, None])
            loss = loss + check
    return loss, qualities, check


def groups(model, checker, recipe):
    added = [value for name, value in model.named_parameters() if "skip" in name or "marks" in name]
    known = {id(value) for value in [*model.image_encoder.parameters(), *added]}
    chooser = [value for value in model.parameters() if id(value) not in known]
    rate = recipe["rate"]
    rates = (chooser, rate), (added, rate * recipe["added_rate"]), (list(checker.parameters()), rate * recipe["checker_rate"])
    return [dict(params=params, top=top) for params, top in rates]


def round_trained(model, checker, bits):
    for part in (model.prompt_encoder, model.mask_decoder, checker):
        round_weights(part, bits)


def fingerprint(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(trained, recipe, step):
    origin = {"license": NOTICE, "recipe": json.dumps(recipe), "step": str(step), "start": fingerprint(recipe["start"]), "pictures": fingerprint(Path(recipe["pictures"]) / "index.json")}
    with safe_open(recipe["start"], "pt") as start:
        origin["before"] = json.dumps(start.metadata() or {})
    trained = {name: (tensor.half() if tensor.is_floating_point() else tensor).contiguous().cpu() for name, tensor in trained.items()}
    save_file(load_file(recipe["start"]) | trained, recipe["result"], metadata=origin)


def read_recipe():
    recipe = json.loads(Path(sys.argv[1]).read_text()) | json.loads(sys.argv[2] if len(sys.argv) > 2 else "{}")
    if Path(recipe["start"]).resolve() == Path(recipe["result"]).resolve():
        sys.exit("start and result are the same file")
    print(recipe, flush=True)
    return recipe


def main():
    recipe = read_recipe()
    os.nice(12)
    torch.set_num_threads(1)
    torch.manual_seed(recipe["seed"])
    rng = np.random.default_rng(recipe["seed"])
    model, checker = SelectionModel(), EdgeChecker()
    model.load(recipe["start"])
    model.outline_decoder = None
    round_trained(model, checker, recipe["bits"])
    trained = torch.nn.ModuleList([model, checker]).cuda().to(memory_format=torch.channels_last).train()
    for part in model.modules():
        if isinstance(part, torch.nn.BatchNorm2d):
            part.eval()
    average = copy.deepcopy(trained).eval()
    model.image_encoder.requires_grad_(False)
    optimizer = torch.optim.AdamW(groups(model, checker, recipe), lr=0, weight_decay=0.01, betas=(0.9, 0.98), fused=True)
    batches = iter(torch.utils.data.DataLoader(Examples(recipe), batch_size=recipe["batch"], num_workers=recipe["workers"], pin_memory=True, prefetch_factor=3))
    started, waited, recent, checks = time.time(), 0.0, deque(maxlen=600), deque(maxlen=300)
    for step in range(1, recipe["steps"] + 1):
        for group in optimizer.param_groups:
            group["lr"] = group["top"] * (min(1, step / 200) * (0.5 + 0.5 * math.cos(math.pi * (step / recipe["steps"]))) + 0.01)
        asked = time.time()
        batch = next(batches)
        waited += time.time() - asked
        with torch.autocast("cuda", torch.bfloat16):
            loss, qualities, check = paint_and_score(model, checker, batch, recipe, rng)
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        size = torch.nn.utils.clip_grad_norm_(trained.parameters(), 1.0)
        if torch.isfinite(size):
            optimizer.step()
        recent += qualities
        if check is not None:
            checks.append(float(check))
        with torch.no_grad():
            torch._foreach_lerp_(list(average.parameters()), list(trained.parameters()), 1 - min(0.999, step / (step + 50)))
        if step % recipe["report_every"] == 0:
            means = [np.mean([float(quality) for number, quality in recent if number == wanted] or [0]) for wanted in range(recipe["strokes"])]
            spent = time.time() - started
            print(f"{step} of {recipe['steps']} {step * recipe['batch'] / spent:.1f}/s waiting {waited / spent:.2f} loss {float(loss):.3f} edges {np.mean(checks or [0]):.4f} strokes " + " ".join(f"{mean:.3f}" for mean in means), flush=True)
        if step % 500 == 0 or step == recipe["steps"]:
            save(settled(average[0]) | {f"edge_checker.{name}": tensor for name, tensor in settled(average[1]).items()}, recipe, step)
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
