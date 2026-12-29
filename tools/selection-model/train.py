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
from safetensors.torch import save_file

from examples import Library, make_example
from model import NOT_A_POINT, SelectionModel
from selecting import MEAN, MOST_POINTS, PAINTED_SHARE, STD, as_hint, best_guess, in_picture, keep_points, stroke_change
from shrink import narrow, round_weights, settled
from strokes import Stroke, next_stroke, painted_area

OUTLINE_POINTS, SCATTERED_POINTS = 6000, 2000
STARTS_SELECTED = 0.15
LATER_STROKES = 0.5
UNFINISHED = 0.6, 0.25
NOTICE = "Apache License 2.0. MobileSAM, changed by Capy Canvas: see LICENSE-MobileSAM."


def points_to_check(target, rng):
    reach = np.ones((9, 9), np.uint8)
    ys, xs = np.nonzero(cv2.dilate(target, reach) - cv2.erode(target, reach) > 0.5)
    scattered = rng.random((SCATTERED_POINTS, 2)) * 2 - 1
    if len(ys) == 0:
        return np.tile(scattered, (1 + OUTLINE_POINTS // SCATTERED_POINTS, 1)).astype(np.float32)
    chosen = rng.integers(len(ys), size=OUTLINE_POINTS)
    near = (np.stack([xs[chosen], ys[chosen]], -1) + rng.random((OUTLINE_POINTS, 2))) / target.shape[0] * 2 - 1
    return np.concatenate([near, scattered]).astype(np.float32)


class Examples(torch.utils.data.IterableDataset):
    def __init__(self, recipe):
        self.recipe = recipe

    def __iter__(self):
        torch.set_num_threads(1)
        worker = torch.utils.data.get_worker_info()
        library, rng = Library(self.recipe["pictures"], self.recipe["mix"]), np.random.default_rng([self.recipe["seed"], worker.id if worker else 0])
        while True:
            size = int(rng.choice(self.recipe["sizes"], p=self.recipe["size_odds"]))
            for _ in range(self.recipe["batch"]):
                image, target, trusted, earlier = make_example(library, size, rng)
                yield tuple(torch.from_numpy(part.copy()) for part in (image, target, trusted, earlier, points_to_check(target, rng)))


def look_up(maps, points):
    return F.grid_sample(maps, points[:, None], align_corners=False)[:, :, 0]


def score_guesses(guesses, ratings, target, trusted, points):
    truth = look_up(target[:, None], points)
    weight = look_up(trusted[:, None], points)
    weight = torch.cat([weight[..., :OUTLINE_POINTS], weight[..., OUTLINE_POINTS:] * 0.4], -1)
    pointwise = F.binary_cross_entropy_with_logits(look_up(guesses, points), truth.expand(-1, guesses.shape[1], -1), reduction="none")
    near = (pointwise * weight).sum(-1) / weight.sum(-1).clamp(min=1)
    side = guesses.shape[-1]
    truth = F.adaptive_avg_pool2d(target[:, None], side)
    trust = F.adaptive_avg_pool2d(trusted[:, None], side)
    likely = guesses.sigmoid()
    miss = F.binary_cross_entropy_with_logits(guesses, truth.expand_as(guesses), reduction="none") * (likely - truth).abs() ** 2
    focal = (miss * trust).sum((2, 3)) / trust.sum((2, 3)).clamp(min=1)
    dice = 1 - (2 * (likely * truth * trust).sum((2, 3)) + 1) / ((likely * trust).sum((2, 3)) + (truth * trust).sum((2, 3)) + 1)
    chosen, wanted = (guesses > 0) & (trust > 0.5), (truth > 0.5) & (trust > 0.5)
    quality = (chosen & wanted).sum((2, 3)) / (chosen | wanted).sum((2, 3)).clamp(min=1)
    return 20 * focal + dice + near, (ratings - quality) ** 2, quality


class Painter:
    def __init__(self, target, trusted, earlier, size, rng):
        self.side, self.rng = size // 4, rng
        self.wanted = F.adaptive_avg_pool2d(target[:, None], self.side)[:, 0].cpu().numpy() > 0.5
        self.ignored = F.adaptive_avg_pool2d(trusted[:, None], self.side)[:, 0].cpu().numpy() < 0.3
        earlier = F.adaptive_avg_pool2d(earlier[:, None], self.side)[:, 0].cpu().numpy() > 0.5
        self.selected = np.stack([given if given.any() else self.earlier_selection(wanted) for given, wanted in zip(earlier, self.wanted)])
        self.painted = np.zeros((len(target), 2, self.side, self.side), np.float32)
        self.points, self.strokes = [[] for _ in target], [None for _ in target]

    def earlier_selection(self, wanted):
        if self.rng.random() > STARTS_SELECTED:
            return np.zeros_like(wanted)
        blobs = cv2.resize(self.rng.random((7, 7)).astype(np.float32), wanted.shape, interpolation=cv2.INTER_CUBIC) > self.rng.uniform(0.6, 0.85)
        return wanted ^ blobs

    def paint(self):
        active = []
        for number, points in enumerate(self.points):
            stroke = next_stroke(self.selected[number], self.wanted[number], self.ignored[number], self.rng, float(self.rng.uniform(0.3, 0.75)))
            if stroke is None:
                continue
            if self.rng.random() < UNFINISHED[bool(points)] and len(stroke.path) > 2:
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


def paint_and_score(model, batch, recipe, rng):
    image, target, trusted, earlier, points = (part.cuda(non_blocking=True) for part in batch)
    size = image.shape[1]
    painter = Painter(target, trusted, earlier, size, rng)
    pixels = ((image.permute(0, 3, 1, 2).float() - MEAN.cuda()) / STD.cuda()).to(memory_format=torch.channels_last)
    reading = model.image_encoder(pixels)
    weights = [1.0] + [LATER_STROKES] * int(rng.integers(0, recipe["strokes"]))
    loss, qualities = 0, []
    for number, weight in enumerate(weights):
        active = painter.paint()
        if not active:
            break
        rows = torch.tensor(active, device="cuda")
        prompt = painter.prompt(active)
        guesses, ratings = model.decode([part[rows] for part in reading], size=size, **prompt)
        guesses, ratings = guesses.float(), ratings.float()
        costs, rating_costs, quality = score_guesses(guesses, ratings, target[rows], trusted[rows], points[rows])
        loss = loss + weight * (costs[:, 0] * 0.5 + costs[:, 1:].amin(1) + rating_costs.mean(1)).sum() / sum(weights) / len(target)
        every, best = torch.arange(len(rows), device="cuda"), best_guess(guesses.detach(), ratings.detach(), prompt["painted"])
        painter.settle(active, (guesses[every, best] > 0).cpu().numpy())
        qualities.append((number, quality[every, best].mean()))
    return loss, qualities


def groups(model, recipe):
    encoder = list(model.image_encoder.parameters())
    added = [value for name, value in model.named_parameters() if "skip" in name or "marks" in name]
    known = {id(value) for value in encoder + added}
    decoder = [value for value in model.parameters() if id(value) not in known]
    rate = recipe["rate"]
    rates = (encoder, rate * recipe["encoder_rate"]), (decoder, rate), (added, rate * recipe["added_rate"])
    return [dict(params=params, top=top) for params, top in rates if top]


def round_trained(model, recipe):
    for name, part in model.named_children():
        if recipe["encoder_rate"] or name != "image_encoder":
            round_weights(part, recipe["bits"])


def fingerprint(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def save(model, recipe, step):
    origin = {"license": NOTICE, "recipe": json.dumps(recipe), "step": str(step), "start": fingerprint(recipe["start"]), "pictures": fingerprint(Path(recipe["pictures"]) / "index.json")}
    with safe_open(recipe["start"], "pt") as start:
        origin["before"] = json.dumps(start.metadata() or {})
    save_file({name: (tensor.half() if tensor.is_floating_point() else tensor).contiguous().cpu() for name, tensor in settled(model).items()}, recipe["result"], metadata=origin)


def main():
    recipe = json.loads(Path(sys.argv[1]).read_text()) | json.loads(sys.argv[2] if len(sys.argv) > 2 else "{}")
    if Path(recipe["start"]).resolve() == Path(recipe["result"]).resolve():
        sys.exit("start and result are the same file")
    print(recipe, flush=True)
    os.nice(12)
    torch.set_num_threads(1)
    torch.manual_seed(recipe["seed"])
    rng = np.random.default_rng(recipe["seed"])
    model = SelectionModel()
    model.load(recipe["start"])
    model.outline_decoder = None
    if recipe["hidden"]:
        narrow(model, recipe["hidden"])
    if recipe["bits"]:
        round_trained(model, recipe)
    model = model.cuda().to(memory_format=torch.channels_last).train()
    for part in model.modules():
        if isinstance(part, torch.nn.BatchNorm2d):
            part.eval()
    average = copy.deepcopy(model).eval()
    if not recipe["encoder_rate"]:
        model.image_encoder.requires_grad_(False)
    optimizer = torch.optim.AdamW(groups(model, recipe), lr=0, weight_decay=0.01, betas=(0.9, 0.98), fused=True)
    batches = iter(torch.utils.data.DataLoader(Examples(recipe), batch_size=recipe["batch"], num_workers=recipe["workers"], pin_memory=True, prefetch_factor=3))
    started, waited, recent, resting = time.time(), 0.0, deque(maxlen=600), 0.0
    for step in range(1, recipe["steps"] + 1):
        progress = step / recipe["steps"]
        for group in optimizer.param_groups:
            group["lr"] = group["top"] * (min(1, step / 200) * (0.5 + 0.5 * math.cos(math.pi * progress)) + 0.01)
        time.sleep(resting)
        asked = time.time()
        batch = next(batches)
        waited += time.time() - asked
        with torch.autocast("cuda", torch.bfloat16):
            loss, qualities = paint_and_score(model, batch, recipe, rng)
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        size = torch.nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        if torch.isfinite(size):
            optimizer.step()
        recent += qualities
        with torch.no_grad():
            torch._foreach_lerp_(list(average.parameters()), list(model.parameters()), 1 - min(0.999, step / (step + 50)))
        if step % recipe["report_every"] == 0:
            means = [np.mean([float(quality) for number, quality in recent if number == wanted] or [0]) for wanted in range(recipe["strokes"])]
            spent = time.time() - started
            resting = recipe["rest"] * (spent / step - resting)
            print(f"{step} of {recipe['steps']} {step * recipe['batch'] / spent:.1f}/s waiting {waited / spent:.2f} loss {float(loss):.3f} strokes " + " ".join(f"{mean:.3f}" for mean in means), flush=True)
        if step % 500 == 0 or step == recipe["steps"]:
            save(average, recipe, step)
    print("DONE", flush=True)


if __name__ == "__main__":
    main()
