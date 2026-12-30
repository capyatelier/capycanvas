import json
import math
import pickle
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np

from examples import LEAST_SHOWN, NARROW_REACH, SMALL_SIDE
from labels import side_by_side
from regions import narrow_parts

cv2.setNumThreads(1)
cv2.ocl.setUseOpenCL(False)

SIZE, ACROSS = 1280, 4
TILES = ACROSS**2
SEED = 4711
THREE = np.ones((3, 3), np.uint8)

INKS = {
    "CalligraphyPen": (6, 14),
    "AntiquePen": (4, 10),
    "BlottyInk": (5, 11),
    "FloodedReedPen": (6, 13),
    "PermanentFineMarker": (5, 12),
    "BrushNib": (6, 14),
    "BulletTip": (5, 12),
    "Rigger": (5, 12),
    "DryScript": (7, 16),
    "SplitLiner": (7, 15),
}
PENCILS = {
    "Woodless": (5, 12),
    "PastelPencil": (6, 14),
    "Drafting4H": (4, 9),
    "BlackboardChalk": (8, 18),
    "CrumblingCharcoal": (8, 18),
    "LightCharcoal": (8, 18),
    "DeepCharcoal": (8, 18),
    "PavementChalk": (9, 20),
}
SHADES = {
    "Spray": (90, 220),
    "SprayCan": (90, 220),
    "BroadCharcoal": (60, 140),
    "CharcoalVeil": (60, 140),
    "SoftLayeredGouache": (50, 130),
    "PastelStipple": (50, 120),
}
PAINTS = {
    "Mongoose": (50, 150),
    "AllaPrima": (50, 150),
    "PorousGouache": (50, 150),
    "DryFlat": (50, 150),
    "AcrylicFan": (60, 160),
    "Scumble": (50, 150),
    "PaintRoller": (80, 180),
    "DraggedCharcoal": (50, 140),
    "Chisel": (30, 90),
    "PaintMarkerChisel": (30, 90),
}
KINDS = ("line art", "broken line", "pencil line", "partly filled", "filled", "filled and shaded")
ODDS = (0.3, 0.12, 0.23, 0.13, 0.11, 0.11)
UNPAINTED = KINDS[:3]


def disk(diameter):
    side = int(diameter) | 1
    return cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (side, side))


def largest(mask):
    count, labels, boxes, _ = cv2.connectedComponentsWithStats(mask.astype(np.uint8))
    if count <= 1:
        return mask
    return labels == 1 + boxes[1:, cv2.CC_STAT_AREA].argmax()


def over(page, color, alpha):
    page += (np.asarray(color, np.float32) - page) * alpha[..., None]


def pick(brushes, rng):
    brush = list(brushes)[rng.integers(len(brushes))]
    return brush, rng.uniform(*brushes[brush])


def hue(rng):
    hsv = np.float32([[[rng.uniform(0, 360), rng.beta(1.6, 2.6), rng.uniform(0.35, 1)]]])
    return cv2.cvtColor(hsv, cv2.COLOR_HSV2RGB)[0, 0]


def smooth(points, sigma, closed):
    count = len(points)
    radius = min(max(1, int(3 * sigma)), count - 1) if count > 1 else 0
    if radius < 1:
        return points
    kernel = np.exp(-(np.arange(-radius, radius + 1) ** 2) / (2 * sigma**2))
    kernel /= kernel.sum()
    padded = np.pad(points, ((radius, radius), (0, 0)), mode="wrap" if closed else "edge")
    return np.stack([np.convolve(padded[:, axis], kernel, "valid") for axis in (0, 1)], 1)


def spaced(points, step):
    distance = np.r_[0, np.cumsum(np.hypot(*np.diff(points, axis=0).T))]
    if distance[-1] < step * 2:
        return None
    at = np.arange(0, distance[-1], step)
    return np.stack([np.interp(at, distance, points[:, axis]) for axis in (0, 1)], 1)


def wander(count, step, rng, size, reach):
    knots = max(4, int(count * step / reach) + 3)
    curve = smooth(rng.normal(0, 1, (knots, 2)), 1, False)
    at = np.linspace(1, knots - 2, count)
    return np.stack([np.interp(at, np.arange(knots), curve[:, axis]) for axis in (0, 1)], 1) * size


def pressed(count, rng, base, taper):
    along = np.linspace(0, 1, count)
    wave = base + 0.12 * wander(count, 1, rng, 1, count / 4)[:, 0]
    ends = np.minimum(1, np.minimum(along, 1 - along) / max(taper, 1e-3) + 0.25)
    return np.clip(wave * ends, 0.05, 1)


def loose_curve(rng):
    turns = int(rng.integers(3, 6))
    points = [rng.uniform(0.2, 0.8, 2)]
    heading = rng.uniform(0, 6.28)
    for _ in range(turns):
        heading += rng.normal(0, 1)
        step = rng.uniform(0.15, 0.32) * np.array([math.cos(heading), math.sin(heading)])
        points.append(np.clip(points[-1] + step, 0.1, 0.9))
    return spaced(smooth(np.repeat(np.array(points) * SIZE, 40, 0), 22, False), 5)


def patch_strokes(area, width, rng):
    ys, xs = np.nonzero(area)
    middle = np.array([xs.mean(), ys.mean()])
    turn = rng.uniform(0, math.pi)
    along = np.array([math.cos(turn), math.sin(turn)])
    across = np.array([-math.sin(turn), math.cos(turn)])
    offset = np.stack([xs, ys], 1) - middle
    u, v = offset @ along, offset @ across
    strokes = []
    for row in np.arange(v.min() + width * 0.3, v.max(), width * 0.55):
        on = u[np.abs(v - row) < 1]
        if len(on) < 5:
            continue
        ordered = np.sort(on)
        cuts = np.flatnonzero(np.diff(ordered) > width * 0.5)
        for part in np.split(ordered, cuts + 1):
            if part[-1] - part[0] <= width * 0.4:
                continue
            ends = np.array([middle + along * part[0] + across * row, middle + along * part[-1] + across * row])
            path = spaced(ends, 5)
            if path is not None:
                strokes.append(path + wander(len(path), 5, rng, width * 0.05, 80))
    return strokes


class Sheet:
    def __init__(self):
        self.strokes, self.time = [], 0.0

    def add(self, path, pressure, brush, width, tile, color=(0, 0, 0), tilt=65, speed=900):
        count = len(path)
        step = np.hypot(*np.diff(path, axis=0).T).sum() / max(1, count - 1)
        times = np.arange(count) * step / speed
        row, column = divmod(tile, ACROSS)
        samples = [
            [round(float(t), 4), round(float(x + column * SIZE), 2), round(float(y + row * SIZE), 2), round(float(p), 3), tilt, 40]
            for t, (x, y), p in zip(times, path, pressure)
        ]
        self.strokes.append(
            dict(
                start_s=round(self.time, 4),
                brush=dict(preset=brush, diameter_px=float(width)),
                color_linear=[float(v) for v in color],
                samples=samples,
            )
        )
        self.time += times[-1] + 0.03


def draw_line(sheet, tile, path, closed, brush, width, rng, broken, passes, base):
    path = spaced(np.vstack([path, path[:1]]) if closed else path, 4)
    if path is None:
        return None
    true = path + wander(len(path), 4, rng, rng.uniform(0.4, 1.4), 60)
    ease = min(12, len(true))
    if closed:
        true[-ease:] += (true[0] - true[-1]) * np.linspace(0, 1, ease)[:, None]
    for number in range(passes):
        line = true if number == 0 else path + wander(len(path), 4, rng, rng.uniform(1.5, 4), 90)
        at = 0
        while at < len(line) - 3:
            end = min(len(line), at + int(rng.uniform(30, 130)))
            if len(line) - end < 12:
                end = len(line)
            piece = line[max(0, at - 1) : end]
            sheet.add(piece, pressed(len(piece), rng, base, 0.08 if passes == 1 else 0.2), brush, width, tile)
            gap = int(rng.integers(2, 8)) if broken and rng.random() < 0.45 else -int(rng.integers(1, 4))
            at = max(at + 1, end + gap)
    return true


def lines_of(shape, at):
    mask, regions = shape["mask"], shape["regions"]
    found = []
    for contour in cv2.findContours(np.pad(mask, 2).astype(np.uint8), cv2.RETR_CCOMP, cv2.CHAIN_APPROX_NONE)[0]:
        if len(contour) > 40:
            found.append(("outer", smooth(contour[:, 0].astype(float) - 2 + at, 3, True)))
    deep = cv2.erode(np.pad(mask, 1).astype(np.uint8), THREE)[1:-1, 1:-1] > 0
    for region in range(1, regions.max() + 1):
        higher = cv2.dilate((regions > region).astype(np.uint8), THREE) > 0
        for contour in cv2.findContours(np.pad(regions == region, 1).astype(np.uint8), cv2.RETR_CCOMP, cv2.CHAIN_APPROX_NONE)[0]:
            points = contour[:, 0] - 1
            inside = higher[points[:, 1], points[:, 0]] & deep[points[:, 1], points[:, 0]]
            if inside.all():
                runs = [points]
            elif not inside.any():
                continue
            else:
                start = int(np.argmin(inside))
                points, inside = np.roll(points, -start, 0), np.roll(inside, -start)
                edges = np.flatnonzero(np.diff(np.r_[0, inside, 0]))
                runs = [points[a:b] for a, b in zip(edges[::2], edges[1::2])]
            found += [("inner", smooth(run.astype(float) + at, 3, False)) for run in runs if len(run) > 25]
    return found


def clear_of(path, front):
    at = path.round().astype(int).clip(0, SIZE - 1)
    ok = ~front[at[:, 1], at[:, 0]]
    if ok.all():
        return [(path, True)]
    if not ok.any():
        return []
    start = int(np.argmin(ok))
    path, ok = np.roll(path, -start, 0), np.roll(ok, -start)
    edges = np.flatnonzero(np.diff(np.r_[0, ok, 0]))
    return [(path[a:b], False) for a, b in zip(edges[::2], edges[1::2]) if b - a > 25]


def read_label(folder, name):
    raw = cv2.imread(str(folder / "labels" / f"{name}.png"), cv2.IMREAD_GRAYSCALE)
    if raw is None:
        return None
    return np.hsplit(raw, 2)[0].astype(np.float32) / 255


def candidates(folder):
    index = json.loads((folder / "index.json").read_text())
    found = []
    for record in index["pictures"]:
        if record.get("look") == "drawing":
            continue
        size = record.get("size")
        for outline in record["outlines"]:
            frame = outline.get("frame")
            if not frame or outline["whole"] is not None or outline.get("cut", False):
                continue
            x, y, right, bottom = frame
            width, height = right - x, bottom - y
            if min(width, height) <= 150 or outline.get("rating", 1.0) <= 0.9 or min(width, height) <= 0.22 * max(width, height):
                continue
            if x <= 2 or y <= 2 or (size and (right >= size[0] - 2 or bottom >= size[1] - 2)):
                continue
            found.append((record, outline))
    return found


def shape_of(folder, record, outline, rng, reach):
    x, y, right, bottom = outline["frame"]
    width, height = right - x, bottom - y
    image = cv2.imread(str(folder / record["file"]))
    if image is None:
        return None
    page_size = tuple(record["size"]) if "size" in record else image.shape[1::-1]
    if "size" not in record and (right >= page_size[0] - 2 or bottom >= page_size[1] - 2):
        return None
    if image.shape[1::-1] != page_size:
        image = cv2.resize(image, page_size, interpolation=cv2.INTER_AREA)
    subject = read_label(folder, outline["name"])
    if subject is None:
        return None
    scale = reach / max(width, height)
    size = max(8, round(width * scale)), max(8, round(height * scale))
    mask = cv2.GaussianBlur(cv2.resize(subject, size, interpolation=cv2.INTER_LINEAR), (0, 0), max(size) * 0.004) > 0.5
    count, labels, boxes, _ = cv2.connectedComponentsWithStats(mask.astype(np.uint8))
    if count < 2 or boxes[1:, cv2.CC_STAT_AREA].max() < 0.9 * mask.sum():
        return None
    mask = labels == 1 + boxes[1:, cv2.CC_STAT_AREA].argmax()
    if mask.sum() < 15000:
        return None

    inner = cv2.resize(image[y:bottom, x:right], size, interpolation=cv2.INTER_AREA if scale < 1 else cv2.INTER_CUBIC)
    lab = cv2.cvtColor(cv2.pyrMeanShiftFiltering(inner, 12, 22), cv2.COLOR_BGR2LAB).astype(np.float32)
    pixels = lab[mask]
    clusters = int(rng.integers(3, 7))
    cv2.setRNGSeed(int(rng.integers(1 << 30)))
    _, _, centers = cv2.kmeans(pixels[rng.integers(len(pixels), size=6000)], clusters, None, (3, 30, 0.5), 2, cv2.KMEANS_PP_CENTERS)
    nearest = np.stack([cv2.GaussianBlur((-((lab - center) ** 2).sum(2)).astype(np.float32), (0, 0), max(size) * 0.008) for center in centers]).argmax(0)
    regions, top, color = np.zeros(mask.shape, np.int32), 0, {}
    for cluster in range(clusters):
        pieces, piece_labels, stats, _ = cv2.connectedComponentsWithStats(((nearest == cluster) & mask).astype(np.uint8), connectivity=4)
        for piece in range(1, pieces):
            if stats[piece, cv2.CC_STAT_AREA] > 0.015 * mask.sum():
                top += 1
                regions[piece_labels == piece] = top
                color[top] = centers[cluster]
    if top == 0:
        return None
    distances = np.stack([cv2.GaussianBlur(cv2.distanceTransform((regions != number).astype(np.uint8), cv2.DIST_L2, 5), (0, 0), max(size) * 0.006) for number in range(1, top + 1)])
    regions = np.where(mask, distances.argmin(0) + 1, 0).astype(np.int32)

    parts = sorted(
        (other for other in record["outlines"] if other["whole"] == outline["name"] and other.get("rating", 1.0) > 0.85 and other.get("frame")),
        key=lambda other: -(other["frame"][2] - other["frame"][0]) * (other["frame"][3] - other["frame"][1]),
    )
    for part in parts[:8]:
        part_label = read_label(folder, part["name"])
        if part_label is None:
            continue
        u, v, s, t = part["frame"]
        full = np.zeros((page_size[1], page_size[0]), np.float32)
        full[v:t, u:s] = cv2.resize(part_label, (s - u, t - v))
        part_mask = (cv2.GaussianBlur(cv2.resize(full[y:bottom, x:right], size, interpolation=cv2.INTER_LINEAR), (0, 0), max(size) * 0.004) > 0.5) & mask
        if part_mask.sum() > 0.012 * mask.sum():
            top += 1
            regions[part_mask] = top
            color[top] = lab[part_mask].mean(0)

    for number in np.unique(regions[regions > 0]):
        if (regions == number).sum() < 0.008 * mask.sum():
            regions[regions == number] = 0
    kept = np.unique(regions[regions > 0])
    if len(kept) == 0:
        return None
    hole = (regions == 0) & mask
    if hole.any():
        nearest_kept = np.stack([cv2.distanceTransform((regions != number).astype(np.uint8), cv2.DIST_L2, 5) for number in kept]).argmin(0)
        regions[hole] = kept[nearest_kept][hole]
    rgb = {int(number): cv2.cvtColor(np.uint8([[color[int(number)]]]), cv2.COLOR_LAB2RGB)[0, 0] / 255.0 for number in np.unique(regions[regions > 0])}
    return dict(name=outline["name"], mask=mask, regions=regions, color=rgb, parts=len(parts))


def add_painted_ground(sheet, tile, base, rng):
    brush, _ = pick(PAINTS, rng)
    spread = rng.uniform(0.03, 0.14)
    to_linear = lambda c: np.clip(c, 0, 1) ** 2.2
    for y in np.arange(200, SIZE, 220):
        path = spaced(np.array([[200.0, y], [SIZE - 200.0, y]]), 20)
        sheet.add(path, np.ones(len(path)), "Monoline", 400, tile, to_linear(base))
    for _ in range(int(rng.integers(8, 18))):
        path = loose_curve(rng)
        if path is not None:
            sheet.add(path, pressed(len(path), rng, 0.8, 0.05), brush, rng.uniform(90, 260), tile, to_linear(base + rng.normal(0, spread, 3)))
    return brush


def add_shading(sheet, tile, mask, height, width, rng):
    brush, wide = pick(SHADES, rng)
    light = rng.uniform(0, 6.28)
    depth = cv2.GaussianBlur(mask.astype(np.float32), (0, 0), max(height, width) * 0.07)
    gy, gx = np.gradient(depth)
    side = (gx * math.cos(light) + gy * math.sin(light)) * mask
    for path in patch_strokes(side > np.percentile(side[mask], 70), wide * 0.8, rng):
        sheet.add(path, pressed(len(path), rng, 0.7, 0.15), brush, wide, tile)
    return brush


def plan_picture(index, tile, sheets, next_shape, rng):
    ink, shade, back = (group[-1] for group in sheets.values())
    kind = KINDS[rng.choice(len(KINDS), p=ODDS)]
    plain = kind in UNPAINTED
    draw = rng.random()
    ground = "paper" if draw < (0.62 if plain else 0.3) else "flat" if draw < (0.85 if plain else 0.6) else "painted"
    base = np.ones(3) * rng.uniform(0.9, 1) if ground == "paper" else hue(rng)
    row = dict(i=index, kind=kind, ground=ground, base=[float(v) for v in base], figures=[])
    if ground == "painted":
        row["back_brush"] = add_painted_ground(back, tile, base, rng)

    pencil = kind == "pencil line" or not plain and rng.random() < 0.3
    brush, width = pick(PENCILS if pencil else INKS, rng)
    passes = int(rng.integers(1, 4)) if pencil else 1
    broken = kind == "broken line" or rng.random() < 0.3
    ink_color = np.ones(3) * rng.uniform(0, 0.14) if rng.random() < 0.75 else hue(rng) * 0.45
    row.update(brush=brush, width=width, passes=passes, ink=[float(v) for v in ink_color], broken=bool(broken))

    front, kept = np.zeros((SIZE, SIZE), bool), []
    figure_count = 1 + int(rng.random() < 0.35) + int(rng.random() < 0.12)
    for number in range(figure_count):
        shape = next_shape(SIZE * rng.uniform(0.4, 0.85) * (1 if number == 0 else 0.85))
        height, width_px = shape["mask"].shape
        at = np.array([rng.uniform(16, SIZE - width_px - 16), rng.uniform(16, SIZE - height - 16)]).round()
        y, x = int(at[1]), int(at[0])
        full = np.zeros((SIZE, SIZE), np.uint8)
        full[y : y + height, x : x + width_px] = shape["regions"]
        full[front] = 0
        seen = full > 0
        if number and seen.sum() < 0.35 * shape["mask"].sum():
            continue
        blocked = cv2.dilate(front.astype(np.uint8), THREE, iterations=max(2, int(width * 0.5))) > 0
        edges = []
        for where, path in lines_of(shape, at):
            for run, whole in clear_of(path, blocked):
                stroke_width = width * (1 if where == "outer" else rng.uniform(0.6, 0.95))
                pressure = rng.uniform(0.6, 0.95) if pencil else 0.8
                drawn = draw_line(ink, tile, run, where == "outer" and whole, brush, stroke_width, rng, broken, passes, pressure)
                if drawn is not None and where == "outer" and number == 0:
                    edges.append(drawn)
        colors = {
            region_id: [float(v) for v in np.clip(c * rng.uniform(0.8, 1.15) + rng.normal(0, 0.06, 3), 0, 1)]
            for region_id, c in shape["color"].items()
        }
        partial = rng.uniform(0.25, 0.75)
        fill_chance = partial if kind == "partly filled" else 0 if plain else 1
        fills = {region_id: c for region_id, c in colors.items() if rng.random() < fill_chance}
        opaque = plain and ground != "paper" and rng.random() < 0.3
        body = [float(v) for v in (np.ones(3) * rng.uniform(0.9, 1))] if opaque else None
        row["figures"].append(dict(name=shape["name"], fills=fills, body=body))
        if kind == "filled and shaded":
            row["shade_brush"] = add_shading(shade, tile, seen, height, width_px, rng)
        kept.append((full, edges))
        front |= seen
    return row, kept


def plan(pictures_dir, work_dir, count, shard=0, shards=1, seed=SEED):
    pictures_dir, work_dir = Path(pictures_dir), Path(work_dir)
    rng = np.random.default_rng([seed, shard])
    pool = candidates(pictures_dir)
    order = rng.permutation(len(pool))[shard::shards]
    if len(order) == 0:
        raise ValueError(f"No usable shapes found in {pictures_dir}")
    sheets = {name: [] for name in ("ink", "shade", "back")}
    folder = work_dir / f"shard-{shard}"
    folder.mkdir(parents=True, exist_ok=True)
    pictures, at_pool = [], 0

    def next_shape(reach):
        nonlocal at_pool
        tried = 0
        while tried < len(order) * 2:
            record, outline = pool[order[at_pool % len(order)]]
            at_pool += 1
            tried += 1
            shape = shape_of(pictures_dir, record, outline, rng, reach)
            if shape is not None:
                return shape
        raise ValueError(f"Could not extract a usable shape from {pictures_dir}")

    for index in range(count):
        if index % TILES == 0:
            for group in sheets.values():
                group.append(Sheet())
        row, kept = plan_picture(index, index % TILES, sheets, next_shape, rng)
        with (folder / f"shape-{index}.pkl").open("wb") as handle:
            pickle.dump(kept, handle)
        pictures.append(row)

    for name, group in sheets.items():
        for number, sheet in enumerate(group):
            if sheet.strokes:
                scene = dict(canvas=dict(width_px=SIZE * ACROSS, height_px=SIZE * ACROSS), frames_per_second=8, strokes=sheet.strokes, snapshots_s=[round(sheet.time + 0.5, 3)])
                (folder / f"scene-{name}{number}.json").write_text(json.dumps(scene))
    (folder / "pictures.json").write_text(json.dumps(pictures))
    print(shard, len(pictures), "pool", len(pool), "used", at_pool, {name: [len(s.strokes) for s in group] for name, group in sheets.items()})
    return folder


def shard_dirs(work_dir):
    work_dir = Path(work_dir)
    if (work_dir / "pictures.json").exists():
        return [work_dir]
    return sorted(
        (path for path in work_dir.glob("shard-*") if path.is_dir() and (path / "pictures.json").exists()),
        key=lambda path: int(path.name.split("-", 1)[1]),
    )


def paint(work_dir, gpu_bench, workers=1):
    jobs = []
    for folder in shard_dirs(work_dir):
        out_dir = folder / "out"
        out_dir.mkdir(exist_ok=True)
        for scene in sorted(folder.glob("scene-*.json")):
            if not list(out_dir.glob(f"{scene.stem}_t*.png")):
                jobs.append((scene, out_dir))

    def run_one(job):
        scene, out_dir = job
        subprocess.run([str(gpu_bench), "--replay", str(scene), str(out_dir)], check=True)

    with ThreadPoolExecutor(max_workers=max(1, workers)) as pool:
        list(pool.map(run_one, jobs))
    return len(jobs)


def painted_ground(page, tile):
    _, labels = cv2.connectedComponents((tile.min(2) > 0.985).astype(np.uint8))
    border = np.unique(np.concatenate([labels[0], labels[-1], labels[:, 0], labels[:, -1]]))
    rim = np.isin(labels, border) & (labels > 0)
    merged = np.where(cv2.dilate(rim.astype(np.uint8), np.ones((15, 15), np.uint8))[..., None] > 0, page, tile)
    merged[:8], merged[-8:] = merged[8:9], merged[-9:-8]
    merged[:, :8], merged[:, -8:] = merged[:, 8:9], merged[:, -9:-8]
    return merged


def outline_shows(target):
    padded = np.pad(target, 2)
    scale = SMALL_SIDE / max(padded.shape)
    small = cv2.resize(padded.astype(np.float32), None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA) > 0.5
    narrow = narrow_parts(small, NARROW_REACH, NARROW_REACH)
    total = max(1, small.sum())
    return [name for name, part in narrow.items() if round(float(part.sum() / total), 4) > LEAST_SHOWN[name]]


def compose_picture(shard, row, kept, ink_tile, shade_tile, back_tile):
    page = np.ones((SIZE, SIZE, 3), np.float32) * np.float32(row["base"])
    if row["ground"] == "painted":
        page = painted_ground(page, back_tile)
    ink = 1 - ink_tile.mean(2)
    solid = cv2.GaussianBlur(ink, (0, 0), 1.2) > 0.3
    band = cv2.dilate((ink > 0.15).astype(np.uint8), THREE) > 0
    goals, taken, dropped_areas = [], np.zeros((SIZE, SIZE), bool), 0

    for number, ((full, edges), figure) in enumerate(zip(kept, row["figures"])):
        if number == 0 and edges:
            body_u8 = np.zeros((SIZE, SIZE), np.uint8)
            cv2.fillPoly(body_u8, [np.round(p * 8).astype(np.int32) for p in edges], 255, cv2.LINE_AA, 3)
            body = body_u8 > 127
        else:
            body = full > 0
        near = cv2.dilate(body.astype(np.uint8), THREE, iterations=max(1, int(row["width"] * 1.2))) > 0
        whole = largest((body | (solid & near)) & ~taken)
        grown = full.copy()
        for _ in range(12):
            grown = np.where(grown > 0, grown, cv2.dilate(grown, THREE))
        if figure["body"]:
            over(page, figure["body"], cv2.GaussianBlur((body & ~taken).astype(np.float32), (0, 0), 0.6))
        for region_id, color in figure["fills"].items():
            over(page, color, cv2.GaussianBlur(((grown == int(region_id)) & body & ~taken).astype(np.float32), (0, 0), 0.6))
        if shade_tile is not None:
            page *= 1 - 0.45 * ((1 - shade_tile.mean(2)) * (body & ~taken))[..., None]

        subject = f"drawing-{shard}-{row['i']}-{number}"
        goals.append((subject, None, whole, np.ones_like(whole)))
        line = cv2.dilate((cv2.morphologyEx(full, cv2.MORPH_GRADIENT, THREE) > 0).astype(np.uint8), disk(row["width"] * 1.4)) > 0
        for region_id in np.unique(full[full > 0]):
            want = (full == region_id) & ~line & ~band & ~taken
            if want.sum() < 2500:
                continue
            piece = largest(want)
            share = piece.sum() / max(1, whole.sum())
            deep = cv2.distanceTransform(piece.astype(np.uint8), cv2.DIST_L2, 5).max()
            if piece.sum() < 2500 or not 0.012 < share < 0.7 or 3.14 * deep**2 < 0.12 * piece.sum():
                dropped_areas += 1
                continue
            goals.append((f"{subject}-part{region_id}", subject, piece, ~(line | band | (want & ~piece))))
        taken |= whole

    over(page, row["ink"], ink)
    return page, goals, dropped_areas


def compose_shard(folder, drawings_dir, labels_dir):
    shard = folder.name.split("-", 1)[1] if folder.name.startswith("shard-") else "0"
    sheets, records, stats = {}, [], dict(lost=0, area=0)

    def read_tile(name, index):
        number = index // TILES
        if (name, number) not in sheets:
            for key in [key for key in sheets if key[1] != number]:
                sheets.pop(key)
            found = sorted((folder / "out").glob(f"scene-{name}{number}_t*.png"))
            sheets[name, number] = cv2.imread(str(found[0]))[..., ::-1] if found else None
        sheet = sheets[name, number]
        if sheet is None:
            return None
        row, column = divmod(index % TILES, ACROSS)
        return sheet[row * SIZE : (row + 1) * SIZE, column * SIZE : (column + 1) * SIZE].astype(np.float32) / 255

    for row in json.loads((folder / "pictures.json").read_text()):
        index = row["i"]
        ink_tile = read_tile("ink", index)
        if ink_tile is None:
            stats["lost"] += 1
            continue
        back_tile = read_tile("back", index) if row["ground"] == "painted" else None
        if row["ground"] == "painted" and back_tile is None:
            stats["lost"] += 1
            continue
        shade_tile = read_tile("shade", index) if "shade_brush" in row else None
        with (folder / f"shape-{index}.pkl").open("rb") as handle:
            kept = pickle.load(handle)

        page, goals, dropped = compose_picture(shard, row, kept, ink_tile, shade_tile, back_tile)
        stats["area"] += dropped
        name = f"drawing-{shard}-{index}"
        cv2.imwrite(str(drawings_dir / f"{name}.png"), (page.clip(0, 1)[..., ::-1] * 255).round().astype(np.uint8), [cv2.IMWRITE_PNG_COMPRESSION, 3])
        subjects = [label for label, whole, target, _ in goals if whole is None and target.any()]
        outlines = []
        for label, whole, target, trusted in goals:
            if not target.any():
                continue
            ys, xs = np.nonzero(target)
            x, y, right, bottom = max(0, int(xs.min()) - 24), max(0, int(ys.min()) - 24), min(SIZE, int(xs.max()) + 25), min(SIZE, int(ys.max()) + 25)
            cv2.imwrite(str(labels_dir / f"{label}.png"), side_by_side(target[y:bottom, x:right], trusted[y:bottom, x:right]))
            outlines.append(
                dict(
                    name=label,
                    frame=[x, y, right, bottom],
                    shows=outline_shows(target[y:bottom, x:right]),
                    whole=whole,
                    beside=[] if whole else [other for other in subjects if other != label],
                )
            )
        records.append(dict(file=f"drawings/{name}.png", look="drawing", outlines=outlines))
    print(shard, len(records), "pictures", sum(len(r["outlines"]) for r in records), "outlines", sum(o["whole"] is not None for r in records for o in r["outlines"]), "areas", stats)
    return records


def compose(pictures_dir, work_dir):
    pictures_dir, work_dir = Path(pictures_dir), Path(work_dir)
    drawings_dir, labels_dir = pictures_dir / "drawings", pictures_dir / "labels"
    drawings_dir.mkdir(parents=True, exist_ok=True)
    labels_dir.mkdir(parents=True, exist_ok=True)
    added = []
    for folder in shard_dirs(work_dir):
        added.extend(compose_shard(folder, drawings_dir, labels_dir))

    index_path = pictures_dir / "index.json"
    index = json.loads(index_path.read_text()) if index_path.exists() else dict(cutouts=[], backdrops=[], products={}, pictures=[])
    replaced = {entry["file"] for entry in added}
    index["pictures"] = [entry for entry in index["pictures"] if entry["file"] not in replaced] + added
    index_path.write_text(json.dumps(index))
    return added


def main():
    step = sys.argv[1]
    if step == "plan":
        pictures_dir, work_dir, count = sys.argv[2], sys.argv[3], int(sys.argv[4])
        shard, shards = map(int, sys.argv[5:7] or (0, 1))
        plan(pictures_dir, work_dir, count, shard, shards)
    elif step == "paint":
        work_dir, gpu_bench = sys.argv[2], sys.argv[3]
        workers = int(sys.argv[4]) if len(sys.argv) > 4 else 1
        paint(work_dir, gpu_bench, workers)
    elif step == "compose":
        compose(sys.argv[2], sys.argv[3])
    else:
        sys.exit(f"Unknown step: {step} (expected plan, paint, or compose)")


if __name__ == "__main__":
    main()
