import cv2
import numpy as np
import torch
from torch.nn import functional

from edge import disc, exact_line
from model import NOT_A_POINT
from strokes import painted_area, points_along

MEAN = torch.tensor([123.675, 116.28, 103.53]).view(1, 3, 1, 1)
STD = torch.tensor([58.395, 57.12, 57.375]).view(1, 3, 1, 1)
SIZE_BONUS = 0.04
CERTAIN = 8.0
MOST_POINTS = 24
PAINTED_SHARE = 0.8
PAINTED_CELL = 0.3
SEAM = 2


def best_guess(guesses, ratings, painted):
    chosen = (guesses > 0).float()
    adding, removing = painted[:, :1], painted[:, 1:]
    hit = (chosen * adding).sum((2, 3)) / adding.sum((2, 3)).clamp(min=1)
    missed = (chosen * removing).sum((2, 3)) / removing.sum((2, 3)).clamp(min=1)
    return (ratings + hit - missed + SIZE_BONUS * chosen.sum((2, 3)).clamp(min=1).log2()).argmax(1)


def touching(area, stroke):
    if not stroke.any():
        return np.zeros_like(area)
    _, labels = cv2.connectedComponents((area | stroke).astype(np.uint8), connectivity=4)
    reached = np.zeros(labels.max() + 1, bool)
    reached[labels[stroke]] = True
    reached[0] = False
    return reached[labels]


def stroke_change(selected, guess, stroke, adding, painted):
    wanted = (guess | painted[0].astype(bool)) & ~painted[1].astype(bool)
    if adding:
        return touching(wanted & ~selected, stroke & ~selected)
    return touching(selected & ~wanted, stroke & selected)


def soft_change(change, wanted, adding):
    grown = cv2.dilate(change.astype(np.uint8), disc(SEAM)).astype(bool)
    return grown & (wanted if adding else ~wanted) | change


def keep_points(points, stroke, area):
    kept = [point for point in points if point[2] == int(stroke.adding) or not area[round(point[1]), round(point[0])]]
    return kept + [(float(x), float(y), int(stroke.adding)) for x, y in points_along(stroke, max(area.shape))]


def in_picture(points, scale):
    return (points + 0.5) * scale - 0.5


def as_hint(selected):
    return torch.from_numpy(selected.astype(np.float32) * 2 - 1)[:, None] * CERTAIN


class PaintedSelection:
    def __init__(self, model, image, size):
        self.model, self.image, self.size = model, image, size
        self.height, self.width = image.shape[:2]
        self.scale = size / max(image.shape)
        self.coverage = np.zeros(image.shape[:2], np.float32)
        self.painted = np.zeros((2, *image.shape[:2]), bool)
        self.points = []
        small = cv2.resize(image, self.small_shape(size), interpolation=cv2.INTER_AREA if self.scale < 1 else cv2.INTER_LINEAR)
        with torch.inference_mode():
            pixels = (torch.from_numpy(small).permute(2, 0, 1)[None].float() - MEAN) / STD
            self.reading = model.image_encoder(functional.pad(pixels, (0, size - small.shape[1], 0, size - small.shape[0])))

    @property
    def selected(self):
        return self.coverage > 0.5

    def small_shape(self, size):
        return tuple(max(1, round(side * size / max(self.height, self.width))) for side in (self.width, self.height))

    def shrink(self, area):
        side = self.size // 4
        small = cv2.resize(area.astype(np.float32), self.small_shape(side), interpolation=cv2.INTER_AREA)
        return np.pad(small, ((0, side - small.shape[0]), (0, side - small.shape[1])))

    def enlarge(self, guess):
        return cv2.resize(guess, (self.width, self.height), interpolation=cv2.INTER_LINEAR)

    def remember(self, stroke, area):
        self.painted[0 if stroke.adding else 1] |= area
        self.painted[1 if stroke.adding else 0] &= ~area
        self.points = keep_points(self.points, stroke, area)

    @torch.inference_mode()
    def guess(self):
        recent = np.array([*self.points[-MOST_POINTS:], (0, 0, NOT_A_POINT)], np.float32)
        where, kind = torch.from_numpy(in_picture(recent[None, :, :2], self.scale)), torch.from_numpy(recent[None, :, 2]).long()
        painted = torch.from_numpy(np.stack([self.shrink(area) > PAINTED_CELL for area in self.painted]).astype(np.float32))[None]
        previous = torch.from_numpy(self.shrink(self.coverage) * 2 - 1)[None, None] * CERTAIN
        guesses, ratings = self.model.decode(self.reading, where, kind, previous, self.size, painted)
        width, height = self.small_shape(self.size // 4)
        guesses, painted = guesses[..., :height, :width], painted[..., :height, :width]
        return self.enlarge(guesses[0, best_guess(guesses, ratings, painted)[0]].numpy())

    def paint(self, stroke):
        area = painted_area(stroke, self.coverage.shape, PAINTED_SHARE)
        self.remember(stroke, area)
        wanted = exact_line(self.image, self.guess(), self.painted)
        change = stroke_change(self.selected, wanted, area, stroke.adding, self.painted)
        self.coverage[soft_change(change, wanted, stroke.adding)] = stroke.adding
