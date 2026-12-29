import cv2
import numpy as np
import torch
import torch.nn.functional as F
from torch import nn

from teacher import ANSWER, INPUT, NO_POINT, OFF, ON, crops, overlap

SIDE = 512
WINDOW_SHARE, SMALLEST_WINDOW, INNER = 0.5, 96, 0.6
POINTS_EACH, SHALLOWEST = 4, 6
STILL_THE_SAME = 0.6
BATCH = 16


def block(inputs, outputs):
    layers = [(nn.Conv2d(width, outputs, 3, padding=1, bias=False), nn.GroupNorm(8, outputs), nn.GELU()) for width in (inputs, outputs)]
    return nn.Sequential(*layers[0], *layers[1])


def enlarged(layer):
    return F.interpolate(layer, scale_factor=2, mode="bilinear")


def as_logits(likely, margin):
    return torch.logit(likely.clamp(margin, 1 - margin))


class Refiner(nn.Module):
    def __init__(self):
        super().__init__()
        self.near, self.mid, self.far = block(5, 32), block(32, 48), block(48, 64)
        self.deep, self.up1, self.up2, self.up3 = block(256 + 3, 256), block(256 + 64 + 64 + 3, 160), block(160 + 32 + 48 + 3, 96), block(96 + 32 + 3, 48)
        self.out = nn.Conv2d(48, 1, 1)
        nn.init.zeros_(self.out.weight)
        nn.init.zeros_(self.out.bias)

    def forward(self, reading, picture, outline, closer):
        fine, medium, coarse = reading
        drawn = torch.cat([outline, (outline - 0.5).abs() * 2, closer], 1)
        near = self.near(torch.cat([picture, outline, closer], 1))
        mid = self.mid(F.avg_pool2d(near, 2))
        far = self.far(F.avg_pool2d(mid, 2))
        hints = [F.interpolate(drawn, (side, side), mode="area") for side in (SIDE // 8, SIDE // 4, SIDE // 2)]
        x = self.deep(torch.cat([coarse, hints[0]], 1))
        x = self.up1(torch.cat([enlarged(x), medium, far, hints[1]], 1))
        x = self.up2(torch.cat([enlarged(x), fine, mid, hints[2]], 1))
        x = self.up3(torch.cat([enlarged(x), near, drawn], 1))
        return self.out(x) + (as_logits(outline, 0.02) + as_logits(closer, 0.02)) / 2


def deepest_points(area):
    depth = cv2.distanceTransform(np.pad(area.astype(np.uint8), 1), cv2.DIST_L2, 5)[1:-1, 1:-1]
    points = []
    for _ in range(POINTS_EACH):
        y, x = np.unravel_index(depth.argmax(), depth.shape)
        if depth[y, x] < SHALLOWEST:
            break
        points.append((x, y))
        cv2.circle(depth, (int(x), int(y)), max(8, int(depth[y, x] * 1.5)), 0, -1)
    return points


def closer_answer(teacher, reading, outline):
    guess = as_logits(outline, 5e-5)
    points, kinds = np.zeros((len(guess), 2 * POINTS_EACH, 2), np.float32), np.full((len(guess), 2 * POINTS_EACH), NO_POINT)
    for row, inside in enumerate((guess[:, 0] > 0).cpu().numpy()):
        found = [(point, kind) for kind, area in ((ON, inside), (OFF, ~inside)) for point in deepest_points(area)]
        for place, (point, kind) in enumerate(found):
            points[row, place], kinds[row, place] = point, kind
    scale = INPUT / ANSWER
    answers, _ = teacher.answer(reading, input_masks=guess.clamp(-10, 10), input_points=torch.from_numpy(points).cuda()[:, None] * scale + scale / 2, input_labels=torch.from_numpy(kinds).cuda()[:, None])
    answers = answers[:, 0]
    alike, best = overlap(answers > 0, guess > 0).max(1)
    chosen = answers[torch.arange(len(answers)), best][:, None]
    return torch.where((alike > STILL_THE_SAME)[:, None, None, None], chosen, guess)


def look_closely(teacher, views, outline_at):
    reading = teacher.read(views)
    closer = closer_answer(teacher, reading, outline_at(ANSWER)).sigmoid()
    return [layer.clone().float() for layer in reading], F.avg_pool2d(views, INPUT // SIDE), outline_at(SIDE), F.interpolate(closer, (SIDE, SIDE), mode="bilinear")


def windows_along(area, side):
    page = np.array(area.shape)
    size = np.minimum(side, page)
    rim = cv2.morphologyEx(np.pad(area.astype(np.uint8), 1, mode="edge"), cv2.MORPH_GRADIENT, np.ones((3, 3), np.uint8))[1:-1, 1:-1] > 0
    margin, windows, at = ((1 - INNER) / 2 * size).astype(int), [], None
    while rim.any():
        places = np.argwhere(rim)
        at = places[len(places) // 2 if at is None else np.hypot(*(places - at).T).argmin()]
        near = places[(np.abs(places - at) < INNER * size / 2).all(1)]
        low = np.clip((near.min(0) + near.max(0)) // 2 - size // 2, 0, page - size)
        high = low + size
        windows.append([int(edge) for edge in (*low[::-1], *high[::-1])])
        first, last = np.where(low == 0, low, low + margin), np.where(high == page, high, high - margin)
        rim[first[0] : last[0], first[1] : last[1]] = False
        rim[tuple(at)] = False
    return windows


def fading(length):
    return 1 - (((torch.arange(length).cuda() + 0.5) / length * 2 - 1).abs() ** 4)


@torch.inference_mode()
def refine(teacher, refiner, picture, outlines):
    likely, totals, jobs = [], [], []
    for (left, top, right, bottom), answers in outlines:
        likely.append(F.interpolate(answers[None, None], (bottom - top, right - left), mode="bilinear").sigmoid())
        totals.append(torch.zeros(2, bottom - top, right - left).cuda())
        side = max(SMALLEST_WINDOW, round(max(totals[-1].shape[1:]) * WINDOW_SHARE))
        jobs += [(len(likely) - 1, window) for window in windows_along((likely[-1][0, 0] > 0.5).cpu().numpy(), side)]
    for first in range(0, len(jobs), BATCH):
        batch = jobs[first : first + BATCH]
        corners = [(outlines[number][0][:2] * 2, window) for number, window in batch]
        views = teacher.views(picture, [[start + at for start, at in zip(corner, window)] for corner, window in corners])
        reading, small, outline, closer = look_closely(teacher, views, lambda side: torch.cat([crops(likely[number], [window], side) for number, window in batch]))
        with torch.autocast("cuda", torch.bfloat16):
            both_ways = (refiner(reading, small, outline, closer) - refiner(reading, small, 1 - outline, 1 - closer)) / 2
        for (number, (left, top, right, bottom)), answer in zip(batch, both_ways.float().sigmoid()):
            answer = F.interpolate(answer[None], (bottom - top, right - left), mode="bilinear", antialias=True)[0, 0]
            weight = fading(bottom - top)[:, None] * fading(right - left)[None]
            totals[number][:, top:bottom, left:right] += torch.stack([weight * answer, weight])
    return [torch.where(weight > 0.02, total / weight.clamp(min=0.02), before[0, 0]) for before, (total, weight) in zip(likely, totals)]
