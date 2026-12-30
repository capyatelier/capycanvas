import json
import math
from pathlib import Path

import cv2
import numpy as np
from numba import njit

from regions import narrow_parts

cv2.setNumThreads(1)

SOLID = 0.5
SMALLEST_SHARE = 0.0001
LARGER_PAGE, LEAST_ON_PAGE = 0.4, 0.12
MOST_TRIES = 1000
NO_SUBJECT = f"None of {MOST_TRIES} pictures had a usable subject. Outlines must be filled: white inside, black outside."
ROOM, SMALLEST_FRAME, FINDING_INPUT = 1.5, 64, 384
FRAMES = "settled", "around a stroke", "close to the edge", "page"
FINDING_ODDS, PAGE_ODDS, LATER_ODDS = (0.0, 0.9, 0.0, 0.1), (0.0, 0.25, 0.0, 0.75), (0.65, 0.15, 0.15, 0.05)
PADDING = (124, 116, 104)
WITH_LIMBS, LEAST_VISIBLE, TWO_SUBJECTS = 0.6, 0.45, 0.3
LOOKS = "photo", "art", "drawing", "exact"
LOOK_ODDS = 0.28, 0.28, 0.22, 0.22
OF_A_PART = "part", "add", "take off"
OF_A_SUBJECT = "whole", "restore", "spill"
OF_WHAT_MAY_BE_A_PART = "part", "restore", "spill"
LEAST_SHOWN = {"open gap": 0.005, "closed pocket": 0.003, "thin": 0.04}
TASKS = "whole", "part", "add", "take off", "restore", "spill", *LEAST_SHOWN
FROM_NOTHING = "whole", "part", *LEAST_SHOWN
TASK_ODDS = 0.1, 0.3, 0.1, 0.13, 0.09, 0.09, 0.07, 0.06, 0.06
PICTURED_TASK_ODDS = 0.32, 0.08, *TASK_ODDS[2:]
NARROW_REACH, SMALL_SIDE = 10, 256
PRODUCT_SHARE, SHAPES_BELOW, SHOWING_PRODUCTS = 0.6, 0.8, 0.8
MOST_SEARCHES = 12
THINNEST = 2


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


def tasks_for(outline):
    if outline["whole"]:
        return OF_A_PART
    return OF_WHAT_MAY_BE_A_PART if outline.get("unsure") else (*OF_A_SUBJECT, *outline.get("shows", ()))


class Library:
    def __init__(self, folder):
        self.folder = Path(folder)
        index = json.loads((self.folder / "index.json").read_text())
        self.cutouts, self.backdrops, self.products, self.pictures = (index[name] for name in ("cutouts", "backdrops", "products", "pictures"))
        self.cutout_odds = np.array([entry["weight"] for entry in self.cutouts], float)
        self.cutout_odds /= self.cutout_odds.sum()
        self.choices = {(look, task): [] for look in LOOKS[:3] for task in TASKS}
        for picture in self.pictures:
            for outline in picture["outlines"]:
                for task in tasks_for(outline):
                    self.choices[picture["look"], task].append((picture, outline))

    def offers(self, look, task):
        return bool(self.cutouts if look == "exact" else self.choices[look, task])

    def cutout(self, rng):
        entry = self.cutouts[rng.choice(len(self.cutouts), p=self.cutout_odds)]
        return read_cutout(self.folder / entry["file"]), entry

    def product(self, task, rng):
        files = self.products[task if task in LEAST_SHOWN and rng.random() < SHOWING_PRODUCTS else "whole"]
        return read_cutout(self.folder / files[rng.integers(len(files))])

    def label(self, name, picture, shape):
        height, width = shape
        frame = next(outline.get("frame") for outline in picture["outlines"] if outline["name"] == name)
        drawn = cv2.imread(str(self.folder / "labels" / f"{name}.png"), cv2.IMREAD_GRAYSCALE).astype(np.float32) / 255
        if not frame and cv2.distanceTransform((drawn > SOLID).astype(np.uint8), cv2.DIST_L2, 5).max() < THINNEST:
            raise ValueError(f"The outline {name} must be filled: white inside, black outside.")
        parts = np.hsplit(drawn, 2) if frame else (drawn, np.ones_like(drawn))
        x, y, right, bottom = frame or (0, 0, width, height)
        target, trusted = np.zeros((height, width), np.float32), np.ones((height, width), np.float32)
        for whole, part in zip((target, trusted), parts):
            whole[y:bottom, x:right] = cv2.resize(part, (right - x, bottom - y), interpolation=cv2.INTER_AREA if max(right - x, bottom - y) < len(part) else cv2.INTER_LINEAR)
        return target, trusted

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
    if target.sum() < LEAST_VISIBLE * whole:
        return None
    if rng.random() < 0.25:
        image = add_haze(image, target, rng)
    return image, target, np.ones((size, size), np.float32), np.zeros_like(target)


def slip(subject, rng):
    solid = (subject > SOLID).astype(np.uint8)
    edge = cv2.morphologyEx(solid, cv2.MORPH_GRADIENT, np.ones((3, 3), np.uint8))
    ys, xs = np.nonzero(edge if edge.any() else solid)
    if not len(ys):
        return np.zeros_like(subject)
    at, radius = rng.integers(len(ys)), math.sqrt(cv2.countNonZero(solid)) * rng.uniform(0.12, 0.4)
    down, across = np.ogrid[: subject.shape[0], : subject.shape[1]]
    away = np.hypot(down - ys[at], (across - xs[at]) * rng.uniform(0.6, 1.6))
    return (away * (0.6 + 0.8 * smooth_noise(subject.shape, 8, rng)) < radius).astype(np.float32)


def before_and_after(library, picture, outline, task, shape, rng):
    subject, trusted = library.label(outline["name"], picture, shape)
    nothing = np.zeros_like(subject)
    if outline["whole"]:
        whole, also_trusted = library.label(outline["whole"], picture, shape)
        whole, trusted = np.maximum(whole, subject), np.minimum(trusted, also_trusted)
        rest = whole * (1 - subject)
        return {"part": (subject, nothing), "add": (whole, rest), "take off": (rest, whole)}[task], trusted
    if task in ("restore", "spill") and outline["beside"] and rng.random() < TWO_SUBJECTS:
        beside, also_trusted = library.label(outline["beside"][rng.integers(len(outline["beside"]))], picture, shape)
        both, trusted = np.maximum(beside, subject), np.minimum(trusted, also_trusted)
        return (both, subject) if task == "restore" else (subject, both), trusted
    if task in ("restore", "spill"):
        return (subject, with_mistake(subject, task, rng)), trusted
    return (subject, nothing), trusted


def with_mistake(subject, task, rng):
    missed = slip(subject, rng)
    return subject * (1 - missed) if task == "restore" else np.maximum(subject, missed)


def frame(target, earlier, odds, rng):
    height, width = target.shape
    longest = max(height, width)
    changed = ((target > SOLID) != (earlier > SOLID)).astype(np.uint8)
    depth = cv2.distanceTransform(np.pad(changed, 1), cv2.DIST_L2, 5)[1:-1, 1:-1]
    if depth.max() < 2:
        return None
    kind = FRAMES[rng.choice(len(FRAMES), p=odds)]
    if kind == "settled":
        ys, xs = np.nonzero(np.maximum(target, earlier) > SOLID)
        side = ROOM * max(np.ptp(ys), np.ptp(xs), 1) * math.exp(rng.uniform(-0.35, 0.35))
        middle = np.array([(xs.min() + xs.max()) / 2, (ys.min() + ys.max()) / 2]) + rng.uniform(-0.12, 0.12, 2) * side
    elif kind == "around a stroke":
        ys, xs = np.nonzero(depth > 1.5)
        at = rng.integers(len(ys))
        side = math.exp(rng.uniform(math.log(SMALLEST_FRAME), math.log(longest)))
        middle = np.array([xs[at], ys[at]]) + rng.uniform(-0.1, 0.1, 2) * side
    elif kind == "close to the edge":
        solid = (target > SOLID).astype(np.uint8)
        ys, xs = np.nonzero(cv2.morphologyEx(solid, cv2.MORPH_GRADIENT, np.ones((3, 3), np.uint8)))
        if not len(ys):
            return None
        at = rng.integers(len(ys))
        side = max(np.ptp(ys), np.ptp(xs)) * math.exp(rng.uniform(math.log(0.3), math.log(0.8)))
        middle = np.array([xs[at], ys[at]]) + rng.uniform(-0.3, 0.3, 2) * side
    else:
        side, middle = longest * rng.uniform(0.6, 1.0), np.array([width, height]) / 2 + rng.uniform(-0.2, 0.2, 2) * longest
    side = min(max(side, SMALLEST_FRAME), longest)
    w, h = min(round(side), width), min(round(side), height)
    x, y = (int(np.clip(round(at - length / 2), 0, whole - length)) for at, length, whole in zip(middle, (w, h), (width, height)))
    return x, y, w, h


def look(image, target, trusted, earlier, size, odds, rng):
    place = frame(target, earlier, odds, rng)
    if place is None:
        return None
    x, y, w, h = place
    scale = size / max(w, h)
    shape = max(1, min(size, round(w * scale))), max(1, min(size, round(h * scale)))
    changed = np.abs(target - earlier) * trusted
    beyond = float(changed.sum() - changed[y : y + h, x : x + w].sum()) / max(w, h) ** 2
    layers = [layer[y : y + h, x : x + w] for layer in (image, target * trusted, trusted, earlier)]
    image, target, trusted, earlier = (cv2.resize(layer, shape, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_LINEAR) for layer in layers)
    target = target / np.maximum(trusted, 1e-3)
    if rng.random() < 0.5:
        image, target, trusted, earlier = (layer[:, ::-1] for layer in (image, target, trusted, earlier))
    padding = ((0, size - target.shape[0]), (0, size - target.shape[1]))
    return image, np.pad(target, padding), np.pad(trusted, padding), np.pad(earlier, padding), beyond


def on_a_larger_page(library, look_of, layers, rng):
    choices = library.choices[look_of, "whole"]
    page = read_rgb(library.folder / choices[rng.integers(len(choices))][0]["file"])
    scale = math.exp(rng.uniform(math.log(LEAST_ON_PAGE), 0)) * min(page.shape[0] / layers[0].shape[0], page.shape[1] / layers[0].shape[1])
    shape = max(1, int(layers[0].shape[1] * scale)), max(1, int(layers[0].shape[0] * scale))
    y, x = (int(rng.integers(whole - part + 1)) for whole, part in zip(page.shape[:2], shape[::-1]))
    larger = [page, *(np.full(page.shape[:2], known, np.float32) for known in (0, 1, 0))]
    for whole, layer in zip(larger, layers):
        whole[y : y + shape[1], x : x + shape[0]] = cv2.resize(layer.astype(whole.dtype), shape, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_LINEAR)
    return larger


def outlined_picture(library, look_of, task, size, odds, rng):
    choices = library.choices[look_of, task]
    picture, outline = choices[rng.integers(len(choices))]
    image = read_rgb(library.folder / picture["file"])
    (target, earlier), trusted = before_and_after(library, picture, outline, task, image.shape[:2], rng)
    layers = image, target, trusted, earlier
    if odds is not LATER_ODDS and task not in LEAST_SHOWN and rng.random() < LARGER_PAGE:
        layers = on_a_larger_page(library, look_of, layers, rng)
    return look(*layers, size, odds, rng)


def shows(target, task):
    solid, speck = (cv2.resize(target, (SMALL_SIDE, SMALL_SIDE), interpolation=cv2.INTER_AREA) > SOLID).astype(np.uint8), np.ones((3, 3), np.uint8)
    solid = cv2.morphologyEx(cv2.morphologyEx(solid, cv2.MORPH_CLOSE, speck), cv2.MORPH_OPEN, speck) > 0
    return narrow_parts(solid, NARROW_REACH, NARROW_REACH)[task].sum() > LEAST_SHOWN[task] * solid.sum()


def blend_in(image, color, coverage, corner, rng):
    (y, x), (height, width), side = corner, coverage.shape, len(image)
    here = slice(y, y + height), slice(x, x + width)
    target = np.zeros(image.shape[:2], np.float32)
    target[here] = coverage
    color, coverage = np.ascontiguousarray(color, np.float32), np.ascontiguousarray(coverage)
    color = match_surroundings(color, coverage, image, rng.uniform(0.05, 0.45))
    if rng.random() < 0.5:
        shadow = cv2.GaussianBlur(np.roll(target, rng.integers(-side // 40, side // 40 + 1, 2), (0, 1)), (0, 0), side * rng.uniform(0.008, 0.03))
        image *= 1 - shadow[..., None] * rng.uniform(0.2, 0.55)
    lay_over(image[here], color * coverage[..., None], coverage)
    if rng.random() < 0.4:
        soft = rng.uniform(0.4, 0.9)
        image, target = cv2.GaussianBlur(image, (0, 0), soft), cv2.GaussianBlur(target, (0, 0), soft)
    return image, target


def product_picture(library, task, rng):
    cutout = library.product(task, rng)
    image = np.array(library.backdrop(int(rng.integers(640, 1000)), rng), np.float32, order="C")
    side = len(image)
    cutout = resized(cutout, min(1, side * math.exp(rng.uniform(math.log(0.06), math.log(0.95))) / max(cutout.shape[:2])))
    color, coverage = change_light(cutout[..., :3].copy(), rng), cutout[..., 3]
    if rng.random() < 0.5:
        color, coverage = color[:, ::-1], coverage[:, ::-1]
    corner = [rng.integers(0, side - length + 1) for length in coverage.shape]
    image, target = blend_in(image, color, coverage, corner, rng)
    return image, target, np.ones_like(target), np.zeros_like(target)


def exact_picture(library, task, size, odds, rng):
    for _ in range(MOST_SEARCHES):
        kind = rng.random()
        cutout = task not in ("add", "take off") and kind >= SHAPES_BELOW
        if library.products and task not in OF_A_PART and kind < PRODUCT_SHARE:
            made = product_picture(library, task, rng)
        else:
            made = composite(library, 768, rng) if cutout else shapes(task, rng)
        if made is None:
            continue
        image, target, trusted, earlier = made
        if task in LEAST_SHOWN and not shows(target, task):
            continue
        if task in ("restore", "spill"):
            earlier = with_mistake(target, task, rng)
        return look(image, target, trusted, earlier, size, odds, rng), cutout
    return None, False


def shape_outline(rng):
    kind, turn = rng.random(), rng.uniform(0, 2 * math.pi)
    if kind < 0.25:
        around, reach = np.linspace(0, 2 * math.pi, 48, endpoint=False), np.ones(48)
    elif kind < 0.6:
        around = np.sort(rng.uniform(0, 2 * math.pi, rng.integers(3, 8)))
        reach = rng.uniform(0.6, 1, len(around))
    else:
        around = np.linspace(0, 2 * math.pi, 96, endpoint=False)
        waves = range(1, rng.integers(3, 7))
        reach = 1 + sum(rng.uniform(-0.5, 0.5) / wave * np.sin(wave * around + rng.uniform(0, 2 * math.pi)) for wave in waves)
        reach = reach.clip(0.2) / reach.max()
    points = np.stack([np.cos(around) * reach, np.sin(around) * reach * rng.uniform(0.12, 1) ** 0.7], -1)
    return points @ np.array([[math.cos(turn), math.sin(turn)], [-math.sin(turn), math.cos(turn)]])


def with_limbs(points, side, rng):
    solid = np.zeros((side, side), np.uint8)
    cv2.fillPoly(solid, [np.round(points).astype(np.int32)], 255)
    middle, reach = points.mean(0), np.ptp(points, 0).max()
    along = np.linspace(0, 1, 24)[:, None]
    for _ in range(rng.integers(1, 6)):
        start, end = points[rng.integers(len(points), size=2)]
        if rng.random() < 0.3:
            end = start + rng.uniform(-0.8, 0.8, 2) * reach
        outward = (start + end) / 2 - middle
        bend = (start + end) / 2 + outward / (np.hypot(*outward) + 1) * reach * rng.uniform(0.15, 0.9)
        limb = (1 - along) ** 2 * start + 2 * along * (1 - along) * bend + along**2 * end
        cv2.polylines(solid, [np.round(limb).astype(np.int32)], False, 255, max(3, round(reach * rng.uniform(0.03, 0.2))))
    return [edge[:, 0] for edge in cv2.findContours(solid, cv2.RETR_CCOMP, cv2.CHAIN_APPROX_SIMPLE)[0]]


def shape_color(colors, rng):
    if colors and rng.random() < 0.35:
        return (colors[rng.integers(len(colors))] * rng.uniform(0.65, 1.35) + rng.uniform(-0.04, 0.04, 3)).clip(0.01, 1)
    return rng.random(3) if rng.random() < 0.7 else np.full(3, rng.random())


def paint_shape(image, color, shade, cover):
    x, y, width, height = cv2.boundingRect(cover)
    part = slice(y, y + height), slice(x, x + width)
    share = cover[part].astype(np.float32) / 255
    lay_over(image[part], np.float32(color) * (shade[part] * share)[..., None], share)


def shapes(task, rng):
    side, count = 640, int(rng.integers(3, 16))
    image, owner, colors = np.empty((side, side, 3), np.float32), np.zeros((side, side), np.int32), [shape_color([], rng)]
    image[:] = colors[0]
    ink, inked, biggest = np.float32(rng.uniform(0, 0.25, 3)), rng.random() < 0.45, rng.uniform(0.25, 0.9)
    width = int(rng.integers(1, 7))
    for number in range(1, count + 1):
        points = shape_outline(rng) * side * math.exp(rng.uniform(math.log(0.02), math.log(biggest))) * 0.7 + rng.uniform(0.05, 0.95, 2) * side
        edges = with_limbs(points, side, rng) if rng.random() < WITH_LIMBS else [points]
        corners, cover = [np.round(edge * 16).astype(np.int32) for edge in edges], np.zeros((side, side), np.uint8)
        cv2.fillPoly(cover, corners, 255, cv2.LINE_AA, 4)
        colors.append(np.float32(shape_color(colors, rng)))
        shade = 1 + (smooth_noise((side, side), int(rng.integers(1, 5)), rng) - 0.5) * rng.uniform(0, 0.5) * (rng.random() < 0.6)
        paint_shape(image, colors[-1], shade, cover)
        if inked:
            line = np.zeros((side, side), np.uint8)
            cv2.polylines(line, corners, True, 255, width, cv2.LINE_AA, 4)
            paint_shape(image, ink, np.ones((side, side), np.float32), line)
        owner[cover > 127] = number
    if rng.random() < 0.5:
        image = image * (1 + (smooth_noise((side, side), int(rng.integers(40, 200)), rng)[..., None] - 0.5) * rng.uniform(0.02, 0.3))
    _, pieces, boxes, _ = cv2.connectedComponentsWithStats((owner == rng.permutation(np.unique(owner))[0]).astype(np.uint8), connectivity=4)
    if len(boxes) < 2:
        return None
    target = (pieces == 1 + boxes[1:, cv2.CC_STAT_AREA].argmax()).astype(np.float32)
    earlier = np.zeros_like(target)
    if task in ("add", "take off"):
        both = np.maximum(target, owner == rng.integers(0, count + 1))
        target, earlier = (both, target) if task == "add" else (target, both)
    return image, target, np.ones_like(target), earlier


def small_mark_means_something_else(look_of, task, cutout):
    return task in FROM_NOTHING and (cutout if look_of == "exact" else (task == "part") != (look_of == "drawing"))


def choose_task(library, rng):
    for _ in range(MOST_TRIES):
        look_of = LOOKS[rng.choice(len(LOOKS), p=LOOK_ODDS)]
        task = TASKS[rng.choice(len(TASKS), p=PICTURED_TASK_ODDS if look_of in ("photo", "art") else TASK_ODDS)]
        if library.offers(look_of, task):
            return look_of, task
    raise ValueError(NO_SUBJECT)


def make_example(library, size, input_size, rng, page=False):
    look_of, task = choose_task(library, rng)
    odds = PAGE_ODDS if page else LATER_ODDS if input_size > FINDING_INPUT else FINDING_ODDS
    for _ in range(MOST_TRIES):
        example, cutout = exact_picture(library, task, size, odds, rng) if look_of == "exact" else (outlined_picture(library, look_of, task, size, odds, rng), False)
        if example is None:
            continue
        image, target, trusted, earlier, beyond = example
        if (target > SOLID).mean() > SMALLEST_SHARE and (task not in LEAST_SHOWN or shows(target, task)):
            finished = np.full((size, size, 3), PADDING, np.uint8)
            finished[: image.shape[0], : image.shape[1]] = finish(image, rng)
            return finished, *(layer.astype(np.float32) for layer in (target, trusted, earlier)), np.float32(beyond), small_mark_means_something_else(look_of, task, cutout)
    raise ValueError(NO_SUBJECT)
