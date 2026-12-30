import math
from dataclasses import dataclass

import cv2
import numpy as np
from numba import njit

SMALLEST_MISTAKE = 12
THINNEST, WIDEST = 3, 45
REFERENCE_SIZE = 800
NEIGHBORS = np.array([(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)])
SPECK = 2
LONG, SHORT = 0.35, 0.35
LEAST_BRUSH, MOST_BRUSH = 0.004, 0.15
LOOSE, LOOSEST = 0.25, 1.6
LONG_BRUSH = 0.1, 0.75


@dataclass(frozen=True)
class Stroke:
    path: np.ndarray
    radius: float
    adding: bool


@njit(cache=True)
def farthest_walk(free, start_y, start_x):
    height, width = free.shape
    came_from = np.full(height * width, -2, np.int64)
    queue = np.empty(height * width, np.int64)
    queue[0] = start_y * width + start_x
    came_from[queue[0]] = -1
    head, tail = 0, 1
    while head < tail:
        here = queue[head]
        head += 1
        for step in range(len(NEIGHBORS)):
            y, x = here // width + NEIGHBORS[step, 0], here % width + NEIGHBORS[step, 1]
            if 0 <= y < height and 0 <= x < width and free[y, x] and came_from[y * width + x] == -2:
                came_from[y * width + x] = here
                queue[tail] = y * width + x
                tail += 1
    return queue[tail - 1], came_from


def longest_path(area, inside):
    ys, xs = np.nonzero(area)
    top, left = ys.min(), xs.min()
    skip = max(1, int(math.sqrt(len(ys) / 4000)))
    free = area[top : ys.max() + 1 : skip, left : xs.max() + 1 : skip]
    start = (inside[0] - top) // skip, (inside[1] - left) // skip
    if not free[start]:
        return np.array([inside[::-1]], np.float32)
    end, _ = farthest_walk(free, *start)
    at, came_from = farthest_walk(free, *divmod(end, free.shape[1]))
    path = []
    while at >= 0:
        path.append((left + at % free.shape[1] * skip, top + at // free.shape[1] * skip))
        at = came_from[at]
    return np.array(path, np.float32)


def largest_mistake(selected, wanted, ignored):
    largest = None
    for adding, wrong in ((True, wanted & ~selected & ~ignored), (False, selected & ~wanted & ~ignored)):
        count, labels, stats, _ = cv2.connectedComponentsWithStats(wrong.astype(np.uint8), connectivity=8)
        if count > 1:
            piece = 1 + int(stats[1:, cv2.CC_STAT_AREA].argmax())
            area = int(stats[piece, cv2.CC_STAT_AREA])
            if largest is None or area > largest[0]:
                largest = area, adding, wrong, labels == piece
    return largest


def next_stroke(selected, wanted, ignored, rng, brush, sloppiness=0.15):
    mistake = largest_mistake(selected, wanted, ignored)
    if mistake is None or mistake[0] < SMALLEST_MISTAKE:
        return None
    _, adding, wrong, piece = mistake
    depth = np.where(piece, cv2.distanceTransform(np.pad(wrong.astype(np.uint8), 1), cv2.DIST_L2, 5)[1:-1, 1:-1], 0)
    scale = max(wanted.shape) / REFERENCE_SIZE
    radius = float(np.clip(depth.max() * brush, THINNEST * scale, WIDEST * scale))
    middle = np.unravel_index(depth.argmax(), depth.shape)
    _, labels = cv2.connectedComponents((depth > min(depth.max() * 0.6, radius * 1.15)).astype(np.uint8), connectivity=8)
    path = longest_path(labels == labels[middle], middle)
    if len(path) > 2:
        path = np.vstack([path[:: max(1, int(radius / 3))], path[-1:]])
        path = path + cv2.blur(rng.normal(0, 1, path.shape).astype(np.float32), (1, 5)) * radius * sloppiness
    return Stroke(path.clip(0, np.array(wanted.shape[::-1]) - 1).astype(np.float32), radius, adding)


def loose_stroke(selected, wanted, ignored, rng):
    kind = rng.random()
    if kind < LONG:
        return next_stroke(selected, wanted, ignored, rng, float(rng.uniform(*LONG_BRUSH)))
    mistake = largest_mistake(selected, wanted, ignored)
    if mistake is None or mistake[0] < SPECK:
        return None
    _, adding, wrong, piece = mistake
    depth = np.where(piece, cv2.distanceTransform(np.pad(wrong.astype(np.uint8), 1), cv2.DIST_L2, 5)[1:-1, 1:-1], 0)
    radius = min(max(wanted.shape) * math.exp(rng.uniform(math.log(LEAST_BRUSH), math.log(MOST_BRUSH))), float(depth.max()) * (LOOSEST if rng.random() < LOOSE else 1))
    ys, xs = np.nonzero(depth >= min(radius, depth.max() * 0.6))
    at = rng.integers(len(ys))
    path = [(xs[at], ys[at])]
    if kind < LONG + SHORT:
        turn, bend, step = rng.uniform(0, 2 * math.pi), rng.normal(0, 0.12), max(1.0, radius / 3)
        for _ in range(int(rng.uniform(1, 12) * radius / step)):
            x, y = path[-1][0] + math.cos(turn) * step, path[-1][1] + math.sin(turn) * step
            if not (0 <= round(y) < depth.shape[0] and 0 <= round(x) < depth.shape[1] and depth[round(y), round(x)] >= min(radius, depth.max()) * 0.5):
                break
            path.append((x, y))
            turn += bend
    return Stroke(np.array(path, np.float32), radius, adding)


def painted_area(stroke, shape, share=1.0):
    area = np.zeros(shape, np.uint8)
    radius = max(0.6, stroke.radius * share)
    path = np.round(stroke.path * 16).astype(np.int32)
    if len(path) > 1:
        cv2.polylines(area, [path.reshape(-1, 1, 2)], False, 1, max(1, round(2 * radius)), cv2.LINE_8, 4)
    for x, y in (path[0].tolist(), path[-1].tolist()):
        cv2.circle(area, (x, y), max(1, round(radius * 16)), 1, -1, cv2.LINE_8, 4)
    return area.astype(bool)


def points_along(stroke, size):
    path = stroke.path
    if len(path) == 1:
        return path
    lengths = np.concatenate([[0], np.cumsum(np.hypot(*np.diff(path, axis=0).T))])
    count = int(np.clip(round(lengths[-1] / max(stroke.radius * 1.5, size / 20)) + 1, 2, 5))
    at = (np.arange(count) + 0.5) / count * lengths[-1]
    return np.stack([np.interp(at, lengths, path[:, axis]) for axis in (0, 1)], -1).astype(np.float32)
