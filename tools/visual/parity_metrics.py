import base64
import hashlib
import io
import json
import math
import re
import zlib
from collections import defaultdict
from functools import lru_cache
from pathlib import Path

import numpy as np
from PIL import Image


BOUNDS_LIMIT = 1.0
FLAT_LIMIT = 2.0
PIXEL_DELTA = 5.0
FRACTION_LIMIT = 0.02
AA_BINS = 12


def srgb_lab(rgb):
    v = np.asarray(rgb, dtype=np.float32) / 255
    linear = np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)
    xyz = linear @ np.array([[0.4124564, 0.2126729, 0.0193339],
                             [0.3575761, 0.7151522, 0.1191920],
                             [0.1804375, 0.0721750, 0.9503041]], dtype=np.float32)
    xyz /= np.array([0.95047, 1., 1.08883], dtype=np.float32)
    e = 6 / 29
    f = np.where(xyz > e**3, np.cbrt(xyz), xyz / (3 * e**2) + 4 / 29)
    x, y, z = np.moveaxis(f, -1, 0)
    return np.stack([116 * y - 16, 500 * (x - y), 200 * (y - z)], axis=-1)


def _metric(value, limit, **info):
    return {"value": float(value), "limit": limit, "passed": bool(value <= limit), **info}


def _intersect(*boxes):
    return (max(b[0] for b in boxes), max(b[1] for b in boxes),
            min(b[2] for b in boxes), min(b[3] for b in boxes))


def _raster_bounds(rect, scale):
    x, y, w, h = rect
    return tuple(math.floor(v * scale + 0.5) for v in (x, y, x + w, y + h))


def _area(box):
    return max(0, box[2] - box[0]) * max(0, box[3] - box[1])


def _shift(box, x, y):
    return box[0] + x, box[1] + y, box[2] + x, box[3] + y


def _slice(image, box):
    return image[box[1]:box[3], box[0]:box[2]]


class Region:
    def __init__(self, frame, bounds, scale):
        if len(bounds) != 4 or not all(math.isfinite(v) for v in bounds) or min(bounds[2:]) <= 0:
            raise ValueError(f"Invalid logical bounds {bounds}")
        self.x, self.y, right, bottom = _raster_bounds(bounds, scale)
        self.frame = frame
        height, width = frame.rgb.shape[:2]
        self.visible = _shift(_intersect((self.x, self.y, right, bottom), (0, 0, width, height)), -self.x, -self.y)

    def pixels(self, channel, box):
        return _slice(getattr(self.frame, channel), _shift(box, self.x, self.y))


class Frame:
    def __init__(self, image):
        self.rgb = np.asarray(image.convert("RGB"))
        self.lab = np.empty(self.rgb.shape, dtype=np.float32)
        for y in range(0, len(self.rgb), 128):
            self.lab[y:y + 128] = srgb_lab(self.rgb[y:y + 128])
        equal_x = np.all(self.rgb[:, 1:] == self.rgb[:, :-1], axis=2)
        equal_y = np.all(self.rgb[1:] == self.rgb[:-1], axis=2)
        self.flat = np.zeros(self.rgb.shape[:2], dtype=bool)
        self.flat[1:-1, 1:-1] = (equal_x[1:-1, :-1] & equal_x[1:-1, 1:]
                                  & equal_y[:-1, 1:-1] & equal_y[1:, 1:-1])


def _ink(region, palette=None):
    box = region.visible
    if not _area(box):
        return None
    patch = region.pixels("rgb", box)
    if palette is None:
        border = np.concatenate((patch[0], patch[-1], patch[1:-1, 0], patch[1:-1, -1]))
        colors, counts = np.unique(border, axis=0, return_counts=True)
        bg = colors[counts.argmax()].astype(np.float32)
        distance = np.sum((patch - bg)**2, axis=-1)
        if distance.max() < 12**2:
            return None
        fg = np.median(patch[distance >= distance.max() * 0.95], axis=0)
    else:
        bg, fg = (np.asarray(c, dtype=np.float32) for c in palette)
    direction = fg - bg
    norm = np.dot(direction, direction)
    if norm < 12**2:
        return None
    alpha = np.clip(((patch - bg) @ direction) / norm, 0, 1)
    core = alpha >= 0.5
    ys, xs = np.nonzero(core)
    if not xs.size:
        return None
    x0, y0 = region.x + box[0], region.y + box[1]
    bottoms = core.shape[0] - np.argmax(core[::-1], axis=0)[core.any(axis=0)]
    mono = np.max(np.abs(patch - (bg + alpha[:, :, None] * direction)), axis=-1) <= 2
    return {"alpha": alpha, "mono": mono, "bg": bg, "fg": fg,
            "baseline": y0 + int(np.bincount(bottoms).argmax()),
            "bounds": (x0 + int(xs.min()), y0 + int(ys.min()), x0 + int(xs.max()) + 1, y0 + int(ys.max()) + 1)}


def _edge_bin(alpha):
    return np.minimum((alpha * AA_BINS).astype(np.int32), AA_BINS - 1)


def _edge_candidates(a, b):
    return (a > 0) & (a < 1) & (b > 0) & (b < 1) & ((a >= 0.5) == (b >= 0.5))


def calibrate_font(gtk_image, gpu_image, gtk_bounds, gpu_bounds, *, text, scale=1, palette=None):
    if not text.strip() or not math.isfinite(scale) or scale <= 0:
        raise ValueError("Invalid font control text or scale")
    regions = [Region(Frame(image), bounds, scale) for image, bounds in
               ((gtk_image, gtk_bounds), (gpu_image, gpu_bounds))]
    inks = [_ink(r, palette) for r in regions]
    if any(ink is None for ink in inks):
        raise ValueError("Font calibration has no measurable glyphs")
    left, right = inks
    a, b = left["alpha"], right["alpha"]
    if a.shape != b.shape:
        raise ValueError("Font calibration crop sizes differ")
    core_a, core_b = a >= 0.5, b >= 0.5
    core_iou = np.logical_and(core_a, core_b).sum() / np.logical_or(core_a, core_b).sum()
    if core_iou < 0.60:
        raise ValueError(f"Font calibration glyph cores disagree (IoU {core_iou:.3f})")
    usable = _edge_candidates(a, b) & left["mono"] & right["mono"]
    if usable.sum() < 8:
        raise ValueError("Font calibration has too few shared antialiased edges")
    bins = _edge_bin(a)
    signed = b - a
    ranges = []
    for i in range(AA_BINS):
        samples = signed[usable & (bins == i)]
        if len(samples) < 4:
            ranges.append(None)
        else:
            low, high = np.percentile(samples, [2, 98])
            ranges.append([float(max(-0.20, min(0., low))), float(min(0.20, max(0., high)))])
    return {"text": text, "scale": scale, "coverage_ranges": ranges,
            "sample_edge_pixels": int(usable.sum()), "core_iou": float(core_iou),
            "ink_baselines": [v["baseline"] / scale for v in inks],
            "ink_bounds": [[c / scale for c in v["bounds"]] for v in inks]}


FONT_SPEC_FILE = Path(__file__).with_name("parity_font.json")
FONT_SPEC = json.loads(FONT_SPEC_FILE.read_bytes())
FONT_SPEC_SHA = hashlib.sha256(FONT_SPEC_FILE.read_bytes()).hexdigest()
PANGO_SCALE = 1024


def font_size_units(size):
    if not isinstance(size, (float, int)) or not math.isfinite(size) or size <= 0:
        return None
    return math.floor(size * PANGO_SCALE + 0.5)


def font_style_key(units, weight):
    if not isinstance(weight, (int, float)) or not math.isfinite(weight) or weight != int(weight):
        return None
    return f"{units}/{int(weight)}"


def _fixed_glyph_reference(images, samples, row, theme, scale):
    cell_w, cell_h = (round(v * scale) for v in FONT_SPEC["cell"])
    cols = FONT_SPEC["columns"]
    glyphs = FONT_SPEC["glyphs"]
    height = math.ceil(len(glyphs) / cols) * cell_h
    strip = (0, row * height, cols * cell_w, (row + 1) * height)
    tiles = [np.array(image.crop(strip)) for image in images]
    bg, fg = (255, 0) if theme == "light" else (0, 255)
    for tile in tiles:
        if np.all(tile == bg, axis=-1).mean() < 0.5 or not np.any(np.max(np.abs(tile.astype(int) - fg), axis=-1) <= 24):
            raise ValueError("Font reference glyph or background colours contradict the declared theme")
    supported = []
    excluded = {}
    for i, char in enumerate(glyphs):
        x, y = i % cols * cell_w, i // cols * cell_h
        patches = [tile[y:y + cell_h, x:x + cell_w] for tile in tiles]
        cores = [np.abs(patch.astype(float).mean(axis=2) - bg) >= 127.5 for patch in patches]
        union = np.logical_or(*cores).sum()
        why = None
        if not all(char in arm["verified_chars"] for arm in samples):
            why = "missing glyph or alternate face"
        elif char == " ":
            if any(np.any(patch != bg) for patch in patches):
                why = "ink in space"
        elif not union or any(not v.any() for v in cores):
            why = "missing core ink"
        else:
            overlap = float(np.logical_and(*cores).sum() / union)
            extents = [(xs.min(), ys.min(), xs.max(), ys.max()) for ys, xs in map(np.nonzero, cores)]
            if overlap < 0.60 or max(abs(a - b) for a, b in zip(*extents)) > scale:
                why = f"fixed-origin shape differs (core IoU {overlap:.3f})"
        if why is None:
            supported.append(char)
        else:
            excluded[char] = why
            for patch in patches:
                patch[:] = bg
    result = {"verified_chars": "".join(supported), "excluded_glyphs": excluded}
    try:
        if not any(c != " " for c in supported):
            raise ValueError("No common fixed-origin glyph shapes")
        bounds = [0, 0, cols * cell_w / scale, height / scale]
        gtk, gpu = (Image.fromarray(tile) for tile in tiles)
        result.update(calibrate_font(gtk, gpu, bounds, bounds, text="".join(supported),
                                     scale=scale, palette=([bg] * 3, [fg] * 3)))
        result["status"] = "measured"
    except ValueError as exc:
        result.update(status="unsupported", reason=str(exc))
    return result


def load_font_reference(directory, host, *, run_id, theme, scale):
    if theme not in ("light", "dark") or scale <= 0 or int(scale) != scale:
        raise ValueError("Invalid native font reference theme or scale")
    glyphs, columns = FONT_SPEC["glyphs"], FONT_SPEC["columns"]
    w, h = FONT_SPEC["cell"]
    styles = FONT_SPEC["styles"]
    size = [columns * w, math.ceil(len(glyphs) / columns) * h * len(styles)]
    bg, fg = (255, 0) if theme == "light" else (0, 255)
    directory = Path(directory)
    try:
        data = json.loads((directory / "font-calibration.json").read_text())
        encoded = (directory / "font-calibration.png").read_bytes()
        expected = {"schema": FONT_SPEC["schema"], "spec_sha256": FONT_SPEC_SHA,
                    "run_id": run_id, "host": host, "theme": theme, "scale": scale,
                    "size": size, "foreground": [fg] * 3, "background": [bg] * 3,
                    "png_sha256": hashlib.sha256(encoded).hexdigest()}
        if not isinstance(data, dict) or any(data.get(k) != v for k, v in expected.items()):
            raise ValueError("Font reference identity, specification or digest differs from capture")
        with Image.open(io.BytesIO(encoded)) as image:
            if image.size != tuple(v * scale for v in size) or image.convert("RGBA").getchannel("A").getextrema() != (255, 255):
                raise ValueError("Invalid reference raster size or transparency")
            raster = image.convert("RGB")
    except (OSError, ValueError) as exc:
        raise ValueError(f"Cannot read {host} font calibration from {directory}: {exc}") from exc
    rows = data.get("samples")
    if not isinstance(rows, list) or len(rows) != len(styles):
        raise ValueError(f"{host} reference style set is incomplete")
    for sample, (units, weight) in zip(rows, styles):
        if (not isinstance(sample, dict) or sample.get("size_units") != units or sample.get("weight") != weight
                or sample.get("requested_family") != (FONT_SPEC["family"] if host == "gtk" else "sans-serif")
                or not isinstance(sample.get("resolved_style"), bool) or not isinstance(sample.get("verified_chars"), str)
                or not set(sample["verified_chars"]) <= set(glyphs)
                or "font_sha256" not in sample
                or sample["font_sha256"] is not None and not re.fullmatch(r"[0-9a-f]{64}", str(sample["font_sha256"]))):
            raise ValueError(f"Invalid native {host} style reference {units}/{weight}")
    return raster, rows


def load_font_calibration(gtk_dir, gpu_dir, *, run_id, theme, scale):
    references = [load_font_reference(directory, host, run_id=run_id, theme=theme, scale=scale)
                  for directory, host in ((gtk_dir,"gtk"), (gpu_dir,"gpu"))]
    images, samples = zip(*references)
    styles = FONT_SPEC["styles"]
    controls = {}
    for row, ((units, weight), left, right) in enumerate(zip(styles, *samples)):
        control = {"size_units": units, "size_px": units / PANGO_SCALE, "weight": weight, "family": FONT_SPEC["family"],
                   "gtk_requested_family": left["requested_family"], "gpu_requested_family": right["requested_family"],
                   "gtk_sha256": left["font_sha256"], "gpu_sha256": right["font_sha256"]}
        controls[font_style_key(units, weight)] = control
        invalid_faces = [f"{host} resolved {sample.get('family')!r} at requested weight {weight}"
                         for host, sample in (("gtk",left),("gpu",right))
                         if sample.get("family") != FONT_SPEC["family"] or not sample["resolved_style"] or not sample["font_sha256"]]
        if invalid_faces:
            control.update(status="unsupported", reason="Unverified face or weight: " + ", ".join(invalid_faces))
        elif left["font_sha256"] != right["font_sha256"]:
            control.update(status="unsupported", reason="GTK and GPU resolved different font files")
        else:
            control["font_sha256"] = left["font_sha256"]
            control.update(_fixed_glyph_reference(images, (left, right), row, theme, scale))
    return controls


TILE_SIZE = 8
TILE_FRACTION = 0.06
TILE_MIN_PIXELS = 4
REGION_PREVIEWS = 8


def _outside(rect, common):
    if not _area(common):
        return [rect] if _area(rect) else []
    l, t, r, b = rect
    x0, y0, x1, y1 = common
    return [v for v in ((l,t,r,y0), (l,y1,r,b), (l,y0,x0,y1), (x1,y0,r,y1)) if _area(v)]


def _pack(mask):
    if mask is None or not mask.any():
        return None
    return base64.b64encode(zlib.compress(np.packbits(mask).tobytes(), level=1)).decode("ascii")


@lru_cache(maxsize=8)
def _unpack(encoded, width, height):
    data = np.frombuffer(zlib.decompress(base64.b64decode(encoded)), dtype=np.uint8)
    return np.unpackbits(data, count=width * height).reshape(height, width)


def _region_stats(request, mask, common, extras, scale):
    within = _intersect(request, common)
    boxes = [_intersect(request, v) for v in extras]
    boxes = [v for v in boxes if _area(v)]
    count = sum(_area(v) for v in boxes)
    total = count + _area(within)
    if mask is not None and _area(within):
        tile = _slice(mask, _shift(within, -common[0], -common[1]))
        changed = int(np.count_nonzero(tile))
        if changed:
            xx, yy = (np.flatnonzero(tile.any(axis=k)) for k in (0, 1))
            boxes.append(_shift((int(xx[0]), int(yy[0]), int(xx[-1])+1, int(yy[-1])+1), *within[:2]))
            count += changed
    bounds = None
    if boxes:
        l, t = min(v[0] for v in boxes), min(v[1] for v in boxes)
        bounds = [l / scale, t / scale, (max(v[2] for v in boxes)-l) / scale, (max(v[3] for v in boxes)-t) / scale]
    return {"bounds": bounds, "pixels": count, "total_pixels": total, "fraction": count / total if total else 0.}


def region_evidence(metric, local_bounds, raw=False):
    scale = metric["scale"]
    request = _raster_bounds(local_bounds, scale)
    common = metric["common_pixels"]
    data = metric.get("raw_mask", metric["mask"]) if raw else metric["mask"]
    mask = _unpack(data, common[2] - common[0], common[3] - common[1]) if data else None
    return _region_stats(request, mask, common, metric["exclusive_pixels"], scale)


def _local_result(raw, mask, common, visible, scale):
    extras = [box for rect in visible for box in _outside(rect, common)]
    minimum = math.ceil(TILE_MIN_PIXELS * scale**2)
    output = {"scale": scale, "tile_logical_px": TILE_SIZE, "minimum_pixels": minimum,
              "common_pixels": common, "exclusive_pixels": extras, "mask": _pack(mask)}
    if raw is not mask:
        output["raw_mask"] = _pack(raw)
    regions = [_region_stats(box, None, common, extras, scale) for box in extras]
    peak = float(any(x["pixels"] >= minimum for x in regions))
    if output["mask"]:
        h, w = mask.shape
        size = max(1, round(TILE_SIZE * scale))
        stride = max(1, size // 2)
        ys, xs = np.arange(0, h, stride), np.arange(0, w, stride)
        ye, xe = np.minimum(ys + size, h), np.minimum(xs + size, w)
        integral = np.zeros((h+1, w+1), dtype=np.int32)
        np.cumsum(mask, axis=0, dtype=np.int32, out=integral[1:, 1:])
        np.cumsum(integral[1:, 1:], axis=1, out=integral[1:, 1:])
        pixels = (integral[np.ix_(ye, xe)] - integral[np.ix_(ys, xe)]
                  - integral[np.ix_(ye, xs)] + integral[np.ix_(ys, xs)])
        scores = np.where(pixels >= minimum, pixels / np.outer(ye - ys, xe - xs), 0.)
        peak = max(peak, float(scores.max()))
        for _ in range(REGION_PREVIEWS):
            iy, ix = np.unravel_index(scores.argmax(), scores.shape)
            if not scores[iy, ix]:
                break
            sample = _shift((int(xs[ix]), int(ys[iy]), int(xe[ix]), int(ye[iy])), *common[:2])
            regions.append(_region_stats(sample, mask, common, extras, scale))
            scores[(ys < ye[iy])[:, None] & (ye > ys[iy])[:, None]
                   & (xs < xe[ix])[None, :] & (xe > xs[ix])[None, :]] = 0.
    return _metric(peak, TILE_FRACTION, regions=regions, **output)


def bounds_metric(bounds):
    edges = [(x, y, w, h, x + w, y + h) for x, y, w, h in bounds]
    return _metric(max(abs(a - b) for a, b in zip(*edges)), BOUNDS_LIMIT)


class RasterMetrics:
    def __init__(self, gtk_image, gpu_image, scale=1):
        if not math.isfinite(scale) or scale <= 0:
            raise ValueError("Invalid capture scale")
        self.frames = Frame(gtk_image), Frame(gpu_image)
        self.scale = scale
        self.text_edges = defaultdict(list)

    def _regions(self, bounds):
        return tuple(Region(frame, rect, self.scale) for frame, rect in zip(self.frames, bounds))

    @staticmethod
    def _difference(left, right, box):
        return np.linalg.norm(left.pixels("lab", box) - right.pixels("lab", box), axis=2)

    def _font_edges(self, parents, regions, inks, calibration):
        if not calibration or calibration["scale"] != self.scale or any(i is None for i in inks):
            return None
        a, b = inks
        if any(np.linalg.norm(srgb_lab(a[c]) - srgb_lab(b[c])) > FLAT_LIMIT for c in ("bg", "fg")):
            return None
        positioned = [_shift(r.visible, r.x - p.x, r.y - p.y) for r, p in zip(regions, parents)]
        box = _intersect(*(p.visible for p in parents), *positioned)
        if not _area(box):
            return None
        local = [_shift(box, -p[0], -p[1]) for p in positioned]
        x, y = [_slice(ink["alpha"], rect) for ink, rect in zip(inks, local)]
        mono = _slice(a["mono"], local[0]) & _slice(b["mono"], local[1])
        ranges = np.array([v if v is not None else [1., -1.] for v in calibration["coverage_ranges"]])
        lo, hi = np.moveaxis(ranges[_edge_bin(x)], -1, 0)
        allowed = mono & _edge_candidates(x, y) & (y - x >= lo) & (y - x <= hi)
        if not allowed.any():
            return None
        return _shift(box, parents[0].x, parents[0].y), allowed

    def _text_regions(self, bounds, text_bounds):
        return self._regions([rect if rect is not None else box for rect, box in zip(text_bounds, bounds)])

    def prime_text(self, gtk_bounds, gpu_bounds, *, gtk_text_bounds=None, gpu_text_bounds=None, calibration):
        bounds = gtk_bounds, gpu_bounds
        left, right = self._regions(bounds)
        regions = self._text_regions(bounds, (gtk_text_bounds, gpu_text_bounds))
        patch = self._font_edges((left, right), regions, [_ink(r) for r in regions], calibration)
        if patch:
            self.text_edges[right.x - left.x, right.y - left.y].append(patch)

    def measure(self, gtk_bounds, gpu_bounds, *, text=False, gtk_text_bounds=None, gpu_text_bounds=None,
                gtk_baseline=None, gpu_baseline=None, calibration=None):
        bounds = (gtk_bounds, gpu_bounds)
        left, right = self._regions(bounds)
        view = _intersect(left.visible, right.visible)
        common = _area(view)
        total = _area(left.visible) + _area(right.visible) - common
        out = {"bounds_px": bounds_metric(bounds)}
        visible = left.visible, right.visible
        if not common:
            out["local_fraction"] = _local_result(None, None, view, visible, self.scale)
            out["interior_fraction"] = _metric(1., FRACTION_LIMIT, pixels=total)
            return out
        delta = self._difference(left, right, view)
        different = delta > PIXEL_DELTA
        patches = self.text_edges.get((right.x - left.x, right.y - left.y), [])
        raw = total - common + int(different.sum())
        flat = left.pixels("flat", view) & right.pixels("flat", view)
        if flat.any():
            out["flat_delta_e"] = _metric(delta[flat].max(), FLAT_LIMIT, pixels=int(flat.sum()))
        if text:
            ink_regions = self._text_regions(bounds, (gtk_text_bounds, gpu_text_bounds))
            inks = [_ink(r) for r in ink_regions]
            if any(ink is None for ink in inks):
                out["text_ink_missing"] = _metric(1, 0)
            else:
                a, b = inks
                relative = [_shift(ink["bounds"], -r.x, -r.y) for ink, r in zip(inks, (left, right))]
                baseline = abs((a["baseline"] - left.y) - (b["baseline"] - right.y)) / self.scale
                extent = max(abs(l - r) for l, r in zip(*relative)) / self.scale
                ink_baseline = _metric(baseline, BOUNDS_LIMIT, method="modal_column_ink_bottom")
                if gtk_baseline is not None and gpu_baseline is not None:
                    reported = abs((gtk_baseline - gtk_bounds[1]) - (gpu_baseline - gpu_bounds[1]))
                    out["baseline_px"] = _metric(reported, BOUNDS_LIMIT, method="layout")
                    out["ink_baseline_px"] = ink_baseline
                else:
                    out["baseline_px"] = ink_baseline
                out["extent_px"] = _metric(extent, BOUNDS_LIMIT)
                if calibration:
                    patch = self._font_edges((left, right), ink_regions, inks, calibration)
                    if patch:
                        patches = [*patches, patch]
        calibrated = different
        global_view = _shift(view, left.x, left.y)
        for box, allowed in patches:
            sub = _intersect(global_view, box)
            if not _area(sub):
                continue
            slot = _shift(sub, -global_view[0], -global_view[1])
            eligible = _slice(allowed, _shift(sub, -box[0], -box[1]))
            if (_slice(calibrated, slot) & eligible).any():
                if calibrated is different:
                    calibrated = different.copy()
                _slice(calibrated, slot)[:] &= ~eligible
        exempt = 0 if calibrated is different else int(different.sum() - calibrated.sum())
        out["local_fraction"] = _local_result(different, calibrated, view, visible, self.scale)
        out["interior_fraction"] = _metric((raw - exempt) / total, FRACTION_LIMIT,
                                            pixels=total, raw_fraction=raw / total, aa_pixels=exempt)
        return out

    def crops(self, gtk_bounds, gpu_bounds):
        left, right = self._regions((gtk_bounds, gpu_bounds))
        available = [r.visible for r in (left, right) if _area(r.visible)]
        if not available:
            return tuple(Image.new("RGB", (1, 1), "magenta") for _ in range(3))
        x, y = min(b[0] for b in available), min(b[1] for b in available)
        w = min(max(f.rgb.shape[1] for f in self.frames), max(b[2] for b in available) - x)
        h = min(max(f.rgb.shape[0] for f in self.frames), max(b[3] for b in available) - y)
        window = x, y, x + w, y + h
        panels = []
        for region in (left, right):
            tile = Image.new("RGB", (w, h), "magenta")
            box = _intersect(region.visible, window)
            if _area(box):
                tile.paste(Image.fromarray(region.pixels("rgb", box)), (box[0] - x, box[1] - y))
            panels.append(tile)
        heat = Image.new("RGB", (w, h), "magenta")
        box = _intersect(left.visible, right.visible, window)
        if _area(box):
            delta = self._difference(left, right, box)
            strength = np.clip(delta * 8, 0, 255).astype("uint8")
            colors = np.stack([strength, np.where(delta > PIXEL_DELTA, 0, strength), np.zeros_like(strength)], axis=2)
            heat.paste(Image.fromarray(colors), (box[0] - x, box[1] - y))
        return *panels, heat
