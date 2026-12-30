import cv2
import numpy as np
from numba import njit

WORKING_SIDE = 1024
PASSES = 80
BAND = 1 / 256
LINE_REACH, LINE_WEIGHT = 1.5, 0.1
SURE_LIMIT, SURE_WEIGHT = 6.0, 0.075
COLOR_LIMIT, COLOR_WEIGHT = 3.0, 0.075
COLOR_REACH, COLOR_BINS, COLOR_FLOOR, LEAST_PIXELS = 4, 16, 2e-4, 50
CONTRAST, FLOOR = 9.0, 0.02
STEP = 0.2886
LINKS = np.array([(0, 1), (1, 0), (1, 1), (1, -1)])
LINK_WEIGHTS = np.array([1.0, 1.0, 0.7071, 0.7071], np.float32)


def disc(radius):
    return cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * radius + 1, 2 * radius + 1))


def color_shares(colors):
    bins = (colors.astype(np.int32) * COLOR_BINS) >> 8
    shares = np.zeros((COLOR_BINS,) * 3, np.float32)
    np.add.at(shares, tuple(bins.T), 1)
    kernel = np.exp(-np.arange(-2, 3) ** 2 / 2).astype(np.float32)
    kernel /= kernel.sum()
    for axis in range(3):
        shares = np.apply_along_axis(np.convolve, axis, shares, kernel, "same")
    return shares / len(colors)


def color_evidence(image, inside, outside):
    if min(inside.sum(), outside.sum()) <= LEAST_PIXELS:
        return 0
    bins = tuple(np.moveaxis((image.astype(np.int32) * COLOR_BINS) >> 8, -1, 0))
    ours, theirs = color_shares(image[inside])[bins], color_shares(image[outside])[bins]
    return np.clip(np.log((ours + COLOR_FLOOR) / (theirs + COLOR_FLOOR)), -COLOR_LIMIT, COLOR_LIMIT)


def link_strengths(image):
    lab = cv2.GaussianBlur(cv2.cvtColor(image.astype(np.float32) / 255, cv2.COLOR_RGB2LAB), (3, 3), 0.6)
    height, width = image.shape[:2]
    strengths = np.zeros((len(LINKS), height, width), np.float32)
    for strength, (down, right), weight in zip(strengths, LINKS, LINK_WEIGHTS):
        here = slice(0, height - down), slice(max(0, -right), width - max(0, right))
        there = slice(down, height), slice(max(0, right), width + min(0, right))
        strength[here] = weight * (FLOOR + 1 / (1 + ((lab[here] - lab[there]) ** 2).sum(-1) / CONTRAST**2))
    return strengths


@njit(cache=True)
def settle(selected, evidence, strengths, free):
    height, width = evidence.shape
    ahead, flow = selected.copy(), np.zeros(strengths.shape, np.float32)
    ys, xs = np.nonzero(free)
    for _ in range(PASSES):
        for link in range(len(LINKS)):
            down, right = LINKS[link]
            for back in (0, 1):
                for y, x in zip(ys - back * down, xs - back * right):
                    if y < 0 or not 0 <= x < width or y + down >= height or not 0 <= x + right < width or back and free[y, x]:
                        continue
                    limit = strengths[link, y, x]
                    flow[link, y, x] = min(limit, max(-limit, flow[link, y, x] + STEP * (ahead[y + down, x + right] - ahead[y, x])))
        for y, x in zip(ys, xs):
            change = evidence[y, x]
            for link in range(len(LINKS)):
                from_y, from_x = y - LINKS[link, 0], x - LINKS[link, 1]
                change += flow[link, y, x]
                if from_y >= 0 and 0 <= from_x < width:
                    change -= flow[link, from_y, from_x]
            settled = min(1.0, max(0.0, selected[y, x] + STEP * change))
            ahead[y, x] = 2 * settled - selected[y, x]
            selected[y, x] = settled
    return selected


def resized(area, shape):
    shrinking = shape[0] < area.shape[0]
    return cv2.resize(area.astype(np.float32), shape[::-1], interpolation=cv2.INTER_AREA if shrinking else cv2.INTER_LINEAR)


def settle_outline(image, chosen, certainty, painted, reach):
    adding, removing = painted
    chosen = chosen.astype(np.uint8)
    near = (cv2.dilate(chosen, disc(reach)) > cv2.erode(chosen, disc(reach), borderValue=1)) & ~adding & ~removing
    inside = (chosen.astype(bool) | adding) & ~near & ~removing
    if not near.any():
        return inside.astype(np.float32)
    ring = cv2.dilate(near.astype(np.uint8), disc(COLOR_REACH * reach)).astype(bool)
    evidence = certainty + COLOR_WEIGHT * color_evidence(image, ring & inside, ring & ~near & ~inside)
    start = np.where(near, evidence > 0, inside).astype(np.float32)
    return settle(start, evidence.astype(np.float32), link_strengths(image), near)


def exact_line(image, guess, painted):
    full = guess.shape
    scale = min(1, WORKING_SIDE / max(full))
    if scale < 1:
        shape = tuple(max(1, round(side * scale)) for side in full)
        small = cv2.resize(image, shape[::-1], interpolation=cv2.INTER_AREA)
        guess, small_painted = resized(guess, shape), [resized(area, shape) > 0.5 for area in painted]
    else:
        small, small_painted = image, painted
    line = settle_outline(small, guess > 0, SURE_WEIGHT * np.clip(guess, -SURE_LIMIT, SURE_LIMIT), small_painted, round(max(guess.shape) * BAND) + 1)
    if scale == 1:
        return line > 0.5
    line = resized(line, full)
    return settle_outline(image, line > 0.5, LINE_WEIGHT * (2 * line - 1), painted, round(LINE_REACH / scale)) > 0.5
