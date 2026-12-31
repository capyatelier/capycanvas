import math
from dataclasses import dataclass, replace
from functools import cached_property

import cv2
import numpy as np
import torch
from torch.nn import functional

from edge import disc, exact_line
from model import CELL, NOT_A_POINT
from strokes import painted_area, points_along

MEAN = torch.tensor([123.675, 116.28, 103.53]).view(1, 3, 1, 1)
STD = torch.tensor([58.395, 57.12, 57.375]).view(1, 3, 1, 1)
CERTAIN = 8.0
MOST_POINTS = 24
PAINTED_SHARE = 0.8
PAINTED_CELL = 0.3
SEAM = 2
SMALLEST, PLACES_PER_SIDE = 160, 16
PAGE_INPUT, FINDING_INPUT, LAST_INPUT, KEPT_READINGS = 640, 384, 768, 8
HALVED_FROM = 4
STROKE_ROOM, BORDER, LEAST_CLOSER = 1.4, 0.2, 1.4
RUNNING_OUT, SURE, STEADY = 0.03, 1.8, 1
MOST_MOVES, MOVED_ROOM = 2, 0.1


def scored(guesses, ratings, painted):
    chosen = (guesses > 0).float()
    adding, removing = painted[:, :1], painted[:, 1:]
    hit = (chosen * adding).sum((2, 3)) / adding.sum((2, 3)).clamp(min=1)
    missed = (chosen * removing).sum((2, 3)) / removing.sum((2, 3)).clamp(min=1)
    steady = (guesses > STEADY).sum((2, 3)) / (guesses > -STEADY).sum((2, 3)).clamp(min=1)
    return ratings * steady + hit - missed


def touching(area, stroke):
    if not stroke.any():
        return np.zeros_like(area)
    _, labels = cv2.connectedComponents((area | stroke).astype(np.uint8), connectivity=4)
    reached = np.zeros(labels.max() + 1, bool)
    reached[labels[stroke]] = True
    reached[0] = False
    return reached[labels]


def solid(area):
    block = np.ones((2, 2), np.uint8)
    return cv2.dilate(cv2.erode(area.astype(np.uint8), block, borderValue=0), block, anchor=(0, 0)) > 0


def stroke_change(selected, guess, stroke, adding, painted, only_added=False):
    wanted = (guess | painted[0].astype(bool)) & ~painted[1].astype(bool)
    change = touching(wanted & ~selected, stroke & ~selected) if adding else touching(selected & ~wanted, stroke & selected)
    return change | solid(touching(wanted, stroke & ~selected) & ~selected) if only_added else change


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
    return model.image_encoder(functional.pad(pixels, (0, -small.shape[1] % CELL, 0, -small.shape[0] % CELL)))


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
    def around(cls, middle, side, page):
        side = nearest(side)
        lengths = tuple(min(side, whole) for whole in page)
        return cls((0, 0), lengths, FINDING_INPUT).placed([at - length / 2 for at, length in zip(middle, lengths)], page)

    def placed(self, corner, page):
        place = nearest(max(self.lengths) / PLACES_PER_SIDE)
        return replace(self, corner=tuple(int(np.clip(nearest(at / place) * place, 0, whole - length)) for at, length, whole in zip(corner, self.lengths, page)))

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

    def cut_off(self, change, page):
        rims = zip((change[:, 0], change[0], change[:, -1], change[-1]), (*(at > 0 for at in self.corner), *(at + length < whole for at, length, whole in zip(self.corner, self.lengths, page))))
        return [int(rim.sum()) * goes_on for rim, goes_on in rims]

    def runs_out(self, change, page):
        solid = change.astype(np.uint8)
        outline = solid - cv2.erode(solid, disc(1), borderValue=1)
        lost = sum(self.cut_off(change, page))
        return lost > RUNNING_OUT * max(1, lost + int(outline.sum()))

    def moved_after(self, change, stroke, page):
        (low, high), (rows, columns), cut = painted_reach(stroke), np.nonzero(change), self.cut_off(change, page)
        corner = list(self.corner)
        for axis, cells in enumerate((columns, rows)):
            near, far = (self.corner[axis] + at * self.cell[axis] for at in (cells.min(), cells.max() + 1))
            length = self.lengths[axis]
            if cut[axis] and not cut[axis + 2]:
                corner[axis] = min(corner[axis], max(far, high[axis]) + (MOVED_ROOM - 1) * length)
            elif cut[axis + 2] and not cut[axis]:
                corner[axis] = max(corner[axis], min(near, low[axis]) - MOVED_ROOM * length)
        return self.placed(corner, page)

    def seen_from(self, wider, guess):
        width, height = wider.grid
        cells = np.stack(np.meshgrid(np.arange(width), np.arange(height)), -1)
        x, y = np.moveaxis(np.floor((wider.corner + (cells + 0.5) * wider.cell - self.corner) / self.cell).astype(int), -1, 0)
        seen = (x >= 0) & (x < self.grid[0]) & (y >= 0) & (y < self.grid[1])
        return np.where(seen, guess[y.clip(0, self.grid[1] - 1), x.clip(0, self.grid[0] - 1)], np.nan)


def painted_reach(stroke):
    return stroke.path.min(0) - stroke.radius, stroke.path.max(0) + stroke.radius


def worth_framing(change, stroke, guess):
    return touching(change, stroke & change) | solid(change & (guess > STEADY))


def views(stroke, page):
    low, high = painted_reach(stroke)
    found, side = [Square((0, 0), tuple(page), PAGE_INPUT)], max(page) / 2
    while side > max(SMALLEST, STROKE_ROOM * (high - low).max()):
        found.append(Square.around((low + high) / 2, side, page))
        side /= 2
    return found


def last_square(square, change, stroke, page):
    low, high = painted_reach(stroke)
    rows, columns = np.nonzero(change)
    if len(rows):
        low = np.minimum(low, square.corner + np.array([columns.min(), rows.min()]) * square.cell)
        high = np.maximum(high, square.corner + np.array([columns.max() + 1, rows.max() + 1]) * square.cell)
    span = (high - low).max()
    margin = max(BORDER * span, (SMALLEST - span) / 2)
    near, far = np.floor(np.maximum(low - margin, 0)).astype(int), np.ceil(np.minimum(high + margin, page)).astype(int)
    side = int((far - near).max())
    size = min(LAST_INPUT, max(FINDING_INPUT, math.ceil(side / CELL) * CELL))
    closer = max(square.lengths) / square.input > LEAST_CLOSER * side / size
    return Square(tuple(map(int, near)), tuple(map(int, far - near)), size) if closer or any(square.cut_off(change, page)) else None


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

    def touched(self, square):
        touched = square.shrink(self.strokes[-1][1])
        return touched > min(PAINTED_CELL, 0.99 * touched.max())

    @torch.inference_mode()
    def look(self, square):
        (stroke, _), (width, height), reading = self.strokes[-1], square.grid, self.reading(square)
        touched, selected = self.touched(square), square.shrink(self.coverage)
        marks = np.stack([square.shrink(painted) > PAINTED_CELL for painted in self.painted])
        marks[int(not stroke.adding)] |= touched
        points, given = self.points(square), np.zeros((3, *reading[1].shape[-2:]), np.float32)
        given[:, :height, :width] = np.stack([selected, *marks])
        given = torch.from_numpy(given)[None]
        where, kind = torch.from_numpy(in_picture(points[..., :2], square.input / max(square.lengths))), torch.from_numpy(points[..., 2]).long()
        guesses, ratings = self.model.decode(reading, where, kind, (given[:, :1] * 2 - 1) * CERTAIN, square.input, given[:, 1:])
        guesses = guesses[..., :height, :width]
        scores, only_added = scored(guesses, ratings, torch.from_numpy(marks)[None].float())[0].tolist(), all(earlier.adding for earlier, _ in self.strokes)
        return [(score, guess, stroke_change(selected > 0.5, guess > 0, touched, stroke.adding, marks, only_added)) for score, guess in zip(scores, guesses[0].numpy())]

    def best_of(self, square, found):
        score, guess, change = max(found, key=lambda one: (one[2].any(), one[0]))
        return change.any(), not square.runs_out(change, self.page), score, square, guess, change

    def find(self, stroke):
        best, waiting, moves = None, views(stroke, self.page), 0
        while waiting and (best is None or best[:3] < (True, True, SURE)):
            square = waiting.pop(0)
            seen = self.best_of(square, self.look(square))
            changes, whole, score, *_, change = seen
            if changes and not whole and moves < MOST_MOVES and (best is None or best[:2] < (True, True) or score > best[2]):
                moved = square.moved_after(change, stroke, self.page)
                if moved != square:
                    waiting.insert(0, moved)
                    moves += 1
            best = seen if best is None or seen[:3] > best[:3] else best
        *settled, _, square, guess, change = best
        last = last_square(square, worth_framing(change, self.touched(square), guess), stroke, self.page)
        if last is None:
            return square, guess, change
        before, editable = square.seen_from(last, change.astype(np.float32)), (last.shrink(self.coverage) > 0.5) != stroke.adding
        closer = self.best_of(last, ((score + agreement(change, before, editable), guess, change) for score, guess, change in self.look(last)))
        return closer[3:] if closer[1] and closer[0] >= settled[0] else (square, guess, change)

    def paint(self, stroke):
        area = painted_area(stroke, self.coverage.shape, PAINTED_SHARE)
        same, other = (0, 1) if stroke.adding else (1, 0)
        self.painted[same] |= area
        self.painted[other] &= ~area
        self.strokes.append((stroke, area))
        looked, guess, change = self.find(stroke)
        near = cv2.dilate(change.astype(np.uint8), disc(SEAM)).astype(bool)
        certainty = np.where(near, guess if stroke.adding else -guess, -CERTAIN).astype(np.float32)
        line = exact_line(looked.cut(self.image), cv2.resize(certainty, looked.lengths, interpolation=cv2.INTER_LINEAR), np.stack([looked.cut(self.painted[plane]) for plane in (same, other)]))
        looked_at = np.zeros_like(area)
        (x, y), (width, height) = looked.corner, looked.lengths
        looked_at[y : y + height, x : x + width] = line
        self.coverage[looked_at | area] = stroke.adding
