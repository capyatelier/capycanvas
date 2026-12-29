import math
from dataclasses import dataclass, replace
from functools import cached_property, partial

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
DAB_STEP = 0.16
SEAM = 2
SMALLEST, SIZES_PER_DOUBLING, PLACES_PER_SIDE = 160, 2, 16
FIRST_INPUT, LATER_INPUT, LAST_INPUT, KEPT_READINGS = 256, 384, 768, 3
LAST_FROM = 1.4 * LATER_INPUT
HALVED_FROM = 4
FIRST_ROOM, STROKE_ROOM, ROOM, LEAST_ROOM, LEAST_GROWTH, BORDER = 16, 1.4, 1.5, 8, 1.4, 1 / 16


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


def keep_points(points, stroke, area, side=None):
    kept = [point for point in points if point[2] == int(stroke.adding) or not area[round(point[1]), round(point[0])]]
    return kept + [(float(x), float(y), int(stroke.adding)) for x, y in points_along(stroke, side or max(area.shape))]


def in_picture(points, scale):
    return (points + 0.5) * scale - 0.5


def as_hint(selected):
    return torch.from_numpy(selected.astype(np.float32) * 2 - 1)[:, None] * CERTAIN


def small_shape(image, size):
    height, width = image.shape[:2]
    return tuple(max(1, round(side * (size / max(height, width)))) for side in (width, height))


@torch.inference_mode()
def read_picture(model, image, size):
    small = cv2.resize(image, small_shape(image, size), interpolation=cv2.INTER_AREA if size < max(image.shape) else cv2.INTER_LINEAR)
    pixels = (torch.from_numpy(small).permute(2, 0, 1)[None].float() - MEAN) / STD
    return model.image_encoder(functional.pad(pixels, (0, size - small.shape[1], 0, size - small.shape[0])))


@torch.inference_mode()
def outline_map(model, image, size):
    width, height = small_shape(image, size)
    return model.outline_decoder(read_picture(model, image, size))[0, :height, :width].sigmoid().numpy()


def nearest(value):
    return math.floor(value + 0.5)


@dataclass(frozen=True)
class Square:
    corner: tuple
    lengths: tuple
    input: int

    @classmethod
    def around(cls, middle, side, page, size):
        side = nearest(SMALLEST * 2 ** (nearest(math.log2(max(1, side / SMALLEST)) * SIZES_PER_DOUBLING) / SIZES_PER_DOUBLING))
        place = nearest(side / PLACES_PER_SIDE)
        lengths = tuple(min(side, whole) for whole in page)
        corner = (int(np.clip(nearest((at - length / 2) / place) * place, 0, whole - length)) for at, length, whole in zip(middle, lengths, page))
        return cls(tuple(corner), lengths, size)

    def cut(self, layer):
        (x, y), (width, height) = self.corner, self.lengths
        return np.ascontiguousarray(layer[y : y + height, x : x + width])

    def shrink(self, layer):
        return cv2.resize(self.cut(layer).astype(np.float32), self.grid, interpolation=cv2.INTER_AREA)

    @property
    def grid(self):
        return small_shape(np.empty(self.lengths[::-1]), self.input // 4)

    @property
    def cell(self):
        return np.divide(self.lengths, self.grid)

    def holds(self, low, high, page):
        margin = BORDER * max(self.lengths)
        return all((corner == 0 or start >= corner + margin) and (corner + length >= whole or end <= corner + length - margin) for start, end, corner, length, whole in zip(low, high, self.corner, self.lengths, page))

    def seen_from(self, wider, guess):
        width, height = wider.grid
        cells = np.stack(np.meshgrid(np.arange(width), np.arange(height)), -1)
        x, y = np.moveaxis(np.floor((wider.corner + (cells + 0.5) * wider.cell - self.corner) / self.cell).astype(int), -1, 0)
        seen = (x >= 0) & (x < self.grid[0]) & (y >= 0) & (y < self.grid[1])
        return np.where(seen, guess[y.clip(0, self.grid[1] - 1), x.clip(0, self.grid[0] - 1)], np.nan)


def dabs(stroke):
    step, places = max(DAB_STEP * stroke.radius, 0.5), [stroke.path[:1]]
    for start, end in zip(stroke.path[:-1], stroke.path[1:]):
        count = max(1, math.ceil(np.hypot(*(end - start)) / step))
        places.append(start + (end - start) * np.arange(1, count + 1)[:, None] / count)
    return np.concatenate(places)


def first_square(stroke, page):
    square = Square.around(stroke.path[0], FIRST_ROOM * stroke.radius, page, FIRST_INPUT)
    low = high = stroke.path[0]
    for place in dabs(stroke):
        low, high = np.minimum(low, place - stroke.radius), np.maximum(high, place + stroke.radius)
        if not square.holds(low, high, page):
            square = Square.around((low + high) / 2, max(FIRST_ROOM * stroke.radius, STROKE_ROOM * (high - low).max()), page, FIRST_INPUT)
    return square


def wider_square(square, change, stroke, page, first):
    low, high = stroke.path.min(0) - stroke.radius, stroke.path.max(0) + stroke.radius
    rows, columns = np.nonzero(change)
    if len(rows):
        low = np.minimum(low, square.corner + np.array([columns.min(), rows.min()]) * square.cell)
        high = np.maximum(high, square.corner + np.array([columns.max() + 1, rows.max() + 1]) * square.cell)
    fits = square.holds(low, high, page)
    if fits and not first:
        return None
    side = max(ROOM * (high - low).max(), LEAST_ROOM * stroke.radius, 0 if fits else LEAST_GROWTH * max(square.lengths))
    wider = Square.around((low + high) / 2, side, page, LATER_INPUT)
    return None if (wider.corner, wider.lengths) == (square.corner, square.lengths) else wider


def finer_square(square):
    return replace(square, input=LAST_INPUT) if square.input != LAST_INPUT and max(square.lengths) > LAST_FROM else None


def agreement(change, before, editable):
    seen, before = ~np.isnan(before), (before > 0) & editable
    return seen.mean() ** 2 * (change & before & seen).sum() / max(1, ((change | before) & seen).sum())


class PaintedSelection:
    def __init__(self, model, image):
        self.model, self.image = model, image
        self.page = image.shape[1::-1]
        self.coverage = np.zeros(image.shape[:2], np.float32)
        self.painted = np.zeros((2, *image.shape[:2]), bool)
        self.strokes, self.readings = [], {}

    @property
    def selected(self):
        return self.coverage > 0.5

    @cached_property
    def halved(self):
        height, width = self.page[::-1]
        even = np.pad(self.image, ((0, height % 2), (0, width % 2), (0, 0)), mode="edge")
        small = cv2.resize(even, (even.shape[1] // 2, even.shape[0] // 2), interpolation=cv2.INTER_AREA)
        return small.repeat(2, 0).repeat(2, 1)[:height, :width]

    def picture(self, square):
        return self.image if max(square.lengths) < HALVED_FROM * square.input else self.halved

    def reading(self, square):
        kept = self.readings.pop(square, None)
        self.readings[square] = read_picture(self.model, square.cut(self.picture(square)), square.input) if kept is None else kept
        self.readings = dict(list(self.readings.items())[-KEPT_READINGS:])
        return self.readings[square]

    def points(self, square):
        points = []
        for stroke, area in self.strokes:
            points = keep_points(points, stroke, area, max(square.lengths))
        places = [(x - square.corner[0], y - square.corner[1], kind) for x, y, kind in points]
        inside = [place for place in places if 0 <= place[0] < square.lengths[0] and 0 <= place[1] < square.lengths[1]]
        return np.array([*inside[-MOST_POINTS:], (0, 0, NOT_A_POINT)], np.float32)[None]

    @torch.inference_mode()
    def guess(self, square, marks, before, change_by):
        (width, height), side = square.grid, square.input // 4
        points, given = self.points(square), np.zeros((3, side, side), np.float32)
        given[0, :height, :width] = square.shrink(self.coverage)
        given[1:, :height, :width] = marks
        given = torch.from_numpy(given)[None]
        where, kind = torch.from_numpy(in_picture(points[..., :2], square.input / max(square.lengths))), torch.from_numpy(points[..., 2]).long()
        guesses, ratings = self.model.decode(self.reading(square), where, kind, (given[:, :1] * 2 - 1) * CERTAIN, square.input, given[:, 1:])
        guesses = guesses[..., :height, :width]
        if before is not None:
            editable = (given[0, 0, :height, :width].numpy() > 0.5) != self.strokes[-1][0].adding
            ratings = ratings + torch.tensor([[agreement(change_by(guess.numpy()), before[1], editable) for guess in guesses[0]]])
        guess = guesses[0, best_guess(guesses, ratings, torch.from_numpy(marks)[None].float())[0]].numpy()
        if before is None or square.input == LAST_INPUT:
            return guess
        seen = ~np.isnan(before[0])
        weight = seen.mean() ** 2
        return np.where(seen, (guess + weight * np.nan_to_num(before[0])) / (1 + weight), guess).astype(np.float32)

    def change_by(self, square, adding, touched, marks, guess):
        return stroke_change(square.shrink(self.coverage) > 0.5, guess > 0, touched, adding, marks)

    def paint(self, stroke):
        area = painted_area(stroke, self.coverage.shape, PAINTED_SHARE)
        same, other = (0, 1) if stroke.adding else (1, 0)
        self.painted[same] |= area
        self.painted[other] &= ~area
        self.strokes.append((stroke, area))
        square, before, change = first_square(stroke, self.page), None, None
        while square:
            looked, touched = square, square.shrink(area)
            touched = touched > min(PAINTED_CELL, 0.99 * touched.max())
            marks = np.stack([square.shrink(area) > PAINTED_CELL for area in self.painted])
            marks[same] |= touched
            change_by = partial(self.change_by, square, stroke.adding, touched, marks)
            guess = self.guess(square, marks, before, change_by)
            first, change = change is None, change_by(guess)
            wider = wider_square(looked, change, stroke, self.page, first) if looked.input != LAST_INPUT else None
            square = wider or finer_square(looked)
            before = square and [looked.seen_from(square, layer.astype(np.float32)) for layer in (guess, change)]
        near = cv2.dilate(change.astype(np.uint8), disc(SEAM)).astype(bool)
        certainty = np.where(near, guess if stroke.adding else -guess, -CERTAIN).astype(np.float32)
        line = exact_line(looked.cut(self.image), cv2.resize(certainty, looked.lengths, interpolation=cv2.INTER_LINEAR), np.stack([looked.cut(self.painted[plane]) for plane in (same, other)]))
        looked_at = np.zeros_like(area)
        (x, y), (width, height) = looked.corner, looked.lengths
        looked_at[y : y + height, x : x + width] = line
        self.coverage[looked_at | area] = stroke.adding
