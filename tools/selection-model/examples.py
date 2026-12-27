import json
import math
from collections import Counter
from pathlib import Path

import cv2
import numpy as np
from numba import njit

cv2.setNumThreads(1)

SOLID = 0.5
OUTLINE_SLACK = 0.006
SMALLEST_SHARE, LARGEST_SHARE = 0.004, 0.85
LEAST_VISIBLE = 0.45
PIECE_CHANGES = 0.6, 0.25, 0.15
TWO_SUBJECTS = 0.3
PADDING = (124, 116, 104)


def read_rgb(path):
    image = cv2.imread(str(path), cv2.IMREAD_COLOR)
    return None if image is None else image[..., ::-1].astype(np.float32) / 255


def read_cutout(path):
    image = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if image is None or image.ndim != 3 or image.shape[2] != 4:
        return None
    return cv2.cvtColor(image, cv2.COLOR_BGRA2RGBA).astype(np.float32) / 255


def resized(image, scale, nearest=False):
    mode = cv2.INTER_NEAREST if nearest else cv2.INTER_AREA if scale < 1 else cv2.INTER_LINEAR
    return cv2.resize(image, None, fx=scale, fy=scale, interpolation=mode)


def smooth_noise(shape, cells, rng):
    grid = rng.random((cells + 1, cells + 1)).astype(np.float32)
    return cv2.resize(grid, shape[::-1], interpolation=cv2.INTER_CUBIC).clip(0, 1)


def outward_direction(coverage, reach):
    blurred = cv2.GaussianBlur(coverage, (0, 0), max(1.0, reach))
    x, y = cv2.Sobel(blurred, cv2.CV_32F, 1, 0), cv2.Sobel(blurred, cv2.CV_32F, 0, 1)
    length = np.hypot(x, y) + 1e-6
    return -x / length, -y / length


def depth_inside(coverage):
    return cv2.distanceTransform((coverage > SOLID).astype(np.uint8), cv2.DIST_L2, 5)


def change_light(color, rng):
    choice = rng.random()
    if choice < 0.25:
        return color ** rng.uniform(1.4, 2.8) * rng.uniform(0.2, 0.7)
    if choice < 0.35:
        return 1 - (1 - color) ** rng.uniform(1.3, 2.2)
    if choice < 0.5:
        return (color * rng.uniform(0.6, 1.3, 3).astype(np.float32)).clip(0, 1)
    return color


def add_rim_light(color, coverage, rng):
    size = max(coverage.shape)
    angle = rng.uniform(0, 2 * math.pi)
    normal_x, normal_y = outward_direction(coverage, size * 0.01)
    facing = (normal_x * math.cos(angle) + normal_y * math.sin(angle)).clip(0, 1)
    inset, width = size * rng.uniform(0.0, 0.025), size * rng.uniform(0.003, 0.014)
    band = np.exp(-(((depth_inside(coverage) - inset) / width) ** 2)) * facing ** rng.uniform(0.5, 1.5)
    light = np.array([1, rng.uniform(0.5, 1), rng.uniform(0.2, 1)], np.float32)
    strength = (band * rng.uniform(0.6, 1.2)).clip(0, 1)[..., None]
    return color * (1 - strength) + rng.permutation(light) * strength


def add_ink_outline(color, coverage, rng):
    width = max(coverage.shape) * rng.uniform(0.002, 0.012)
    ink = np.exp(-((depth_inside(coverage) / width) ** 2))[..., None] * rng.uniform(0.6, 1)
    return color * (1 - ink) + rng.uniform(0, 0.2) * ink


def grow_hair(color, coverage, rng):
    size = max(coverage.shape)
    longest = size * rng.uniform(0.03, 0.14)
    margin = int(longest * 1.6) + 2
    color = cv2.copyMakeBorder(color, *[margin] * 4, cv2.BORDER_REPLICATE)
    coverage = cv2.copyMakeBorder(coverage, *[margin] * 4, cv2.BORDER_CONSTANT)
    outlines, _ = cv2.findContours((coverage > SOLID).astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    outline = max(outlines, key=len)[:, 0]
    normal_x, normal_y = outward_direction(coverage, size * 0.02)
    share = rng.uniform(0.2, 0.8)
    first, count = rng.integers(len(outline)), int(len(outline) * share * rng.uniform(0.6, 2.5))
    along = rng.random(count)
    roots = outline[(first + along * share * len(outline)).astype(int) % len(outline)]
    tufts = np.interp(along, np.linspace(0, 1, 24), rng.uniform(0.15, 1, 24)) * np.minimum(1, 6 * np.minimum(along, 1 - along))
    flow = rng.normal(0, 0.5) + np.interp(along, np.linspace(0, 1, 12), rng.normal(0, 0.35, 12))
    heading = np.arctan2(normal_y[roots[:, 1], roots[:, 0]], normal_x[roots[:, 1], roots[:, 0]]) + flow + rng.normal(0, 0.18, count)
    length = longest * tufts * rng.uniform(0.5, 1.1, count)
    bend = rng.normal(0, 0.6) + rng.normal(0, 0.3, count)
    steps = np.linspace(-0.25, 1, 9)[:, None]
    turned = heading + bend * steps.clip(0)
    x, y = roots[:, 0] + length * steps * np.cos(turned), roots[:, 1] + length * steps * np.sin(turned)
    strands = np.ascontiguousarray(np.round(np.stack([x.T, y.T], -1) * 16).astype(np.int32))
    inner = roots - np.stack([np.cos(heading), np.sin(heading)], -1) * size * 0.012
    inner = inner.round().astype(int).clip(0, np.array(coverage.shape[::-1]) - 1)
    shades = color[inner[:, 1], inner[:, 0]] * rng.uniform(0.75, 1.3, (count, 1))
    paint, hair = np.zeros(color.shape, np.uint8), np.zeros(coverage.shape, np.uint8)
    for strand, shade in zip(strands, (shades.clip(0, 1) * 255).tolist()):
        cv2.polylines(paint, [strand], False, shade, 3, cv2.LINE_8, 4)
        cv2.polylines(hair, [strand], False, int(rng.integers(110, 256)), 1, cv2.LINE_AA, 4)
    paint, hair = paint.astype(np.float32) / 255, hair.astype(np.float32) / 255 * (1 - coverage)
    total = coverage + hair
    mixed = (color * coverage[..., None] + paint * hair[..., None]) / np.maximum(total, 1e-4)[..., None]
    return mixed, total


@njit(cache=True)
def calmest_neighbor(means, spread, reach):
    height, width = spread.shape
    chosen = np.empty_like(means)
    for y in range(height):
        for x in range(width):
            best_y, best_x, least = y, x, np.inf
            for corner_y in (max(0, y - reach), min(height - 1, y + reach)):
                for corner_x in (max(0, x - reach), min(width - 1, x + reach)):
                    if spread[corner_y, corner_x] < least:
                        best_y, best_x, least = corner_y, corner_x, spread[corner_y, corner_x]
            for channel in range(3):
                chosen[y, x, channel] = means[best_y, best_x, channel]
    return chosen


def painted_look(image, reach):
    window, half = (reach | 1, reach | 1), (reach | 1) // 2
    image = np.ascontiguousarray(image, np.float32)
    means = cv2.blur(image, window, borderType=cv2.BORDER_REFLECT)
    spread = cv2.transform(cv2.blur(image * image, window, borderType=cv2.BORDER_REFLECT) - means * means, np.ones((1, 3)))
    return calmest_neighbor(means, spread, half)


@njit(cache=True)
def lay_over(image, color, coverage):
    for y in range(image.shape[0]):
        for x in range(image.shape[1]):
            behind = 1 - coverage[y, x]
            if behind < 1:
                for channel in range(3):
                    image[y, x, channel] = color[y, x, channel] + image[y, x, channel] * behind


def add_haze(image, coverage, rng):
    fog = rng.uniform(0.4, 1, 3).astype(np.float32)
    if rng.random() < 0.5:
        glow = cv2.GaussianBlur(coverage, (0, 0), image.shape[0] * rng.uniform(0.01, 0.05)) * rng.uniform(0.2, 0.7)
        amount = glow * (1 - 0.6 * coverage)
    else:
        amount = smooth_noise(coverage.shape, int(rng.integers(2, 6)), rng) * rng.uniform(0.2, 0.7)
    return image * (1 - amount[..., None]) + fog * amount[..., None]


def match_surroundings(color, coverage, backdrop, strength):
    solid = (coverage > SOLID).astype(np.uint8)
    if cv2.countNonZero(solid) < 50:
        return color
    (own_mean, own_spread), around = cv2.meanStdDev(color, mask=solid), backdrop.reshape(-1, 3)[::17]
    gain = (around.std(0) + 0.05) / (own_spread[:, 0].astype(np.float32) + 0.05) * strength + 1 - strength
    shift = (around.mean(0) - own_mean[:, 0].astype(np.float32) * (around.std(0) + 0.05) / (own_spread[:, 0].astype(np.float32) + 0.05)) * strength
    return (color * gain + shift).clip(0, 1)


def to_pixels(image):
    return cv2.convertScaleAbs(np.maximum(image, 0), alpha=255)


def finish(image, rng):
    if rng.random() < 0.25:
        image = painted_look(image, int(rng.integers(2, 7)))
    if rng.random() < 0.15:
        image = cv2.GaussianBlur(image, (0, 0), rng.uniform(0.4, 1.3))
    if rng.random() < 0.25:
        image = image + rng.standard_normal((*image.shape[:2], 1), np.float32) * rng.uniform(0.005, 0.04)
    pixels, levels = to_pixels(image), np.linspace(0, 1, 256)[:, None]
    if rng.random() < 0.5:
        levels = levels ** rng.uniform(0.7, 1.4) * rng.uniform(0.85, 1.15, 3)
    if rng.random() < 0.04:
        steps = rng.integers(4, 9)
        levels = np.round(levels * steps) / steps
    pixels = cv2.LUT(pixels, to_pixels(np.broadcast_to(levels, (256, 3)))[None])
    if rng.random() < 0.06:
        pixels = cv2.cvtColor(cv2.cvtColor(pixels, cv2.COLOR_RGB2GRAY), cv2.COLOR_GRAY2RGB)
    if rng.random() < 0.35:
        _, packed = cv2.imencode(".jpg", pixels, [cv2.IMWRITE_JPEG_QUALITY, int(rng.integers(40, 95))])
        pixels = cv2.imdecode(packed, cv2.IMREAD_COLOR)
    return pixels


class Library:
    def __init__(self, folder, mix, index="index.json"):
        self.folder = Path(folder)
        index = json.loads((self.folder / index).read_text())
        self.cutouts, self.outlined, self.backdrops = index["cutouts"], index["outlined"], index["backdrops"]
        self.cutout_odds = np.array([entry["weight"] for entry in self.cutouts], float)
        self.cutout_odds /= self.cutout_odds.sum()
        self.composed_share = mix["composed"] / sum(mix.values())
        totals = Counter()
        for entry in self.outlined:
            totals[entry["group"]] += entry["weight"]
        self.outlined_odds = np.array([mix[entry["group"]] * entry["weight"] / totals[entry["group"]] for entry in self.outlined], float)
        self.outlined_odds /= self.outlined_odds.sum()

    def cutout(self, rng):
        entry = self.cutouts[rng.choice(len(self.cutouts), p=self.cutout_odds)]
        return read_cutout(self.folder / entry["file"]), entry

    def backdrop(self, size, rng):
        if rng.random() < 0.12:
            first, second = rng.random((2, 3)).astype(np.float32)
            ramp = np.linspace(0, 1, size, dtype=np.float32)
            ramp = ramp[:, None] if rng.random() < 0.5 else ramp[None]
            return first + (second - first) * np.broadcast_to(ramp, (size, size))[..., None]
        image = read_rgb(self.folder / self.backdrops[rng.integers(len(self.backdrops))])
        image = resized(image, max(size / image.shape[0], size / image.shape[1]) * rng.uniform(1.001, 1.6))
        y, x = rng.integers(0, image.shape[0] - size + 1), rng.integers(0, image.shape[1] - size + 1)
        image = image[y : y + size, x : x + size]
        return image[:, ::-1] if rng.random() < 0.5 else image


def place_cutout(library, size, rng):
    cutout, entry = library.cutout(rng)
    if cutout is None:
        return None
    ys, xs = np.nonzero(cutout[..., 3] > 0.08)
    cutout = cutout[ys.min() : ys.max() + 1, xs.min() : xs.max() + 1]
    wanted = size * math.exp(rng.uniform(math.log(0.45), math.log(1.6))) / max(cutout.shape[:2])
    pixel_art = entry["pixel_art"]
    scale = max(1, round(wanted)) if pixel_art else min(wanted, 2.0)
    cutout = resized(cutout, scale, nearest=pixel_art)
    if max(cutout.shape[:2]) > size * 1.7:
        cutout = resized(cutout, size * 1.7 / max(cutout.shape[:2]))
    color, coverage = change_light(cutout[..., :3].clip(0, 1), rng), cutout[..., 3]
    if not pixel_art:
        if rng.random() < 0.2:
            color = color * (0.75 + 0.5 * smooth_noise(coverage.shape, int(rng.integers(2, 8)), rng)[..., None])
        if rng.random() < 0.12:
            color = add_ink_outline(color, coverage, rng)
        if rng.random() < 0.4:
            color = add_rim_light(color, coverage, rng)
        if rng.random() < 0.25:
            color, coverage = grow_hair(color, coverage, rng)
    if rng.random() < 0.5:
        color, coverage = color[:, ::-1], coverage[:, ::-1]
    height, width = coverage.shape
    turn = 0 if pixel_art or rng.random() < 0.4 else rng.normal(0, 14)
    middle = rng.uniform(0.2, 0.8, 2) * size
    move = cv2.getRotationMatrix2D((width / 2, height / 2), turn, 1)
    move[:, 2] += middle - (width / 2, height / 2)
    placed = cv2.warpAffine(np.dstack([color * coverage[..., None], coverage]).astype(np.float32), move, (size, size), flags=cv2.INTER_LINEAR)
    return placed[..., :3], placed[..., 3].clip(0, 1)


def composite(library, size, rng):
    image = library.backdrop(size, rng)
    if rng.random() < 0.3:
        image = cv2.GaussianBlur(image, (0, 0), size * rng.uniform(0.002, 0.014))
    image = np.array(image, np.float32, order="C")
    count = 1 + int(rng.random() < 0.4) + int(rng.random() < 0.2)
    others = np.zeros((size, size), np.float32)
    chosen = 0 if count > 1 and rng.random() < 0.35 else count - 1
    target, whole = None, 0.0
    for position in range(count):
        layer = place_cutout(library, size, rng)
        if layer is None:
            return None
        color, coverage = layer
        if rng.random() < 0.5:
            plain = color / np.maximum(coverage, 1e-4)[..., None]
            color = match_surroundings(plain, coverage, image, rng.uniform(0.2, 0.8)) * coverage[..., None]
        if rng.random() < 0.3:
            shift = rng.integers(-size // 30, size // 30 + 1, 2)
            shadow = cv2.GaussianBlur(np.roll(coverage, shift, (0, 1)), (0, 0), size * 0.012)
            lay_over(image, np.zeros_like(image), shadow * rng.uniform(0.2, 0.6))
        lay_over(image, color, coverage)
        if position == chosen:
            target, whole = coverage, coverage.sum()
        elif target is not None:
            target = target * (1 - coverage)
        if position != chosen:
            others = np.maximum(others, coverage)
    if target.sum() < LEAST_VISIBLE * whole:
        return None
    if rng.random() < 0.25:
        image = add_haze(image, target, rng)
    earlier = np.maximum(target, others) if count > 1 and rng.random() < TWO_SUBJECTS else np.zeros_like(target)
    return image, target, np.ones((size, size), np.float32), earlier


def wanted_change(entry, outline, rng):
    subject = outline(entry["mask"])
    if entry["whole"]:
        whole = np.maximum(outline(entry["whole"]), subject)
        rest = whole * (1 - subject)
        return [(rest, whole), (whole, rest), (subject, whole)][rng.choice(3, p=PIECE_CHANGES)]
    if entry["beside"] and rng.random() < TWO_SUBJECTS:
        both = np.maximum(outline(entry["beside"][rng.integers(len(entry["beside"]))]), subject)
        return (both, subject) if rng.random() < 0.5 else (subject, both)
    return subject, np.zeros_like(subject)


def outlined_picture(library, size, rng):
    entry = library.outlined[rng.choice(len(library.outlined), p=library.outlined_odds)]
    image = read_rgb(library.folder / entry["file"])
    if image is None:
        return None

    def outline(name):
        return cv2.resize(cv2.imread(str(library.folder / name), cv2.IMREAD_GRAYSCALE), image.shape[1::-1], interpolation=cv2.INTER_LINEAR).astype(np.float32) / 255

    target, earlier = wanted_change(entry, outline, rng)
    ys, xs = np.nonzero(np.maximum(target, earlier) > SOLID)
    if len(ys) < 200:
        return None
    longest = max(image.shape[:2])
    scale = size / longest
    if rng.random() < 0.75:
        scale *= rng.uniform(1, min(2.6, max(1.01, longest / max(np.ptp(ys), np.ptp(xs), 1))))
    image, target, earlier = resized(image, scale), resized(target, scale), resized(earlier, scale)
    corner = np.array([ys.mean(), xs.mean()]) * scale - size / 2 + rng.uniform(-size / 6, size / 6, 2)
    y, x = (int(np.clip(at, 0, max(0, length - size))) for at, length in zip(corner, target.shape))
    image, target, earlier = (layer[y : y + size, x : x + size] for layer in (image, target, earlier))
    if rng.random() < 0.5:
        image, target, earlier = image[:, ::-1], target[:, ::-1], earlier[:, ::-1]
    slack = np.ones((2 * round(size * OUTLINE_SLACK) + 1,) * 2, np.uint8)
    solid = (target > SOLID).astype(np.uint8)
    trusted = (cv2.dilate(solid, slack) == cv2.erode(solid, slack)).astype(np.float32)
    padding = ((0, size - target.shape[0]), (0, size - target.shape[1]))
    return image, np.pad(target, padding), np.pad(trusted, padding), np.pad(earlier, padding)


def make_example(library, size, rng):
    while True:
        source = composite if rng.random() < library.composed_share else outlined_picture
        example = source(library, size, rng)
        if example is None:
            continue
        image, target, trusted, earlier = example
        if SMALLEST_SHARE < (target > SOLID).mean() < LARGEST_SHARE:
            finished = np.full((size, size, 3), PADDING, np.uint8)
            finished[: image.shape[0], : image.shape[1]] = finish(image, rng)
            return finished, target.astype(np.float32), trusted, earlier.astype(np.float32)
